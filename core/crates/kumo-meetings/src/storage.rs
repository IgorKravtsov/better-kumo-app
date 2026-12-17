use std::path::{Path, PathBuf};

use anyhow::Context;
use serde::Serialize;

use crate::audio::SAMPLE_RATE;
use crate::config::MeetingsConfig;
use crate::recording::{AUDIO_DIR, MEETING_FILE, MeetingFile, RecordedMeeting};
use crate::transcript::TRANSCRIPT_FILE;

const DAY_MS: i64 = 24 * 60 * 60 * 1_000;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct AudioUsage {
    pub bytes: u64,
    pub meetings: usize,
}

fn meeting_dirs(folder: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(folder)
        .map(|entries| {
            entries
                .flatten()
                // file_type does not follow links: a linked folder may be another meeting's.
                .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
                .map(|e| e.path())
                .filter(|dir| dir.join(MEETING_FILE).exists())
                .collect()
        })
        .unwrap_or_default()
}

fn dir_size(dir: &Path) -> u64 {
    std::fs::read_dir(dir)
        .map(|entries| {
            entries
                .flatten()
                .filter_map(|e| e.metadata().ok())
                .filter(|m| m.is_file())
                .map(|m| m.len())
                .sum()
        })
        .unwrap_or(0)
}

pub fn audio_usage(folder: &Path) -> AudioUsage {
    let mut usage = AudioUsage::default();
    for dir in meeting_dirs(folder) {
        let audio = dir.join(AUDIO_DIR);
        if audio.is_dir() {
            usage.bytes += dir_size(&audio);
            usage.meetings += 1;
        }
    }
    usage
}

fn transcribed_with_audio(dir: &Path) -> bool {
    dir.join(TRANSCRIPT_FILE).exists() && dir.join(AUDIO_DIR).is_dir()
}

/// Meeting folders whose audio may go: untranscribed meetings still need theirs.
pub fn settled_meetings(folder: &Path) -> Vec<PathBuf> {
    meeting_dirs(folder)
        .into_iter()
        .filter(|dir| transcribed_with_audio(dir))
        .collect()
}

/// Names a meeting in the log by when it began: its folder is named after the room too, and
/// the log can end up in a problem report.
fn label(dir: &Path) -> String {
    let name = dir
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let when: String = name.chars().take(16).collect();
    format!("the {when} meeting")
}

/// Fails when the folder or any meeting in it could not be read, or any audio deleted. One
/// scan, every error counted: "Deleted" must mean every transcribed meeting was looked at.
pub fn delete_audio(folder: &Path) -> anyhow::Result<usize> {
    let entries = match std::fs::read_dir(folder) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        entries => entries.context("cannot read the meetings folder")?,
    };
    let mut deleted = 0;
    let mut failed = Vec::new();
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(e) => {
                failed.push(format!("reading the folder: {e}"));
                continue;
            }
        };
        let dir = entry.path();
        // file_type does not follow links: a linked folder may be another meeting's.
        match entry.file_type() {
            Ok(t) if t.is_dir() => {}
            Ok(_) => continue,
            Err(e) => {
                failed.push(format!("{}: {e}", label(&dir)));
                continue;
            }
        }
        // No meeting.json parsing: a damaged one must not keep its audio from being deleted.
        if !dir.join(MEETING_FILE).exists() || !transcribed_with_audio(&dir) {
            continue;
        }
        match std::fs::remove_dir_all(dir.join(AUDIO_DIR)) {
            Ok(()) => deleted += 1,
            Err(e) => failed.push(format!("{}: {e}", label(&dir))),
        }
    }
    if let Some(first) = failed.first() {
        anyhow::bail!(
            "deleted the audio of {deleted} meetings, but {} failed (first: {first})",
            failed.len()
        );
    }
    Ok(deleted)
}

fn expired(recorded: &RecordedMeeting, config: &MeetingsConfig, now_ms: i64) -> bool {
    // Saturating: a hand-edited huge value must mean "long ago", never wrap into the future.
    let kept_ms = i64::try_from(config.audio_days)
        .unwrap_or(i64::MAX)
        .saturating_mul(DAY_MS);
    config.audio_days > 0 && recorded.meeting.ended_ms < now_ms.saturating_sub(kept_ms)
}

