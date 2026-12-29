use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use anyhow::Context;

use jiff::Timestamp;
use jiff::tz::TimeZone;
use serde::Serialize;
use tokio::sync::watch;
use tokio::task::JoinHandle;

use crate::audio::Chunk;
use crate::config::MeetingsConfig;
use crate::detector::{Decision, Detector, Group, Moment};
use crate::list::{Jobs, LABEL_FILE, MeetingEntry, STOPPED_FILE, label_text, list};
use crate::model::{Model, download};
use crate::module::{Job, Module, ModuleState, Transcribe, asset_name};
use crate::page::{self, MeetingPage, PageTick};
use crate::recording::{MEETING_FILE, MeetingFile, Note, RecordedMeeting, Recording, note_text};
use crate::transcript::{Journal, OLD_TRANSCRIPT_FILE, Progress, TRANSCRIPT_FILE};

pub const ANNOUNCEMENT: &str =
    "🔴 Better Kumo is recording this conversation to transcribe it for my notes.";
const PREROLL_SLACK_MS: i64 = 5_000;
const TIDY_EVERY: Duration = Duration::from_secs(60 * 60);
const TITLE_PROBLEM: &str = "meeting title: ";
/// In the meetings folder while transcription is paused by hand, so it stays paused after a
/// restart. Empty: paused until resumed; otherwise the Unix time in milliseconds it resumes at.
pub const PAUSE_FILE: &str = ".transcription-paused";
const MORNING_HOUR: i8 = 8;
/// How long a transcription runs before its time left is guessed from its speed.
const ETA_AFTER: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Activity {
    #[default]
    Off,
    NeedsModule,
    Unavailable,
    NotInCall,
    Listening,
    Waiting {
        people: Vec<String>,
        seconds_left: u64,
    },
    /// `since_ms` is the meeting's start moved later by its pauses: `now - since_ms` is the time
    /// recorded.
    Recording {
        since_ms: i64,
        people: Vec<String>,
    },
    /// The recording is paused at `paused_ms`; `paused_ms - since_ms` was recorded.
    Paused {
        since_ms: i64,
        paused_ms: i64,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Transcription {
    #[default]
    Idle,
    Running {
        meeting: String,
        percent: Option<u8>,
        eta_seconds: Option<u64>,
    },
    /// `meeting` and `percent`: where the paused transcription got to. `until_ms`: when it
    /// carries on by itself; none until it is resumed by hand.
    Paused {
        meeting: Option<String>,
        percent: Option<u8>,
        until_ms: Option<i64>,
    },
    /// Waits for the recording to end, then carries on by itself.
    WaitingForRecording,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
pub struct MeetingsStatus {
    pub activity: Activity,
    pub module: ModuleState,
    pub transcribing: usize,
    pub model_download: Option<u8>,
    pub last_transcript: Option<PathBuf>,
    pub problem: Option<String>,
    pub transcription: Transcription,
}

impl MeetingsStatus {
    pub fn summary(&self, now_ms: i64) -> String {
        let base = match (&self.activity, &self.problem) {
            (Activity::Recording { since_ms, people }, _) => {
                let secs = ((now_ms - since_ms).max(0) / 1_000) as u64;
                format!("recording {}:{:02}{}", secs / 60, secs % 60, with(people))
            }
            (
                Activity::Paused {
                    since_ms,
                    paused_ms,
                },
                _,
            ) => {
                let secs = ((paused_ms - since_ms).max(0) / 1_000) as u64;
                format!("paused at {}:{:02}", secs / 60, secs % 60)
            }
            (Activity::Off, _) => "start a recording by hand".into(),
            (Activity::NeedsModule, _) => match &self.module {
                ModuleState::Installing { percent, .. } => format!("installing {percent}%"),
                _ => "install the module in Settings".into(),
            },
            (_, Some(problem)) => {
                let short: String = problem.chars().take(50).collect();
                format!("problem: {short}")
            }
            (Activity::Unavailable, _) => "waiting for Kumospace".into(),
            (Activity::NotInCall, _) => "nobody nearby".into(),
            (Activity::Listening, _) => "listening".into(),
            (
                Activity::Waiting {
                    people,
                    seconds_left,
                },
                _,
            ) => format!("starting in {seconds_left} s{}", with(people)),
        };
        let mut line = format!("Meetings: {base}");
        if let Some(percent) = self.model_download {
            line.push_str(&format!(" · speech model {percent}%"));
        }
        match &self.transcription {
            Transcription::Paused {
                percent, until_ms, ..
            } => {
                line.push_str(" · transcription paused");
                if let Some(p) = percent {
                    line.push_str(&format!(" at {p}%"));
                }
                if let Some(until) = until_ms {
                    line.push_str(&format!(" until {}", until_text(*until, now_ms, &local())));
                }
            }
            Transcription::WaitingForRecording => {
                line.push_str(" · transcription waits for the recording")
            }
            Transcription::Running {
                percent: Some(p),
                eta_seconds,
                ..
            } => {
                line.push_str(&format!(" · transcribing {p}%"));
                if let Some(eta) = eta_seconds {
                    line.push_str(&format!(" ~{}", eta_text(*eta)));
                }
            }
            _ if self.transcribing > 0 => {
                line.push_str(&format!(" · transcribing {}", self.transcribing))
            }
            _ => {}
        }
        line
    }
}

impl Transcription {
    /// One line for people: "Transcribing 43% · about 6 min left", "Paused at 43%", ….
    pub fn line(&self) -> String {
        match self {
            Self::Idle => "Nothing to transcribe".into(),
            Self::Running { percent: None, .. } => "Transcribing…".into(),
            Self::Running {
                percent: Some(p),
                eta_seconds,
                ..
            } => match eta_seconds {
                Some(eta) => format!("Transcribing {p}% · about {} left", eta_text(*eta)),
                None => format!("Transcribing {p}%"),
            },
            Self::Paused {
                percent, until_ms, ..
            } => {
                let mut line = String::from("Transcription paused");
                if let Some(p) = percent {
                    line.push_str(&format!(" at {p}%"));
                }
                if let Some(until) = until_ms {
                    let now = Timestamp::now().as_millisecond();
                    line.push_str(&format!(" until {}", until_text(*until, now, &local())));
                }
                line
            }
            Self::WaitingForRecording => "Transcription waits for the recording to end".into(),
        }
    }

    pub fn busy(&self) -> bool {
        !matches!(self, Self::Idle)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PauseFor {
    #[default]
    UntilResumed,
    OneHour,
    ThreeHours,
    UntilMorning,
}

impl PauseFor {
    pub const ALL: [Self; 4] = [
        Self::UntilResumed,
        Self::OneHour,
        Self::ThreeHours,
        Self::UntilMorning,
    ];

    /// When it carries on by itself; none until it is resumed by hand.
    pub fn until_ms(self, now_ms: i64, tz: &TimeZone) -> Option<i64> {
        const HOUR_MS: i64 = 60 * 60 * 1_000;
        match self {
            Self::UntilResumed => None,
            Self::OneHour => Some(now_ms + HOUR_MS),
            Self::ThreeHours => Some(now_ms + 3 * HOUR_MS),
            Self::UntilMorning => {
                let Ok(now) = Timestamp::from_millisecond(now_ms) else {
                    return Some(now_ms + 12 * HOUR_MS);
                };
                let now = now.to_zoned(tz.clone());
                let at = |date: jiff::civil::Date| {
                    date.at(MORNING_HOUR, 0, 0, 0)
                        .to_zoned(tz.clone())
                        .ok()
                        .map(|z| z.timestamp().as_millisecond())
                };
                at(now.date())
                    .filter(|ms| *ms > now_ms)
                    .or_else(|| at(now.date().tomorrow().ok()?))
                    .or(Some(now_ms + 12 * HOUR_MS))
            }
        }
    }
}

impl std::fmt::Display for PauseFor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::UntilResumed => "Until I resume it",
            Self::OneHour => "For 1 hour",
            Self::ThreeHours => "For 3 hours",
            Self::UntilMorning => "Until 8:00 in the morning",
        })
    }
}

fn local() -> TimeZone {
    TimeZone::try_system().unwrap_or(TimeZone::UTC)
}

/// "14:30", "tomorrow 08:00", "Fri 1 Jan 08:00".
fn until_text(until_ms: i64, now_ms: i64, tz: &TimeZone) -> String {
    let (Ok(until), Ok(now)) = (
        Timestamp::from_millisecond(until_ms),
        Timestamp::from_millisecond(now_ms),
    ) else {
        return String::new();
    };
    let (until, now) = (until.to_zoned(tz.clone()), now.to_zoned(tz.clone()));
    let time = until.strftime("%H:%M").to_string();
    if until.date() == now.date() {
        time
    } else if now.date().tomorrow().ok() == Some(until.date()) {
        format!("tomorrow {time}")
    } else {
        format!("{} {time}", until.strftime("%a %-d %b"))
    }
}

/// Whether transcription is paused, and until when: `Some(None)` until it is resumed by hand.
fn read_pause(folder: &Path) -> Option<Option<i64>> {
    match std::fs::read_to_string(folder.join(PAUSE_FILE)) {
        Ok(text) => Some(text.trim().parse().ok()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        // There but unreadable: paused, as it was meant to be.
        Err(_) => Some(None),
    }
}

/// A time left, roughly: "40 s", "6 min", "1 h 20 min".
pub fn eta_text(seconds: u64) -> String {
    match seconds {
        0..60 => format!("{} s", seconds.div_ceil(10).max(1) * 10),
        60..3_600 => format!("{} min", seconds.div_ceil(60)),
        _ => {
            let minutes = seconds.div_ceil(60);
            format!("{} h {} min", minutes / 60, minutes % 60)
        }
    }
}

fn pause_body(until_ms: Option<i64>) -> String {
    until_ms.map(|ms| ms.to_string()).unwrap_or_default()
}

fn with(people: &[String]) -> String {
    let named: Vec<&str> = people
        .iter()
        .map(String::as_str)
        .filter(|n| !n.is_empty())
        .collect();
    match named.len() {
        0 => String::new(),
        1..=3 => format!(" · {}", named.join(", ")),
        n => format!(" · {} +{}", named[..2].join(", "), n - 2),
    }
}

pub struct MeetingsDeps {
    pub page: Arc<dyn MeetingPage>,
    pub config: MeetingsConfig,
    pub models_dir: PathBuf,
    pub module: Module,
    pub transcriber: Arc<dyn Transcribe>,
}

pub struct Meetings {
    page: Arc<dyn MeetingPage>,
    models_dir: PathBuf,
    module: Module,
    transcriber: Arc<dyn Transcribe>,
    installing: tokio::sync::Mutex<()>,
    runtime: tokio::runtime::Handle,
    inner: Mutex<Inner>,
    jobs: Arc<tokio::sync::Mutex<()>>,
    /// Taken by a settings save and by tidying while it decides on and deletes expired audio.
    retention: std::sync::Mutex<()>,
    /// A name is written while the folder cannot move: on Windows a file open in it would keep a
    /// title's rename from happening, elsewhere the write would fail.
    moving: std::sync::Mutex<()>,
    /// One tidy pass at a time; a request while one runs makes it go round once more.
    tidying: std::sync::atomic::AtomicBool,
    tidy_again: std::sync::atomic::AtomicBool,
    stopped: std::sync::atomic::AtomicBool,
    model_lock: tokio::sync::Mutex<()>,
    task: Mutex<Option<JoinHandle<()>>>,
    gate: watch::Sender<Gate>,
    /// Held across a change of the pause file and of the gate, so the two always agree.
    pause_lock: Mutex<()>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Gate {
    paused: bool,
    until_ms: Option<i64>,
    recording: bool,
}

impl Gate {
    fn open(self) -> bool {
        !self.paused && !self.recording
    }
}

/// The recording that is paused, waiting to be continued or stopped.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Paused {
    dir: PathBuf,
    since_ms: i64,
    paused_ms: i64,
}

impl Paused {
    fn of(recorded: &RecordedMeeting) -> Option<Self> {
        let paused_ms = recorded.meeting.paused_ms?;
        Some(Self {
            dir: recorded.dir.clone(),
            since_ms: recorded.meeting.started_ms + recorded.meeting.paused_for_ms(paused_ms),
            paused_ms,
        })
    }
}

/// The transcription under way, for its percentage and time left.
#[derive(Debug, Clone)]
struct Running {
    dir: PathBuf,
    at: Progress,
    /// When it (re)started and how far it was then: the speed counts this run only.
    since: Option<(tokio::time::Instant, i64)>,
}

struct Inner {
    config: MeetingsConfig,
    detector: Detector,
    recording: Option<Recording>,
    paused: Option<Paused>,
    preroll: VecDeque<Chunk>,
    capturing: bool,
    model_requested: bool,
    queued: HashSet<PathBuf>,
    cancels: HashMap<PathBuf, watch::Sender<bool>>,
    /// A cancelled reservation must release before a replacement can claim its directory.
    resume: HashSet<PathBuf>,
    transcribing: Option<PathBuf>,
    progress: HashMap<PathBuf, Progress>,
    running: Option<Running>,
    /// The transcription a closed gate stopped mid-way: it goes first when the gate opens.
    held: Option<PathBuf>,
    /// Audio storage upkeep at work: no meeting it covers may be continued meanwhile.
    upkeep: Option<Upkeep>,
    failed: HashMap<PathBuf, String>,
    naming: HashSet<PathBuf>,
    earshot: Group,
    people: Vec<String>,
    zone: String,
    status: MeetingsStatus,
}

#[derive(Clone, PartialEq, Eq)]
enum Upkeep {
    Every,
    One(PathBuf),
}

/// Ends the upkeep it was made for when dropped, also when its request is.
struct UpkeepGuard(Arc<Meetings>);

impl Drop for UpkeepGuard {
    fn drop(&mut self) {
        self.0.inner().upkeep = None;
    }
}

enum Event {
    Announce,
    PrepareModel,
    Transcribe(RecordedMeeting),
}

impl Meetings {
    pub fn new(deps: MeetingsDeps) -> Arc<Self> {
        let pause = read_pause(&deps.config.folder());
        Arc::new(Self {
            page: deps.page,
            models_dir: deps.models_dir,
            installing: tokio::sync::Mutex::new(()),
            runtime: tokio::runtime::Handle::current(),
            inner: Mutex::new(Inner {
                detector: Detector::new(deps.config.rules()),
                config: deps.config,
                recording: None,
                paused: None,
                preroll: VecDeque::new(),
                capturing: false,
                model_requested: false,
                queued: HashSet::new(),
                cancels: HashMap::new(),
                resume: HashSet::new(),
                transcribing: None,
                progress: HashMap::new(),
                running: None,
                held: None,
                upkeep: None,
                failed: HashMap::new(),
                naming: HashSet::new(),
                earshot: Group::new(),
                people: Vec::new(),
                zone: String::new(),
                status: MeetingsStatus {
                    module: initial_module_state(&deps.module),
                    ..MeetingsStatus::default()
                },
            }),
            module: deps.module,
            transcriber: deps.transcriber,
            jobs: Arc::new(tokio::sync::Mutex::new(())),
            retention: std::sync::Mutex::new(()),
            moving: std::sync::Mutex::new(()),
            tidying: Default::default(),
            tidy_again: Default::default(),
            stopped: Default::default(),
            model_lock: tokio::sync::Mutex::new(()),
            task: Mutex::new(None),
            gate: watch::channel(Gate {
                paused: pause.is_some(),
                until_ms: pause.flatten(),
                recording: false,
            })
            .0,
            pause_lock: Mutex::new(()),
        })
    }

    pub fn status(&self) -> MeetingsStatus {
        let gate = *self.gate.borrow();
        let inner = self.inner();
        let mut status = inner.status.clone();
        status.transcription = inner.transcription(gate);
        status
    }

    pub fn transcription_paused(&self) -> bool {
        self.gate.borrow().paused
    }

    pub fn transcription_paused_until(&self) -> Option<i64> {
        let gate = *self.gate.borrow();
        gate.paused.then_some(gate.until_ms).flatten()
    }

    /// Also across restarts; the transcription under way is killed and carries on from its journal.
    pub fn pause_transcription(&self) -> anyhow::Result<()> {
        self.pause_transcription_for(PauseFor::UntilResumed)
    }

    /// Paused again while paused, the new length replaces the old one.
    pub fn pause_transcription_for(&self, length: PauseFor) -> anyhow::Result<()> {
        let until_ms = length.until_ms(Timestamp::now().as_millisecond(), &local());
        self.pause_until(until_ms)
    }

    fn pause_until(&self, until_ms: Option<i64>) -> anyhow::Result<()> {
        let _pause = self.pause_lock();
        let folder = self.folder();
        std::fs::create_dir_all(&folder)
            .and_then(|()| std::fs::write(folder.join(PAUSE_FILE), pause_body(until_ms)))
            .with_context(|| format!("cannot change {}", folder.display()))?;
        self.gate.send_if_modified(|g| {
            let was = *g;
            g.paused = true;
            g.until_ms = until_ms;
            *g != was
        });
        Ok(())
    }

    fn pause_lock(&self) -> MutexGuard<'_, ()> {
        self.pause_lock.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Also ends a pause whose time passed while Better Kumo was not running.
    fn resume_when_due(&self, now_ms: i64) {
        let due = |g: &Gate| g.paused && g.until_ms.is_some_and(|until| until <= now_ms);
        if !due(&self.gate.borrow()) {
            return;
        }
        let _pause = self.pause_lock();
        let resumed = self.gate.send_if_modified(|g| {
            if !g.paused || g.until_ms.is_none_or(|until| until > now_ms) {
                return false;
            }
            g.paused = false;
            g.until_ms = None;
            true
        });
        if resumed {
            let _ = std::fs::remove_file(self.folder().join(PAUSE_FILE));
        }
    }

    pub fn resume_transcription(&self) -> anyhow::Result<()> {
        let _pause = self.pause_lock();
        let folder = self.folder();
        match std::fs::remove_file(folder.join(PAUSE_FILE)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                return Err(e).with_context(|| format!("cannot change {}", folder.display()));
            }
            _ => {}
        }
        self.gate.send_if_modified(|g| {
            g.until_ms = None;
            std::mem::replace(&mut g.paused, false)
        });
        Ok(())
    }

    fn sync_gate(&self) {
        let recording = self.inner().recording.is_some();
        self.gate
            .send_if_modified(|g| std::mem::replace(&mut g.recording, recording) != recording);
    }

    async fn gate_open(&self) -> anyhow::Result<()> {
        let mut gate = self.gate.subscribe();
        gate.wait_for(|g| g.open()).await?;
        Ok(())
    }

    fn note_progress(&self, dir: &Path, at: Progress) {
        let mut inner = self.inner();
        inner.progress.insert(dir.to_path_buf(), at);
        if let Some(running) = inner.running.as_mut().filter(|r| r.dir == dir) {
            running.at = at;
            running
                .since
                .get_or_insert((tokio::time::Instant::now(), at.done_ms));
        }
    }

    pub fn meetings(&self) -> anyhow::Result<Vec<MeetingEntry>> {
        let (folder, jobs) = {
            let inner = self.inner();
            (
                inner.config.folder(),
                Jobs {
                    recording: inner.recording.as_ref().map(|r| r.dir().to_path_buf()),
                    transcribing: inner.transcribing.clone(),
                    queued: inner.queued.clone(),
                    failed: inner.failed.clone(),
                    naming: inner.naming.clone(),
                    progress: inner
                        .progress
                        .iter()
                        .map(|(dir, p)| (dir.clone(), p.percent()))
                        .collect(),
                },
            )
        };
        list(&folder, &jobs)
    }

    pub fn transcribe_pending(self: &Arc<Self>) -> anyhow::Result<()> {
        if !self.module_ready() {
            anyhow::bail!("install the meetings module first");
        }
        self.recover();
        Ok(())
    }

    pub fn transcribe_meeting(self: &Arc<Self>, name: &str) -> anyhow::Result<()> {
        if !self.module_ready() {
            anyhow::bail!("install the meetings module first");
        }
        let dir = self.meeting_dir(name)?;
        {
            let mut inner = self.inner();
            match std::fs::remove_file(dir.join(STOPPED_FILE)) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                    return Err(e).with_context(|| format!("cannot change {}", dir.display()));
                }
                _ => {}
            }
            if inner.cancels.get(&dir).is_some_and(|c| *c.borrow()) {
                inner.resume.insert(dir);
                return Ok(());
            }
        }
        self.transcribe_dir(&dir)
    }

    fn transcribe_dir(self: &Arc<Self>, dir: &Path) -> anyhow::Result<()> {
        if dir.join(TRANSCRIPT_FILE).exists() {
            return Ok(());
        }
        let recorded = RecordedMeeting::load(dir)?;
        let (_, pending) = self.inner().claim(vec![recorded]);
        for recorded in pending {
            self.run(recorded);
        }
        Ok(())
    }

    pub fn title_meeting(self: &Arc<Self>, name: &str) -> anyhow::Result<()> {
        let dir = self.meeting_dir(name)?;
        if !dir.join(TRANSCRIPT_FILE).exists() {
            anyhow::bail!("transcribe the meeting first");
        }
        if !self.config().title.enabled() {
            anyhow::bail!("choose a model for meeting titles first");
        }
        self.name_soon(dir);
        Ok(())
    }

    /// An empty `label` takes the name away.
    pub fn label_meeting(&self, name: &str, label: &str) -> anyhow::Result<()> {
        let _moving = self.moving.lock().unwrap_or_else(|e| e.into_inner());
        let dir = self.meeting_dir(name)?;
        let label = label_text(label);
        if label.is_empty() {
            return match std::fs::remove_file(dir.join(LABEL_FILE)) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                    Err(e).with_context(|| format!("cannot change {}", dir.display()))
                }
                _ => Ok(()),
            };
        }
        crate::storage::replace_file(&dir, LABEL_FILE, format!("{label}\n").as_bytes())
            .with_context(|| format!("cannot save the name in {}", dir.display()))
    }

    fn name_soon(self: &Arc<Self>, dir: PathBuf) {
        if !self.inner().naming.insert(dir.clone()) {
            return;
        }
        let me = self.clone();
        self.runtime.spawn(async move {
            // Takes the meeting off the naming list also when the job panics.
            let naming = Naming {
                meetings: me.clone(),
                dir: dir.clone(),
            };
            let result = me.name(&dir).await;
            let mut inner = me.inner();
            match result {
                Ok((title, named)) => {
                    eprintln!("meetings: \"{title}\" is now {}", named.display());
                    if inner
                        .status
                        .problem
                        .as_ref()
                        .is_some_and(|p| p.starts_with(TITLE_PROBLEM))
                    {
                        inner.status.problem = None;
                    }
                    if let Some(last) = &inner.status.last_transcript
                        && last.parent() == Some(dir.as_path())
                    {
                        inner.status.last_transcript = Some(named.join(TRANSCRIPT_FILE));
                    }
                }
                Err(e) => {
                    eprintln!("meetings: naming {} failed: {e:#}", dir.display());
                    // A title matters less than a problem with recording or transcribing.
                    if inner
                        .status
                        .problem
                        .as_ref()
                        .is_none_or(|p| p.starts_with(TITLE_PROBLEM))
                    {
                        inner.status.problem = Some(format!("{TITLE_PROBLEM}{e:#}"));
                    }
                }
            }
            drop(inner);
            drop(naming);
        });
    }

    /// The model is asked without the job lock (it may take a minute); the folder changes under
    /// it, so no transcription, compression or audio delete is working in it meanwhile.
    async fn name(self: &Arc<Self>, dir: &Path) -> anyhow::Result<(String, PathBuf)> {
        let config = self.config().title;
        let transcript = tokio::fs::read_to_string(dir.join(TRANSCRIPT_FILE))
            .await
            .with_context(|| format!("cannot read the transcript in {}", dir.display()))?;
        let scratch = self.models_dir.with_file_name("title-scratch");
        let title = crate::title::generate(&config, &transcript, &scratch).await?;
        let job = self.jobs.clone().lock_owned().await;
        // Continued meanwhile: its folder is being recorded into and must not move.
        let upkeep = self
            .upkeep(Upkeep::One(dir.to_path_buf()))
            .context("it is being recorded again")?;
        let (folder, dir, named) = (self.folder(), dir.to_path_buf(), title.clone());
        let me = self.clone();
        let renamed = tokio::task::spawn_blocking(move || {
            let _job = (job, upkeep);
            let _moving = me.moving.lock().unwrap_or_else(|e| e.into_inner());
            apply_title(&folder, &dir, &named)
        })
        .await??;
        Ok((title, renamed))
    }

    /// The marker changes only under the lock `claim` checks it under, so the marker, the
    /// reservation and a pending resume always agree.
    pub fn stop_transcribing(self: &Arc<Self>, name: &str) -> anyhow::Result<()> {
        let dir = self.meeting_dir(name)?;
        let events = {
            let mut inner = self.inner();
            std::fs::write(dir.join(STOPPED_FILE), b"")
                .with_context(|| format!("cannot change {}", dir.display()))?;
            inner.resume.remove(&dir);
            if let Some(cancel) = inner.cancels.get(&dir) {
                cancel.send_replace(true);
            }
            if inner.recording.as_ref().is_some_and(|r| r.dir() == dir) {
                inner.stop_recording()
            } else {
                Vec::new()
            }
        };
        self.handle(events);
        Ok(())
    }

    /// As Stop transcribing on every meeting in the line and every one a start or Transcribe the
    /// rest would put there; the one being recorded or paused goes on.
    pub fn stop_all_transcriptions(&self) -> anyhow::Result<usize> {
        let (waiting, _) = untranscribed(&self.folder());
        let mut inner = self.inner();
        let mut dirs: Vec<PathBuf> = inner
            .queued
            .iter()
            .cloned()
            // `claim` deletes an empty meeting rather than transcribing it.
            .chain(
                waiting
                    .into_iter()
                    .filter(|r| !r.meeting.tracks.is_empty() || !r.meeting.notes.is_empty())
                    .map(|r| r.dir),
            )
            .filter(|dir| !inner.live(dir))
            .collect();
        dirs.sort();
        dirs.dedup();
        let mut stopped = 0;
        let mut failed = None;
        for dir in dirs {
            // Transcribed, renamed or deleted since the scan: nothing to stop.
            if !inner.queued.contains(&dir)
                && (!dir.join(MEETING_FILE).exists() || dir.join(TRANSCRIPT_FILE).exists())
            {
                continue;
            }
            // A folder removed by hand has nothing left to transcribe: its job is still ended.
            match std::fs::write(dir.join(STOPPED_FILE), b"") {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                    failed.get_or_insert_with(|| format!("cannot change {}: {e}", dir.display()));
                    continue;
                }
                _ => {}
            }
            inner.resume.remove(&dir);
            if let Some(cancel) = inner.cancels.get(&dir) {
                cancel.send_replace(true);
            }
            stopped += 1;
        }
        match failed {
            Some(error) => anyhow::bail!("{error}"),
            None => Ok(stopped),
        }
    }

    /// Only an untranscribed meeting: storage upkeep works on transcribed ones outside `inner`.
    pub fn delete_meeting(&self, name: &str) -> anyhow::Result<()> {
        let dir = self.meeting_dir(name)?;
        {
            let mut inner = self.inner();
            if inner.paused.as_ref().is_some_and(|p| p.dir == dir) {
                anyhow::bail!("stop its recording first");
            }
            if inner.recording.as_ref().is_some_and(|r| r.dir() == dir)
                || inner.queued.contains(&dir)
            {
                anyhow::bail!("stop its transcription first");
            }
            // A continued meeting's earlier transcript waits beside it as `.old`.
            if dir.join(TRANSCRIPT_FILE).exists() || dir.join(OLD_TRANSCRIPT_FILE).exists() {
                anyhow::bail!("a transcribed meeting can only be deleted from its folder");
            }
            // Without its meeting.json no claim or list sees the folder while it is deleted.
            std::fs::remove_file(dir.join(MEETING_FILE))
                .with_context(|| format!("cannot delete {}", dir.display()))?;
            inner.failed.remove(&dir);
        }
        std::fs::remove_dir_all(&dir).with_context(|| format!("cannot delete {}", dir.display()))
    }

    fn meeting_dir(&self, name: &str) -> anyhow::Result<PathBuf> {
        // A Windows drive prefix such as `C:x` is one component too, but not a Normal one.
        let mut parts = Path::new(name).components();
        let plain = !name.contains(['/', '\\'])
            && matches!(
                (parts.next(), parts.next()),
                (Some(std::path::Component::Normal(part)), None) if part == name
            );
        let dir = self.folder().join(name);
        if !plain || !dir.join(MEETING_FILE).exists() {
            anyhow::bail!("no meeting named \"{name}\"");
        }
        Ok(dir)
    }

    pub fn audio_usage(&self) -> crate::storage::AudioUsage {
        crate::storage::audio_usage(&self.folder())
    }

    /// `folder` is the one shown when the person confirmed; if the setting has moved on since,
    /// nothing is deleted. The guard moves into the blocking work, so a dropped request cannot
    /// let a tidy pass start while files are still being deleted.
    pub async fn delete_audio(self: &Arc<Self>, folder: PathBuf) -> anyhow::Result<usize> {
        let job = self.jobs.clone().lock_owned().await;
        if folder != self.folder() {
            anyhow::bail!("the meetings folder has changed since; look at the storage again");
        }
        let upkeep = self.upkeep(Upkeep::Every);
        tokio::task::spawn_blocking(move || {
            let _job = (job, upkeep);
            crate::storage::delete_audio(&folder)
        })
        .await?
    }

    /// Takes `jobs` for one meeting at a time, so a transcription or a delete waits for at most
    /// one compression, and a transcription finishing meanwhile cannot settle the same meeting
    /// twice. Settings are read again for each meeting.
    pub async fn tidy(self: Arc<Self>) {
        use std::sync::atomic::Ordering;
        self.tidy_again.store(true, Ordering::Release);
        if self.tidying.swap(true, Ordering::AcqRel) {
            return;
        }
        loop {
            self.tidy_again.store(false, Ordering::Release);
            self.clone().tidy_pass().await;
            self.tidying.store(false, Ordering::Release);
            // A request that came in during the pass (new settings, say) gets a pass of its own.
            if !self.tidy_again.load(Ordering::Acquire) || self.tidying.swap(true, Ordering::AcqRel)
            {
                return;
            }
        }
    }

    async fn tidy_pass(self: Arc<Self>) {
        use std::sync::atomic::Ordering;
        let folder = self.folder();
        let scan = folder.clone();
        let dirs = tokio::task::spawn_blocking(move || crate::storage::settled_meetings(&scan))
            .await
            .unwrap_or_default();
        for dir in dirs {
            let job = self.jobs.clone().lock_owned().await;
            if self.stopped.load(Ordering::Acquire) {
                break;
            }
            let Some(upkeep) = self.upkeep(Upkeep::One(dir.clone())) else {
                continue;
            };
            let (me, folder) = (self.clone(), folder.clone());
            let more = tokio::task::spawn_blocking(move || {
                let _job = (job, upkeep);
                let now_ms = Timestamp::now().as_millisecond();
                crate::storage::tidy_one(&folder, &dir, || me.config(), &me.retention, now_ms)
            })
            .await
            .unwrap_or(false);
            if !more {
                break;
            }
        }
    }

    /// Only one upkeep runs at a time: each holds `jobs`. None for the meeting being recorded
    /// or paused.
    fn upkeep(self: &Arc<Self>, upkeep: Upkeep) -> Option<UpkeepGuard> {
        let mut inner = self.inner();
        if let Upkeep::One(dir) = &upkeep
            && inner.live(dir)
        {
            return None;
        }
        inner.upkeep = Some(upkeep);
        Some(UpkeepGuard(self.clone()))
    }

    pub fn tidy_soon(self: &Arc<Self>) {
        let me = self.clone();
        self.runtime.spawn(me.tidy());
    }

    pub fn config(&self) -> MeetingsConfig {
        self.inner().config.clone()
    }

    /// Waits for a tidy pass deleting expired audio under the old policy, never for compression.
    pub fn set_config(&self, config: MeetingsConfig) {
        let _policy = self.retention.lock().unwrap_or_else(|e| e.into_inner());
        // Before `inner`: a resume must not fall between the folder change and the file's move.
        let _pause = self.pause_lock();
        let mut inner = self.inner();
        inner.detector.set_rules(config.rules());
        if config.model != inner.config.model {
            inner.model_requested = false;
        }
        let (old, new) = (inner.config.folder(), config.folder());
        inner.config = config;
        drop(inner);
        // The pause goes with the meetings to their new folder, so it outlasts a restart.
        let gate = *self.gate.borrow();
        if old != new && gate.paused {
            let body = pause_body(gate.until_ms);
            match std::fs::create_dir_all(&new)
                .and_then(|()| std::fs::write(new.join(PAUSE_FILE), body))
            {
                Ok(()) => {
                    let _ = std::fs::remove_file(old.join(PAUSE_FILE));
                }
                Err(e) => eprintln!("meetings: cannot keep the transcription paused: {e}"),
            }
        }
    }

    pub fn folder(&self) -> PathBuf {
        self.inner().config.folder()
    }

    pub fn module_ready(&self) -> bool {
        self.inner().status.module.is_ready()
    }

    pub fn install_module(self: &Arc<Self>) {
        let me = self.clone();
        self.runtime.spawn(async move {
            let Ok(_installing) = me.installing.try_lock() else {
                return;
            };
            let result = me.install().await;
            let installed = result.is_ok();
            let state = match result {
                Ok(version) => ModuleState::Ready { version },
                Err(e) => {
                    eprintln!("meetings: installing the module failed: {e:#}");
                    ModuleState::Failed {
                        error: format!("{e:#}"),
                    }
                }
            };
            me.inner().status.module = state;
            if installed {
                me.recover();
            }
        });
    }

    async fn install(self: &Arc<Self>) -> anyhow::Result<String> {
        self.set_installing("Waiting for the current transcription", 0);
        let _jobs = self.jobs.lock().await;
        self.set_installing("Downloading the transcriber", 0);
        self.module
            .install(|percent| self.set_installing("Downloading the transcriber", percent))
            .await?;
        let version = self.module.installed_version().await?;
        self.set_installing("Downloading the speech model", 0);
        let model = Model::named(&self.config().model)?;
        let _guard = self.model_lock.lock().await;
        download(&model, &self.models_dir, |percent| {
            self.set_installing("Downloading the speech model", percent)
        })
        .await?;
        Ok(version)
    }

    pub async fn remove_module(&self) -> anyhow::Result<()> {
        let _installing = self
            .installing
            .try_lock()
            .ok()
            .context("the meetings module is being installed")?;
        let busy = || {
            (self.inner().status.transcribing != 0).then(|| {
                anyhow::anyhow!("a meeting is being transcribed, remove the module when it is done")
            })
        };
        if let Some(e) = busy() {
            return Err(e);
        }
        // Storage upkeep holds `jobs` for one meeting at a time: wait for it, it is short.
        let _jobs = self.jobs.lock().await;
        if let Some(e) = busy() {
            return Err(e);
        }
        let _model = self.model_lock.lock().await;
        self.module.remove().await?;
        if self.models_dir.exists() {
            tokio::fs::remove_dir_all(&self.models_dir).await?;
        }
        self.inner().status.module = initial_module_state(&self.module);
        Ok(())
    }

    fn set_installing(&self, step: &str, percent: u8) {
        self.inner().status.module = ModuleState::Installing {
            step: step.into(),
            percent,
        };
    }

    /// Whether the module is being installed again; its install then transcribes what waits.
    async fn check_module(self: &Arc<Self>) -> bool {
        if self.module.binary().is_none() {
            return false;
        }
        let state = match self.module.installed_version().await {
            Ok(version) => ModuleState::Ready { version },
            Err(e) => ModuleState::Failed {
                error: format!("{e:#}"),
            },
        };
        let outdated = matches!(state, ModuleState::Failed { .. })
            && self.module.override_path.is_none()
            && self.module.asset_url().is_some();
        self.inner().status.module = state;
        // A module from an older Better Kumo speaks an older protocol: get the matching one.
        if outdated {
            eprintln!("meetings: the module does not answer as expected, installing it again");
            self.install_module();
        }
        outdated
    }

    pub fn spawn(self: &Arc<Self>) {
        {
            let _pause = self.pause_lock();
            let pause = read_pause(&self.folder());
            self.gate.send_modify(|g| {
                g.paused = pause.is_some();
                g.until_ms = pause.flatten();
            });
        }
        self.resume_when_due(Timestamp::now().as_millisecond());
        self.stopped
            .store(false, std::sync::atomic::Ordering::Release);
        self.recover_with(false);
        let me = self.clone();
        let task = self.runtime.spawn(async move {
            // A module too old for this app is replaced before anything is transcribed with it.
            if !me.check_module().await {
                me.recover();
            }
            let mut every = tokio::time::interval(Duration::from_secs(1));
            every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            let mut tidied: Option<tokio::time::Instant> = None;
            loop {
                every.tick().await;
                me.step(Timestamp::now().as_millisecond()).await;
                if tidied.is_none_or(|t| t.elapsed() >= TIDY_EVERY) {
                    tidied = Some(tokio::time::Instant::now());
                    let me = me.clone();
                    me.runtime.clone().spawn(me.tidy());
                }
            }
        });
        if let Ok(mut slot) = self.task.lock() {
            *slot = Some(task);
        }
    }

    pub fn stop(&self) {
        self.stopped
            .store(true, std::sync::atomic::Ordering::Release);
        if let Ok(mut slot) = self.task.lock()
            && let Some(task) = slot.take()
        {
            task.abort();
        }
        let mut inner = self.inner();
        for event in inner.end() {
            if let Event::Transcribe(recorded) = event {
                inner.release(&recorded.dir);
            }
        }
        // The transcriber is killed, not left running: what it did is in its journal, and the
        // next start carries on from there.
        for cancel in inner.cancels.values() {
            cancel.send_replace(true);
        }
        drop(inner);
        self.sync_gate();
    }

    pub async fn step(self: &Arc<Self>, now_ms: i64) {
        self.resume_when_due(now_ms);
        let (auto_start, capturing, ready, recording) = {
            let inner = self.inner();
            (
                inner.config.auto_start,
                inner.capturing,
                inner.status.module.is_ready(),
                inner.detector.recording(),
            )
        };
        if !ready || !(auto_start || recording) {
            if capturing {
                let _ = page::read(self.page.as_ref(), false).await;
            }
            let events = {
                let mut inner = self.inner();
                inner.capturing = false;
                inner.preroll.clear();
                inner.status.activity = if !ready {
                    Activity::NeedsModule
                } else if let Some(paused) = &inner.paused {
                    paused.activity()
                } else {
                    Activity::Off
                };
                inner.end()
            };
            self.handle(events);
            return;
        }
        let tick = page::read(self.page.as_ref(), true).await;
        let events = self.inner().apply(tick, now_ms);
        self.handle(events);
    }

    pub fn recording(&self) -> bool {
        self.inner().detector.recording()
    }

    pub fn start_now(self: &Arc<Self>) -> anyhow::Result<()> {
        if self.inner().paused.is_some() {
            return self.resume_recording();
        }
        let events = {
            let mut inner = self.inner();
            if !inner.status.module.is_ready() {
                anyhow::bail!("install the meetings module first");
            }
            let now_ms = Timestamp::now().as_millisecond();
            let Decision::Start { from_ms } = inner.detector.start_now(now_ms) else {
                return Ok(());
            };
            let zone = inner.zone.clone();
            if let Err(e) = inner.begin(from_ms, &zone) {
                inner.detector.end();
                return Err(e);
            }
            inner.status.activity = Activity::Recording {
                since_ms: from_ms,
                people: inner.people.clone(),
            };
            vec![Event::Announce]
        };
        self.handle(events);
        Ok(())
    }

    pub fn stop_now(self: &Arc<Self>) {
        let events = {
            let mut inner = self.inner();
            if inner.recording.is_some() {
                inner.stop_recording()
            } else {
                inner.finish_paused()
            }
        };
        self.handle(events);
    }

    /// Whether a recording is paused.
    pub fn recording_paused(&self) -> bool {
        self.inner().paused.is_some()
    }

    /// Holds automatic recording and this meeting's transcription until it is continued or
    /// stopped, also across restarts.
    pub fn pause_recording(self: &Arc<Self>) -> anyhow::Result<()> {
        let (events, result) = {
            let mut inner = self.inner();
            let now_ms = Timestamp::now().as_millisecond();
            inner.pause(now_ms)
        };
        self.handle(events);
        result
    }

    pub fn resume_recording(self: &Arc<Self>) -> anyhow::Result<()> {
        let result = {
            let mut inner = self.inner();
            if inner.recording.is_some() {
                return Ok(());
            }
            if !inner.status.module.is_ready() {
                anyhow::bail!("install the meetings module first");
            }
            let paused = inner.paused.clone().context("no recording is paused")?;
            let now_ms = Timestamp::now().as_millisecond();
            inner.continue_in(&paused.dir, now_ms)
        };
        // The people in earshot may have changed during the pause.
        self.handle(if result.is_ok() {
            vec![Event::Announce]
        } else {
            Vec::new()
        });
        result
    }

    /// Only the new audio is transcribed; the transcript is written again.
    pub fn continue_meeting(self: &Arc<Self>, name: &str) -> anyhow::Result<()> {
        let dir = self.meeting_dir(name)?;
        if self.inner().paused.as_ref().is_some_and(|p| p.dir == dir) {
            return self.resume_recording();
        }
        {
            let mut inner = self.inner();
            if !inner.status.module.is_ready() {
                anyhow::bail!("install the meetings module first");
            }
            if inner.recording.is_some() || inner.paused.is_some() {
                anyhow::bail!("stop the current recording first");
            }
            if inner.queued.contains(&dir) {
                anyhow::bail!("stop its transcription first");
            }
            if inner.naming.contains(&dir) {
                anyhow::bail!("its title is being written; try again in a moment");
            }
            if inner
                .upkeep
                .as_ref()
                .is_some_and(|u| *u == Upkeep::Every || *u == Upkeep::One(dir.clone()))
            {
                anyhow::bail!("its audio is being tidied up; try again in a moment");
            }
            let recorded = RecordedMeeting::load(&dir)?;
            if !Journal::can_redo(&recorded) {
                anyhow::bail!(
                    "its audio is gone and it was transcribed before Better Kumo kept what it \
                     recognised, so it cannot be continued"
                );
            }
            // The transcript is written again with the new part; until then the old one stays
            // beside it. Nothing has changed yet if this fails.
            let (transcript, old) = (dir.join(TRANSCRIPT_FILE), dir.join(OLD_TRANSCRIPT_FILE));
            let moved = transcript.exists();
            let unmarked = |e: std::io::Error| match e.kind() {
                std::io::ErrorKind::NotFound => Ok(()),
                _ => Err(e),
            };
            if moved {
                std::fs::rename(&transcript, &old)
                    .with_context(|| format!("cannot change {}", dir.display()))?;
            }
            if let Err(e) = inner.continue_in(&dir, Timestamp::now().as_millisecond()) {
                if moved {
                    let _ = std::fs::rename(&old, &transcript);
                }
                return Err(e);
            }
            // Nothing reads the marker before this recording finishes.
            if let Err(e) = std::fs::remove_file(dir.join(STOPPED_FILE)).or_else(unmarked) {
                eprintln!("meetings: cannot unmark {}: {e}", dir.display());
            }
            inner.failed.remove(&dir);
            inner.progress.remove(&dir);
        };
        self.handle(vec![Event::Announce]);
        Ok(())
    }

    /// A note at this moment of the recording, or at the pause of a paused one.
    pub fn add_note(&self, text: &str) -> anyhow::Result<()> {
        let mut inner = self.inner();
        let now_ms = Timestamp::now().as_millisecond();
        if let Some(recording) = inner.recording.as_mut() {
            return recording.add_note(now_ms, text);
        }
        let paused = inner
            .paused
            .clone()
            .context("start a recording to add a note")?;
        let mut recorded = RecordedMeeting::load(&paused.dir)?;
        recorded.meeting.notes.push(Note {
            at_ms: paused.paused_ms,
            text: note_text(text)?,
        });
        recorded.save()
    }

    pub async fn model(self: &Arc<Self>) -> anyhow::Result<PathBuf> {
        let _guard = self.model_lock.lock().await;
        let model = Model::named(&self.config().model)?;
        let path = model.path_in(&self.models_dir);
        if path.exists() {
            return Ok(path);
        }
        eprintln!(
            "meetings: downloading the speech model {}",
            model.file_name()
        );
        // A stopped transcription drops this future mid-download.
        let _clear = ClearDownload(self);
        download(&model, &self.models_dir, |percent| {
            self.inner().status.model_download = Some(percent);
        })
        .await
    }

    fn handle(self: &Arc<Self>, events: Vec<Event>) {
        for event in events {
            match event {
                Event::Announce => {
                    if !self.config().announce {
                        continue;
                    }
                    let page = self.page.clone();
                    self.runtime.spawn(async move {
                        if let Err(e) = page.announce(ANNOUNCEMENT).await {
                            eprintln!("meetings: could not post to Nearby Chat: {e:#}");
                        }
                    });
                }
                Event::PrepareModel => {
                    let me = self.clone();
                    self.runtime.spawn(async move {
                        if let Err(e) = me.model().await {
                            me.inner().status.problem = Some(format!("speech model: {e:#}"));
                        }
                    });
                }
                Event::Transcribe(recorded) => self.run(recorded),
            }
        }
        self.sync_gate();
    }

    fn run(self: &Arc<Self>, recorded: RecordedMeeting) {
        let me = self.clone();
        self.runtime.spawn(async move {
            let dir = recorded.dir.clone();
            // Releases the meeting, and starts an asked-for resume, also when the job panics.
            let reservation = Reservation {
                meetings: me.clone(),
                dir: dir.clone(),
            };
            let cancel = me.inner().cancels.get(&dir).map(|c| c.subscribe());
            let result = me.transcribe(recorded, cancel).await;
            let mut inner = me.inner();
            match result {
                Err(e) if e.is::<Stopped>() => {
                    eprintln!("meetings: stopped transcribing {}", dir.display());
                    inner.failed.remove(&dir);
                }
                Ok(path) => {
                    eprintln!("meetings: transcript saved to {}", path.display());
                    inner.failed.remove(&dir);
                    inner.status.last_transcript = Some(path);
                    inner.status.problem = None;
                    if inner.config.title.enabled() {
                        drop(inner);
                        me.name_soon(dir.clone());
                        drop(reservation);
                        return;
                    }
                }
                Err(e) => {
                    eprintln!("meetings: transcribing {} failed: {e:#}", dir.display());
                    inner.failed.insert(dir.clone(), format!("{e:#}"));
                    inner.status.problem = Some(format!("transcription failed: {e:#}"));
                }
            }
            drop(inner);
            drop(reservation);
        });
    }

    /// A gate that closes mid-way kills the transcriber; the journal lets it carry on.
    async fn transcribe(
        self: &Arc<Self>,
        recorded: RecordedMeeting,
        cancel: Option<watch::Receiver<bool>>,
    ) -> anyhow::Result<PathBuf> {
        let dir = recorded.dir.clone();
        let mut recorded = recorded;
        loop {
            until(&cancel, self.gate_open()).await?;
            let job = until(&cancel, async { Ok(self.jobs.lock().await) }).await?;
            if !self.gate.borrow().open() {
                continue;
            }
            let other_first = {
                let inner = self.inner();
                inner
                    .held
                    .as_ref()
                    .is_some_and(|held| *held != dir && inner.queued.contains(held))
            };
            if other_first {
                drop(job);
                tokio::time::sleep(Duration::from_millis(50)).await;
                continue;
            }
            match self.transcribe_once(recorded, &cancel).await {
                Err(e) if e.is::<Held>() => {
                    eprintln!("meetings: transcription of {} waits", dir.display());
                    let mut inner = self.inner();
                    inner.transcribing = None;
                    inner.running = None;
                    inner.held = Some(dir.clone());
                }
                done => return done,
            }
            drop(job);
            recorded = RecordedMeeting::load(&dir)?;
        }
    }

    async fn transcribe_once(
        self: &Arc<Self>,
        recorded: RecordedMeeting,
        cancel: &Option<watch::Receiver<bool>>,
    ) -> anyhow::Result<PathBuf> {
        let cancel = &halts(cancel, self.gate.subscribe());
        {
            let mut inner = self.inner();
            inner.held = None;
            inner.transcribing = Some(recorded.dir.clone());
            inner.running = Some(Running {
                dir: recorded.dir.clone(),
                at: inner
                    .progress
                    .get(&recorded.dir)
                    .copied()
                    .unwrap_or_default(),
                since: None,
            });
        }
        // Retranscribing compressed audio: the transcriber reads WAV only.
        let recorded = if recorded
            .meeting
            .tracks
            .iter()
            .any(|t| t.file.ends_with(".flac"))
        {
            tokio::task::spawn_blocking(move || crate::storage::decompress(&recorded)).await??
        } else {
            recorded
        };
        let binary = self
            .module
            .binary()
            .context("install the meetings module in Settings")?;
        let model = halt(cancel, self.model()).await?;
        let config = self.config();
        let path = recorded.dir.join(TRANSCRIPT_FILE);
        let progress = {
            let me = self.clone();
            let dir = recorded.dir.clone();
            move |at: Progress| me.note_progress(&dir, at)
        };
        // Stopping drops the transcriber's future, which kills its process.
        let done = halt(
            cancel,
            self.transcriber.transcribe(Job {
                binary: &binary,
                model: &model,
                language: &config.language,
                meeting: &recorded.dir,
                gentle: config.gentle_transcription,
                progress: &progress,
            }),
        )
        .await;
        let _ = std::fs::remove_file(recorded.dir.join(format!("{TRANSCRIPT_FILE}.part")));
        if let Err(e) = &done
            && e.is::<Held>()
            && !path.exists()
        {
            return done.map(|()| path);
        }
        // A transcript next to a stop is whole (the transcriber renames it into place): it finished
        // just as it was stopped, so it is kept.
        if let Err(e) = done
            && !((e.is::<Stopped>() || e.is::<Held>()) && path.exists())
        {
            // Whatever a failed transcriber left is incomplete; it must not count as transcribed,
            // which is what lets the audio go.
            let _ = std::fs::remove_file(&path);
            return Err(e);
        }
        if !path.exists() {
            anyhow::bail!("the transcriber wrote no transcript");
        }
        // The settings now, not when the transcription began: Keep audio may have been turned on.
        let current = self.config();
        let now_ms = Timestamp::now().as_millisecond();
        tokio::task::spawn_blocking(move || crate::storage::settle(&recorded, &current, now_ms))
            .await?;
        Ok(path)
    }

    fn recover(self: &Arc<Self>) {
        self.recover_with(true);
    }

    /// `queue`: also transcribe what waits; without it only a paused recording is taken up.
    fn recover_with(self: &Arc<Self>, queue: bool) {
        let (candidates, paused) = untranscribed(&self.folder());
        let (empty, pending) = {
            let mut inner = self.inner();
            // One recording waits paused; any other paused one (there should be none) is stopped.
            // Read again under the lock: a Stop since the scan has unpaused and queued it.
            let mut paused: Vec<Paused> = paused
                .iter()
                .filter(|r| !inner.queued.contains(&r.dir))
                .filter_map(|r| RecordedMeeting::load(&r.dir).ok())
                .filter_map(|r| Paused::of(&r))
                .collect();
            paused.sort_by_key(|p| p.paused_ms);
            if inner.paused.is_none() && inner.recording.is_none() {
                inner.paused = paused.pop();
                if let Some(paused) = &inner.paused {
                    inner.status.activity = paused.activity();
                }
            }
            if !queue {
                return;
            }
            let keep = inner.paused.as_ref().map(|p| p.dir.clone());
            let mut candidates = candidates;
            for mut recorded in paused_others(paused, keep.as_deref()) {
                recorded.meeting.paused_ms = None;
                if recorded.save().is_ok() {
                    candidates.push(recorded);
                }
            }
            inner.claim(candidates)
        };
        for dir in empty {
            let _ = std::fs::remove_dir_all(dir);
        }
        for recorded in pending {
            eprintln!(
                "meetings: transcribing {}, it has no transcript yet",
                recorded.dir.display()
            );
            self.run(recorded);
        }
    }

    fn inner(&self) -> MutexGuard<'_, Inner> {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

