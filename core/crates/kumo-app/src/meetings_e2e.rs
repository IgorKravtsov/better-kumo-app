//! Better Kumo's meetings end to end inside Kumo, without a call: the Relay's own meetings
//! service, assembled as the bundled Relay assembles it (`kumo_relay::meetings_with_page`, the
//! real `ProcessTranscriber` running a transcriber program), reads a fake call through
//! [`KumoMeetings`], and the Relay's settings routes are served on a loopback port. The fake
//! call's audio goes through Kumo's own tap pipeline (`calls/heard.rs`) (48 kHz stereo frames → `Resampler`
//! → `Chunker`), and taps run only while the service asks for capture, as the real ones do.
//!
//! Nothing here joins Daily, reaches Kumospace or posts to Nearby Chat: the announcement is
//! recorded by the fake. Everything is written into a temporary folder.
//!
//! `whisper_transcribes_each_speaker` (ignored) runs the real Whisper transcriber over clips
//! spoken by macOS `say`: build `better-kumo-transcriber` (`cargo build --release -p
//! kumo-transcriber`), download a ggml model, and set `KUMO_E2E_TRANSCRIBER` and
//! `KUMO_E2E_MODEL` (the model's path, e.g. `…/ggml-base.en.bin`).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use kumo_core::call::{CallPhase, CallTile, CallView};
use kumo_core::desktop::{NearbyRoom, Presence};
use kumo_meetings::pcm::{Chunker, Resampler};
use kumo_meetings::recording::{RecordedMeeting, read_track};
use kumo_meetings::{ANNOUNCEMENT, Activity, Meetings, MeetingsConfig};
use kumo_relay::{Config, Relay, RelayParts};
use serde_json::{Value, json};

use super::{Heard, KumoMeetings, MeetingCall, Reading};

const RATE: usize = 16_000;

/// One person in the fake call: the census key, Daily participant and name.
#[derive(Clone, Copy)]
struct Who {
    key: &'static str,
    peer: &'static str,
    name: &'static str,
}

const ME: Who = Who {
    key: "u-me",
    peer: "p-me",
    name: "Kim",
};
const ANNA: Who = Who {
    key: "u-anna",
    peer: "p-anna",
    name: "Anna",
};
const BOB: Who = Who {
    key: "u-bob",
    peer: "p-bob",
    name: "Bob",
};
/// In your Zone but not in the call (no Daily participant): never heard, never recorded.
const DAVE: Who = Who {
    key: "u-dave",
    peer: "",
    name: "Dave",
};

fn tile(w: Who, local: bool, in_call: bool) -> CallTile {
    CallTile {
        key: w.key.into(),
        participant_id: in_call.then(|| w.peer.to_string()),
        name: w.name.into(),
        avatar: String::new(),
        presence: Presence::of(None, false),
        is_local: local,
        in_call,
        mic_on: true,
        has_camera: false,
        has_screen: false,
        speaking: false,
    }
}

fn call_with(people: &[Who]) -> CallView {
    let mut tiles = vec![tile(ME, true, true)];
    tiles.extend(people.iter().map(|w| tile(*w, false, !w.peer.is_empty())));
    CallView {
        phase: CallPhase::Joined,
        mic_on: true,
        tiles,
        ..CallView::idle()
    }
}

/// A tap as Kumo's: libwebrtc's 10 ms frames, here 48 kHz stereo, made 16 kHz mono and
/// cut into 100 ms chunks on a steady clock.
struct Tap {
    resampler: Resampler,
    chunker: Chunker,
}

impl Tap {
    fn new() -> Self {
        Self {
            resampler: Resampler::new(48_000, 2),
            chunker: Chunker::default(),
        }
    }