fn remove_audio(recorded: &RecordedMeeting) {
    match std::fs::remove_dir_all(recorded.dir.join(AUDIO_DIR)) {
        Ok(()) => eprintln!("meetings: deleted the audio of {}", label(&recorded.dir)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => eprintln!(
            "meetings: cannot delete the audio of {}: {e}",
            label(&recorded.dir)
        ),
    }
}

/// Right after a transcription succeeded: the audio goes unless it is kept, and kept audio is
/// compressed if that is on.
pub fn settle(recorded: &RecordedMeeting, config: &MeetingsConfig, now_ms: i64) {
    if !config.keep_audio || expired(recorded, config, now_ms) {
        remove_audio(recorded);
    } else if config.compress_audio
        && let Err(e) = compress(recorded)
    {
        eprintln!("meetings: cannot compress {}: {e:#}", label(&recorded.dir));
    }
}

/// Upkeep of meetings transcribed before: only an explicit "Delete kept audio after" deletes
/// here. Turning Keep the audio off applies to meetings transcribed from then on, so audio kept
/// before stays until that limit or the Delete audio button. False once the folder setting has
/// moved away.
/// `config` is read under `retention`, the lock a settings save also takes, and the expired audio
/// is deleted before letting go: a save never reports success while the old policy still deletes.
pub fn tidy_one(
    folder: &Path,
    dir: &Path,
    config: impl Fn() -> MeetingsConfig,
    retention: &std::sync::Mutex<()>,
    now_ms: i64,
) -> bool {
    if !transcribed_with_audio(dir) {
        return config().folder() == folder;
    }
    let Ok(recorded) = RecordedMeeting::load(dir) else {
        return config().folder() == folder;
    };
    {
        let _policy = retention.lock().unwrap_or_else(|e| e.into_inner());
        let config = config();
        if config.folder() != folder {
            return false;
        }
        if expired(&recorded, &config, now_ms) {
            remove_audio(&recorded);
            return true;
        }
    }
    finish_compressing(&recorded);
    true
}

/// `config` is read before each meeting, so a change saved meanwhile applies at once.
pub fn tidy(folder: &Path, config: impl Fn() -> MeetingsConfig, now_ms: i64) {
    let retention = std::sync::Mutex::new(());
    for dir in settled_meetings(folder) {
        if !tidy_one(folder, &dir, &config, &retention, now_ms) {
            return;
        }
    }
}

/// Makes renames and unlinks inside `dir` durable. Directories cannot be synced on Windows,
/// where NTFS journals the names itself.
fn sync_dir(dir: &Path) -> std::io::Result<()> {
    if cfg!(unix) {
        std::fs::File::open(dir)?.sync_all()
    } else {
        Ok(())
    }
}

/// A track as recorded: a link in its place (planted to read a file from elsewhere) is refused.
fn open_track(path: &Path) -> std::io::Result<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::custom_flags(&mut options, libc::O_NOFOLLOW);
    let file = options.open(path)?;
    // Windows opens a link's target, and a Unix FIFO or device is no track either.
    if !file.metadata()?.is_file() || std::fs::symlink_metadata(path)?.file_type().is_symlink() {
        return Err(std::io::Error::other("not a plain file"));
    }
    Ok(file)
}

/// A new file at `path`: whatever was there (a leftover, or a link planted to point elsewhere)
/// is removed first, and `create_new` never follows a link that appears meanwhile.
fn fresh_file(path: &Path) -> std::io::Result<std::fs::File> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    std::fs::File::create_new(path)
}

/// A track name from meeting.json must stay inside the meeting's audio folder.
fn plain_name(name: &str) -> bool {
    let mut parts = Path::new(name).components();
    matches!(
        (parts.next(), parts.next()),
        (Some(std::path::Component::Normal(_)), None)
    )
}

/// WAVs are deleted only after meeting.json points at the FLACs, so a crash leaves both, never neither.
/// Removes the WAVs an earlier compression left beside their FLACs, once meeting.json is known
/// to point at the FLACs for good: the audio folder and the meeting folder are both synced first.
fn finish_compressing(recorded: &RecordedMeeting) {
    let leftovers: Vec<PathBuf> = recorded
        .meeting
        .tracks
        .iter()
        .filter(|t| plain_name(&t.file) && t.file.ends_with(".flac"))
        .filter(|t| recorded.track_path(t).is_file())
        .map(|t| {
            recorded
                .dir
                .join(AUDIO_DIR)
                .join(format!("{}.wav", t.file.trim_end_matches(".flac")))
        })
        .filter(|wav| wav.is_file())
        .collect();
    if leftovers.is_empty()
        || sync_dir(&recorded.dir.join(AUDIO_DIR))
            .and_then(|()| sync_dir(&recorded.dir))
            .is_err()
    {
        return;
    }
    for wav in leftovers {
        let _ = std::fs::remove_file(wav);
    }
}

