use std::collections::HashMap;
use std::fmt::Write as _;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use anyhow::Context;
use jiff::Timestamp;
use jiff::tz::TimeZone;
use serde::{Deserialize, Serialize};

use crate::audio::{Region, samples_to_ms, speech_pieces, to_f32};
use crate::recording::{MeetingFile, RecordedMeeting, TrackFile, read_track};

pub const TRANSCRIPT_FILE: &str = "transcript.md";
/// A continued meeting's transcript until the new one is written.
pub const OLD_TRANSCRIPT_FILE: &str = "transcript.md.old";
/// What the transcriber recognised so far, piece by piece. Kept after the transcript is written,
/// so a stopped transcription and a continued meeting need no old audio.
pub const JOURNAL_FILE: &str = "transcribed.jsonl";
const JOIN_GAP_MS: i64 = 1_500;
const GHOSTS: &[&str] = &[
    "продолжение следует",
    "субтитры сделал",
    "субтитры создавал",
    "редактор субтитров",
    "спасибо за просмотр",
    "thank you for watching",
    "thanks for watching",
    "дякую за перегляд",
    "амара.орг",
    "amara.org",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Segment {
    pub start_ms: i64,
    pub end_ms: i64,
    pub text: String,
}

pub trait SpeechToText {
    fn transcribe(&mut self, samples: &[f32]) -> anyhow::Result<Vec<Segment>>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    pub at_ms: i64,
    pub end_ms: i64,
    pub speaker_id: String,
    pub speaker: String,
    pub me: bool,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Transcript {
    pub meeting: MeetingFile,
    pub lines: Vec<Line>,
}

/// One recognised phrase, from the meeting's start.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Said {
    pub at_ms: i64,
    pub end_ms: i64,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Entry {
    /// The model, language and way of cutting pieces the entries after it were made with.
    Setup { setup: String },
    /// One piece of a track: `start`..`end` in samples.
    Piece {
        track: String,
        start: usize,
        end: usize,
        said: Vec<Said>,
    },
    /// Every piece of a track is in: its audio is not needed again.
    Track { track: String, speech_ms: i64 },
}

/// Bumped when [`speech_pieces`] cuts differently, so old pieces are not mixed with new ones.
const PIECES_VERSION: u32 = 1;

/// What a journal entry depends on besides the audio: entries made with another model or
/// language are transcribed again where the audio is still there.
pub fn setup(model: &Path, language: &str) -> String {
    let model = model
        .file_name()
        .unwrap_or(model.as_os_str())
        .to_string_lossy();
    format!("{model} {language} pieces-{PIECES_VERSION}")
}

/// A track's key in the journal: its file name without the extension, which compressing the
/// audio to FLAC (and back) changes.
pub fn track_key(track: &TrackFile) -> String {
    match track.file.rsplit_once('.') {
        Some((stem, _)) => stem.to_string(),
        None => track.file.clone(),
    }
}

type PieceId = (String, usize, usize);

/// The transcriber's progress on disk (see [`JOURNAL_FILE`]). A line cut off by a kill or a
/// power loss is ignored.
#[derive(Default)]
pub struct Journal {
    file: Option<(std::fs::File, PathBuf)>,
    setup: Option<String>,
    pieces: HashMap<PieceId, Vec<Said>>,
    tracks: HashMap<String, i64>,
}

impl Journal {
    pub fn memory() -> Self {
        Self::default()
    }

    pub fn open(dir: &Path) -> anyhow::Result<Self> {
        let path = dir.join(JOURNAL_FILE);
        let bytes = std::fs::read(&path).unwrap_or_default();
        let mut journal = Self::parse(&bytes);
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .with_context(|| format!("cannot write {}", path.display()))?;
        // A line cut off by a kill: the next entry starts on a line of its own.
        if bytes.last().is_some_and(|b| *b != b'\n') {
            file.write_all(b"\n")?;
        }
        journal.file = Some((file, path));
        Ok(journal)
    }

    fn parse(bytes: &[u8]) -> Self {
        let mut journal = Self::default();
        for entry in bytes
            .split(|b| *b == b'\n')
            .filter_map(|l| serde_json::from_slice::<Entry>(l).ok())
        {
            journal.remember(entry);
        }
        journal
    }

    /// Whether every track of `recorded` can still be transcribed: done in its journal, or with
    /// its audio there.
    pub fn can_redo(recorded: &RecordedMeeting) -> bool {
        let bytes = std::fs::read(recorded.dir.join(JOURNAL_FILE)).unwrap_or_default();
        let journal = Self::parse(&bytes);
        recorded.meeting.tracks.iter().all(|track| {
            journal.tracks.contains_key(&track_key(track)) || audio_exists(recorded, track)
        })
    }

    /// Whether `track` is done and its audio is not needed.
    pub fn done(&self, track: &TrackFile) -> bool {
        self.tracks.contains_key(&track_key(track))
    }

    /// Makes `setup` the journal's: what was done with another one is forgotten for every track
    /// whose audio is still there, so it is transcribed again.
    pub fn adopt(&mut self, recorded: &RecordedMeeting, setup: &str) -> anyhow::Result<()> {
        if self.setup.as_deref() == Some(setup) {
            return Ok(());
        }
        for track in &recorded.meeting.tracks {
            if audio_exists(recorded, track) {
                let key = track_key(track);
                self.tracks.remove(&key);
                self.pieces.retain(|(k, _, _), _| *k != key);
            }
        }
        self.setup = Some(setup.to_string());
        // Written again without what was forgotten, so a later open does not bring it back.
        let Some((_, path)) = self.file.take() else {
            return Ok(());
        };
        let mut entries = vec![Entry::Setup {
            setup: setup.to_string(),
        }];
        entries.extend(
            self.pieces
                .iter()
                .map(|((track, start, end), said)| Entry::Piece {
                    track: track.clone(),
                    start: *start,
                    end: *end,
                    said: said.clone(),
                }),
        );
        entries.extend(self.tracks.iter().map(|(track, speech_ms)| Entry::Track {
            track: track.clone(),
            speech_ms: *speech_ms,
        }));
        let mut bytes = Vec::new();
        for entry in &entries {
            serde_json::to_writer(&mut bytes, entry)?;
            bytes.push(b'\n');
        }
        let partial = path.with_extension("jsonl.part");
        let mut file = std::fs::File::create(&partial)
            .with_context(|| format!("cannot write {}", partial.display()))?;
        file.write_all(&bytes)?;
        file.sync_data()?;
        std::fs::rename(&partial, &path)?;
        let file = std::fs::OpenOptions::new().append(true).open(&path)?;
        self.file = Some((file, path));
        Ok(())
    }

    fn remember(&mut self, entry: Entry) {
        match entry {
            Entry::Setup { setup } => self.setup = Some(setup),
            Entry::Piece {
                track,
                start,
                end,
                said,
            } => {
                self.pieces.insert((track, start, end), said);
            }
            Entry::Track { track, speech_ms } => {
                self.tracks.insert(track, speech_ms);
            }
        }
    }

    fn add(&mut self, entry: Entry) -> anyhow::Result<()> {
        if let Some((file, _)) = &mut self.file {
            let mut line = serde_json::to_vec(&entry)?;
            line.push(b'\n');
            file.write_all(&line)?;
            // A done track's audio may be deleted next: its entry must be on disk first.
            if matches!(entry, Entry::Track { .. }) {
                file.sync_data()?;
            }
        }
        self.remember(entry);
        Ok(())
    }

    /// What was said in `key`'s pieces, in order; only those of `only` when given.
    fn said(&self, key: &str, only: Option<&[Region]>) -> Vec<&Said> {
        let mut pieces: Vec<(&PieceId, &Vec<Said>)> = self
            .pieces
            .iter()
            .filter(|((track, start, end), _)| {
                track == key
                    && only.is_none_or(|o| o.iter().any(|r| r.start == *start && r.end == *end))
            })
            .collect();
        pieces.sort_by_key(|((_, start, _), _)| *start);
        pieces.into_iter().flat_map(|(_, said)| said).collect()
    }
}

fn audio_exists(recorded: &RecordedMeeting, track: &TrackFile) -> bool {
    let path = recorded.track_path(track);
    path.is_file()
        || ["wav", "flac"]
            .iter()
            .any(|ext| path.with_extension(ext).is_file())
}

/// How far a transcription is, in milliseconds of speech.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Progress {
    pub done_ms: i64,
    pub total_ms: i64,
}

impl Progress {
    /// The line the transcriber prints for the app.
    pub fn line(&self) -> String {
        format!("progress {} {}", self.done_ms, self.total_ms)
    }

    pub fn parse(line: &str) -> Option<Self> {
        let mut words = line.split_whitespace();
        (words.next()? == "progress").then_some(())?;
        Some(Self {
            done_ms: words.next()?.parse().ok()?,
            total_ms: words.next()?.parse().ok()?,
        })
    }

    pub fn percent(&self) -> u8 {
        if self.total_ms <= 0 {
            return 0;
        }
        (self.done_ms.clamp(0, self.total_ms) * 100 / self.total_ms) as u8
    }
}

/// A track's audio is read once to plan and once more when its turn comes, so only one track
/// is in memory at a time.
pub fn transcribe(
    recorded: &RecordedMeeting,
    stt: &mut dyn SpeechToText,
    journal: &mut Journal,
    progress: &mut dyn FnMut(Progress),
) -> anyhow::Result<Transcript> {
    let mut plan: Vec<(&TrackFile, String, Option<Vec<Region>>)> = Vec::new();
    let mut at = Progress::default();
    for track in &recorded.meeting.tracks {
        let key = track_key(track);
        if let Some(speech_ms) = journal.tracks.get(&key) {
            at.total_ms += speech_ms;
            at.done_ms += speech_ms;
            plan.push((track, key, None));
            continue;
        }
        let pieces = speech_pieces(&to_f32(&read_track(&recorded.track_path(track))?));
        for piece in &pieces {
            let ms = samples_to_ms(piece.end - piece.start);
            at.total_ms += ms;
            if journal
                .pieces
                .contains_key(&(key.clone(), piece.start, piece.end))
            {
                at.done_ms += ms;
            }
        }
        plan.push((track, key, Some(pieces)));
    }
    progress(at);
    for (track, key, pieces) in &plan {
        let Some(pieces) = pieces else {
            continue;
        };
        let mut samples = None;
        let mut speech_ms = 0;
        for piece in pieces {
            let ms = samples_to_ms(piece.end - piece.start);
            speech_ms += ms;
            let id = (key.clone(), piece.start, piece.end);
            if journal.pieces.contains_key(&id) {
                continue;
            }
            if samples.is_none() {
                samples = Some(to_f32(&read_track(&recorded.track_path(track))?));
            }
            let samples = samples.as_deref().unwrap_or_default();
            let offset = track.offset_ms + samples_to_ms(piece.start);
            let said = stt
                .transcribe(&samples[piece.start..piece.end])?
                .into_iter()
                .map(|segment| Said {
                    at_ms: offset + segment.start_ms,
                    end_ms: offset + segment.end_ms,
                    text: segment.text,
                })
                .collect();
            journal.add(Entry::Piece {
                track: id.0,
                start: id.1,
                end: id.2,
                said,
            })?;
            at.done_ms += ms;
            progress(at);
        }
        journal.add(Entry::Track {
            track: key.clone(),
            speech_ms,
        })?;
    }
    let mut lines = Vec::new();
    for (track, key, pieces) in &plan {
        for said in journal.said(key, pieces.as_deref()) {
            let text = clean(&said.text);
            if text.is_empty() {
                continue;
            }
            lines.push(Line {
                at_ms: said.at_ms,
                end_ms: said.end_ms,
                speaker_id: track.id.clone(),
                speaker: track.name.clone(),
                me: track.me,
                text,
            });
        }
    }
    lines.sort_by_key(|l| l.at_ms);
    Ok(Transcript {
        meeting: recorded.meeting.clone(),
        lines: joined(lines),
    })
}

pub fn transcribe_dir(
    dir: &Path,
    stt: &mut dyn SpeechToText,
    setup: &str,
    tz: &TimeZone,
    progress: &mut dyn FnMut(Progress),
) -> anyhow::Result<(PathBuf, usize)> {
    let recorded = RecordedMeeting::load(dir)?;
    let mut journal = Journal::open(dir)?;
    journal.adopt(&recorded, setup)?;
    let transcript = transcribe(&recorded, stt, &mut journal, progress)?;
    let path = dir.join(TRANSCRIPT_FILE);
    let partial = dir.join(format!("{TRANSCRIPT_FILE}.part"));
    std::fs::write(&partial, render(&transcript, tz))
        .with_context(|| format!("cannot write {}", partial.display()))?;
    std::fs::rename(&partial, &path)?;
    let _ = std::fs::remove_file(dir.join(OLD_TRANSCRIPT_FILE));
    Ok((path, transcript.lines.len()))
}

fn clean(text: &str) -> String {
    let text = text.trim();
    let lower = text.to_lowercase();
    if GHOSTS.iter().any(|g| lower.contains(g)) {
        return String::new();
    }
    if !text.chars().any(char::is_alphanumeric) {
        return String::new();
    }
    text.to_string()
}

fn joined(lines: Vec<Line>) -> Vec<Line> {
    let mut out: Vec<Line> = Vec::new();
    for line in lines {
        match out.last_mut() {
            Some(last)
                if last.speaker_id == line.speaker_id
                    && line.at_ms - last.end_ms <= JOIN_GAP_MS =>
            {
                last.text.push(' ');
                last.text.push_str(&line.text);
                last.end_ms = last.end_ms.max(line.end_ms);
            }
            _ => out.push(line),
        }
    }
    out
}

pub fn render(transcript: &Transcript, tz: &TimeZone) -> String {
    let meeting = &transcript.meeting;
    let start = local(meeting.started_ms, tz);
    let end = local(meeting.ended_ms, tz);
    let recorded_ms =
        meeting.ended_ms - meeting.started_ms - meeting.paused_for_ms(meeting.ended_ms);
    let minutes = (recorded_ms as f64 / 60_000.0).round() as i64;
    let where_ = if meeting.zones.is_empty() {
        "the open floor".to_string()
    } else {
        meeting.zones.join(", ")
    };
    let mut seen = std::collections::HashSet::new();
    let who: Vec<String> = meeting
        .tracks
        .iter()
        .filter(|t| seen.insert(t.id.as_str()))
        .map(|t| {
            if t.me {
                format!("{} (me)", t.name)
            } else {
                t.name.clone()
            }
        })
        .collect();

    let mut out = String::new();
    match &meeting.title {
        Some(title) => writeln!(out, "# {title}"),
        None => writeln!(out, "# {} · {}", start.strftime("%Y-%m-%d %H:%M"), where_),
    }
    .ok();
    let _ = writeln!(out);
    let _ = writeln!(
        out,
        "- **When:** {}–{} ({} min)",
        start.strftime("%Y-%m-%d %H:%M"),
        end.strftime("%H:%M"),
        minutes.max(1)
    );
    let _ = writeln!(out, "- **Where:** {where_}");
    let _ = writeln!(out, "- **Who:** {}", who.join(", "));
    let _ = writeln!(out);
    let _ = writeln!(out, "---");
    let _ = writeln!(out);
    if transcript.lines.is_empty() {
        let _ = writeln!(out, "_No speech was recognised._");
        let _ = writeln!(out);
    }
    // Pauses and notes go between the lines, by time; a note just as someone speaks comes first.
    let mut items: Vec<(i64, u8, String)> = transcript
        .lines
        .iter()
        .map(|line| {
            let text = format!(
                "**[{}] {}:** {}",
                clock(line.at_ms),
                line.speaker,
                line.text
            );
            (line.at_ms, 2, text)
        })
        .collect();
    for pause in &meeting.pauses {
        let (from, to) = (local(pause.from_ms, tz), local(pause.to_ms, tz));
        // A pause into another day says which.
        let until = if from.date() == to.date() {
            to.strftime("%H:%M").to_string()
        } else {
            to.strftime("%Y-%m-%d %H:%M").to_string()
        };
        let text = format!("_— Paused {}–{until} —_", from.strftime("%H:%M"));
        items.push((pause.from_ms - meeting.started_ms, 0, text));
    }
    for note in &meeting.notes {
        let at = note.at_ms - meeting.started_ms;
        items.push((at, 1, format!("📝 **[{}] Note:** {}", clock(at), note.text)));
    }
    items.sort_by_key(|(at, order, _)| (*at, *order));
    for (_, _, text) in items {
        let _ = writeln!(out, "{text}");
        let _ = writeln!(out);
    }
    out
}

/// The transcript with `title` as its heading, or None when it has no heading to replace.
pub fn retitled(text: &str, title: &str) -> Option<String> {
    let (first, rest) = text.split_once('\n').unwrap_or((text, ""));
    first
        .starts_with("# ")
        .then(|| format!("# {title}\n{rest}"))
}

fn local(ms: i64, tz: &TimeZone) -> jiff::Zoned {
    Timestamp::from_millisecond(ms)
        .unwrap_or(Timestamp::UNIX_EPOCH)
        .to_zoned(tz.clone())
}

fn clock(ms: i64) -> String {
    let s = ms.max(0) / 1_000;
    format!("{:02}:{:02}:{:02}", s / 3_600, s / 60 % 60, s % 60)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::Chunk;
    use crate::audio::Speaker;
    use crate::audio::tests::tone_i16;
    use crate::recording::Recording;

    struct Fake {
        calls: Vec<usize>,
    }

    impl SpeechToText for Fake {
        fn transcribe(&mut self, samples: &[f32]) -> anyhow::Result<Vec<Segment>> {
            self.calls.push(samples.len());
            let n = self.calls.len();
            Ok(vec![Segment {
                start_ms: 100,
                end_ms: samples_to_ms(samples.len()) - 100,
                text: format!(" phrase {n} "),
            }])
        }
    }

    fn speaker(id: &str, name: &str, me: bool) -> Speaker {
        Speaker {
            id: id.into(),
            name: name.into(),
            me,
        }
    }

    fn talk(rec: &mut Recording, who: &Speaker, at_ms: i64, ms: i64) {
        rec.push(&Chunk {
            speaker: who.clone(),
            at_ms,
            samples: tone_i16(ms, 0.3),
        })
        .unwrap();
    }

    #[test]
    fn interleaves_every_speaker_by_time_and_names_them() {
        let dir = tempfile::tempdir().unwrap();
        let me = speaker("u-me", "Igor", true);
        let anna = speaker("u-anna", "Anna", false);
        let mut rec = Recording::create(dir.path().join("m"), 0).unwrap();
        talk(&mut rec, &me, 1_000, 2_000);
        talk(&mut rec, &anna, 5_000, 2_000);
        talk(&mut rec, &me, 10_000, 1_000);
        rec.note_zone("Kitchen");
        let recorded = rec.finish().unwrap();

        let mut stt = Fake { calls: vec![] };
        let transcript =
            transcribe(&recorded, &mut stt, &mut Journal::memory(), &mut |_| {}).unwrap();
        let said: Vec<(String, i64)> = transcript
            .lines
            .iter()
            .map(|l| (l.speaker.clone(), l.at_ms / 1_000))
            .collect();
        assert_eq!(
            said,
            vec![("Igor".into(), 0), ("Anna".into(), 4), ("Igor".into(), 9)]
        );
        assert_eq!(
            stt.calls.len(),
            3,
            "only the speech regions are transcribed"
        );

        let text = render(&transcript, &TimeZone::UTC);
        assert!(text.starts_with("# 1970-01-01 00:00 · Kitchen\n"));
        assert!(
            text.contains("- **Who:** Igor (me), Anna\n")
                || text.contains("- **Who:** Anna, Igor (me)\n")
        );
        assert!(text.contains("**[00:00:04] Anna:** phrase"));
    }

    #[test]
    fn joins_one_speakers_close_lines_and_drops_ghost_phrases() {
        let line = |at_ms: i64, speaker: &str, text: &str| Line {
            at_ms,
            end_ms: at_ms + 1_000,
            speaker_id: format!("u-{speaker}"),
            speaker: speaker.into(),
            me: false,
            text: text.into(),
        };
        let joined = joined(vec![
            line(0, "Anna", "Hello"),
            line(1_500, "Anna", "there"),
            line(5_000, "Anna", "Later"),
            line(6_000, "Bob", "Hi"),
        ]);
        assert_eq!(joined.len(), 3);
        assert_eq!(joined[0].text, "Hello there");
        assert_eq!(clean("Продолжение следует..."), "");
        assert_eq!(clean(" ... "), "");
        assert_eq!(clean(" Привет "), "Привет");
    }

    #[test]
    fn two_people_with_the_same_name_stay_apart() {
        let dir = tempfile::tempdir().unwrap();
        let me = speaker("u-alex-1", "Alex", true);
        let other = speaker("u-alex-2", "Alex", false);
        let mut rec = Recording::create(dir.path().join("m"), 0).unwrap();
        talk(&mut rec, &me, 1_000, 1_000);
        talk(&mut rec, &other, 2_200, 1_000);
        let recorded = rec.finish().unwrap();
        let transcript = transcribe(
            &recorded,
            &mut Fake { calls: vec![] },
            &mut Journal::memory(),
            &mut |_| {},
        )
        .unwrap();
        let who: Vec<(&str, bool)> = transcript
            .lines
            .iter()
            .map(|l| (l.speaker_id.as_str(), l.me))
            .collect();
        assert_eq!(who, vec![("u-alex-1", true), ("u-alex-2", false)]);
    }

    struct FailsAfter {
        left: usize,
        calls: usize,
    }

    impl SpeechToText for FailsAfter {
        fn transcribe(&mut self, samples: &[f32]) -> anyhow::Result<Vec<Segment>> {
            if self.left == 0 {
                anyhow::bail!("killed");
            }
            self.left -= 1;
            self.calls += 1;
            Ok(vec![Segment {
                start_ms: 0,
                end_ms: samples_to_ms(samples.len()),
                text: format!("piece {}", self.calls),
            }])
        }
    }

    #[test]
    fn a_stopped_transcription_carries_on_from_its_journal() {
        let dir = tempfile::tempdir().unwrap();
        let anna = speaker("u-anna", "Anna", false);
        let mut rec = Recording::create(dir.path().join("m"), 0).unwrap();
        talk(&mut rec, &anna, 1_000, 1_000);
        talk(&mut rec, &anna, 5_000, 1_000);
        talk(&mut rec, &anna, 9_000, 1_000);
        let recorded = rec.finish().unwrap();

        let mut seen = Vec::new();
        let mut first = FailsAfter { left: 2, calls: 0 };
        let mut journal = Journal::open(&recorded.dir).unwrap();
        assert!(transcribe(&recorded, &mut first, &mut journal, &mut |p| seen.push(p)).is_err());
        drop(journal);
        assert_eq!(seen.first().unwrap().done_ms, 0);
        assert_eq!(seen.len(), 3, "the start and each piece done");
        let total = seen[0].total_ms;
        // A kill can cut the last line off, even inside a letter.
        let path = recorded.dir.join(JOURNAL_FILE);
        let mut bytes = std::fs::read(&path).unwrap();
        bytes.extend_from_slice("{\"kind\":\"piece\",\"said\":\"Пр".as_bytes());
        bytes.pop();
        std::fs::write(&path, bytes).unwrap();

        let mut seen = Vec::new();
        let mut second = FailsAfter { left: 5, calls: 0 };
        let mut journal = Journal::open(&recorded.dir).unwrap();
        let transcript =
            transcribe(&recorded, &mut second, &mut journal, &mut |p| seen.push(p)).unwrap();
        assert_eq!(second.calls, 1, "only the piece left over");
        assert_eq!(seen[0].total_ms, total);
        assert!(
            (60..80).contains(&seen[0].percent()),
            "two of three pieces: {:?}",
            seen[0]
        );
        assert_eq!(seen.last().unwrap().percent(), 100);
        let said: Vec<&str> = transcript.lines.iter().map(|l| l.text.as_str()).collect();
        assert_eq!(said, ["piece 1", "piece 2", "piece 1"]);

        // The same model does not transcribe it again; another one does, while the audio is there.
        let mut journal = Journal::open(&recorded.dir).unwrap();
        journal.adopt(&recorded, "small ru").unwrap();
        let mut same = FailsAfter { left: 5, calls: 0 };
        transcribe(&recorded, &mut same, &mut journal, &mut |_| {}).unwrap();
        assert_eq!(same.calls, 3, "the journal had no setup yet");
        let mut journal = Journal::open(&recorded.dir).unwrap();
        journal.adopt(&recorded, "small ru").unwrap();
        let mut same = FailsAfter { left: 5, calls: 0 };
        transcribe(&recorded, &mut same, &mut journal, &mut |_| {}).unwrap();
        assert_eq!(same.calls, 0);
        // Another setup stopped after one piece: what the old one did does not come back.
        let mut journal = Journal::open(&recorded.dir).unwrap();
        journal.adopt(&recorded, "large en").unwrap();
        let mut cut = FailsAfter { left: 1, calls: 0 };
        assert!(transcribe(&recorded, &mut cut, &mut journal, &mut |_| {}).is_err());
        drop(journal);
        let mut journal = Journal::open(&recorded.dir).unwrap();
        journal.adopt(&recorded, "large en").unwrap();
        let mut rest = FailsAfter { left: 5, calls: 0 };
        let transcript = transcribe(&recorded, &mut rest, &mut journal, &mut |_| {}).unwrap();
        assert_eq!(rest.calls, 2, "the two pieces the new setup lacks");
        let said: Vec<&str> = transcript.lines.iter().map(|l| l.text.as_str()).collect();
        assert_eq!(said, ["piece 1", "piece 1", "piece 2"]);

        // Once the track is done its audio is not needed again.
        std::fs::remove_dir_all(recorded.dir.join(crate::recording::AUDIO_DIR)).unwrap();
        assert!(Journal::can_redo(&recorded));
        let mut journal = Journal::open(&recorded.dir).unwrap();
        let again = transcribe(
            &recorded,
            &mut FailsAfter { left: 0, calls: 0 },
            &mut journal,
            &mut |_| {},
        )
        .unwrap();
        assert_eq!(again.lines, transcript.lines);
    }

    #[test]
    fn a_continued_meeting_keeps_its_old_words_and_shows_its_pause_and_notes() {
        let dir = tempfile::tempdir().unwrap();
        let anna = speaker("u-anna", "Anna", false);
        let mut rec = Recording::create(dir.path().join("m"), 0).unwrap();
        talk(&mut rec, &anna, 1_000, 1_000);
        rec.add_note(1_500, "  first\n point ").unwrap();
        let paused = rec.pause(3_000).unwrap();
        assert_eq!(paused.meeting.paused_ms, Some(3_000));
        assert_eq!(RecordedMeeting::load(&paused.dir).unwrap(), paused);
        let mut first = FailsAfter { left: 1, calls: 0 };
        let mut journal = Journal::open(&paused.dir).unwrap();
        transcribe(&paused, &mut first, &mut journal, &mut |_| {}).unwrap();
        drop(journal);
        std::fs::remove_dir_all(paused.dir.join(crate::recording::AUDIO_DIR)).unwrap();

        let mut rec = Recording::resume(&paused.dir, 60_000).unwrap();
        assert_eq!(rec.since_ms(), 57_000, "the pause is not recording time");
        talk(&mut rec, &anna, 61_000, 1_000);
        let recorded = rec.finish().unwrap();
        assert_eq!(recorded.meeting.tracks.len(), 2);
        assert_eq!(recorded.meeting.tracks[1].offset_ms, 60_000);
        assert_ne!(
            recorded.meeting.tracks[0].file,
            recorded.meeting.tracks[1].file
        );
        assert_eq!(
            recorded.meeting.pauses,
            vec![crate::recording::Span {
                from_ms: 3_000,
                to_ms: 60_000
            }]
        );

        let mut second = FailsAfter { left: 1, calls: 1 };
        let mut journal = Journal::open(&recorded.dir).unwrap();
        let transcript = transcribe(&recorded, &mut second, &mut journal, &mut |_| {}).unwrap();
        let said: Vec<(i64, &str)> = transcript
            .lines
            .iter()
            .map(|l| (l.at_ms / 1_000, l.text.as_str()))
            .collect();
        assert_eq!(said[0].1, "piece 1");
        assert_eq!(said[1], (60, "piece 2"));
        let text = render(&transcript, &TimeZone::UTC);
        assert!(text.contains("- **Who:** Anna\n"), "{text}");
        let note = text.find("📝 **[00:00:01] Note:** first point").unwrap();
        let pause = text.find("_— Paused 00:00–00:01 —_").unwrap();
        let later = text.find("**[00:01:00] Anna:** piece 2").unwrap();
        assert!(note < pause && pause < later, "{text}");
    }

    #[test]
    fn reads_progress_lines() {
        let p = Progress {
            done_ms: 500,
            total_ms: 2_000,
        };
        assert_eq!(Progress::parse(&p.line()), Some(p));
        assert_eq!(p.percent(), 25);
        assert_eq!(Progress::parse("nope 1 2"), None);
        assert_eq!(Progress::default().percent(), 0);
    }

    #[test]
    fn a_title_replaces_the_heading() {
        assert_eq!(
            retitled("# 2026-12-17 10:00 · Kitchen\n\n- **When:** x\n", "Budget").as_deref(),
            Some("# Budget\n\n- **When:** x\n")
        );
        assert_eq!(retitled("no heading", "Budget"), None);
    }

    #[test]
    fn formats_clock_offsets() {
        assert_eq!(clock(3_725_000), "01:02:05");
        assert_eq!(clock(-5), "00:00:00");
    }
}