    /// `samples` (16 kHz mono) as heard from `start_ms`, through the tap.
    fn hear(&mut self, peer: Option<&str>, start_ms: i64, samples: &[i16]) -> Vec<Heard> {
        let mut out = Vec::new();
        for (i, frame) in samples.chunks(RATE / 100).enumerate() {
            let stereo48: Vec<i16> = frame.iter().flat_map(|&s| [s; 6]).collect();
            let mut mono = Vec::new();
            self.resampler.push(&stereo48, &mut mono);
            let end_ms = start_ms + (i as i64 + 1) * 10;
            out.extend(
                self.chunker
                    .push(&mono, end_ms)
                    .into_iter()
                    .map(|(at_ms, samples)| Heard {
                        peer_id: peer.map(String::from),
                        at_ms,
                        samples,
                    }),
            );
        }
        out
    }
}

struct State {
    view: CallView,
    zone: String,
    /// The Relay's space or account is no longer the one Kumo has open.
    other_owner: bool,
    /// The taps run (the last poll asked for capture while in the call).
    taps: bool,
    tap: HashMap<Option<String>, Tap>,
    pending: Vec<Heard>,
    /// Every poll's `capture`.
    polls: Vec<bool>,
    error: Option<String>,
}

/// Kumo's call, faked: what `LiveCall` reads from `Calls` and its listener.
struct FakeCall {
    state: Mutex<State>,
    announced: Mutex<Vec<String>>,
}

impl FakeCall {
    fn new(view: CallView) -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(State {
                view,
                zone: "Kitchen".into(),
                other_owner: false,
                taps: false,
                tap: HashMap::new(),
                pending: Vec::new(),
                polls: Vec::new(),
                error: None,
            }),
            announced: Mutex::default(),
        })
    }

    fn set_view(&self, view: CallView) {
        self.state.lock().unwrap().view = view;
    }

    fn polls(&self) -> Vec<bool> {
        self.state.lock().unwrap().polls.clone()
    }

    fn taps(&self) -> bool {
        self.state.lock().unwrap().taps
    }

    /// What the call plays during one second from `start_ms`: `talking` say their next words,
    /// everyone else in the call is silent. Nothing is captured while the taps are off.
    fn play(
        &self,
        start_ms: i64,
        talking: &HashMap<&str, Vec<i16>>,
    ) -> Vec<(String, i64, Vec<i16>)> {
        let mut s = self.state.lock().unwrap();
        if !s.taps {
            return Vec::new();
        }
        let voices: Vec<(Option<String>, String)> = s
            .view
            .tiles
            .iter()
            .filter(|t| t.in_call && (!t.is_local || s.view.mic_on))
            .map(|t| {
                let peer = (!t.is_local).then(|| t.participant_id.clone().unwrap_or_default());
                (peer, t.key.clone())
            })
            .collect();
        let mut fed = Vec::new();
        for (peer, key) in voices {
            let samples = talking
                .get(key.as_str())
                .cloned()
                .unwrap_or_else(|| vec![0; RATE]);
            let heard = s.tap.entry(peer.clone()).or_insert_with(Tap::new).hear(
                peer.as_deref(),
                start_ms,
                &samples,
            );
            fed.push((key, start_ms, samples));
            s.pending.extend(heard);
        }
        fed
    }
}

impl MeetingCall for FakeCall {
    fn read(&self, capture: bool) -> anyhow::Result<Reading> {
        let mut s = self.state.lock().unwrap();
        if s.other_owner {
            anyhow::bail!("Kumo has another space or account open");
        }
        s.polls.push(capture);
        let on = capture && s.view.phase == CallPhase::Joined;
        if !on {
            // As `Listener::listen(false)`: taps stop and what was not taken is dropped.
            s.tap.clear();
            s.pending.clear();
        }
        s.taps = on;
        let capturing = if on {
            s.view
                .tiles
                .iter()
                .filter(|t| t.in_call && (!t.is_local || s.view.mic_on))
                .count()
        } else {
            0
        };
        Ok(Reading {
            view: s.view.clone(),
            zone: s.zone.clone(),
            capturing,
            heard: std::mem::take(&mut s.pending),
            error: s.error.take(),
            names: Default::default(),
        })
    }

    fn send_nearby(&self, text: &str) -> anyhow::Result<()> {
        self.announced.lock().unwrap().push(text.into());
        Ok(())
    }
}