pub(crate) fn write_meeting(dir: &Path, meeting: &MeetingFile) -> anyhow::Result<()> {
    replace_file(
        dir,
        MEETING_FILE,
        serde_json::to_string_pretty(meeting)?.as_bytes(),
    )
}

/// Replaces a meeting's file with a synced copy through a fresh `.part` file, never a planted link.
pub(crate) fn replace_file(dir: &Path, name: &str, bytes: &[u8]) -> anyhow::Result<()> {
    use std::io::Write;
    let partial = dir.join(format!("{name}.part"));
    let written = fresh_file(&partial).and_then(|mut file| {
        file.write_all(bytes)?;
        file.sync_all()
    });
    if let Err(e) = written.and_then(|()| std::fs::rename(&partial, dir.join(name))) {
        let _ = std::fs::remove_file(&partial);
        return Err(e.into());
    }
    Ok(())
}

pub fn compress(recorded: &RecordedMeeting) -> anyhow::Result<()> {
    let mut meeting = recorded.meeting.clone();
    let mut changed = false;
    for track in &mut meeting.tracks {
        if !plain_name(&track.file) {
            anyhow::bail!("track {:?} is not a file name", track.file);
        }
        if !track.file.ends_with(".wav") {
            continue;
        }
        let wav = recorded.track_path(track);
        if !wav.exists() {
            continue;
        }
        let flac_name = format!("{}.flac", track.file.trim_end_matches(".wav"));
        let flac = recorded.dir.join(AUDIO_DIR).join(&flac_name);
        write_flac(&wav, &flac)?;
        track.file = flac_name;
        changed = true;
    }
    if !changed {
        finish_compressing(recorded);
        return Ok(());
    }
    // The FLAC names first: meeting.json must never point at names a power loss could undo.
    sync_dir(&recorded.dir.join(AUDIO_DIR))?;
    write_meeting(&recorded.dir, &meeting)?;
    // The FLAC names and the new meeting.json must survive a power loss before any WAV goes;
    // if that cannot be confirmed the WAVs stay, and a later pass removes them.
    if let Err(e) = sync_dir(&recorded.dir) {
        eprintln!("meetings: kept the WAVs of {}: {e}", label(&recorded.dir));
        return Ok(());
    }
    for track in &recorded.meeting.tracks {
        if track.file.ends_with(".wav") {
            let _ = std::fs::remove_file(recorded.track_path(track));
        }
    }
    eprintln!("meetings: compressed the audio of {}", label(&recorded.dir));
    Ok(())
}

/// Back to WAV before a transcription: the transcriber reads WAV only, and a module installed
/// before compression existed must still be able to retranscribe. A failure leaves the FLACs.
/// A track whose audio is gone keeps its name.
pub fn decompress(recorded: &RecordedMeeting) -> anyhow::Result<RecordedMeeting> {
    let mut meeting = recorded.meeting.clone();
    let mut changed = false;
    for track in &mut meeting.tracks {
        if !track.file.ends_with(".flac") {
            continue;
        }
        if !plain_name(&track.file) {
            anyhow::bail!("track {:?} is not a file name", track.file);
        }
        let wav_name = format!("{}.wav", track.file.trim_end_matches(".flac"));
        let wav = recorded.dir.join(AUDIO_DIR).join(&wav_name);
        // Audio removed after its track was transcribed: the journal has its words.
        if !wav.is_file() && !recorded.track_path(track).is_file() {
            continue;
        }
        // A WAV left beside its FLAC (by a compression that stopped early) is the same audio.
        if !wav.is_file() {
            let partial = wav.with_extension("wav.part");
            let written = decode_flac(&recorded.track_path(track), &partial)
                .and_then(|()| Ok(std::fs::rename(&partial, &wav)?));
            if written.is_err() {
                let _ = std::fs::remove_file(&partial);
            }
            written?;
        }
        track.file = wav_name;
        changed = true;
    }
    if !changed {
        return Ok(recorded.clone());
    }
    sync_dir(&recorded.dir.join(AUDIO_DIR))?;
    write_meeting(&recorded.dir, &meeting)?;
    sync_dir(&recorded.dir)?;
    for track in &recorded.meeting.tracks {
        if track.file.ends_with(".flac") && plain_name(&track.file) {
            let _ = std::fs::remove_file(recorded.track_path(track));
        }
    }
    eprintln!(
        "meetings: decompressed the audio of {} to transcribe it",
        label(&recorded.dir)
    );
    RecordedMeeting::load(&recorded.dir)
}