fn paused_others(paused: Vec<Paused>, keep: Option<&Path>) -> Vec<RecordedMeeting> {
    paused
        .into_iter()
        .filter(|p| Some(p.dir.as_path()) != keep)
        .filter_map(|p| RecordedMeeting::load(&p.dir).ok())
        .collect()
}

impl Paused {
    fn activity(&self) -> Activity {
        Activity::Paused {
            since_ms: self.since_ms,
            paused_ms: self.paused_ms,
        }
    }
}

impl Inner {
    /// The meeting being recorded or paused: storage upkeep leaves it alone.
    fn live(&self, dir: &Path) -> bool {
        self.recording.as_ref().is_some_and(|r| r.dir() == dir)
            || self.paused.as_ref().is_some_and(|p| p.dir == dir)
    }

    fn transcription(&self, gate: Gate) -> Transcription {
        let name = |dir: &Path| {
            dir.file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default()
        };
        if gate.paused {
            let held = self.held.as_ref().filter(|dir| self.queued.contains(*dir));
            return Transcription::Paused {
                meeting: held.map(|dir| name(dir)),
                percent: held
                    .and_then(|dir| self.progress.get(dir))
                    .map(Progress::percent),
                until_ms: gate.until_ms,
            };
        }
        if self.queued.is_empty() {
            return Transcription::Idle;
        }
        if let Some(running) = &self.running {
            let eta_seconds = running.since.and_then(|(since, from_ms)| {
                let elapsed = since.elapsed();
                let done = running.at.done_ms - from_ms;
                if elapsed < ETA_AFTER || done <= 0 {
                    return None;
                }
                let left = (running.at.total_ms - running.at.done_ms).max(0) as f64;
                Some((left / done as f64 * elapsed.as_secs_f64()).ceil() as u64)
            });
            return Transcription::Running {
                meeting: name(&running.dir),
                percent: (running.at.total_ms > 0).then(|| running.at.percent()),
                eta_seconds,
            };
        }
        if gate.recording {
            return Transcription::WaitingForRecording;
        }
        Transcription::Running {
            meeting: self.transcribing.as_deref().map(name).unwrap_or_default(),
            percent: None,
            eta_seconds: None,
        }
    }