/// Speech-like sound: a voiced harmonic series at `pitch` Hz in syllables (~4 a second).
fn voice(pitch: f32, seconds: usize) -> Vec<i16> {
    (0..seconds * RATE)
        .map(|i| {
            let t = i as f32 / RATE as f32;
            let syllable = 0.4 + 0.6 * (2.0 * std::f32::consts::PI * 3.7 * t).sin().abs();
            let tone: f32 = (1..=5)
                .map(|k| (2.0 * std::f32::consts::PI * pitch * k as f32 * t).sin() / k as f32)
                .sum();
            (0.18 * syllable * tone * 32_767.0) as i16
        })
        .collect()
}

struct Rig {
    call: Arc<FakeCall>,
    meetings: Arc<Meetings>,
    relay: Arc<Relay>,
    base: String,
    http: reqwest::Client,
    dir: tempfile::TempDir,
    /// What the fake transcriber was asked, one folder per meeting.
    runs: PathBuf,
    now_ms: i64,
    /// Every second of audio the call played: (census key, start, 16 kHz samples).
    fed: Vec<(String, i64, Vec<i16>)>,
    voices: HashMap<&'static str, (Vec<i16>, usize)>,
}

/// A transcriber program as the meetings module's: `--version`, then `--model M --language L
/// --threads N <meeting>`. It notes what it was given and writes a transcript.
fn fake_transcriber(dir: &Path, runs: &Path) -> PathBuf {
    let path = dir.join("better-kumo-transcriber");
    let script = format!(
        r#"#!/bin/sh
if [ "$1" = "--version" ]; then echo "0.0.0-test 2"; exit 0; fi
for arg; do meeting="$arg"; done
run="{runs}/$(basename "$meeting")"
mkdir -p "$run"
printf '%s\n' "$@" > "$run/args"
cp "$meeting/meeting.json" "$run/meeting.json"
ls "$meeting/audio" > "$run/audio"
printf '# Transcript\n\nfake\n' > "$meeting/transcript.md"
"#,
        runs = runs.display()
    );
    std::fs::write(&path, script).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}

impl Rig {
    async fn start(view: CallView, meetings: MeetingsConfig) -> Self {
        Self::start_with(view, meetings, None).await
    }