fn decode_flac(flac: &Path, partial: &Path) -> anyhow::Result<()> {
    let track = flac.file_name().unwrap_or_default().to_string_lossy();
    let mut reader = claxon::FlacReader::new(std::io::BufReader::new(
        open_track(flac).with_context(|| format!("cannot open {track}"))?,
    ))
    .with_context(|| format!("cannot read {track}"))?;
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: SAMPLE_RATE,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let info = reader.streaminfo();
    if info.channels != 1 || info.bits_per_sample != 16 || info.sample_rate != SAMPLE_RATE {
        anyhow::bail!("{track} is not a 16 kHz mono 16-bit track");
    }
    let file = fresh_file(partial).with_context(|| format!("cannot write {track}"))?;
    let mut writer = hound::WavWriter::new(std::io::BufWriter::new(file), spec)?;
    for sample in reader.samples() {
        let sample = sample.with_context(|| format!("cannot read {track}"))?;
        writer.write_sample(i16::try_from(sample).context("sample out of range")?)?;
    }
    writer.flush()?;
    writer.finalize()?;
    std::fs::File::open(partial)?.sync_all()?;
    Ok(())
}

fn write_flac(wav: &Path, flac: &Path) -> anyhow::Result<()> {
    let partial = flac.with_extension("flac.part");
    let written = encode_flac(wav, &partial).and_then(|()| Ok(std::fs::rename(&partial, flac)?));
    if written.is_err() {
        let _ = std::fs::remove_file(&partial);
    }
    written
}