    fn pause(&mut self, now_ms: i64) -> (Vec<Event>, anyhow::Result<()>) {
        let Some(recording) = self.recording.take() else {
            return (
                Vec::new(),
                Err(anyhow::anyhow!("nothing is being recorded")),
            );
        };
        self.detector.end();
        self.detector.hold(&self.earshot);
        self.preroll.clear();
        let dir = recording.dir().to_path_buf();
        let recorded = match recording.pause(now_ms) {
            Ok(recorded) => recorded,
            Err(e) => {
                self.status.problem = Some(format!("recording: {e:#}"));
                self.status.activity = Activity::Listening;
                // What reached the disk is transcribed like a recording cut off by a crash.
                let events = match RecordedMeeting::load(&dir) {
                    Ok(recorded) if self.reserve(&dir) => vec![Event::Transcribe(recorded)],
                    _ => Vec::new(),
                };
                return (events, Err(e));
            }
        };
        eprintln!("meetings: recording paused in {}", recorded.dir.display());
        let Some(paused) = Paused::of(&recorded) else {
            return (Vec::new(), Err(anyhow::anyhow!("the pause was not saved")));
        };
        self.status.activity = paused.activity();
        self.paused = Some(paused);
        (Vec::new(), Ok(()))
    }

    /// Records a new part into the meeting in `dir`, until it is stopped by hand.
    fn continue_in(&mut self, dir: &Path, now_ms: i64) -> anyhow::Result<()> {
        let recording = Recording::resume(dir, now_ms)?;
        self.detector.start_now(now_ms);
        self.preroll.clear();
        eprintln!("meetings: recording continues in {}", dir.display());
        self.status.activity = Activity::Recording {
            since_ms: recording.since_ms(),
            people: self.people.clone(),
        };
        self.recording = Some(recording);
        self.paused = None;
        Ok(())
    }