    /// `transcriber`: a real transcriber and model; otherwise the fake above.
    async fn start_with(
        view: CallView,
        meetings: MeetingsConfig,
        transcriber: Option<(PathBuf, PathBuf)>,
    ) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let runs = dir.path().join("runs");
        std::fs::create_dir_all(&runs).unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let mut config = Config::template("secret-0123456789abcdef", "office");
        config.listen = format!("127.0.0.1:{port}");
        config.data_dir = Some(dir.path().join("relay"));
        config.meetings = MeetingsConfig {
            folder: Some(dir.path().join("Meetings")),
            ..meetings
        };
        match transcriber {
            Some((binary, model)) => {
                config.meetings.transcriber = Some(binary);
                let name = model.file_name().unwrap().to_string_lossy().into_owned();
                config.meetings.model = name
                    .strip_prefix("ggml-")
                    .and_then(|n| n.strip_suffix(".bin"))
                    .unwrap()
                    .into();
                std::fs::create_dir_all(config.models_dir()).unwrap();
                let link = config.models_dir().join(name);
                std::fs::hard_link(&model, &link)
                    .or_else(|_| std::fs::copy(&model, &link).map(|_| ()))
                    .unwrap();
            }
            None => {
                config.meetings.transcriber = Some(fake_transcriber(dir.path(), &runs));
                std::fs::create_dir_all(config.models_dir()).unwrap();
                let model = format!("ggml-{}.bin", config.meetings.model);
                std::fs::write(config.models_dir().join(model), b"").unwrap();
            }
        }
        let config_path = dir.path().join("relay.toml");
        config.save(&config_path).unwrap();
        let call = FakeCall::new(view);
        let meetings = kumo_relay::meetings_with_page(
            &config,
            Arc::new(KumoMeetings::with_call(call.clone())),
        );
        let relay = Relay::new(RelayParts {
            uid: "uid-me".into(),
            data_dir: config.data_dir(),
            apns: None,
            ntfy: None,
            config_path: Some(config_path),
            agents_path: dir.path().join("agents.json"),
            watch_path: dir.path().join("watch.json"),
            desktop: None,
            meetings: Some(meetings.clone()),
        });
        tokio::spawn(kumo_relay::serve(
            listener,
            relay.clone(),
            config,
            std::future::pending(),
        ));
        Self {
            call,
            meetings,
            relay,
            base: format!("http://127.0.0.1:{port}"),
            http: reqwest::Client::new(),
            dir,
            runs,
            now_ms: now(),
            fed: Vec::new(),
            voices: HashMap::new(),
        }
    }

    fn says(&mut self, who: Who, words: Vec<i16>) {
        self.voices.insert(who.key, (words, 0));
    }

    /// One second of the call: `talking` say their next second of words, then the service
    /// takes its one-second step.
    async fn second(&mut self, talking: &[Who]) {
        let mut now: HashMap<&str, Vec<i16>> = HashMap::new();
        for w in talking {
            let (words, at) = self.voices.get_mut(w.key).expect("nothing to say");
            let mut next: Vec<i16> = words.iter().skip(*at).take(RATE).copied().collect();
            next.resize(RATE, 0);
            *at += RATE;
            now.insert(w.key, next);
        }
        let fed = self.call.play(self.now_ms, &now);
        self.fed.extend(fed);
        self.now_ms += 1_000;
        self.meetings.step(self.now_ms).await;
    }

    async fn seconds(&mut self, n: usize, talking: &[Who]) {
        for _ in 0..n {
            self.second(talking).await;
        }
    }

    fn activity(&self) -> Activity {
        self.meetings.status().activity
    }

    async fn transcribed(&self) -> PathBuf {
        for _ in 0..1_500 {
            let status = self.meetings.status();
            if status.transcribing == 0
                && let Some(path) = status.last_transcript
            {
                return path;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("no transcript: {:?}", self.meetings.status());
    }

    fn request(&self, method: reqwest::Method, path: &str) -> reqwest::RequestBuilder {
        self.http
            .request(method, format!("{}{path}", self.base))
            .header("x-better-kumo", "settings")
    }

    async fn get(&self, path: &str) -> Value {
        let response = self
            .request(reqwest::Method::GET, path)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 200, "GET {path}");
        response.json().await.unwrap()
    }

    /// The transcriber's run for `meeting`: its arguments, `meeting.json` and audio files.
    fn run_of(&self, meeting: &Path) -> (Vec<String>, RecordedMeeting, Vec<String>) {
        let run = self.runs.join(meeting.file_name().unwrap());
        let lines = |f: &str| -> Vec<String> {
            std::fs::read_to_string(run.join(f))
                .unwrap()
                .lines()
                .map(String::from)
                .collect()
        };
        let recorded = RecordedMeeting {
            dir: meeting.to_path_buf(),
            meeting: serde_json::from_str(
                &std::fs::read_to_string(run.join("meeting.json")).unwrap(),
            )
            .unwrap(),
        };
        (lines("args"), recorded, lines("audio"))
    }

    fn runs(&self) -> usize {
        std::fs::read_dir(&self.runs)
            .map(|d| d.count())
            .unwrap_or(0)
    }

    fn meeting_dirs(&self) -> Vec<PathBuf> {
        std::fs::read_dir(self.dir.path().join("Meetings"))
            .map(|d| d.flatten().map(|e| e.path()).collect())
            .unwrap_or_default()
    }
}

fn now() -> i64 {
    jiff::Timestamp::now().as_millisecond()
}

fn rules(auto_start: bool) -> MeetingsConfig {
    MeetingsConfig {
        auto_start,
        settle_seconds: 2,
        alone_stop_seconds: 2,
        quiet_stop_seconds: 10,
        min_speech_seconds: 3,
        language: "en".into(),
        model: "tiny.en".into(),
        keep_audio: true,
        ..MeetingsConfig::default()
    }
}