/// Encodes and writes one frame at a time: memory stays at one block whatever the track's length.
fn encode_flac(wav: &Path, partial: &Path) -> anyhow::Result<()> {
    use std::io::Write;

    use flacenc::component::{BitRepr, Stream};
    use flacenc::error::Verify;
    use flacenc::source::{Context, Fill, FrameBuf};

    // File names only in errors: they are logged, and the folder is named after the room.
    let track = wav.file_name().unwrap_or_default().to_string_lossy();
    let mut reader = hound::WavReader::new(std::io::BufReader::new(
        open_track(wav).with_context(|| format!("cannot open {track}"))?,
    ))
    .with_context(|| format!("cannot read {track}"))?;
    let spec = reader.spec();
    if spec.channels != 1 || spec.bits_per_sample != 16 || spec.sample_rate != SAMPLE_RATE {
        anyhow::bail!("{track} is not a 16 kHz mono 16-bit track");
    }
    let flac_err = |e: &dyn std::fmt::Debug| anyhow::anyhow!("flac encoding: {e:?}");
    let config = flacenc::config::Encoder::default()
        .into_verified()
        .map_err(|(_, e)| flac_err(&e))?;
    let block_size = config.block_size;
    let mut stream = Stream::new(SAMPLE_RATE as usize, 1, 16).map_err(|e| flac_err(&e))?;
    let info = stream.stream_info_mut();
    info.set_block_sizes(block_size, block_size)
        .map_err(|e| flac_err(&e))?;
    info.set_total_samples(reader.len() as usize);

    let file = fresh_file(partial).with_context(|| format!("cannot write {track}"))?;
    let mut out = std::io::BufWriter::new(file);
    let mut sink = flacenc::bitsink::ByteSink::new();
    stream.write(&mut sink).map_err(|e| flac_err(&e))?;
    out.write_all(sink.as_slice())?;

    let mut buffers = (
        FrameBuf::with_size(1, block_size).map_err(|e| flac_err(&e))?,
        Context::new(16, 1),
    );
    let mut block: Vec<i32> = Vec::with_capacity(block_size);
    let mut samples = reader.samples::<i16>();
    loop {
        block.clear();
        for sample in samples.by_ref().take(block_size) {
            block.push(i32::from(sample?));
        }
        if block.is_empty() {
            break;
        }
        buffers.fill_interleaved(&block).map_err(|e| flac_err(&e))?;
        let number = buffers.1.current_frame_number().unwrap_or_default();
        let frame =
            flacenc::encode_fixed_size_frame(&config, &buffers.0, number, stream.stream_info())
                .map_err(|e| flac_err(&e))?;
        sink.clear();
        frame.write(&mut sink).map_err(|e| flac_err(&e))?;
        out.write_all(sink.as_slice())?;
    }
    out.into_inner().map_err(|e| e.into_error())?.sync_all()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recording::TrackFile;

    fn meeting(folder: &Path, name: &str, ended_ms: i64, transcribed: bool) -> RecordedMeeting {
        let dir = folder.join(name);
        std::fs::create_dir_all(dir.join(AUDIO_DIR)).unwrap();
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: SAMPLE_RATE,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut writer =
            hound::WavWriter::create(dir.join(AUDIO_DIR).join("01-a.wav"), spec).unwrap();
        // A minute that is mostly silence with a little tone, like a real track.
        for i in 0..SAMPLE_RATE * 60 {
            let s = if i < SAMPLE_RATE {
                ((i % 50) as i16 - 25) * 200
            } else {
                0
            };
            writer.write_sample(s).unwrap();
        }
        writer.finalize().unwrap();
        let meeting = MeetingFile {
            started_ms: ended_ms - 60_000,
            ended_ms,
            zones: vec!["Gold Office".into()],
            tracks: vec![TrackFile {
                id: "a".into(),
                name: "Amy".into(),
                me: false,
                file: "01-a.wav".into(),
                ..TrackFile::default()
            }],
            ..MeetingFile::default()
        };
        std::fs::write(
            dir.join(MEETING_FILE),
            serde_json::to_string(&meeting).unwrap(),
        )
        .unwrap();
        if transcribed {
            std::fs::write(dir.join(TRANSCRIPT_FILE), "# done").unwrap();
        }
        RecordedMeeting::load(&dir).unwrap()
    }

    const NOW: i64 = 100 * DAY_MS;

    #[test]
    fn kept_audio_is_compressed_and_expires() {
        let folder = tempfile::tempdir().unwrap();
        let fresh = meeting(folder.path(), "fresh", NOW - DAY_MS, true);
        let old = meeting(folder.path(), "old", NOW - 8 * DAY_MS, true);
        let pending = meeting(folder.path(), "pending", NOW - 30 * DAY_MS, false);
        let before = audio_usage(folder.path());
        assert_eq!(before.meetings, 3);
        let config = MeetingsConfig {
            keep_audio: true,
            compress_audio: true,
            ..MeetingsConfig::default()
        };
        let current = || MeetingsConfig {
            folder: Some(folder.path().to_path_buf()),
            audio_days: 7,
            ..config.clone()
        };
        // Upkeep only expires; compressing is for a meeting just transcribed.
        tidy(folder.path(), current, NOW);
        assert!(!old.dir.join(AUDIO_DIR).exists());
        assert!(pending.dir.join(AUDIO_DIR).join("01-a.wav").exists());
        assert!(fresh.dir.join(AUDIO_DIR).join("01-a.wav").exists());
        settle(&fresh, &current(), NOW);
        let fresh = RecordedMeeting::load(&fresh.dir).unwrap();
        assert_eq!(fresh.meeting.tracks[0].file, "01-a.flac");
        let flac = fresh.track_path(&fresh.meeting.tracks[0]);
        assert!(flac.exists());
        assert!(!fresh.dir.join(AUDIO_DIR).join("01-a.wav").exists());
        let mut decoded = claxon::FlacReader::open(&flac).unwrap();
        assert_eq!(
            decoded.streaminfo().samples,
            Some(u64::from(SAMPLE_RATE) * 60)
        );
        let samples: Vec<i32> = decoded.samples().map(Result::unwrap).collect();
        assert_eq!(samples.len(), SAMPLE_RATE as usize * 60);
        assert_eq!(samples[49], (49 - 25) * 200);
        assert!(samples[SAMPLE_RATE as usize..].iter().all(|&s| s == 0));
        let flac_size = std::fs::metadata(&flac).unwrap().len();
        assert!(flac_size * 10 < 60 * 2 * SAMPLE_RATE as u64, "{flac_size}");
        assert_eq!(audio_usage(folder.path()).meetings, 2);

        std::fs::write(fresh.dir.join(AUDIO_DIR).join("01-a.wav"), b"left over").unwrap();
        tidy(
            folder.path(),
            || MeetingsConfig {
                audio_days: 0,
                ..current()
            },
            NOW + 1_000 * DAY_MS,
        );
        assert!(flac.exists());
        assert!(!fresh.dir.join(AUDIO_DIR).join("01-a.wav").exists());

        tidy(
            folder.path(),
            || MeetingsConfig {
                audio_days: u64::MAX,
                ..current()
            },
            NOW,
        );
        assert!(flac.exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_planted_part_link_is_replaced_not_followed() {
        let folder = tempfile::tempdir().unwrap();
        let recorded = meeting(folder.path(), "linked", NOW, true);
        let outside = folder.path().join("outside.txt");
        std::fs::write(&outside, "keep me").unwrap();
        for part in ["audio/01-a.flac.part", "meeting.json.part"] {
            std::os::unix::fs::symlink(&outside, recorded.dir.join(part)).unwrap();
        }
        compress(&recorded).unwrap();
        assert_eq!(std::fs::read_to_string(&outside).unwrap(), "keep me");
        assert_eq!(
            RecordedMeeting::load(&recorded.dir).unwrap().meeting.tracks[0].file,
            "01-a.flac"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_track_that_is_a_link_is_not_read_or_replaced() {
        let folder = tempfile::tempdir().unwrap();
        let recorded = meeting(folder.path(), "linked track", NOW, true);
        let wav = recorded.dir.join(AUDIO_DIR).join("01-a.wav");
        let outside = folder.path().join("elsewhere.wav");
        std::fs::rename(&wav, &outside).unwrap();
        std::os::unix::fs::symlink(&outside, &wav).unwrap();
        assert!(compress(&recorded).is_err());
        assert!(outside.exists());
        assert!(
            std::fs::symlink_metadata(&wav)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert!(!recorded.dir.join(AUDIO_DIR).join("01-a.flac").exists());
    }

    #[test]
    fn compressed_audio_goes_back_to_wav_for_a_new_transcription() {
        let folder = tempfile::tempdir().unwrap();
        let recorded = meeting(folder.path(), "again", NOW, true);
        let wav = recorded.dir.join(AUDIO_DIR).join("01-a.wav");
        let original = std::fs::read(&wav).unwrap();
        let before: Vec<i16> = crate::recording::read_track(&wav).unwrap();
        compress(&recorded).unwrap();
        assert!(!wav.exists());

        let back = decompress(&RecordedMeeting::load(&recorded.dir).unwrap()).unwrap();
        assert_eq!(back.meeting.tracks[0].file, "01-a.wav");
        assert_eq!(
            RecordedMeeting::load(&recorded.dir).unwrap().meeting.tracks[0].file,
            "01-a.wav"
        );
        assert!(!recorded.dir.join(AUDIO_DIR).join("01-a.flac").exists());
        assert_eq!(crate::recording::read_track(&wav).unwrap(), before);
        assert_eq!(std::fs::read(&wav).unwrap().len(), original.len());
        // Nothing to do the second time.
        assert_eq!(
            decompress(&back).unwrap().meeting.tracks[0].file,
            "01-a.wav"
        );
    }

    #[test]
    fn a_damaged_track_stays_as_wav_with_no_partial_file() {
        let folder = tempfile::tempdir().unwrap();
        let recorded = meeting(folder.path(), "cut", NOW, true);
        let wav = recorded.dir.join(AUDIO_DIR).join("01-a.wav");
        let file = std::fs::OpenOptions::new().write(true).open(&wav).unwrap();
        file.set_len(100_000).unwrap();
        assert!(compress(&recorded).is_err());
        let left: Vec<String> = std::fs::read_dir(recorded.dir.join(AUDIO_DIR))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(left, ["01-a.wav"]);
        assert_eq!(
            RecordedMeeting::load(&recorded.dir).unwrap().meeting.tracks[0].file,
            "01-a.wav"
        );
    }

    #[test]
    fn keep_audio_off_applies_to_new_transcripts_and_the_button_to_all() {
        let folder = tempfile::tempdir().unwrap();
        let kept = meeting(folder.path(), "kept before", NOW - 30 * DAY_MS, true);
        let pending = meeting(folder.path(), "pending", NOW, false);
        let config = || MeetingsConfig {
            folder: Some(folder.path().to_path_buf()),
            ..MeetingsConfig::default()
        };
        assert!(!config().keep_audio && !config().compress_audio);
        // Audio kept before the setting was turned off stays.
        tidy(folder.path(), config, NOW);
        assert!(kept.dir.join(AUDIO_DIR).join("01-a.wav").exists());

        let new = meeting(folder.path(), "just transcribed", NOW, true);
        settle(&new, &config(), NOW);
        assert!(!new.dir.join(AUDIO_DIR).exists());

        assert_eq!(delete_audio(folder.path()).unwrap(), 1);
        assert!(!kept.dir.join(AUDIO_DIR).exists());
        assert!(pending.dir.join(AUDIO_DIR).exists());
        assert_eq!(delete_audio(&folder.path().join("missing")).unwrap(), 0);
    }
}