    fn finish_paused(&mut self) -> Vec<Event> {
        let Some(paused) = self.paused.take() else {
            return Vec::new();
        };
        self.detector.hold(&self.earshot);
        self.status.activity = Activity::Listening;
        let mut recorded = match RecordedMeeting::load(&paused.dir) {
            Ok(recorded) => recorded,
            Err(e) => {
                self.status.problem = Some(format!("recording: {e:#}"));
                return Vec::new();
            }
        };
        recorded.meeting.paused_ms = None;
        if let Err(e) = recorded.save() {
            self.status.problem = Some(format!("recording: {e:#}"));
            return Vec::new();
        }
        if recorded.meeting.tracks.is_empty() && recorded.meeting.notes.is_empty() {
            let _ = std::fs::remove_dir_all(&recorded.dir);
            return Vec::new();
        }
        if recorded.dir.join(STOPPED_FILE).exists() || !self.reserve(&recorded.dir) {
            return Vec::new();
        }
        vec![Event::Transcribe(recorded)]
    }

    fn release(&mut self, dir: &Path) {
        if self.transcribing.as_deref() == Some(dir) {
            self.transcribing = None;
        }
        if self.running.as_ref().is_some_and(|r| r.dir == dir) {
            self.running = None;
        }
        if self.held.as_deref() == Some(dir) {
            self.held = None;
        }
        self.progress.remove(dir);
        if self.queued.remove(dir) {
            self.cancels.remove(dir);
            self.status.transcribing = self.status.transcribing.saturating_sub(1);
        }
    }

    fn reserve(&mut self, dir: &Path) -> bool {
        if !self.queued.insert(dir.to_path_buf()) {
            return false;
        }
        self.failed.remove(dir);
        self.cancels
            .insert(dir.to_path_buf(), watch::channel(false).0);
        self.status.transcribing += 1;
        true
    }

    fn claim(&mut self, candidates: Vec<RecordedMeeting>) -> (Vec<PathBuf>, Vec<RecordedMeeting>) {
        let mut empty = Vec::new();
        let mut pending = Vec::new();
        for recorded in candidates {
            let dir = recorded.dir.clone();
            if self.live(&dir)
                || recorded.meeting.paused_ms.is_some()
                || self.queued.contains(&dir)
                || !dir.join(MEETING_FILE).exists()
                || dir.join(STOPPED_FILE).exists()
            {
                continue;
            }
            let empty_meeting = |m: &MeetingFile| m.tracks.is_empty() && m.notes.is_empty();
            let still_empty = empty_meeting(&recorded.meeting)
                && RecordedMeeting::load(&dir).is_ok_and(|now| empty_meeting(&now.meeting));
            if still_empty {
                empty.push(dir);
            } else if self.reserve(&dir) {
                pending.push(recorded);
            }
        }
        (empty, pending)
    }

    fn apply(&mut self, tick: anyhow::Result<PageTick>, now_ms: i64) -> Vec<Event> {
        let mut events = Vec::new();
        if !self.model_requested {
            self.model_requested = true;
            events.push(Event::PrepareModel);
        }
        self.capturing = true;
        let (tick, reachable) = match tick {
            Ok(tick) => (tick, true),
            Err(_) => (PageTick::default(), false),
        };
        if let Some(error) = &tick.error {
            self.status.problem = Some(format!("Kumospace audio: {error}"));
        }
        let speech_ms = speech_of(&tick.chunks);
        self.earshot = tick.earshot();
        self.people = tick.people.iter().map(|p| p.name.clone()).collect();
        self.zone = tick.zone.clone();
        match self.recording.as_mut() {
            Some(recording) => {
                for chunk in &tick.chunks {
                    if let Err(e) = recording.push(chunk) {
                        self.status.problem = Some(format!("recording: {e:#}"));
                    }
                }
                recording.note_zone(&tick.zone);
                if let Err(e) = recording.checkpoint() {
                    self.status.problem = Some(format!("recording: {e:#}"));
                }
            }
            None => {
                self.preroll.extend(tick.chunks.iter().cloned());
                let keep_from =
                    now_ms - self.detector.rules().settle.as_millis() as i64 - PREROLL_SLACK_MS;
                while self.preroll.front().is_some_and(|c| c.end_ms() < keep_from) {
                    self.preroll.pop_front();
                }
            }
        }
        // A paused recording waits for its owner: nothing starts or stops by itself meanwhile.
        if let Some(paused) = &self.paused {
            self.status.activity = paused.activity();
            return events;
        }
        let decision = self.detector.tick(Moment {
            now_ms,
            earshot: &tick.earshot(),
            speech_ms,
        });
        match decision {
            Decision::Start { from_ms } => match self.begin(from_ms, &tick.zone) {
                Ok(()) => events.push(Event::Announce),
                Err(e) => self.status.problem = Some(format!("cannot start recording: {e:#}")),
            },
            Decision::Stop { keep, reason } => {
                eprintln!("meetings: recording stopped ({reason:?}), keep={keep}");
                events.extend(self.finish(keep));
            }
            Decision::Wait => {}
        }
        self.status.activity = self.activity(&tick, reachable, now_ms);
        events
    }

    fn begin(&mut self, from_ms: i64, zone: &str) -> anyhow::Result<()> {
        let folder = self.config.folder();
        let dir = unique_dir(&folder, &folder_name(from_ms, zone));
        let mut recording = Recording::create(dir, from_ms)?;
        recording.note_zone(zone);
        for chunk in self.preroll.drain(..) {
            recording.push(&chunk)?;
        }
        recording.checkpoint()?;
        eprintln!("meetings: recording into {}", recording.dir().display());
        self.recording = Some(recording);
        Ok(())
    }

    fn stop_recording(&mut self) -> Vec<Event> {
        let earshot = self.earshot.clone();
        match self.detector.stop_now(&earshot) {
            Decision::Stop { keep, .. } => {
                self.status.activity = Activity::Listening;
                self.finish(keep).into_iter().collect()
            }
            _ => Vec::new(),
        }
    }

    fn finish(&mut self, keep: bool) -> Option<Event> {
        let recording = self.recording.take()?;
        let dir = recording.dir().to_path_buf();
        // A meeting with earlier parts or notes has something worth keeping, whatever this part
        // holds.
        let keep = keep || recording.continued();
        match recording.finish() {
            // Stop transcribing promised to keep it, even one too short for an automatic recording.
            Ok(recorded)
                if !recorded.meeting.tracks.is_empty()
                    && recorded.dir.join(STOPPED_FILE).exists() =>
            {
                None
            }
            // A name given to it says the person wants it, as a note does.
            Ok(recorded)
                if (keep || recorded.dir.join(LABEL_FILE).exists())
                    && (!recorded.meeting.tracks.is_empty()
                        || !recorded.meeting.notes.is_empty()) =>
            {
                self.reserve(&recorded.dir);
                Some(Event::Transcribe(recorded))
            }
            Ok(_) => {
                let _ = std::fs::remove_dir_all(&dir);
                None
            }
            Err(e) => {
                self.status.problem = Some(format!("recording: {e:#}"));
                None
            }
        }
    }