/// Each speaker's WAV holds exactly what the call played for them, at the right offset.
fn assert_attributed(recorded: &RecordedMeeting, fed: &[(String, i64, Vec<i16>)]) {
    let started = recorded.meeting.started_ms;
    for track in &recorded.meeting.tracks {
        let wav = read_track(&recorded.track_path(track)).unwrap();
        let mut checked = 0;
        for (_, at, samples) in fed.iter().filter(|(key, ..)| *key == track.id) {
            if *at < started || *at > recorded.meeting.ended_ms {
                continue;
            }
            let from = ((at - started) as usize) * RATE / 1_000;
            let got = &wav[from.min(wav.len())..(from + samples.len()).min(wav.len())];
            if got.len() < samples.len() {
                // The tail of the last second: chunks still in the tap when it stopped.
                assert_eq!(got, &samples[..got.len()], "{} at {at}", track.name);
                continue;
            }
            assert_eq!(got, samples.as_slice(), "{}'s second at {at}", track.name);
            checked += 1;
        }
        assert!(checked > 0, "nothing of {} was checked", track.name);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_conversation_in_earshot_records_itself_and_stops_when_they_leave() {
    let mut rig = Rig::start(call_with(&[ANNA, BOB, DAVE]), rules(true)).await;
    rig.says(ANNA, voice(210.0, 6));
    rig.says(BOB, voice(120.0, 6));
    rig.says(ME, voice(160.0, 3));

    // The first poll starts the taps, and the people in the call start the settle time.
    rig.meetings.step(rig.now_ms).await;
    assert!(rig.call.taps());
    rig.second(&[ANNA]).await;
    assert!(
        matches!(rig.activity(), Activity::Waiting { ref people, .. } if people == &["Anna", "Bob"]),
        "{:?}",
        rig.activity()
    );
    rig.second(&[ANNA]).await;
    rig.second(&[BOB]).await;
    assert!(
        matches!(rig.activity(), Activity::Recording { ref people, .. } if people == &["Anna", "Bob"]),
        "the same people for the settle time start a recording: {:?}",
        rig.activity()
    );
    rig.second(&[BOB, ME]).await;
    rig.second(&[ANNA, ME]).await;
    rig.second(&[ANNA, BOB]).await;
    // The announcement is posted from a task: wait for it, up to a deadline.
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while rig.call.announced.lock().unwrap().is_empty() && std::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(
        rig.call.announced.lock().unwrap().as_slice(),
        [ANNOUNCEMENT],
        "announced once, by the fake (nothing is posted)"
    );

    // While it records, the settings page lists it.
    let list = rig.get("/settings/meetings/list").await;
    assert_eq!(list[0]["state"]["state"], "recording");
    let summary = rig.get("/settings/meetings").await;
    assert_eq!(summary["recording"], true);
    assert!(
        summary["summary"].as_str().unwrap().contains("recording"),
        "{summary}"
    );

    // Everyone walks off: alone for the stop time ends it.
    rig.call.set_view(call_with(&[]));
    rig.seconds(3, &[]).await;
    assert_eq!(rig.activity(), Activity::Listening);
    let transcript = rig.transcribed().await;
    let meeting = transcript.parent().unwrap().to_path_buf();
    assert!(
        meeting
            .file_name()
            .unwrap()
            .to_string_lossy()
            .ends_with(" Kitchen")
    );

    let (args, recorded, audio) = rig.run_of(&meeting);
    let model = rig.dir.path().join("relay/models/ggml-tiny.en.bin");
    assert_eq!(
        args,
        [
            "--model",
            &model.display().to_string(),
            "--language",
            "en",
            "--threads",
            &kumo_meetings::module::threads(false).to_string(),
            &meeting.display().to_string()
        ]
    );
    let names: Vec<(&str, &str, bool)> = recorded
        .meeting
        .tracks
        .iter()
        .map(|t| (t.id.as_str(), t.name.as_str(), t.me))
        .collect();
    assert_eq!(
        names,
        [
            ("u-anna", "Anna", false),
            ("u-bob", "Bob", false),
            ("u-me", "Kim", true)
        ],
        "a track per voice, Dave (not in the call) has none"
    );
    assert_eq!(audio.len(), 3);
    assert!(audio.iter().all(|f| f.ends_with(".wav")), "{audio:?}");
    assert_eq!(recorded.meeting.zones, ["Kitchen"]);
    // The settle time's words were kept (the recording starts where the group formed).
    let first_anna = rig.fed.iter().find(|(k, ..)| k == "u-anna").unwrap().1;
    assert!(recorded.meeting.started_ms <= first_anna + 100);
    assert_attributed(&recorded, &rig.fed);

    let list = rig.get("/settings/meetings/list").await;
    assert_eq!(list.as_array().unwrap().len(), 1);
    assert_eq!(list[0]["state"]["state"], "done");
    assert_eq!(list[0]["people"], json!(["Anna", "Bob", "Kim"]));
    assert_eq!(list[0]["transcript"], json!(transcript));
    let unlisted = rig
        .request(reqwest::Method::POST, "/settings/meetings/open")
        .json(&json!({ "name": "../relay.toml" }))
        .send()
        .await
        .unwrap();
    assert_eq!(unlisted.status(), 400, "only listed meetings open");

    // Auto start off: one last poll stops the taps, then nothing is read at all.
    let polls = rig.call.polls().len();
    assert!(rig.call.polls().iter().all(|c| *c));
    let mut config = rig.meetings.config();
    config.auto_start = false;
    let saved = rig
        .request(reqwest::Method::PUT, "/settings/meetings")
        .json(&config)
        .send()
        .await
        .unwrap();
    assert_eq!(saved.status(), 200);
    rig.seconds(3, &[]).await;
    assert_eq!(rig.call.polls()[polls..], [false]);
    assert!(!rig.call.taps());
    assert_eq!(rig.activity(), Activity::Off);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_recording_started_on_the_settings_page_outlives_the_call_until_stopped() {
    let mut config = rules(false);
    config.keep_audio = false;
    let mut rig = Rig::start(call_with(&[ANNA]), config).await;
    rig.says(ANNA, voice(210.0, 4));
    rig.seconds(2, &[]).await;
    assert!(
        rig.call.polls().is_empty(),
        "nothing is captured until asked"
    );
    assert!(!rig.call.taps());

    let started = rig
        .request(reqwest::Method::POST, "/settings/meetings/recording")
        .send()
        .await
        .unwrap();
    assert_eq!(started.status(), 200);
    assert!(rig.relay.meeting_recording());
    rig.now_ms = now();
    rig.seconds(4, &[ANNA]).await;
    assert!(rig.call.taps());

    // The call ends mid-recording (Kumo left the Floor): the taps stop, the recording goes on
    // until stopped by hand, as Better Kumo's.
    rig.call.set_view(CallView::idle());
    rig.seconds(3, &[]).await;
    assert!(!rig.call.taps(), "no call, no taps");
    assert!(matches!(rig.activity(), Activity::Recording { .. }));
    let stopped = rig
        .request(reqwest::Method::DELETE, "/settings/meetings/recording")
        .send()
        .await
        .unwrap();
    assert_eq!(stopped.status(), 200);
    let transcript = rig.transcribed().await;
    let meeting = transcript.parent().unwrap();
    let (_, recorded, audio) = rig.run_of(meeting);
    let ids: Vec<&str> = recorded
        .meeting
        .tracks
        .iter()
        .map(|t| t.id.as_str())
        .collect();
    assert_eq!(ids, ["u-anna", "u-me"]);
    assert_eq!(audio.len(), 2);
    assert!(
        !meeting.join("audio").exists(),
        "without Keep audio the audio goes once transcribed"
    );
    assert!(transcript.exists());

    // Stopped and auto start off: one poll stops what is left, then none.
    let polls = rig.call.polls().len();
    rig.seconds(2, &[]).await;
    assert_eq!(rig.call.polls()[polls..], [false]);
}

#[tokio::test(flavor = "multi_thread")]
async fn too_little_speech_is_dropped_and_silence_stops_a_recording() {
    let mut config = rules(true);
    config.announce = false;
    let mut rig = Rig::start(call_with(&[ANNA]), config).await;
    rig.says(ANNA, voice(210.0, 8));
    rig.meetings.step(rig.now_ms).await;

    // Someone walking past: no recording.
    rig.call.set_view(call_with(&[ANNA, BOB]));
    rig.second(&[]).await;
    rig.call.set_view(call_with(&[ANNA]));

    // One second of words, then silence: recording starts after the settle time, stops after
    // ten quiet seconds and is deleted (under the minimum speech).
    rig.second(&[ANNA]).await;
    rig.seconds(2, &[]).await;
    assert!(matches!(rig.activity(), Activity::Recording { .. }));
    assert_eq!(rig.meeting_dirs().len(), 1);
    rig.seconds(10, &[]).await;
    assert!(!rig.meetings.recording());
    assert!(
        rig.meeting_dirs().is_empty(),
        "too little speech is not kept"
    );

    // Talk again with the same people: it resumes, and with enough speech it is kept.
    rig.seconds(4, &[ANNA]).await;
    assert!(matches!(rig.activity(), Activity::Recording { .. }));
    rig.seconds(10, &[]).await;
    assert!(!rig.meetings.recording(), "silence stops it");
    rig.transcribed().await;
    assert_eq!(rig.runs(), 1);
    assert!(
        rig.call.announced.lock().unwrap().is_empty(),
        "with announcing off nothing goes to Nearby Chat"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn kept_audio_is_compressed_counted_and_deleted_from_the_settings_page() {
    let mut config = rules(true);
    config.compress_audio = true;
    let mut rig = Rig::start(call_with(&[BOB]), config).await;
    rig.says(BOB, voice(120.0, 6));
    rig.meetings.step(rig.now_ms).await;
    rig.seconds(6, &[BOB]).await;
    rig.call.set_view(call_with(&[]));
    rig.seconds(3, &[]).await;
    let transcript = rig.transcribed().await;
    let audio = transcript.parent().unwrap().join("audio");
    let files: Vec<String> = std::fs::read_dir(&audio)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    assert!(
        !files.is_empty() && files.iter().all(|f| f.ends_with(".flac")),
        "{files:?}"
    );

    let storage = rig.get("/settings/storage").await;
    assert_eq!(storage["audio"]["meetings"], 1);
    assert!(storage["audio"]["bytes"].as_u64().unwrap() > 0);
    let folder = storage["audio_folder"].as_str().unwrap().to_string();
    let url = reqwest::Url::parse_with_params(
        &format!("{}/settings/storage/audio", rig.base),
        &[("folder", folder)],
    )
    .unwrap();
    let deleted: Value = rig
        .http
        .delete(url)
        .header("x-better-kumo", "settings")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(deleted["deleted"], 1, "{deleted}");
    assert!(!audio.exists());
    assert!(transcript.exists(), "the transcript stays");

    // Saved settings land in this test's relay.toml, never the user's.
    let mut config = rig.meetings.config();
    config.audio_days = 30;
    let saved = rig
        .request(reqwest::Method::PUT, "/settings/meetings")
        .json(&config)
        .send()
        .await
        .unwrap();
    assert_eq!(saved.status(), 200);
    let on_disk = Config::load(&rig.dir.path().join("relay.toml")).unwrap();
    assert_eq!(on_disk.meetings.audio_days, 30);
}

#[tokio::test(flavor = "multi_thread")]
async fn another_space_or_a_deaf_microphone_shows_and_a_recording_still_ends() {
    let mut rig = Rig::start(call_with(&[ANNA]), rules(true)).await;
    rig.says(ANNA, voice(210.0, 8));
    rig.meetings.step(rig.now_ms).await;
    rig.call.state.lock().unwrap().error =
        Some("cannot hear your microphone: no microphone".into());
    rig.seconds(6, &[ANNA]).await;
    assert!(matches!(rig.activity(), Activity::Recording { .. }));
    let problem = rig.meetings.status().problem.unwrap_or_default();
    assert!(problem.contains("cannot hear your microphone"), "{problem}");

    // Kumo switched space or account: this Relay's reads fail; it is alone, so it stops and
    // keeps what it had.
    rig.call.state.lock().unwrap().other_owner = true;
    rig.seconds(3, &[]).await;
    assert!(!rig.meetings.recording());
    rig.transcribed().await;
    assert_eq!(rig.runs(), 1);
    assert_eq!(rig.activity(), Activity::Unavailable);
}

#[test]
fn the_announcement_is_a_nearby_chat_message_to_the_people_in_earshot() {
    let room = NearbyRoom::from_page(json!({
        "selfId": "u-me", "floorId": "floor-1", "zoneId": "z-kitchen", "zoneName": "Kitchen",
        "participantIds": ["fb-bob", "fb-anna", "fb-anna"], "messages": [],
    }))
    .unwrap();
    let frame: Value = serde_json::from_str(&room.outgoing(ANNOUNCEMENT).to_frame()).unwrap();
    assert_eq!(
        frame["data"],
        json!({
            "message": ANNOUNCEMENT, "range": "nearby",
            "participantIds": ["fb-anna", "fb-bob"], "zoneId": "z-kitchen",
        }),
        "{frame}"
    );
    assert_eq!(room.floor_id(), Some("floor-1"));
}

/// Spoken clips (macOS `say`) as 16 kHz mono.
fn spoken(dir: &Path, name: &str, voice: &str, text: &str) -> Vec<i16> {
    let aiff = dir.join(format!("{name}.aiff"));
    let wav = dir.join(format!("{name}.wav"));
    let ok = std::process::Command::new("say")
        .args(["-v", voice, "-o"])
        .arg(&aiff)
        .arg(text)
        .status()
        .unwrap()
        .success();
    assert!(ok, "say failed");
    let ok = std::process::Command::new("afconvert")
        .args(["-f", "WAVE", "-d", "LEI16@16000", "-c", "1"])
        .arg(&aiff)
        .arg(&wav)
        .status()
        .unwrap()
        .success();
    assert!(ok, "afconvert failed");
    read_track(&wav).unwrap()
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs the transcriber and a Whisper model: KUMO_E2E_TRANSCRIBER, KUMO_E2E_MODEL"]
async fn whisper_transcribes_each_speaker() {
    let binary = PathBuf::from(std::env::var("KUMO_E2E_TRANSCRIBER").unwrap());
    let model = PathBuf::from(std::env::var("KUMO_E2E_MODEL").unwrap());
    let clips = tempfile::tempdir().unwrap();
    let anna = spoken(
        clips.path(),
        "anna",
        "Samantha",
        "Let's ship the release on Friday afternoon.",
    );
    let bob = spoken(
        clips.path(),
        "bob",
        "Daniel",
        "Fine, I will update the changelog tomorrow morning.",
    );
    let mut rig =
        Rig::start_with(call_with(&[ANNA, BOB]), rules(true), Some((binary, model))).await;
    let (a, b) = (anna.len().div_ceil(RATE), bob.len().div_ceil(RATE));
    rig.says(ANNA, anna);
    rig.says(BOB, bob);
    rig.meetings.step(rig.now_ms).await;
    rig.seconds(a, &[ANNA]).await;
    rig.second(&[]).await;
    rig.seconds(b, &[BOB]).await;
    rig.second(&[]).await;
    rig.call.set_view(call_with(&[]));
    rig.seconds(3, &[]).await;
    let text = std::fs::read_to_string(rig.transcribed().await).unwrap();
    eprintln!("{text}");
    let line = |who: &str, word: &str| {
        text.lines()
            .any(|l| l.contains(&format!("{who}:**")) && l.to_lowercase().contains(word))
    };
    assert!(line("Anna", "friday"), "{text}");
    assert!(line("Bob", "changelog"), "{text}");
    assert!(
        !line("Anna", "changelog") && !line("Bob", "friday"),
        "{text}"
    );
}