    fn end(&mut self) -> Vec<Event> {
        match self.detector.end() {
            Decision::Stop { keep, .. } => self.finish(keep).into_iter().collect(),
            _ => self.finish(false).into_iter().collect(),
        }
    }

    fn activity(&self, tick: &PageTick, reachable: bool, now_ms: i64) -> Activity {
        let people: Vec<String> = tick.people.iter().map(|p| p.name.clone()).collect();
        if let Some(recording) = &self.recording {
            return Activity::Recording {
                since_ms: recording.since_ms(),
                people,
            };
        }
        if let Some(paused) = &self.paused {
            return paused.activity();
        }
        if !reachable {
            return Activity::Unavailable;
        }
        if !tick.in_call {
            return Activity::NotInCall;
        }
        match self.detector.settle_left_ms(now_ms) {
            Some(left) => Activity::Waiting {
                people,
                seconds_left: (left as u64).div_ceil(1_000),
            },
            None => Activity::Listening,
        }
    }
}

struct Naming {
    meetings: Arc<Meetings>,
    dir: PathBuf,
}

impl Drop for Naming {
    fn drop(&mut self) {
        self.meetings.inner().naming.remove(&self.dir);
    }
}

/// A folder that cannot be renamed (a file open in it on Windows) keeps its name.
fn apply_title(folder: &Path, dir: &Path, title: &str) -> anyhow::Result<PathBuf> {
    let mut recorded = RecordedMeeting::load(dir)?;
    recorded.meeting.title = Some(title.to_string());
    crate::storage::write_meeting(dir, &recorded.meeting)
        .with_context(|| format!("cannot save the title in {}", dir.display()))?;
    let transcript = dir.join(TRANSCRIPT_FILE);
    if let Ok(text) = std::fs::read_to_string(&transcript)
        && let Some(retitled) = crate::transcript::retitled(&text, title)
        && let Err(e) = crate::storage::replace_file(dir, TRANSCRIPT_FILE, retitled.as_bytes())
    {
        eprintln!(
            "meetings: cannot put the title in {}: {e}",
            transcript.display()
        );
    }
    let name = folder_name(recorded.meeting.started_ms, title);
    if dir.parent() != Some(folder) {
        return Ok(dir.to_path_buf());
    }
    let target = unique_dir_for(folder, &name, Some(dir));
    if target == dir {
        return Ok(target);
    }
    match std::fs::rename(dir, &target) {
        Ok(()) => Ok(target),
        Err(e) => {
            eprintln!("meetings: cannot rename {}: {e}", dir.display());
            Ok(dir.to_path_buf())
        }
    }
}

struct ClearDownload<'a>(&'a Meetings);

impl Drop for ClearDownload<'_> {
    fn drop(&mut self) {
        self.0.inner().status.model_download = None;
    }
}

struct Reservation {
    meetings: Arc<Meetings>,
    dir: PathBuf,
}

impl Drop for Reservation {
    fn drop(&mut self) {
        let again = {
            let mut inner = self.meetings.inner();
            inner.release(&self.dir);
            inner.resume.remove(&self.dir)
        };
        let stopped = self
            .meetings
            .stopped
            .load(std::sync::atomic::Ordering::Acquire);
        if again
            && !stopped
            && let Err(e) = self.meetings.transcribe_dir(&self.dir)
        {
            eprintln!(
                "meetings: cannot transcribe {} again: {e:#}",
                self.dir.display()
            );
        }
    }
}

fn untranscribed(folder: &Path) -> (Vec<RecordedMeeting>, Vec<RecordedMeeting>) {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return (Vec::new(), Vec::new());
    };
    entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|dir| {
            dir.join(MEETING_FILE).exists()
                && !dir.join(TRANSCRIPT_FILE).exists()
                && !dir.join(STOPPED_FILE).exists()
        })
        .filter_map(|dir| RecordedMeeting::load(&dir).ok())
        .partition(|recorded| recorded.meeting.paused_ms.is_none())
}

#[derive(Debug)]
struct Stopped;

/// Transcription paused, or a recording started: the job waits and carries on later.
#[derive(Debug)]
struct Held;

impl std::fmt::Display for Held {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("transcription held")
    }
}

impl std::error::Error for Held {}

/// What stops a transcription mid-way: Stop for this meeting, or the gate closing.
struct Halts {
    cancel: Option<watch::Receiver<bool>>,
    gate: watch::Receiver<Gate>,
}

fn halts(cancel: &Option<watch::Receiver<bool>>, gate: watch::Receiver<Gate>) -> Halts {
    Halts {
        cancel: cancel.clone(),
        gate,
    }
}

async fn halt<T>(
    halts: &Halts,
    work: impl Future<Output = anyhow::Result<T>>,
) -> anyhow::Result<T> {
    let mut gate = halts.gate.clone();
    let held = async {
        if gate.wait_for(|g| !g.open()).await.is_err() {
            std::future::pending::<()>().await;
        }
    };
    tokio::select! {
        biased;
        stopped = until(&halts.cancel, std::future::pending::<anyhow::Result<T>>()) => stopped,
        () = held => Err(Held.into()),
        done = work => done,
    }
}

impl std::fmt::Display for Stopped {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("transcription stopped")
    }
}

impl std::error::Error for Stopped {}

async fn until<T>(
    cancel: &Option<watch::Receiver<bool>>,
    work: impl Future<Output = anyhow::Result<T>>,
) -> anyhow::Result<T> {
    let mut cancel = cancel.clone();
    let stopped = async {
        let ended = match cancel.as_mut() {
            Some(cancel) => cancel.wait_for(|stopped| *stopped).await.is_err(),
            None => true,
        };
        if ended {
            std::future::pending::<()>().await;
        }
    };
    // A stop already asked for wins over work that is ready too (say the job lock just freed):
    // unbiased, `select!` picks between them at random.
    tokio::select! {
        biased;
        () = stopped => Err(Stopped.into()),
        done = work => done,
    }
}

fn initial_module_state(module: &Module) -> ModuleState {
    if module.binary().is_some() {
        ModuleState::Ready {
            version: module.version.clone(),
        }
    } else if module.override_path.is_none() && asset_name(&module.version).is_none() {
        ModuleState::Unsupported
    } else {
        ModuleState::Missing
    }
}

fn speech_of(chunks: &[Chunk]) -> i64 {
    let mut by_speaker: BTreeMap<&str, i64> = BTreeMap::new();
    for chunk in chunks {
        *by_speaker.entry(chunk.speaker.id.as_str()).or_default() += chunk.speech_ms();
    }
    by_speaker.values().copied().max().unwrap_or(0)
}

fn folder_name(started_ms: i64, place: &str) -> String {
    let when = Timestamp::from_millisecond(started_ms)
        .unwrap_or(Timestamp::UNIX_EPOCH)
        .to_zoned(TimeZone::system())
        .strftime("%Y-%m-%d %H-%M")
        .to_string();
    let place: String = place
        .chars()
        .map(|c| {
            if "/\\:*?\"<>|".contains(c) || c.is_control() {
                ' '
            } else {
                c
            }
        })
        .take(60)
        .collect();
    let place = place.split_whitespace().collect::<Vec<_>>().join(" ");
    // Windows drops a folder name's trailing dots.
    let place = place.trim_end_matches(['.', ' ']);
    if place.is_empty() {
        when
    } else {
        format!("{when} {place}")
    }
}

fn unique_dir(folder: &Path, name: &str) -> PathBuf {
    unique_dir_for(folder, name, None)
}

/// `own` counts as free, so naming a folder again never moves it to `… (2)` and back; compared
/// as the file system sees it, since a name that differs in case alone is the same folder on APFS
/// and NTFS.
fn unique_dir_for(folder: &Path, name: &str, own: Option<&Path>) -> PathBuf {
    let own = own.and_then(|o| std::fs::canonicalize(o).ok().map(|c| (o, c)));
    let candidates = std::iter::once(folder.join(name))
        .chain((2..).map(|n| folder.join(format!("{name} ({n})"))));
    for candidate in candidates.take(10_000) {
        if let Some((own, canonical)) = &own
            && std::fs::canonicalize(&candidate).is_ok_and(|c| &c == canonical)
        {
            return own.to_path_buf();
        }
        if !candidate.exists() {
            return candidate;
        }
    }
    folder.join(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::tests::tone_i16;
    use crate::list::MeetingState;
    use crate::recording::AUDIO_DIR;
    use crate::transcript::{Segment, SpeechToText};
    use base64::Engine;
    use base64::engine::general_purpose::STANDARD;
    use futures_util::future::BoxFuture;
    use serde_json::{Value, json};

    #[derive(Default)]
    struct FakePage {
        ticks: Mutex<VecDeque<Value>>,
        captures: Mutex<Vec<bool>>,
        announced: Mutex<Vec<String>>,
    }

    impl MeetingPage for FakePage {
        fn evaluate<'a>(&'a self, expression: &'a str) -> BoxFuture<'a, anyhow::Result<Value>> {
            Box::pin(async move {
                self.captures
                    .lock()
                    .unwrap()
                    .push(expression.contains("tick(true)"));
                Ok(self
                    .ticks
                    .lock()
                    .unwrap()
                    .pop_front()
                    .unwrap_or_else(|| json!({ "inCall": false, "me": null })))
            })
        }

        fn announce<'a>(&'a self, text: &'a str) -> BoxFuture<'a, anyhow::Result<()>> {
            Box::pin(async move {
                self.announced.lock().unwrap().push(text.to_string());
                Ok(())
            })
        }
    }

    struct Echo;

    struct InProcess;

    #[derive(Default)]
    struct FailsFirst {
        failed: std::sync::atomic::AtomicBool,
    }

    impl Transcribe for FailsFirst {
        fn transcribe<'a>(&'a self, job: Job<'a>) -> BoxFuture<'a, anyhow::Result<()>> {
            Box::pin(async move {
                if !self.failed.swap(true, std::sync::atomic::Ordering::SeqCst) {
                    // A custom transcriber that wrote half a transcript before failing.
                    std::fs::write(job.meeting.join(TRANSCRIPT_FILE), "# half")?;
                    anyhow::bail!("whisper crashed");
                }
                InProcess.transcribe(job).await
            })
        }
    }

    impl Transcribe for InProcess {
        fn transcribe<'a>(&'a self, job: Job<'a>) -> BoxFuture<'a, anyhow::Result<()>> {
            Box::pin(async move {
                crate::transcript::transcribe_dir(
                    job.meeting,
                    &mut Echo,
                    "echo",
                    &TimeZone::UTC,
                    &mut |p| (job.progress)(p),
                )?;
                Ok(())
            })
        }
    }

    impl SpeechToText for Echo {
        fn transcribe(&mut self, samples: &[f32]) -> anyhow::Result<Vec<Segment>> {
            Ok(vec![Segment {
                start_ms: 0,
                end_ms: crate::audio::samples_to_ms(samples.len()),
                text: "hello".into(),
            }])
        }
    }

    struct Rig {
        page: Arc<FakePage>,
        meetings: Arc<Meetings>,
        folder: PathBuf,
        now_ms: i64,
        _dir: tempfile::TempDir,
    }

    impl Rig {
        fn new() -> Self {
            Self::with(Arc::new(InProcess))
        }

        fn with(engine: Arc<dyn Transcribe>) -> Self {
            let dir = tempfile::tempdir().unwrap();
            let models = dir.path().join("models");
            std::fs::create_dir_all(&models).unwrap();
            std::fs::write(models.join("ggml-test.bin"), b"").unwrap();
            let folder = dir.path().join("Meetings");
            let transcriber = dir.path().join("better-kumo-transcriber");
            std::fs::write(&transcriber, b"").unwrap();
            let page = Arc::new(FakePage::default());
            let meetings = Meetings::new(MeetingsDeps {
                page: page.clone(),
                config: MeetingsConfig {
                    auto_start: true,
                    settle_seconds: 2,
                    alone_stop_seconds: 2,
                    min_speech_seconds: 3,
                    model: "test".into(),
                    folder: Some(folder.clone()),
                    ..MeetingsConfig::default()
                },
                models_dir: models,
                module: Module::new(dir.path().join("module"), Some(transcriber)),
                transcriber: engine,
            });
            Self {
                page,
                meetings,
                folder,
                now_ms: 1_700_000_000_000,
                _dir: dir,
            }
        }

        async fn second(&mut self, people: &[(&str, &str)], talking: bool) {
            self.now_ms += 1_000;
            let chunks: Vec<Value> = people
                .iter()
                .map(|(id, name)| {
                    let level = if talking { 0.3 } else { 0.0 };
                    let pcm: Vec<u8> = tone_i16(1_000, level)
                        .into_iter()
                        .flat_map(|s| s.to_le_bytes())
                        .collect();
                    json!({ "id": id, "name": name, "me": false, "at": self.now_ms - 1_000, "pcm": STANDARD.encode(pcm) })
                })
                .collect();
            let people: Vec<Value> = people
                .iter()
                .map(|(id, name)| json!({ "id": id, "name": name }))
                .collect();
            let in_call = !people.is_empty();
            self.page.ticks.lock().unwrap().push_back(json!({
                "inCall": in_call, "me": { "id": "u-me", "name": "Igor" }, "people": people,
                "zone": "Kitchen", "capturing": 1, "error": null, "chunks": chunks
            }));
            self.meetings.step(self.now_ms).await;
        }

        fn meeting_dirs(&self) -> Vec<PathBuf> {
            std::fs::read_dir(&self.folder)
                .map(|entries| entries.flatten().map(|e| e.path()).collect())
                .unwrap_or_default()
        }

        async fn settled(&self, state: &MeetingState) -> Vec<MeetingEntry> {
            for _ in 0..200 {
                let list = self.meetings.meetings().unwrap();
                if list.first().is_some_and(|m| &m.state == state) {
                    return list;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            panic!("never {state:?}: {:?}", self.meetings.meetings());
        }

        async fn transcribed(&self) -> PathBuf {
            for _ in 0..200 {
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
    }

    const ANNA: (&str, &str) = ("u-anna", "Anna");

    /// Its first transcription gets half way and then never ends; the others run in process.
    #[derive(Default)]
    struct HalfWay {
        calls: std::sync::atomic::AtomicUsize,
    }

    impl Transcribe for HalfWay {
        fn transcribe<'a>(&'a self, job: Job<'a>) -> BoxFuture<'a, anyhow::Result<()>> {
            Box::pin(async move {
                if self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 {
                    (job.progress)(Progress {
                        done_ms: 500,
                        total_ms: 1_000,
                    });
                    std::future::pending::<()>().await;
                }
                InProcess.transcribe(job).await
            })
        }
    }

    impl Rig {
        fn by_hand(engine: Arc<dyn Transcribe>) -> Self {
            let rig = Self::with(engine);
            rig.meetings.set_config(MeetingsConfig {
                auto_start: false,
                ..rig.meetings.config()
            });
            rig
        }

        /// A recording started and stopped by hand, with Anna talking.
        async fn record(&mut self, seconds: usize) {
            self.meetings.start_now().unwrap();
            self.now_ms = Timestamp::now().as_millisecond();
            for _ in 0..seconds {
                self.second(&[ANNA], true).await;
            }
            self.meetings.stop_now();
        }

        async fn status_until(&self, what: &str, ok: impl Fn(&MeetingsStatus) -> bool) {
            for _ in 0..200 {
                if ok(&self.meetings.status()) {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            panic!("never {what}: {:?}", self.meetings.status());
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_transcription_paused_by_hand_stops_at_once_and_carries_on_when_resumed() {
        let engine = Arc::new(HalfWay::default());
        let mut rig = Rig::by_hand(engine.clone());
        rig.record(3).await;
        rig.status_until("half way", |s| {
            matches!(
                s.transcription,
                Transcription::Running {
                    percent: Some(50),
                    ..
                }
            )
        })
        .await;
        rig.meetings.pause_transcription().unwrap();
        assert!(rig.folder.join(PAUSE_FILE).exists());
        rig.status_until("paused at 50%", |s| {
            matches!(
                s.transcription,
                Transcription::Paused {
                    meeting: Some(_),
                    percent: Some(50),
                    ..
                }
            )
        })
        .await;
        rig.settled(&MeetingState::Queued).await;
        assert_eq!(rig.meetings.meetings().unwrap()[0].percent, Some(50));
        assert!(
            rig.meetings
                .status()
                .summary(0)
                .contains("transcription paused at 50%")
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(engine.calls.load(std::sync::atomic::Ordering::SeqCst), 1);

        rig.meetings.resume_transcription().unwrap();
        assert!(!rig.folder.join(PAUSE_FILE).exists());
        let text = std::fs::read_to_string(rig.transcribed().await).unwrap();
        assert!(text.contains("Anna:** hello"), "{text}");
        assert_eq!(rig.meetings.status().transcription, Transcription::Idle);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_transcription_paused_for_a_while_carries_on_by_itself_when_its_time_comes() {
        let engine = Arc::new(HalfWay::default());
        let mut rig = Rig::by_hand(engine.clone());
        rig.record(3).await;
        rig.status_until("half way", |s| {
            matches!(
                s.transcription,
                Transcription::Running {
                    percent: Some(50),
                    ..
                }
            )
        })
        .await;
        let until = Timestamp::now().as_millisecond() + 60 * 60 * 1_000;
        rig.meetings.pause_until(Some(until)).unwrap();
        assert_eq!(
            std::fs::read_to_string(rig.folder.join(PAUSE_FILE)).unwrap(),
            until.to_string()
        );
        assert_eq!(rig.meetings.transcription_paused_until(), Some(until));
        rig.status_until("paused until then", |s| {
            matches!(
                s.transcription,
                Transcription::Paused {
                    until_ms: Some(u),
                    ..
                } if u == until
            )
        })
        .await;
        assert!(rig.meetings.status().summary(0).contains(" until "));

        rig.meetings.step(until - 1).await;
        assert!(rig.meetings.transcription_paused());
        rig.meetings.step(until).await;
        assert!(!rig.meetings.transcription_paused());
        assert_eq!(rig.meetings.transcription_paused_until(), None);
        assert!(!rig.folder.join(PAUSE_FILE).exists());
        let text = std::fs::read_to_string(rig.transcribed().await).unwrap();
        assert!(text.contains("Anna:** hello"), "{text}");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_pause_for_a_while_outlasts_a_restart_and_one_that_ran_out_meanwhile_ends() {
        let rig = Rig::new();
        let deps = || MeetingsDeps {
            page: rig.page.clone(),
            config: rig.meetings.config(),
            models_dir: rig._dir.path().join("models"),
            module: Module::new(rig._dir.path().join("module"), None),
            transcriber: Arc::new(InProcess),
        };
        std::fs::create_dir_all(&rig.folder).unwrap();
        std::fs::write(rig.folder.join(PAUSE_FILE), "5000").unwrap();
        let again = Meetings::new(deps());
        assert!(again.transcription_paused());
        assert_eq!(again.transcription_paused_until(), Some(5_000));
        again.step(4_999).await;
        assert!(again.transcription_paused());
        again.step(5_000).await;
        assert!(!again.transcription_paused());
        assert!(!rig.folder.join(PAUSE_FILE).exists());

        std::fs::write(rig.folder.join(PAUSE_FILE), "5000").unwrap();
        let again = Meetings::new(deps());
        again.spawn();
        assert!(!again.transcription_paused());
        assert!(!rig.folder.join(PAUSE_FILE).exists());
        again.stop();

        std::fs::write(rig.folder.join(PAUSE_FILE), "").unwrap();
        let again = Meetings::new(deps());
        again.step(i64::MAX).await;
        assert!(again.transcription_paused());
        assert_eq!(again.transcription_paused_until(), None);
        std::fs::write(rig.folder.join(PAUSE_FILE), "soon").unwrap();
        let again = Meetings::new(deps());
        assert!(again.transcription_paused());
        assert_eq!(again.transcription_paused_until(), None);

        std::fs::write(rig.folder.join(PAUSE_FILE), "5000").unwrap();
        let again = Meetings::new(deps());
        again.pause_transcription().unwrap();
        again.step(i64::MAX).await;
        assert!(again.transcription_paused());
        assert_eq!(
            std::fs::read_to_string(rig.folder.join(PAUSE_FILE)).unwrap(),
            ""
        );
    }

    #[test]
    fn a_pause_lasts_an_hour_three_hours_or_until_the_next_morning() {
        let tz = TimeZone::fixed(jiff::tz::offset(2));
        let at = |s: &str| {
            s.parse::<jiff::civil::DateTime>()
                .unwrap()
                .to_zoned(tz.clone())
                .unwrap()
                .timestamp()
                .as_millisecond()
        };
        let evening = at("2026-12-29T18:30");
        assert_eq!(PauseFor::UntilResumed.until_ms(evening, &tz), None);
        assert_eq!(
            PauseFor::OneHour.until_ms(evening, &tz),
            Some(at("2026-12-29T19:30"))
        );
        assert_eq!(
            PauseFor::ThreeHours.until_ms(evening, &tz),
            Some(at("2026-12-29T21:30"))
        );
        assert_eq!(
            PauseFor::UntilMorning.until_ms(evening, &tz),
            Some(at("2026-12-30T08:00"))
        );
        let night = at("2026-12-30T02:00");
        assert_eq!(
            PauseFor::UntilMorning.until_ms(night, &tz),
            Some(at("2026-12-30T08:00"))
        );
        assert_eq!(
            PauseFor::UntilMorning.until_ms(at("2026-12-30T08:00"), &tz),
            Some(at("2026-12-31T08:00"))
        );

        assert_eq!(until_text(at("2026-12-29T21:30"), evening, &tz), "21:30");
        assert_eq!(
            until_text(at("2026-12-30T08:00"), evening, &tz),
            "tomorrow 08:00"
        );
        assert_eq!(
            until_text(at("2027-01-01T08:00"), evening, &tz),
            "Fri 1 Jan 08:00"
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn stop_all_keeps_every_waiting_meeting_untranscribed_and_lets_the_recording_go_on() {
        let mut rig = Rig::new();
        let names = ["2026-11-18 10-00", "2026-11-18 11-00"];
        for name in names {
            recorded_meeting(&rig.folder, name);
        }
        let jobs = rig.meetings.jobs.clone().lock_owned().await;
        rig.meetings.recover();
        for _ in 0..7 {
            rig.second(&[ANNA], true).await;
        }
        assert!(rig.meetings.recording());
        // Not in the line yet, but a start or Transcribe the rest would put it there.
        recorded_meeting(&rig.folder, "2026-11-18 12-00");
        assert_eq!(rig.meetings.stop_all_transcriptions().unwrap(), 3);
        drop(jobs);
        rig.status_until("nothing waits", |s| s.transcribing == 0)
            .await;
        assert!(rig.meetings.recording());
        let list = rig.meetings.meetings().unwrap();
        for name in names.into_iter().chain(["2026-11-18 12-00"]) {
            let entry = list.iter().find(|m| m.name == name).unwrap();
            assert_eq!(entry.state, MeetingState::Stopped, "{name}");
            assert_eq!(entry.transcript, None);
        }
        assert_eq!(rig.meetings.stop_all_transcriptions().unwrap(), 0);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn transcription_waits_while_recording_and_a_hand_pause_outlasts_it() {
        let engine = Arc::new(HalfWay::default());
        let mut rig = Rig::by_hand(engine.clone());
        rig.record(3).await;
        rig.status_until("running", |s| {
            matches!(
                s.transcription,
                Transcription::Running {
                    percent: Some(_),
                    ..
                }
            )
        })
        .await;
        rig.meetings.start_now().unwrap();
        rig.status_until("waiting for the recording", |s| {
            s.transcription == Transcription::WaitingForRecording
        })
        .await;
        rig.meetings.pause_transcription().unwrap();
        rig.now_ms = Timestamp::now().as_millisecond();
        for _ in 0..3 {
            rig.second(&[ANNA], true).await;
        }
        rig.meetings.stop_now();
        rig.status_until("paused by hand", |s| {
            matches!(s.transcription, Transcription::Paused { .. }) && s.transcribing == 2
        })
        .await;
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(engine.calls.load(std::sync::atomic::Ordering::SeqCst), 1);
        rig.meetings.resume_transcription().unwrap();
        rig.status_until("both transcribed", |s| s.transcribing == 0)
            .await;
        let done = rig
            .meetings
            .meetings()
            .unwrap()
            .iter()
            .filter(|m| m.state == MeetingState::Done)
            .count();
        assert_eq!(done, 2);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_paused_recording_holds_its_meeting_and_its_notes_until_continued() {
        let mut rig = Rig::new();
        rig.meetings.start_now().unwrap();
        rig.now_ms = Timestamp::now().as_millisecond();
        for _ in 0..3 {
            rig.second(&[ANNA], true).await;
        }
        rig.meetings.add_note("before the break").unwrap();
        rig.meetings.pause_recording().unwrap();
        assert!(rig.meetings.recording_paused() && !rig.meetings.recording());
        assert!(matches!(
            rig.meetings.status().activity,
            Activity::Paused { .. }
        ));
        for _ in 0..8 {
            rig.second(&[ANNA], true).await;
        }
        assert!(
            matches!(rig.meetings.status().activity, Activity::Paused { .. }),
            "nothing starts by itself while paused"
        );
        assert_eq!(rig.meeting_dirs().len(), 1);
        let list = rig.meetings.meetings().unwrap();
        assert_eq!(list[0].state, MeetingState::Paused);
        assert!(list[0].can_continue);
        assert_eq!(
            rig.meetings.status().transcribing,
            0,
            "not transcribed while paused"
        );
        rig.meetings.add_note("during the break").unwrap();

        rig.meetings.resume_recording().unwrap();
        assert!(matches!(
            rig.meetings.status().activity,
            Activity::Recording { .. }
        ));
        rig.now_ms = Timestamp::now().as_millisecond();
        for _ in 0..3 {
            rig.second(&[ANNA], true).await;
        }
        rig.meetings.stop_now();
        let text = std::fs::read_to_string(rig.transcribed().await).unwrap();
        assert!(text.contains("Note:** before the break"), "{text}");
        assert!(text.contains("Note:** during the break"), "{text}");
        assert!(text.contains("_— Paused "), "{text}");
        let recorded = RecordedMeeting::load(&rig.meeting_dirs()[0]).unwrap();
        assert_eq!(recorded.meeting.tracks.len(), 2, "a track for each part");
        assert_eq!(recorded.meeting.paused_ms, None);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_paused_recording_stays_paused_after_a_restart_and_stop_transcribes_it() {
        let mut rig = Rig::by_hand(Arc::new(InProcess));
        rig.meetings.start_now().unwrap();
        rig.now_ms = Timestamp::now().as_millisecond();
        for _ in 0..3 {
            rig.second(&[ANNA], true).await;
        }
        rig.meetings.pause_recording().unwrap();
        rig.meetings.pause_transcription().unwrap();
        rig.meetings.stop();

        let again = Meetings::new(MeetingsDeps {
            page: rig.page.clone(),
            config: rig.meetings.config(),
            models_dir: rig._dir.path().join("models"),
            module: Module::new(
                rig._dir.path().join("module"),
                Some(rig._dir.path().join("better-kumo-transcriber")),
            ),
            transcriber: Arc::new(InProcess),
        });
        again.spawn();
        assert!(again.recording_paused());
        assert!(again.transcription_paused());
        assert_eq!(again.status().transcribing, 0);
        assert!(matches!(again.status().activity, Activity::Paused { .. }));
        again.resume_transcription().unwrap();
        again.stop_now();
        assert!(!again.recording_paused());
        rig.meetings = again;
        let text = std::fs::read_to_string(rig.transcribed().await).unwrap();
        assert!(text.contains("Anna:** hello"), "{text}");
        rig.meetings.stop();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_transcribed_meeting_can_be_continued_even_without_its_audio() {
        let mut rig = Rig::by_hand(Arc::new(InProcess));
        rig.record(3).await;
        let first = rig.transcribed().await;
        let dir = first.parent().unwrap().to_path_buf();
        assert!(!dir.join(AUDIO_DIR).exists());
        // As if it had been compressed before its audio was deleted.
        let mut compressed = RecordedMeeting::load(&dir).unwrap();
        for track in &mut compressed.meeting.tracks {
            track.file = track.file.replace(".wav", ".flac");
        }
        compressed.save().unwrap();
        let name = dir.file_name().unwrap().to_string_lossy().into_owned();
        assert!(rig.meetings.meetings().unwrap()[0].can_continue);

        rig.meetings.continue_meeting(&name).unwrap();
        assert!(
            !first.exists() && dir.join(OLD_TRANSCRIPT_FILE).exists(),
            "the transcript is written again at the end"
        );
        assert_eq!(
            rig.meetings.meetings().unwrap()[0].state,
            MeetingState::Recording
        );
        assert!(rig.meetings.start_now().is_ok());
        assert!(
            rig.meetings.continue_meeting(&name).is_err(),
            "already recording"
        );
        rig.now_ms = Timestamp::now().as_millisecond() + 60_000;
        for _ in 0..3 {
            rig.second(&[("u-bob", "Bob")], true).await;
        }
        rig.meetings.stop_now();
        let mut tries = 0;
        while !first.exists() && tries < 200 {
            tokio::time::sleep(Duration::from_millis(20)).await;
            tries += 1;
        }
        let text = std::fs::read_to_string(&first).unwrap();
        assert!(
            text.contains("Anna:** hello"),
            "the first part stays: {text}"
        );
        assert!(text.contains("Bob:** hello"), "{text}");
        assert!(text.contains("_— Paused "), "{text}");
        assert!(!dir.join(OLD_TRANSCRIPT_FILE).exists());
        assert_eq!(rig.meeting_dirs().len(), 1);
    }

    #[cfg(unix)]
    fn use_titles(rig: &Rig, command: &str) {
        let mut config = rig.meetings.config();
        config.title = crate::title::TitleConfig {
            provider: crate::title::TitleProvider::Command,
            command: command.into(),
            ..Default::default()
        };
        rig.meetings.set_config(config);
    }

    #[cfg(unix)]
    async fn titled(rig: &Rig, title: &str) -> MeetingEntry {
        for _ in 0..500 {
            let list = rig.meetings.meetings().unwrap();
            if let Some(m) = list.first()
                && m.title.as_deref() == Some(title)
                && !m.naming
                && m.state == MeetingState::Done
            {
                return m.clone();
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!(
            "never titled {title}: {:?} {:?}",
            rig.meetings.meetings(),
            rig.meetings.status()
        );
    }

    #[cfg(unix)]
    const TITLE_BY_SPEAKERS: &str =
        "sh -c 'if grep -q Bob; then echo \"Title: Second.\"; else echo \"Title: First.\"; fi'";

    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread")]
    async fn a_continued_meeting_keeps_its_title_and_is_named_again() {
        let mut rig = Rig::by_hand(Arc::new(InProcess));
        use_titles(&rig, TITLE_BY_SPEAKERS);
        rig.record(3).await;
        let m = titled(&rig, "First").await;
        rig.meetings.continue_meeting(&m.name).unwrap();
        let live = rig.meetings.meetings().unwrap()[0].clone();
        assert_eq!(live.title.as_deref(), Some("First"));
        assert!(m.dir.join(OLD_TRANSCRIPT_FILE).exists());
        assert!(
            rig.meetings.title_meeting(&live.name).is_err(),
            "no transcript now"
        );
        rig.now_ms = Timestamp::now().as_millisecond() + 60_000;
        for _ in 0..3 {
            rig.second(&[("u-bob", "Bob")], true).await;
        }
        assert_eq!(
            RecordedMeeting::load(&m.dir)
                .unwrap()
                .meeting
                .title
                .as_deref(),
            Some("First"),
            "checkpoints keep the title"
        );
        rig.meetings.stop_now();
        let m2 = titled(&rig, "Second").await;
        assert!(m2.name.ends_with(" Second"), "{}", m2.name);
        assert_eq!(rig.meeting_dirs(), vec![m2.dir.clone()]);
        let text = std::fs::read_to_string(m2.dir.join(TRANSCRIPT_FILE)).unwrap();
        assert!(text.starts_with("# Second\n"), "{text}");
        assert!(
            text.contains("Anna:** hello") && text.contains("Bob:** hello"),
            "{text}"
        );
        assert!(!m2.dir.join(OLD_TRANSCRIPT_FILE).exists());
        let status = rig.meetings.status();
        assert_eq!(status.last_transcript, Some(m2.dir.join(TRANSCRIPT_FILE)));
        assert_eq!(status.problem, None);
        assert_eq!(status.transcribing, 0);
        let inner = rig.meetings.inner();
        assert!(inner.queued.is_empty() && inner.progress.is_empty() && inner.naming.is_empty());
        drop(inner);
        assert!(
            rig.meetings.delete_meeting(&m2.name).is_err(),
            "a transcribed meeting is deleted by hand"
        );
    }

    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread")]
    async fn continue_is_refused_while_the_title_is_written() {
        let mut rig = Rig::by_hand(Arc::new(InProcess));
        use_titles(
            &rig,
            "sh -c 'cat >/dev/null; sleep 2; echo \"Title: Slow.\"'",
        );
        rig.record(3).await;
        let mut seen = None;
        for _ in 0..300 {
            let list = rig.meetings.meetings().unwrap();
            if let Some(m) = list.first()
                && m.naming
                && m.state == MeetingState::Done
            {
                seen = Some(m.clone());
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let m = seen.expect("naming seen");
        let refused = rig.meetings.continue_meeting(&m.name);
        assert!(refused.is_err());
        assert!(m.dir.join(TRANSCRIPT_FILE).exists(), "nothing moved");
        assert!(!m.dir.join(OLD_TRANSCRIPT_FILE).exists());
        let m2 = titled(&rig, "Slow").await;
        rig.meetings.continue_meeting(&m2.name).unwrap();
        rig.meetings.stop_now();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn stopping_a_paused_recording_holds_automatic_recording_like_a_stop() {
        let mut rig = Rig::new();
        rig.meetings.start_now().unwrap();
        rig.now_ms = Timestamp::now().as_millisecond();
        for _ in 0..3 {
            rig.second(&[ANNA], true).await;
        }
        rig.meetings.pause_recording().unwrap();
        rig.second(&[ANNA], true).await;
        rig.meetings.stop_now();
        for _ in 0..8 {
            rig.second(&[ANNA], true).await;
        }
        assert!(
            matches!(rig.meetings.status().activity, Activity::Listening),
            "the same people are around: nothing starts again"
        );
        assert_eq!(rig.meeting_dirs().len(), 1);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn records_a_settled_conversation_and_transcribes_it() {
        let mut rig = Rig::new();
        rig.second(&[ANNA], true).await;
        assert!(matches!(
            rig.meetings.status().activity,
            Activity::Waiting {
                seconds_left: 2,
                ..
            }
        ));
        rig.second(&[ANNA], true).await;
        rig.second(&[ANNA], true).await;
        assert!(matches!(
            rig.meetings.status().activity,
            Activity::Recording { .. }
        ));
        for _ in 0..4 {
            rig.second(&[ANNA], true).await;
        }
        rig.second(&[], false).await;
        rig.second(&[], false).await;
        assert_eq!(rig.meetings.status().activity, Activity::NotInCall);

        let transcript = rig.transcribed().await;
        let text = std::fs::read_to_string(&transcript).unwrap();
        assert!(text.contains("· Kitchen"), "{text}");
        assert!(
            text.contains("**[00:00:00] Anna:** hello"),
            "the first words, from before the settle time, are kept: {text}"
        );
        assert!(
            !transcript.parent().unwrap().join(AUDIO_DIR).exists(),
            "audio is deleted after transcription"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(
            rig.page.announced.lock().unwrap().as_slice(),
            [ANNOUNCEMENT]
        );
    }

    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread")]
    async fn a_transcribed_meeting_is_named_and_its_folder_renamed() {
        let mut rig = Rig::new();
        let mut config = rig.meetings.config();
        config.title = crate::title::TitleConfig {
            provider: crate::title::TitleProvider::Command,
            command: "sh -c 'grep -q hello && echo \"Title: Greetings/plans: Q1.\"'".into(),
            ..Default::default()
        };
        rig.meetings.set_config(config);
        for _ in 0..7 {
            rig.second(&[ANNA], true).await;
        }
        rig.second(&[], false).await;
        rig.second(&[], false).await;

        let mut named = None;
        for _ in 0..300 {
            let list = rig.meetings.meetings().unwrap();
            if let Some(m) = list.first()
                && m.title.is_some()
                && !m.naming
            {
                named = Some(m.clone());
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let m = named.expect("the meeting got a title");
        assert_eq!(m.title.as_deref(), Some("Greetings/plans: Q1"));
        assert!(m.name.ends_with(" Greetings plans Q1"), "{}", m.name);
        assert_eq!(m.people, vec!["Anna".to_string()]);
        assert_eq!(rig.meeting_dirs(), vec![m.dir.clone()]);
        let text = std::fs::read_to_string(m.dir.join(TRANSCRIPT_FILE)).unwrap();
        assert!(text.starts_with("# Greetings/plans: Q1\n"), "{text}");
        assert!(text.contains("- **Where:** Kitchen"), "{text}");
        assert_eq!(
            rig.meetings.status().last_transcript,
            Some(m.dir.join(TRANSCRIPT_FILE))
        );

        rig.meetings.title_meeting(&m.name).unwrap();
        for _ in 0..200 {
            if !rig.meetings.meetings().unwrap()[0].naming {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(rig.meeting_dirs(), vec![m.dir.clone()]);
        assert_eq!(rig.meetings.status().problem, None);
    }

    #[test]
    fn a_folder_named_again_keeps_its_place_among_others_of_that_name() {
        let folder = tempfile::tempdir().unwrap();
        let first = folder.path().join("X");
        let second = folder.path().join("X (2)");
        std::fs::create_dir_all(&first).unwrap();
        std::fs::create_dir_all(&second).unwrap();
        assert_eq!(unique_dir_for(folder.path(), "X", Some(&second)), second);
        assert_eq!(unique_dir_for(folder.path(), "X", Some(&first)), first);
        assert_eq!(unique_dir(folder.path(), "X"), folder.path().join("X (3)"));
    }

    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread")]
    async fn a_failed_title_leaves_the_meeting_as_it_was_and_says_so() {
        let mut rig = Rig::new();
        let mut config = rig.meetings.config();
        config.title = crate::title::TitleConfig {
            provider: crate::title::TitleProvider::Command,
            command: "sh -c 'echo no model >&2; exit 1'".into(),
            ..Default::default()
        };
        rig.meetings.set_config(config);
        for _ in 0..7 {
            rig.second(&[ANNA], true).await;
        }
        rig.second(&[], false).await;
        rig.second(&[], false).await;
        let mut problem = None;
        for _ in 0..300 {
            problem = rig.meetings.status().problem;
            if problem.is_some() && !rig.meetings.meetings().unwrap()[0].naming {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let problem = problem.expect("the failure is shown");
        assert!(
            problem.starts_with(TITLE_PROBLEM) && problem.contains("no model"),
            "{problem}"
        );
        let m = &rig.meetings.meetings().unwrap()[0];
        assert_eq!(m.title, None);
        assert!(m.name.ends_with(" Kitchen"), "{}", m.name);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_meeting_can_be_named_while_it_is_recorded_and_keeps_the_name() {
        let mut rig = Rig::new();
        for _ in 0..7 {
            rig.second(&[ANNA], true).await;
        }
        let live = rig.settled(&MeetingState::Recording).await[0].clone();
        rig.meetings
            .label_meeting(&live.name, "  Weekly\n sync  ")
            .unwrap();
        assert_eq!(
            rig.meetings.meetings().unwrap()[0].label.as_deref(),
            Some("Weekly sync")
        );
        rig.second(&[], false).await;
        rig.second(&[], false).await;
        rig.transcribed().await;
        let done = rig.settled(&MeetingState::Done).await[0].clone();
        assert_eq!(done.name, live.name, "the folder keeps its name");
        assert_eq!(done.label.as_deref(), Some("Weekly sync"));
        assert_eq!(done.people, vec!["Anna".to_string()]);

        rig.meetings.label_meeting(&done.name, "Retro").unwrap();
        assert_eq!(
            rig.meetings.meetings().unwrap()[0].label.as_deref(),
            Some("Retro")
        );
        rig.meetings.label_meeting(&done.name, "   ").unwrap();
        assert_eq!(rig.meetings.meetings().unwrap()[0].label, None);
        rig.meetings.label_meeting(&done.name, "").unwrap();
        assert!(rig.meetings.label_meeting("../x", "Nope").is_err());
    }

    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread")]
    async fn a_name_stays_when_the_title_renames_the_folder() {
        let mut rig = Rig::new();
        use_titles(&rig, "echo 'Title: First.'");
        for _ in 0..7 {
            rig.second(&[ANNA], true).await;
        }
        let live = rig.settled(&MeetingState::Recording).await[0].clone();
        let long = "x".repeat(crate::list::MAX_LABEL_CHARS + 10);
        rig.meetings.label_meeting(&live.name, &long).unwrap();
        assert_eq!(
            rig.meetings.meetings().unwrap()[0].label.as_deref(),
            Some(&long[..crate::list::MAX_LABEL_CHARS])
        );
        rig.meetings
            .label_meeting(&live.name, "Weekly sync")
            .unwrap();
        rig.second(&[], false).await;
        rig.second(&[], false).await;
        let m = titled(&rig, "First").await;
        assert_ne!(m.name, live.name, "the title renamed the folder");
        assert_eq!(m.label.as_deref(), Some("Weekly sync"));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_named_recording_is_kept_even_when_too_short() {
        let mut rig = Rig::new();
        for _ in 0..3 {
            rig.second(&[ANNA], true).await;
        }
        let live = rig.settled(&MeetingState::Recording).await[0].clone();
        rig.meetings
            .label_meeting(&live.name, "Quick chat")
            .unwrap();
        rig.second(&[], false).await;
        rig.second(&[], false).await;
        rig.second(&[], false).await;
        let list = rig.meetings.meetings().unwrap();
        assert_eq!(list.len(), 1, "{list:?}");
        assert_eq!(list[0].label.as_deref(), Some("Quick chat"));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn without_a_title_model_a_meeting_cannot_be_named() {
        let mut rig = Rig::new();
        for _ in 0..7 {
            rig.second(&[ANNA], true).await;
        }
        rig.second(&[], false).await;
        rig.second(&[], false).await;
        let transcript = rig.transcribed().await;
        let name = transcript
            .parent()
            .unwrap()
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        assert!(rig.meetings.title_meeting(&name).is_err());
        assert_eq!(rig.meetings.meetings().unwrap()[0].title, None);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_settings_save_waits_while_expired_audio_is_being_deleted() {
        let rig = Rig::new();
        let deleting = rig.meetings.retention.lock().unwrap();
        let meetings = rig.meetings.clone();
        let mut config = meetings.config();
        config.audio_days = 7;
        let save = std::thread::spawn(move || meetings.set_config(config));
        std::thread::sleep(Duration::from_millis(100));
        assert!(!save.is_finished());
        assert_eq!(rig.meetings.inner().config.audio_days, 0);
        drop(deleting);
        save.join().unwrap();
        assert_eq!(rig.meetings.config().audio_days, 7);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn lists_each_meeting_through_recording_failure_and_retry() {
        let mut rig = Rig::with(Arc::new(FailsFirst::default()));
        for _ in 0..3 {
            rig.second(&[ANNA], true).await;
        }
        let list = rig.meetings.meetings().unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].state, MeetingState::Recording);
        assert_eq!(list[0].people, vec!["Anna".to_string()]);

        for _ in 0..4 {
            rig.second(&[ANNA], true).await;
        }
        let meetings = rig.meetings.clone();
        let jobs = meetings.jobs.lock().await;
        rig.second(&[], false).await;
        rig.second(&[], false).await;
        assert_eq!(
            rig.meetings.meetings().unwrap()[0].state,
            MeetingState::Queued
        );
        drop(jobs);

        let failed = MeetingState::Failed {
            error: "whisper crashed".into(),
        };
        let list = rig.settled(&failed).await;
        assert_eq!(rig.meetings.status().transcribing, 0);
        // Its half transcript is gone, so the meeting still counts as untranscribed and keeps
        // its audio.
        assert_eq!(list[0].transcript, None);
        assert!(crate::storage::settled_meetings(&rig.meetings.folder()).is_empty());

        rig.meetings.transcribe_pending().unwrap();
        let list = rig.settled(&MeetingState::Done).await;
        assert!(list[0].transcript.as_ref().is_some_and(|p| p.exists()));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_recording_started_by_hand_runs_without_auto_start_until_stopped() {
        let mut rig = Rig::new();
        rig.meetings.set_config(MeetingsConfig {
            auto_start: false,
            ..rig.meetings.config()
        });
        rig.second(&[ANNA], true).await;
        assert!(
            rig.page.captures.lock().unwrap().is_empty(),
            "nothing is captured until asked"
        );
        rig.meetings.start_now().unwrap();
        assert!(rig.meetings.recording());
        rig.now_ms = Timestamp::now().as_millisecond();
        for _ in 0..3 {
            rig.second(&[ANNA], true).await;
        }
        for _ in 0..10 {
            rig.second(&[], false).await;
        }
        assert!(rig.meetings.recording(), "being alone does not stop it");
        rig.meetings.stop_now();
        let text = std::fs::read_to_string(rig.transcribed().await).unwrap();
        assert!(text.contains("Anna:** hello"), "{text}");
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(
            rig.page.announced.lock().unwrap().as_slice(),
            [ANNOUNCEMENT]
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_recording_stopped_by_hand_before_any_audio_leaves_nothing() {
        let rig = Rig::new();
        rig.meetings.start_now().unwrap();
        assert_eq!(rig.meeting_dirs().len(), 1);
        rig.meetings.stop_now();
        assert!(rig.meeting_dirs().is_empty());
        assert_eq!(rig.meetings.status().transcribing, 0);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn someone_walking_past_leaves_nothing_behind() {
        let mut rig = Rig::new();
        rig.second(&[ANNA], true).await;
        rig.second(&[], false).await;
        rig.second(&[ANNA], true).await;
        rig.second(&[], false).await;
        assert!(rig.meeting_dirs().is_empty());
        assert!(rig.page.announced.lock().unwrap().is_empty());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_conversation_with_too_little_speech_is_deleted() {
        let mut rig = Rig::new();
        for _ in 0..3 {
            rig.second(&[ANNA], false).await;
        }
        assert_eq!(rig.meeting_dirs().len(), 1);
        rig.second(&[ANNA], false).await;
        rig.second(&[], false).await;
        rig.second(&[], false).await;
        assert!(rig.meeting_dirs().is_empty());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn turning_auto_start_off_lets_the_recording_finish_and_stop_ends_it() {
        let mut rig = Rig::new();
        for _ in 0..6 {
            rig.second(&[ANNA], true).await;
        }
        rig.meetings.set_config(MeetingsConfig {
            auto_start: false,
            ..rig.meetings.config()
        });
        rig.second(&[ANNA], true).await;
        assert!(matches!(
            rig.meetings.status().activity,
            Activity::Recording { .. }
        ));
        rig.meetings.stop_now();
        assert!(!rig.meetings.recording());
        rig.meetings.step(rig.now_ms + 1_000).await;
        assert_eq!(rig.meetings.status().activity, Activity::Off);
        assert_eq!(rig.page.captures.lock().unwrap().last(), Some(&false));
        rig.transcribed().await;
        rig.meetings.step(rig.now_ms + 2_000).await;
        assert_eq!(
            rig.page
                .captures
                .lock()
                .unwrap()
                .iter()
                .filter(|c| !**c)
                .count(),
            1
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_recording_left_untranscribed_is_picked_up_on_start() {
        let rig = Rig::new();
        let dir = rig.folder.join("2026-11-18 10-00 Kitchen");
        let mut recording = Recording::create(dir.clone(), 0).unwrap();
        recording
            .push(&Chunk {
                speaker: crate::audio::Speaker {
                    id: "u-anna".into(),
                    name: "Anna".into(),
                    me: false,
                },
                at_ms: 0,
                samples: tone_i16(2_000, 0.3),
            })
            .unwrap();
        recording.finish().unwrap();
        rig.meetings.recover();
        assert_eq!(rig.transcribed().await, dir.join(TRANSCRIPT_FILE));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn without_the_module_nothing_is_captured() {
        let dir = tempfile::tempdir().unwrap();
        let page = Arc::new(FakePage::default());
        let meetings = Meetings::new(MeetingsDeps {
            page: page.clone(),
            config: MeetingsConfig {
                auto_start: true,
                ..MeetingsConfig::default()
            },
            models_dir: dir.path().join("models"),
            module: Module::new(dir.path().join("module"), Some(dir.path().join("absent"))),
            transcriber: Arc::new(InProcess),
        });
        meetings.step(1_000).await;
        assert_eq!(meetings.status().activity, Activity::NeedsModule);
        assert_eq!(meetings.status().module, ModuleState::Missing);
        assert!(page.captures.lock().unwrap().is_empty());
        assert_eq!(
            meetings.status().summary(0),
            "Meetings: install the module in Settings"
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_module_cannot_be_removed_while_a_meeting_is_transcribed() {
        let rig = Rig::new();
        let _job = rig.meetings.jobs.lock().await;
        rig.meetings.inner().status.transcribing = 1;
        let error = rig.meetings.remove_module().await.unwrap_err();
        assert!(
            format!("{error:#}").contains("being transcribed"),
            "{error:#}"
        );
        assert!(rig.meetings.module_ready());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_recording_cut_off_before_anyone_spoke_is_dropped_on_start() {
        let rig = Rig::new();
        let dir = rig.folder.join("2026-11-18 10-00");
        let recording = Recording::create(dir.clone(), 0).unwrap();
        std::mem::forget(recording);
        rig.meetings.recover();
        assert!(!dir.exists());
        assert_eq!(rig.meetings.status().transcribing, 0);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn recovery_leaves_the_live_recording_alone_and_queues_each_meeting_once() {
        let mut rig = Rig::new();
        for _ in 0..3 {
            rig.second(&[ANNA], true).await;
        }
        assert!(matches!(
            rig.meetings.status().activity,
            Activity::Recording { .. }
        ));
        let _job = rig.meetings.jobs.lock().await;
        rig.meetings.recover();
        assert_eq!(rig.meetings.status().transcribing, 0);
        assert_eq!(rig.meeting_dirs().len(), 1);

        let pending = rig.folder.join("2026-11-18 10-00 Kitchen");
        let mut recording = Recording::create(pending, 0).unwrap();
        recording
            .push(&Chunk {
                speaker: crate::audio::Speaker {
                    id: "u-anna".into(),
                    name: "Anna".into(),
                    me: false,
                },
                at_ms: 0,
                samples: tone_i16(1_000, 0.3),
            })
            .unwrap();
        recording.finish().unwrap();
        rig.meetings.recover();
        rig.meetings.recover();
        assert_eq!(rig.meetings.status().transcribing, 1);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn recovery_never_deletes_a_meeting_it_saw_empty_while_it_was_live() {
        let mut rig = Rig::new();
        let meetings = rig.meetings.clone();
        let _job = meetings.jobs.lock().await;
        for _ in 0..3 {
            rig.second(&[ANNA], true).await;
        }
        let live = rig.meeting_dirs().pop().unwrap();
        let stale = RecordedMeeting {
            dir: live.clone(),
            meeting: crate::recording::MeetingFile {
                started_ms: 0,
                ended_ms: 0,
                zones: vec![],
                tracks: vec![],
                ..crate::recording::MeetingFile::default()
            },
        };
        for _ in 0..4 {
            rig.second(&[ANNA], true).await;
        }
        rig.second(&[], false).await;
        rig.second(&[], false).await;
        assert_eq!(rig.meetings.status().transcribing, 1);
        let (empty, pending) = rig.meetings.inner().claim(vec![stale.clone()]);
        assert!(
            empty.is_empty() && pending.is_empty(),
            "it is already queued"
        );

        rig.meetings.inner().release(&live);
        let (empty, pending) = rig.meetings.inner().claim(vec![stale]);
        assert!(empty.is_empty(), "meeting.json on disk has tracks now");
        assert_eq!(pending.len(), 1);
        assert!(live.exists());
    }

    struct Crashing;

    impl Transcribe for Crashing {
        fn transcribe<'a>(&'a self, _: Job<'a>) -> BoxFuture<'a, anyhow::Result<()>> {
            Box::pin(async { panic!("the transcriber crashed") })
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_crashing_job_releases_its_meeting() {
        let rig = Rig::new();
        let meetings = Meetings::new(MeetingsDeps {
            page: rig.page.clone(),
            config: rig.meetings.config(),
            models_dir: rig._dir.path().join("models"),
            module: Module::new(
                rig._dir.path().join("module"),
                Some(rig._dir.path().join("better-kumo-transcriber")),
            ),
            transcriber: Arc::new(Crashing),
        });
        let dir = rig.folder.join("2026-11-18 10-00");
        let mut recording = Recording::create(dir.clone(), 0).unwrap();
        recording
            .push(&Chunk {
                speaker: crate::audio::Speaker {
                    id: "u-anna".into(),
                    name: "Anna".into(),
                    me: false,
                },
                at_ms: 0,
                samples: tone_i16(1_000, 0.3),
            })
            .unwrap();
        recording.finish().unwrap();
        meetings.recover();
        for _ in 0..200 {
            if meetings.status().transcribing == 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(meetings.status().transcribing, 0);
        assert!(meetings.inner().queued.is_empty());
        assert!(dir.exists(), "the meeting stays for the next try");
    }

    #[derive(Default)]
    struct HangsFirst {
        started: std::sync::atomic::AtomicBool,
        dropped: Arc<std::sync::atomic::AtomicBool>,
    }

    struct SetOnDrop(Arc<std::sync::atomic::AtomicBool>);

    impl Drop for SetOnDrop {
        fn drop(&mut self) {
            self.0.store(true, std::sync::atomic::Ordering::SeqCst);
        }
    }

    impl Transcribe for HangsFirst {
        fn transcribe<'a>(&'a self, job: Job<'a>) -> BoxFuture<'a, anyhow::Result<()>> {
            Box::pin(async move {
                if !self.started.swap(true, std::sync::atomic::Ordering::SeqCst) {
                    let _killed = SetOnDrop(self.dropped.clone());
                    std::future::pending::<()>().await;
                }
                InProcess.transcribe(job).await
            })
        }
    }

    fn recorded_meeting(folder: &Path, name: &str) -> PathBuf {
        let dir = folder.join(name);
        let mut recording = Recording::create(dir.clone(), 0).unwrap();
        recording
            .push(&Chunk {
                speaker: crate::audio::Speaker {
                    id: "u-anna".into(),
                    name: "Anna".into(),
                    me: false,
                },
                at_ms: 0,
                samples: tone_i16(2_000, 0.3),
            })
            .unwrap();
        recording.finish().unwrap();
        dir
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_transcription_stopped_by_hand_stays_stopped_until_asked_again() {
        let engine = Arc::new(HangsFirst::default());
        let rig = Rig::with(engine.clone());
        let name = "2026-11-18 10-00 Kitchen";
        let dir = recorded_meeting(&rig.folder, name);
        rig.meetings.recover();
        rig.settled(&MeetingState::Transcribing).await;
        for _ in 0..200 {
            if engine.started.load(std::sync::atomic::Ordering::SeqCst) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        rig.meetings.stop_transcribing(name).unwrap();
        let list = rig.settled(&MeetingState::Stopped).await;
        assert!(engine.dropped.load(std::sync::atomic::Ordering::SeqCst));
        assert_eq!(list[0].transcript, None);
        assert!(dir.join(AUDIO_DIR).exists(), "the recording stays");
        assert_eq!(rig.meetings.status().transcribing, 0);
        assert_eq!(rig.meetings.status().problem, None);

        rig.meetings.transcribe_pending().unwrap();
        assert_eq!(rig.meetings.status().transcribing, 0);
        assert_eq!(
            rig.meetings.meetings().unwrap()[0].state,
            MeetingState::Stopped
        );

        rig.meetings.transcribe_meeting(name).unwrap();
        rig.settled(&MeetingState::Done).await;
        assert!(!dir.join(STOPPED_FILE).exists());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_meeting_stopped_while_waiting_in_line_is_never_transcribed() {
        let rig = Rig::new();
        let name = "2026-11-18 10-00";
        recorded_meeting(&rig.folder, name);
        let jobs = rig.meetings.jobs.lock().await;
        rig.meetings.recover();
        assert_eq!(
            rig.meetings.meetings().unwrap()[0].state,
            MeetingState::Queued
        );
        rig.meetings.stop_transcribing(name).unwrap();
        let list = rig.settled(&MeetingState::Stopped).await;
        drop(jobs);
        assert_eq!(list[0].transcript, None);
        assert_eq!(rig.meetings.status().transcribing, 0);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn stopping_the_transcription_of_a_live_recording_ends_it_untranscribed() {
        let mut rig = Rig::new();
        for _ in 0..7 {
            rig.second(&[ANNA], true).await;
        }
        let list = rig.meetings.meetings().unwrap();
        assert_eq!(list[0].state, MeetingState::Recording);
        rig.meetings.stop_transcribing(&list[0].name).unwrap();
        assert!(!rig.meetings.recording());
        let list = rig.meetings.meetings().unwrap();
        assert_eq!(list[0].state, MeetingState::Stopped);
        assert_eq!(rig.meetings.status().transcribing, 0);
        assert!(rig.meetings.stop_transcribing("../x").is_err());
        assert!(rig.meetings.stop_transcribing("C:x").is_err());
        assert!(rig.meetings.stop_transcribing("nope").is_err());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn stopping_a_recording_too_short_to_keep_still_keeps_it() {
        let mut rig = Rig::new();
        rig.meetings.set_config(MeetingsConfig {
            min_speech_seconds: 600,
            ..rig.meetings.config()
        });
        for _ in 0..3 {
            rig.second(&[ANNA], true).await;
        }
        let list = rig.meetings.meetings().unwrap();
        assert_eq!(list[0].state, MeetingState::Recording);
        rig.meetings.stop_transcribing(&list[0].name).unwrap();
        let list = rig.meetings.meetings().unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].state, MeetingState::Stopped);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn transcribe_right_after_stop_still_transcribes() {
        let rig = Rig::new();
        let name = "2026-11-18 10-00";
        recorded_meeting(&rig.folder, name);
        let jobs = rig.meetings.jobs.lock().await;
        rig.meetings.recover();
        rig.meetings.stop_transcribing(name).unwrap();
        rig.meetings.transcribe_meeting(name).unwrap();
        drop(jobs);
        rig.settled(&MeetingState::Done).await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_resume_asked_for_while_the_stopped_job_ends_runs_even_if_it_panicked() {
        let rig = Rig::new();
        let name = "2026-11-18 10-00";
        let dir = recorded_meeting(&rig.folder, name);
        {
            let mut inner = rig.meetings.inner();
            assert!(inner.reserve(&dir));
            inner.cancels[&dir].send_replace(true);
        }
        rig.meetings.transcribe_meeting(name).unwrap();
        assert!(rig.meetings.inner().resume.contains(&dir));
        let meetings = rig.meetings.clone();
        let job = dir.clone();
        let unwound = std::thread::spawn(move || {
            let _reservation = Reservation { meetings, dir: job };
            panic!("the job crashed");
        })
        .join();
        assert!(unwound.is_err());
        rig.settled(&MeetingState::Done).await;
        assert!(rig.meetings.inner().resume.is_empty());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_download_dropped_midway_clears_its_progress() {
        let rig = Rig::new();
        rig.meetings.inner().status.model_download = Some(40);
        drop(ClearDownload(&rig.meetings));
        assert_eq!(rig.meetings.status().model_download, None);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn only_an_idle_untranscribed_meeting_can_be_deleted() {
        let rig = Rig::new();
        let name = "2026-11-18 10-00";
        let dir = recorded_meeting(&rig.folder, name);
        let stale = untranscribed(&rig.folder).0;
        let jobs = rig.meetings.jobs.lock().await;
        rig.meetings.recover();
        let error = rig.meetings.delete_meeting(name).unwrap_err();
        assert!(format!("{error:#}").contains("stop its transcription"));
        rig.meetings.stop_transcribing(name).unwrap();
        drop(jobs);
        rig.settled(&MeetingState::Stopped).await;

        rig.meetings.delete_meeting(name).unwrap();
        assert!(!dir.exists());
        assert!(rig.meetings.meetings().unwrap().is_empty());
        let (_, pending) = rig.meetings.inner().claim(stale);
        assert!(
            pending.is_empty(),
            "a scan from before the delete claims nothing"
        );

        let done = recorded_meeting(&rig.folder, "done");
        std::fs::write(done.join(TRANSCRIPT_FILE), "# done").unwrap();
        assert!(rig.meetings.delete_meeting("done").is_err());
        assert!(done.exists());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_scan_from_before_the_stop_does_not_claim_the_meeting() {
        let rig = Rig::new();
        let name = "2026-11-18 10-00";
        let dir = recorded_meeting(&rig.folder, name);
        let stale = untranscribed(&rig.folder).0;
        assert_eq!(stale.len(), 1);
        rig.meetings.stop_transcribing(name).unwrap();
        let (empty, pending) = rig.meetings.inner().claim(stale);
        assert!(empty.is_empty() && pending.is_empty());
        assert!(dir.join(AUDIO_DIR).exists());
    }

    #[test]
    fn the_status_line_says_what_is_happening() {
        let names = |n: &[&str]| n.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let status = |activity| MeetingsStatus {
            activity,
            ..MeetingsStatus::default()
        };
        assert_eq!(
            status(Activity::Off).summary(0),
            "Meetings: start a recording by hand"
        );
        assert_eq!(
            status(Activity::Waiting {
                people: names(&["Anna"]),
                seconds_left: 3
            })
            .summary(0),
            "Meetings: starting in 3 s · Anna"
        );
        let recording = MeetingsStatus {
            activity: Activity::Recording {
                since_ms: 0,
                people: names(&["Anna", "Bob", "Cid", "Dee"]),
            },
            transcribing: 1,
            model_download: Some(42),
            ..MeetingsStatus::default()
        };
        assert_eq!(
            recording.summary(125_000),
            "Meetings: recording 2:05 · Anna, Bob +2 · speech model 42% · transcribing 1"
        );
        let broken = MeetingsStatus {
            activity: Activity::Listening,
            problem: Some("transcription failed".into()),
            ..MeetingsStatus::default()
        };
        assert_eq!(broken.summary(0), "Meetings: problem: transcription failed");
    }

    #[test]
    fn folder_names_are_safe_and_unique() {
        let dir = tempfile::tempdir().unwrap();
        let name = folder_name(0, "R&D: Room/1");
        assert!(name.ends_with(" R&D Room 1"), "{name}");
        std::fs::create_dir_all(dir.path().join("x")).unwrap();
        assert_eq!(unique_dir(dir.path(), "x"), dir.path().join("x (2)"));
    }
}
