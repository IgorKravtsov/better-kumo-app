//! Settings → Phones, → Recordings (meeting recording) and → AI agents (MCP): the bundled
//! Relay's settings, drawn by Kumo and calling the Relay in this process.

use std::sync::Arc;
use std::time::Duration;

use iced::Task;
use iced::widget::{svg, text_editor};
use kumo_core::desktop::AiNote;
use kumo_core::events::{EventKind, Place, WatchRule, WatchRules, Who};
use kumo_meetings::{AudioUsage, MeetingEntry, MeetingsConfig, MeetingsStatus, TitleProvider};
use kumo_relay::Relay;
use kumo_relay::diagnostics::LogsConfig;
use kumo_relay::mcp_setup::McpSetup;

use crate::app::{App, Message};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Tab {
    #[default]
    Kumo,
    Relay,
}

/// The other computer's system, for the remote agent steps.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Os {
    #[default]
    Macos,
    Windows,
    Linux,
}

/// A section's last result line: (text, is an error).
pub type Note = Option<(String, bool)>;

#[derive(Clone)]
pub struct PairCode {
    pub label: &'static str,
    pub url: String,
    pub link: String,
    pub qr: svg::Handle,
}

/// The link holds the Relay's secret.
impl std::fmt::Debug for PairCode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PairCode")
            .field("label", &self.label)
            .finish()
    }
}

/// What the Relay says, read off the UI thread.
#[derive(Debug, Clone)]
pub struct Snapshot {
    pub codes: Vec<PairCode>,
    pub addresses: usize,
    pub phone_seen: bool,
    pub phones: usize,
    pub meetings: Option<Meetings>,
    pub list: Vec<MeetingEntry>,
    pub agents_on: bool,
    pub ai_note: AiNote,
    pub outdated: Option<String>,
    pub watch: WatchRules,
    pub places: Vec<PlaceChoice>,
    pub logs: LogsConfig,
    pub sizes: Sizes,
}

/// The slow part of a snapshot (it walks folders), read every [`SIZES_EVERY`] polls.
#[derive(Debug, Clone, Default)]
pub struct Sizes {
    pub log_bytes: u64,
    pub audio: Option<AudioUsage>,
    pub audio_folder: Option<String>,
}

pub const POLL: Duration = Duration::from_secs(2);
const SIZES_EVERY: u32 = 15;
const MCP_EVERY: u32 = 3;

#[derive(Debug, Clone)]
pub struct Meetings {
    pub recording: bool,
    pub paused: bool,
    pub transcription_paused: bool,
    pub summary: String,
    pub status: MeetingsStatus,
    pub config: MeetingsConfig,
    pub folder: String,
}

/// The meetings settings that wait for Save: numbers as typed, and the language and model
/// (a new model is a download of up to 1.6 GB).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MeetingsDraft {
    pub settle: String,
    pub alone: String,
    pub quiet: String,
    pub min_speech: String,
    pub audio_days: String,
    pub language: String,
    pub model: String,
    pub title_provider: TitleProvider,
    pub title_model: String,
    pub title_command: String,
    pub title_url: String,
    pub title_key: String,
}

impl MeetingsDraft {
    fn of(c: &MeetingsConfig) -> Self {
        Self {
            settle: c.settle_seconds.to_string(),
            alone: c.alone_stop_seconds.to_string(),
            quiet: c.quiet_stop_seconds.to_string(),
            min_speech: c.min_speech_seconds.to_string(),
            audio_days: c.audio_days.to_string(),
            language: c.language.clone(),
            model: c.model.clone(),
            title_provider: c.title.provider,
            title_model: c.title.model.clone(),
            title_command: c.title.command.clone(),
            title_url: c.title.url.clone(),
            title_key: c.title.api_key.clone(),
        }
    }

    /// The config with these values, or which number is out of range.
    pub fn apply(&self, c: &MeetingsConfig) -> Result<MeetingsConfig, &'static str> {
        let num = |s: &str, lo: u64, hi: u64, what: &'static str| {
            s.trim()
                .parse::<u64>()
                .ok()
                .filter(|n| (lo..=hi).contains(n))
                .ok_or(what)
        };
        let mut c = c.clone();
        c.settle_seconds = num(&self.settle, 0, 600, "the wait before recording (0–600 s)")?;
        c.alone_stop_seconds = num(&self.alone, 0, 600, "the time alone (0–600 s)")?;
        c.quiet_stop_seconds = num(&self.quiet, 10, 3600, "the silence (10–3600 s)")?;
        c.min_speech_seconds = num(&self.min_speech, 0, 600, "the least speech (0–600 s)")?;
        c.audio_days = num(&self.audio_days, 0, 3650, "the days to keep audio (0–3650)")?;
        c.language = self.language.clone();
        c.model = self.model.clone();
        c.title.provider = self.title_provider;
        c.title.model = self.title_model.clone();
        c.title.command = self.title_command.clone();
        c.title.url = self.title_url.clone();
        c.title.api_key = self.title_key.clone();
        Ok(c)
    }
}

#[derive(Debug, Clone, Default)]
pub struct RuleDraft {
    pub label: String,
    pub kinds: Vec<EventKind>,
    pub people: Vec<Who>,
    pub places: Vec<PlaceChoice>,
    pub query: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Pairing {
    /// The codes are hidden: they hold the Relay's secret, and Kumo's window is often shared.
    #[default]
    Hidden,
    Opening,
    /// Open to the networks; the codes show with the next snapshot.
    Reading,
    Shown,
}

#[derive(Default)]
pub struct RelayPane {
    pub tab: Tab,
    pub snapshot: Option<Snapshot>,
    pub mcp: Option<Arc<McpSetup>>,
    pub local_mcp: Option<crate::local_mcp::Status>,
    pub remote_listen: String,
    pub remote_note: Note,
    /// `remote_note` reports a failed apply, which any later successful apply repairs.
    remote_failed: bool,
    pub load_error: Option<String>,
    /// Reset when Settings closes, so each opening shows the codes only on request.
    pub pairing: Pairing,
    pub draft: MeetingsDraft,
    pub draft_dirty: bool,
    pub module_note: Note,
    pub meetings_note: Note,
    pub list_note: Note,
    pub confirm_remove: bool,
    pub confirm_stop_all: bool,
    pub confirm_delete_audio: bool,
    pub confirm_delete_meeting: Option<String>,
    /// The meeting Recordings shows beside its list; `None` shows the newest.
    pub selected: Option<Selected>,
    /// A name being saved, kept to put back in its field if the save fails.
    saving_name: Option<Selected>,
    /// The newest meeting while Recordings showed it, for keeping it shown when a newer one
    /// starts.
    shown_newest: Option<i64>,
    /// The meetings list shows the rows [`crate::ui::widgets::fold_recordings`] folds away.
    pub older_recordings: bool,
    pub meeting_note: String,
    pub agents_note: Note,
    pub note_text: String,
    pub note_text_dirty: bool,
    pub note_query: String,
    pub note_found: Vec<Who>,
    pub remote_os: Os,
    pub remote_codex: bool,
    pub copied: Option<String>,
    pub rule: RuleDraft,
    pub rule_found: Vec<Who>,
    pub watch_note: Note,
    pub log_days: String,
    pub log_mb: String,
    pub logs_dirty: bool,
    pub storage_note: Note,
    pub report_title: String,
    pub report_body: text_editor::Content,
    pub report_include: bool,
    pub report_log: Option<String>,
    pub report_note: Note,
    /// The Relay run the shown state came from (`Bundled::run`).
    run: Option<u64>,
    /// Bumped by every change sent to the Relay: a snapshot read before it is stale.
    edits: u64,
    /// Changes still running: a snapshot read meanwhile may predate them.
    pending: u32,
    pub adding_rule: bool,
    loading: bool,
    mcp_loading: bool,
    /// The address changed while a setup read ran: its result shows the old one.
    mcp_stale: bool,
    polls: u32,
    /// Only the newest read of the log for a report counts.
    log_reads: u64,
    /// Made-up state for screenshots (`KUMO_DEMO_SHOW=relay`): nothing is read.
    demo: bool,
}

impl std::fmt::Debug for RelayPane {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RelayPane").field("tab", &self.tab).finish()
    }
}

impl RelayPane {
    /// Each opening of Settings asks for the codes and the confirmations again.
    pub fn closed(&mut self) {
        if self.demo {
            return;
        }
        self.pairing = Pairing::Hidden;
        self.confirm_remove = false;
        self.confirm_stop_all = false;
        self.confirm_delete_audio = false;
        self.confirm_delete_meeting = None;
        // An unsaved name stays for the next opening.
        if !self.unsaved_name() {
            self.selected = None;
        }
        self.shown_newest = None;
        self.older_recordings = false;
    }

    /// Another settings page shows: opened again, Recordings shows the newest meeting.
    pub fn left_recordings(&mut self) {
        self.shown_newest = None;
    }

    /// The shown meeting's name field holds typed text, which Escape puts back.
    pub fn editing_name(&self) -> bool {
        self.selected.as_ref().is_some_and(|sel| {
            sel.typed.is_some()
                && self
                    .snapshot
                    .as_ref()
                    .is_some_and(|s| s.list.iter().any(|m| m.started_ms == sel.started_ms))
        })
    }

    /// Keeps the picked meeting and its typed name across a new `list`, `old` being the one
    /// shown before.
    fn follow_list(
        &mut self,
        old: Option<&[MeetingEntry]>,
        list: &[MeetingEntry],
        on_recordings: bool,
    ) {
        // A picked meeting deleted meanwhile is no pick: the one shown instead is pinned below.
        if self.selected.as_ref().is_some_and(|s| {
            s.typed.is_none() && !list.iter().any(|m| m.started_ms == s.started_ms)
        }) {
            self.selected = None;
        }
        let newest = list.first().map(|m| m.started_ms);
        // Once shown, a meeting stays shown: a new recording must not swap the panel (and a
        // focused name field) under the user.
        if self.selected.is_none()
            && let Some(shown) = self.shown_newest
            && newest != Some(shown)
            && list.iter().any(|m| m.started_ms == shown)
        {
            self.selected = Some(Selected {
                started_ms: shown,
                typed: None,
            });
        }
        self.shown_newest = newest.filter(|_| on_recordings);
        // A name saved, or given elsewhere, is no longer an edit; only then, so typing through a
        // text that names nothing (an emptied field, a trailing space) stays.
        if let Some(sel) = self.selected.as_mut()
            && let Some(typed) = &sel.typed
            && let Some(m) = list.iter().find(|m| m.started_ms == sel.started_ms)
            && let Some(o) = old.and_then(|o| o.iter().find(|o| o.started_ms == m.started_ms))
            && (&o.label, &o.title) != (&m.label, &m.title)
            && (!name_changed(m, typed) || !name_changed(o, typed))
        {
            sel.typed = None;
        }
    }

    /// The shown meeting's field holds a name not saved yet.
    fn unsaved_name(&self) -> bool {
        self.selected.as_ref().is_some_and(|sel| {
            sel.typed.as_ref().is_some_and(|typed| {
                self.snapshot
                    .as_ref()
                    .and_then(|s| s.list.iter().find(|m| m.started_ms == sel.started_ms))
                    .is_some_and(|m| name_changed(m, typed))
            })
        })
    }
}

/// What a name field keeps of `v` typed over `m`: the shown name typed back is no edit, so a
/// later title must not turn it into one; anything else stays as typed.
fn typed_name(m: Option<&MeetingEntry>, v: String) -> Option<String> {
    let typed: String = v.chars().take(kumo_meetings::MAX_LABEL_CHARS).collect();
    (m.map(shown_name) != Some(typed.as_str())).then_some(typed)
}

/// The meeting picked in Recordings, found by when it started: a title may rename its folder
/// meanwhile.
#[derive(Debug, Clone)]
pub struct Selected {
    pub started_ms: i64,
    /// What its name field holds once typed in; `None` shows the name it has.
    pub typed: Option<String>,
}

pub fn shown_name(m: &MeetingEntry) -> &str {
    m.label
        .as_deref()
        .or(m.title.as_deref())
        .unwrap_or_default()
}

/// Compared as the Relay would store it: emptying a field that shows only the AI title, or
/// retyping that title, names nothing.
pub fn name_changed(m: &MeetingEntry, typed: &str) -> bool {
    let typed = kumo_meetings::label_text(typed);
    typed != m.label.as_deref().unwrap_or_default() && typed != shown_name(m)
}

/// Which "Add a person" field a search is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Search {
    Note,
    Rule,
}

#[derive(Debug, Clone)]
pub enum Msg {
    Tab(Tab),
    Poll,
    Loaded {
        run: u64,
        edits: u64,
        snapshot: Result<Box<Snapshot>, String>,
    },
    McpLoaded(Arc<McpSetup>),
    LocalMcpLoaded(crate::local_mcp::Status),
    KeepMcp(bool),
    ServeOthers(bool),
    RemoteListen(String),
    ApplyRemoteListen,
    RemoteApplied(Result<(), String>),
    KeptMcp(bool),
    StartPairing,
    Paired,
    Copy(String),
    Uncopy(String),
    // Meetings
    InstallModule,
    RemoveModule,
    ConfirmRemove(bool),
    Record,
    ToggleRecordingPause,
    MeetingNote(String),
    AddMeetingNote,
    ToggleTranscriptionPause,
    PauseTranscriptionFor(kumo_meetings::PauseFor),
    ConfirmStopAll(bool),
    StopAllTranscriptions,
    Gentle(bool),
    StopTranscribing(String),
    Transcribe(String),
    ContinueMeeting(String),
    ConfirmDeleteMeeting(Option<String>),
    DeleteMeeting(String),
    ToggleOlderRecordings,
    /// Shows the meeting that started at this time beside the list, saving a name typed for the
    /// one shown before.
    SelectMeeting(i64),
    /// A name typed for the meeting that started at this time.
    NameText(i64, String),
    SaveName,
    RevertName,
    AutoStart(bool),
    Announce(bool),
    KeepAudio(bool),
    Compress(bool),
    Language(Choice),
    Model(Choice),
    Settle(String),
    Alone(String),
    Quiet(String),
    MinSpeech(String),
    AudioDays(String),
    TitleProvider(TitleChoice),
    TitleModel(String),
    TitleCommand(String),
    TitleUrl(String),
    TitleKey(String),
    NameMeeting(String),
    SaveMeetings,
    DiscardMeetings,
    ChooseFolder,
    FolderChosen(Result<Option<String>, String>),
    DefaultFolder,
    OpenFolder,
    OpenMeeting(String, bool),
    TranscribeRest,
    // AI agents
    Agents(bool),
    NoteOn(bool),
    NoteText(String),
    SaveNoteText,
    DefaultNoteText,
    Query(Search, String),
    Found(Search, String, Vec<Who>),
    Exclude(Who),
    Unexclude(String),
    RemoteOs(Os),
    RemoteCodex(bool),
    RuleLabel(String),
    RuleKind(EventKind, bool),
    RulePerson(Who),
    RuleUnperson(String),
    RulePlace(PlaceChoice),
    RuleUnplace(PlaceChoice),
    AddRule,
    RemoveRule(WatchRule),
    // Storage
    LogDays(String),
    LogMb(String),
    SaveLogs,
    ConfirmDeleteAudio(bool),
    DeleteAudio,
    // Report
    ReportTitle(String),
    ReportBody(text_editor::Action),
    ReportInclude(bool),
    ReportLog(u64, String),
    Report,
    Done(Section, Result<String, String>),
    /// Something opened (a folder, a transcript, GitHub): nothing changed.
    Opened(Section, Result<String, String>),
}

/// Where an action's result shows; some also settle what was typed once they succeed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Section {
    Module,
    Meetings,
    /// A note added to the recording: its text is cleared once it is in.
    MeetingNote,
    Draft,
    List,
    /// A meeting's name: the field stays open, with what was typed, until it is saved.
    Rename,
    Agents,
    Note,
    Watch,
    AddRule,
    Storage,
    Logs,
    Report,
}

/// A pick-list entry: the value saved and its name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice(pub &'static str, pub &'static str);

impl std::fmt::Display for Choice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.1)
    }
}

pub const LANGUAGES: [Choice; 7] = [
    Choice("auto", "Automatic"),
    Choice("ru", "Russian"),
    Choice("uk", "Ukrainian"),
    Choice("en", "English"),
    Choice("pl", "Polish"),
    Choice("de", "German"),
    Choice("es", "Spanish"),
];

pub const MODELS: [Choice; 5] = [
    Choice("large-v3-turbo-q5_0", "Large v3 Turbo, compact (575 MB)"),
    Choice("large-v3-turbo", "Large v3 Turbo (1.6 GB)"),
    Choice("medium", "Medium (1.5 GB)"),
    Choice("small", "Small (490 MB, fast)"),
    Choice("base", "Base (150 MB, least accurate)"),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TitleChoice(pub TitleProvider);

impl std::fmt::Display for TitleChoice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self.0 {
            TitleProvider::Off => "Nothing",
            TitleProvider::Acp => "An ACP agent (Gemini, OpenCode, …)",
            TitleProvider::Openai => "OpenAI-compatible (Ollama, LM Studio, …)",
            other => other.label(),
        })
    }
}

pub const TITLE_PROVIDERS: [TitleChoice; 6] = [
    TitleChoice(TitleProvider::Off),
    TitleChoice(TitleProvider::Claude),
    TitleChoice(TitleProvider::Codex),
    TitleChoice(TitleProvider::Acp),
    TitleChoice(TitleProvider::Openai),
    TitleChoice(TitleProvider::Command),
];

/// A floor or room for a watch rule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaceChoice {
    pub place: Place,
    pub floor: bool,
}

impl PlaceChoice {
    fn name(&self) -> &str {
        if self.place.name.is_empty() {
            &self.place.id
        } else {
            &self.place.name
        }
    }
}

impl std::fmt::Display for PlaceChoice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let kind = if self.floor { "Floor" } else { "Room" };
        write!(f, "{kind} · {}", self.name())
    }
}

pub fn kind_name(k: EventKind) -> &'static str {
    match k {
        EventKind::Message => "Messages",
        EventKind::Nudge => "Nudges",
        EventKind::Knock => "Knocks",
        EventKind::EnteredRoom => "Entered a room",
        EventKind::LeftRoom => "Left a room",
        EventKind::JoinedFloor => "Joined the floor",
        EventKind::Online => "Online",
        EventKind::Offline => "Offline",
        EventKind::Status => "Status",
        EventKind::NearbyChat => "Nearby chat",
        EventKind::Broadcast => "Broadcasts",
        EventKind::Other => "Other",
    }
}

pub fn who_name(w: &Who) -> &str {
    if w.name.is_empty() {
        &w.user_id
    } else {
        &w.name
    }
}

pub fn describe(rule: &WatchRule) -> String {
    let what = if rule.kinds.is_empty() {
        "Anything".to_string()
    } else {
        rule.kinds
            .iter()
            .map(|k| kind_name(*k))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let who = if rule.people.is_empty() {
        "from anyone".to_string()
    } else {
        format!(
            "from {}",
            rule.people
                .iter()
                .map(who_name)
                .collect::<Vec<_>>()
                .join(", ")
        )
    };
    let mut parts = vec![what, who];
    if !rule.places.is_empty() {
        parts.push(format!(
            "in {}",
            rule.places
                .iter()
                .map(|p| if p.name.is_empty() {
                    p.id.as_str()
                } else {
                    p.name.as_str()
                })
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    parts.join(" · ")
}

/// What to tell an agent so it uses the saved rules (`watch` is its `kumo-mcp watch` command).
pub fn watch_prompt(watch: &str) -> String {
    format!(
        "Run `{watch}` once as a background command whose output lines reach you as they arrive \
         (in Claude Code: under Monitor) and keep it running. If you were set up with your own \
         kumo-mcp options (another account or space), use the command check_events gives \
         instead. If it stops (for example because I removed my last watched rule), tell me why. \
         For each event it prints, do what its rule is for: answer messages as me (if unsure, say \
         I will get back soon), and tell me in my notes channel when someone I watch arrives."
    )
}

/// The page's limits on a report (`kumo-relay`'s server).
const REPORT_TITLE: usize = 256;
const REPORT_TEXT: usize = 100_000;
const REPORT_LOG: usize = 1_000_000;

impl From<Msg> for Message {
    fn from(m: Msg) -> Self {
        Message::RelayPane(Box::new(m))
    }
}

fn codes(relay: &Relay, old: Option<Vec<PairCode>>) -> (Vec<PairCode>, usize) {
    let port = relay.config().map(|c| c.port());
    let addresses = port.map(|p| relay.pair_addresses(p)).unwrap_or_default();
    let reusable = old.filter(|old| {
        old.len() == addresses.len()
            && old
                .iter()
                .zip(&addresses)
                .all(|(c, a)| c.label == a.label && c.url == a.url)
    });
    let codes = reusable.unwrap_or_else(|| match relay.config() {
        Some(config) => kumo_relay::pair_page::codes_for(config, &addresses)
            .into_iter()
            .map(|c| PairCode {
                label: c.label,
                url: c.url,
                link: c.link,
                qr: svg::Handle::from_memory(c.svg.into_bytes()),
            })
            .collect(),
        None => Vec::new(),
    });
    let reachable = port.map_or(0, |p| kumo_relay::network::pair_addresses(p).len());
    (codes, reachable)
}

fn sizes(relay: &Relay) -> Sizes {
    Sizes {
        log_bytes: kumo_relay::diagnostics::log_bytes(&kumo_relay::diagnostics::log_path()),
        audio: relay.meeting_audio_usage(),
        audio_folder: relay
            .meetings_config()
            .map(|c| c.folder().display().to_string()),
    }
}

/// `old_codes` and `old_sizes` are reused when given: the codes while the addresses stay, the
/// sizes between their own reads.
fn snapshot(relay: &Relay, old_codes: Option<Vec<PairCode>>, old_sizes: Option<Sizes>) -> Snapshot {
    let (codes, addresses) = codes(relay, old_codes);
    let status = relay.meetings();
    let config = relay.meetings_config();
    let meetings = status.zip(config).map(|(status, config)| Meetings {
        recording: relay.meeting_recording(),
        paused: relay.meeting_paused(),
        transcription_paused: relay.transcription_paused(),
        summary: status.summary(kumo_core::platform::now_ms() as i64),
        folder: config.folder().display().to_string(),
        status,
        config,
    });
    let places = relay.places();
    let place = |floor: bool| move |place: Place| PlaceChoice { place, floor };
    Snapshot {
        codes,
        addresses,
        phone_seen: relay.phone_seen(),
        phones: relay.status().phones,
        list: if meetings.is_some() {
            relay.meeting_list().unwrap_or_default()
        } else {
            Vec::new()
        },
        meetings,
        agents_on: relay.agents_enabled(),
        ai_note: relay.ai_note(),
        outdated: relay.stale_mcp().map(|m| m.notice()),
        watch: relay.watch_rules(),
        places: places
            .floors
            .into_iter()
            .map(place(true))
            .chain(places.rooms.into_iter().map(place(false)))
            .collect(),
        logs: relay.logs_config(),
        sizes: old_sizes.unwrap_or_else(|| sizes(relay)),
    }
}

fn note(r: Result<String, String>) -> Note {
    Some(match r {
        Ok(s) => (s, false),
        Err(e) => (e, true),
    })
    .filter(|(s, _)| !s.is_empty())
}

pub const DEFAULT_REMOTE_LISTEN: &str = "0.0.0.0:8788";

fn apply_local_mcp() -> Task<Message> {
    Task::perform(blocking(crate::local_mcp::apply_latest), |r| {
        Msg::KeptMcp(matches!(r, Ok(Ok(())))).into()
    })
}

fn set_remote_listen(p: &mut RelayPane, listen: Option<String>) -> Task<Message> {
    if let Some(l) = &listen
        && !l
            .parse::<std::net::SocketAddrV4>()
            .is_ok_and(|a| a.port() != 0)
    {
        p.remote_note = Some((
            format!(
                "\u{201c}{l}\u{201d} is not an IPv4 address and port, e.g. {DEFAULT_REMOTE_LISTEN}"
            ),
            true,
        ));
        p.remote_failed = false;
        return Task::none();
    }
    if let Some(s) = p.local_mcp.as_mut() {
        s.remote_listen = listen.clone();
    }
    p.remote_note = None;
    crate::local_mcp::want_remote(listen);
    Task::perform(blocking(crate::local_mcp::apply_remote), |r| {
        Msg::RemoteApplied(r.and_then(|r| r)).into()
    })
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, String> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|e| e.to_string())
}

impl App {
    fn relay(&self) -> Option<Arc<Relay>> {
        self.backend.bundled.relay()
    }

    /// Runs `work` on the Relay off the UI thread, then refreshes with its note in `section`.
    /// It counts the change in `edits` and `pending`, as the hand-made changes do themselves.
    fn relay_do<F>(&mut self, section: Section, work: F) -> Task<Message>
    where
        F: FnOnce(Arc<Relay>) -> Result<String, String> + Send + 'static,
    {
        self.relay_pane.edits += 1;
        self.relay_pane.pending += 1;
        let Some(relay) = self.relay() else {
            return Task::done(Msg::Done(section, Err(crate::bundled::NOT_RUNNING.into())).into());
        };
        Task::perform(blocking(move || work(relay)), move |r| {
            Msg::Done(section, r.and_then(|r| r)).into()
        })
    }

    fn save_name(&mut self) -> Task<Message> {
        let p = &mut self.relay_pane;
        let Some((name, label)) = p.selected.as_ref().and_then(|sel| {
            let typed = sel.typed.as_ref()?;
            let m = p
                .snapshot
                .as_ref()?
                .list
                .iter()
                .find(|m| m.started_ms == sel.started_ms)?;
            name_changed(m, typed).then(|| (m.name.clone(), typed.clone()))
        }) else {
            return Task::none();
        };
        // The same name already on its way (Enter, then a click elsewhere) is not sent twice.
        if p.saving_name.as_ref().is_some_and(|s| {
            p.selected
                .as_ref()
                .is_some_and(|sel| (s.started_ms, &s.typed) == (sel.started_ms, &sel.typed))
        }) {
            return Task::none();
        }
        p.saving_name = p.selected.clone();
        self.relay_do(Section::Rename, move |r| {
            r.label_meeting(&name, &label)
                .map(|()| String::new())
                .map_err(|e| format!("{e:#}"))
        })
    }

    /// Runs `work`, which changes nothing, off the UI thread and shows its note.
    fn relay_open<F>(&self, section: Section, work: F) -> Task<Message>
    where
        F: FnOnce(Arc<Relay>) -> Result<String, String> + Send + 'static,
    {
        let Some(relay) = self.relay() else {
            return Task::done(
                Msg::Opened(section, Err(crate::bundled::NOT_RUNNING.into())).into(),
            );
        };
        Task::perform(blocking(move || work(relay)), move |r| {
            Msg::Opened(section, r.and_then(|r| r)).into()
        })
    }

    /// Reads a snapshot unless one is already on its way.
    pub fn relay_poll(&mut self) -> Task<Message> {
        let run = self.backend.bundled.run();
        let p = &mut self.relay_pane;
        // While a change runs a read would be dropped: its `Done` reads again.
        if p.demo || p.loading || p.pending > 0 {
            return Task::none();
        }
        let edits = p.edits;
        let Some(relay) = self.relay() else {
            return Task::done(
                Msg::Loaded {
                    run,
                    edits,
                    snapshot: Err(crate::bundled::NOT_RUNNING.into()),
                }
                .into(),
            );
        };
        let p = &mut self.relay_pane;
        p.loading = true;
        let same_run = p.run == Some(run);
        let old = p.snapshot.as_ref().filter(|_| same_run);
        let old_codes = old.map(|s| s.codes.clone());
        let old_sizes = old
            .filter(|_| !p.polls.is_multiple_of(SIZES_EVERY))
            .map(|s| s.sizes.clone());
        p.polls = p.polls.wrapping_add(1);
        let mcp = (p.polls % MCP_EVERY == 1).then(|| self.relay_mcp());
        let read = Task::perform(
            blocking(move || Box::new(snapshot(&relay, old_codes, old_sizes))),
            move |snapshot| {
                Msg::Loaded {
                    run,
                    edits,
                    snapshot,
                }
                .into()
            },
        );
        match mcp {
            Some(mcp) => Task::batch([read, mcp]),
            None => read,
        }
    }

    /// The agents set up on this computer; read again while the tab shows (not on Recordings,
    /// which needs only the meetings and would pay for the network probe), since the user runs
    /// the commands it gives.
    pub(crate) fn recordings_shown(&self) -> bool {
        matches!(&self.screen, crate::app::Screen::Main(m)
            if m.guide.is_none() && m.settings_page == crate::settings_page::Page::Recordings)
    }

    fn relay_mcp(&mut self) -> Task<Message> {
        let recordings = self.recordings_shown();
        let p = &mut self.relay_pane;
        if p.demo || p.mcp_loading || recordings {
            return Task::none();
        }
        p.mcp_loading = true;
        let local = Task::perform(blocking(crate::local_mcp::status), |s| {
            Msg::LocalMcpLoaded(s.unwrap_or_default()).into()
        });
        let setup = Task::perform(
            blocking(|| {
                let serving = crate::local_mcp::status()
                    .remote_listen
                    .and_then(|l| l.parse().ok());
                let mut setup = match serving {
                    Some(bind) => kumo_relay::mcp_setup::current_serving_on(bind),
                    None => kumo_relay::mcp_setup::current(),
                };
                kumo_relay::mcp_setup::probe(&mut setup.remote);
                setup
            }),
            |s| {
                Msg::McpLoaded(Arc::new(
                    s.unwrap_or_else(|_| kumo_relay::mcp_setup::current()),
                ))
                .into()
            },
        );
        Task::batch([local, setup])
    }

    /// Settings opened on this tab, or the tab chosen: read everything afresh.
    pub fn relay_tab_shown(&mut self) -> Task<Message> {
        self.relay_pane.copied = None;
        self.relay_pane.polls = 0;
        Task::batch([self.relay_poll(), self.relay_mcp()])
    }

    fn save_meetings(&mut self, config: MeetingsConfig, section: Section) -> Task<Message> {
        self.relay_do(section, move |r| {
            r.set_meetings_config_here(config)
                .map(|()| "Saved".into())
                .map_err(|e| format!("{e:#}"))
        })
    }

    fn save_note(&mut self, section: Section, exclude: Option<Vec<Who>>) -> Task<Message> {
        let p = &self.relay_pane;
        let note = AiNote {
            enabled: p.snapshot.as_ref().is_some_and(|s| s.ai_note.enabled),
            text: p.note_text.clone(),
            exclude: Vec::new(),
        };
        self.relay_do(section, move |r| {
            r.set_ai_note(note, exclude)
                .map(|_| String::new())
                .map_err(|e| format!("cannot save the AI note: {e}"))
        })
    }

    fn save_rules(&mut self, section: Section, rules: WatchRules) -> Task<Message> {
        if let Some(s) = self.relay_pane.snapshot.as_mut() {
            s.watch = rules.clone();
        }
        self.relay_do(section, move |r| {
            r.set_watch_rules(&rules)
                .map(|_| String::new())
                .map_err(|e| format!("cannot save the watch rules: {e}"))
        })
    }

    /// Saves one switch over the saved settings, so numbers still being typed are not applied
    /// with it.
    fn save_switch(&mut self, change: impl FnOnce(&mut MeetingsConfig)) -> Task<Message> {
        let Some(m) = self
            .relay_pane
            .snapshot
            .as_mut()
            .and_then(|s| s.meetings.as_mut())
        else {
            return Task::none();
        };
        change(&mut m.config);
        let c = m.config.clone();
        self.save_meetings(c, Section::Meetings)
    }

    fn search(&self, search: Search, query: String) -> Task<Message> {
        let Some(relay) = self.relay().filter(|_| query.trim().chars().count() >= 2) else {
            return Task::done(Msg::Found(search, query, Vec::new()).into());
        };
        let q = query.clone();
        // A database query behind the chat store's lock: not on the UI thread.
        Task::perform(blocking(move || relay.find_people(&q)), move |found| {
            Msg::Found(search, query, found.unwrap_or_default()).into()
        })
    }

    pub fn on_relay_pane(&mut self, msg: Msg) -> Task<Message> {
        let relay = self.relay();
        let on_recordings = self.recordings_shown();
        let p = &mut self.relay_pane;
        match msg {
            Msg::Tab(tab) => {
                p.tab = tab;
                if tab == Tab::Relay {
                    return self.relay_tab_shown();
                }
            }
            Msg::Poll => return self.relay_poll(),
            Msg::Loaded {
                run,
                edits,
                snapshot,
            } => {
                p.loading = false;
                if p.pending > 0 {
                    // The change's own `Done` reads again.
                    return Task::none();
                }
                if edits < p.edits {
                    // Read before the last change: it would undo it on screen.
                    return self.relay_poll();
                }
                let s = match snapshot {
                    Ok(s) => s,
                    Err(e) => {
                        p.snapshot = None;
                        p.load_error = Some(e);
                        return Task::none();
                    }
                };
                if p.run != Some(run) {
                    // Another Relay (another space or account): nothing typed carries over. The
                    // agents set up on this computer are the same.
                    *p = RelayPane {
                        tab: p.tab,
                        mcp: p.mcp.take(),
                        local_mcp: p.local_mcp.take(),
                        mcp_loading: p.mcp_loading,
                        mcp_stale: p.mcp_stale,
                        remote_listen: std::mem::take(&mut p.remote_listen),
                        polls: p.polls,
                        run: Some(run),
                        edits: p.edits,
                        log_reads: p.log_reads,
                        ..RelayPane::default()
                    };
                }
                p.load_error = None;
                if let Some(m) = &s.meetings
                    && !p.draft_dirty
                {
                    p.draft = MeetingsDraft::of(&m.config);
                }
                if !p.note_text_dirty {
                    p.note_text = s.ai_note.text.clone();
                }
                if !p.logs_dirty {
                    p.log_days = s.logs.keep_days.to_string();
                    p.log_mb = s.logs.max_mb.to_string();
                }
                if p.pairing == Pairing::Reading {
                    p.pairing = Pairing::Shown;
                }
                // Armed over an empty line, it would wait one click from stopping the next meeting.
                if s.meetings
                    .as_ref()
                    .is_none_or(|m| m.status.transcribing == 0)
                {
                    p.confirm_stop_all = false;
                }
                let old = p.snapshot.take();
                p.follow_list(old.as_ref().map(|o| &o.list[..]), &s.list, on_recordings);
                p.snapshot = Some(*s);
            }
            Msg::McpLoaded(setup) => {
                p.mcp_loading = false;
                if std::mem::take(&mut p.mcp_stale) {
                    return self.relay_mcp();
                }
                p.mcp = Some(setup);
            }
            Msg::LocalMcpLoaded(status) => {
                if p.remote_listen.is_empty() {
                    p.remote_listen = status
                        .remote_listen
                        .clone()
                        .unwrap_or_else(|| DEFAULT_REMOTE_LISTEN.into());
                }
                p.local_mcp = Some(status);
            }
            Msg::KeepMcp(on) => {
                if let Some(s) = p.local_mcp.as_mut() {
                    s.keep_running = on;
                }
                p.agents_note = None;
                crate::local_mcp::want_keep_running(on);
                return apply_local_mcp();
            }
            Msg::ServeOthers(on) => {
                let listen = on.then(|| p.remote_listen.trim().to_string());
                return set_remote_listen(p, listen);
            }
            Msg::RemoteListen(v) => p.remote_listen = v,
            Msg::ApplyRemoteListen => {
                if p.local_mcp
                    .as_ref()
                    .is_some_and(|s| s.remote_listen.is_some())
                {
                    let listen = Some(p.remote_listen.trim().to_string());
                    return set_remote_listen(p, listen);
                }
            }
            Msg::RemoteApplied(result) => {
                p.remote_failed = result.is_err();
                if let Err(e) = result {
                    p.remote_note = Some((e, true));
                }
                let status = Task::perform(blocking(crate::local_mcp::status), |s| {
                    Msg::LocalMcpLoaded(s.unwrap_or_default()).into()
                });
                p.mcp_stale = p.mcp_loading;
                return Task::batch([status, self.relay_mcp()]);
            }
            // Its error shows through the refreshed status, which a later success clears.
            Msg::KeptMcp(ok) => {
                if ok && std::mem::take(&mut p.remote_failed) {
                    p.remote_note = None;
                }
                return Task::perform(blocking(crate::local_mcp::status), |s| {
                    Msg::LocalMcpLoaded(s.unwrap_or_default()).into()
                });
            }
            Msg::StartPairing => {
                let Some(relay) = relay else {
                    return Task::none();
                };
                p.pairing = Pairing::Opening;
                p.pending += 1;
                // Only here does the Relay go onto the network: never without this press.
                return Task::perform(
                    async move {
                        if let Some(config) = relay.config().cloned() {
                            relay.open_for_pairing(&config).await;
                        }
                    },
                    |()| Msg::Paired.into(),
                );
            }
            Msg::Paired => {
                if p.pairing == Pairing::Opening {
                    p.pairing = Pairing::Reading;
                }
                p.pending = p.pending.saturating_sub(1);
                p.edits += 1;
                return self.relay_poll();
            }
            Msg::Copy(text) => {
                p.copied = Some(text.clone());
                let back = text.clone();
                return Task::batch([
                    iced::clipboard::write(text),
                    Task::perform(crate::os::sleep(Duration::from_millis(1500)), move |_| {
                        Msg::Uncopy(back.clone()).into()
                    }),
                ]);
            }
            Msg::Uncopy(text) => {
                if p.copied.as_ref() == Some(&text) {
                    p.copied = None;
                }
            }
            Msg::InstallModule => {
                p.module_note = None;
                return self.relay_do(Section::Module, |r| {
                    r.install_meetings_module()
                        .map(|()| String::new())
                        .map_err(|e| format!("{e:#}"))
                });
            }
            Msg::ConfirmRemove(on) => p.confirm_remove = on,
            Msg::RemoveModule => {
                p.confirm_remove = false;
                let Some(relay) = relay else {
                    return Task::none();
                };
                p.edits += 1;
                p.pending += 1;
                return Task::perform(
                    async move {
                        relay
                            .remove_meetings_module()
                            .await
                            .map(|()| String::new())
                            .map_err(|e| format!("{e:#}"))
                    },
                    |r| Msg::Done(Section::Module, r).into(),
                );
            }
            Msg::Record => {
                let recording = p
                    .snapshot
                    .as_ref()
                    .and_then(|s| s.meetings.as_ref())
                    .is_some_and(|m| m.recording || m.paused);
                return self.relay_do(Section::Meetings, move |r| {
                    if recording {
                        r.stop_meeting_now();
                        Ok(String::new())
                    } else {
                        r.start_meeting_now()
                            .map(|()| String::new())
                            .map_err(|e| format!("{e:#}"))
                    }
                });
            }
            Msg::ToggleRecordingPause => {
                let paused = p
                    .snapshot
                    .as_ref()
                    .and_then(|s| s.meetings.as_ref())
                    .is_some_and(|m| m.paused);
                return self.relay_do(Section::Meetings, move |r| {
                    if paused {
                        r.resume_meeting_recording()
                    } else {
                        r.pause_meeting_recording()
                    }
                    .map(|()| String::new())
                    .map_err(|e| format!("{e:#}"))
                });
            }
            Msg::MeetingNote(text) => p.meeting_note = text,
            Msg::AddMeetingNote => {
                let text = p.meeting_note.trim().to_string();
                if text.is_empty() {
                    return Task::none();
                }
                return self.relay_do(Section::MeetingNote, move |r| {
                    r.add_meeting_note(&text)
                        .map(|()| "Note added".into())
                        .map_err(|e| format!("{e:#}"))
                });
            }
            Msg::ToggleTranscriptionPause => {
                let paused = p
                    .snapshot
                    .as_ref()
                    .and_then(|s| s.meetings.as_ref())
                    .is_some_and(|m| m.transcription_paused);
                return self.relay_do(Section::List, move |r| {
                    if paused {
                        r.resume_transcription()
                    } else {
                        r.pause_transcription()
                    }
                    .map(|()| String::new())
                    .map_err(|e| format!("{e:#}"))
                });
            }
            Msg::PauseTranscriptionFor(length) => {
                return self.relay_do(Section::List, move |r| {
                    r.pause_transcription_for(length)
                        .map(|()| String::new())
                        .map_err(|e| format!("{e:#}"))
                });
            }
            Msg::ConfirmStopAll(on) => p.confirm_stop_all = on,
            Msg::StopAllTranscriptions => {
                p.confirm_stop_all = false;
                return self.relay_do(Section::List, |r| {
                    r.stop_all_transcriptions()
                        .map(|n| match n {
                            0 => "Nothing was waiting to be transcribed".into(),
                            1 => "1 transcription stopped".into(),
                            n => format!("{n} transcriptions stopped"),
                        })
                        .map_err(|e| format!("{e:#}"))
                });
            }
            Msg::Gentle(on) => return self.save_switch(|c| c.gentle_transcription = on),
            Msg::StopTranscribing(name) => {
                return self.relay_do(Section::List, move |r| {
                    r.stop_meeting_transcription(&name)
                        .map(|()| String::new())
                        .map_err(|e| format!("{e:#}"))
                });
            }
            Msg::Transcribe(name) => {
                return self.relay_do(Section::List, move |r| {
                    r.transcribe_meeting(&name)
                        .map(|()| String::new())
                        .map_err(|e| format!("{e:#}"))
                });
            }
            Msg::ContinueMeeting(name) => {
                return self.relay_do(Section::List, move |r| {
                    r.continue_meeting(&name)
                        .map(|()| String::new())
                        .map_err(|e| format!("{e:#}"))
                });
            }
            Msg::ConfirmDeleteMeeting(name) => p.confirm_delete_meeting = name,
            Msg::ToggleOlderRecordings => {
                p.older_recordings = !p.older_recordings;
                p.confirm_delete_meeting = None;
            }
            Msg::SelectMeeting(started_ms) => {
                if p.selected
                    .as_ref()
                    .is_some_and(|s| s.started_ms == started_ms)
                {
                    return Task::none();
                }
                let save = self.save_name();
                let p = &mut self.relay_pane;
                p.selected = Some(Selected {
                    started_ms,
                    typed: None,
                });
                p.confirm_delete_meeting = None;
                return save;
            }
            Msg::NameText(started_ms, v) => {
                let m = p
                    .snapshot
                    .as_ref()
                    .and_then(|s| s.list.iter().find(|m| m.started_ms == started_ms));
                p.selected = Some(Selected {
                    started_ms,
                    typed: typed_name(m, v),
                });
            }
            Msg::SaveName => return self.save_name(),
            Msg::RevertName => {
                if let Some(s) = p.selected.as_mut() {
                    s.typed = None;
                }
            }
            Msg::DeleteMeeting(name) => {
                p.confirm_delete_meeting = None;
                return self.relay_do(Section::List, move |r| {
                    r.delete_meeting(&name)
                        .map(|()| String::new())
                        .map_err(|e| format!("{e:#}"))
                });
            }
            Msg::AutoStart(on) => return self.save_switch(|c| c.auto_start = on),
            Msg::Announce(on) => return self.save_switch(|c| c.announce = on),
            Msg::KeepAudio(on) => return self.save_switch(|c| c.keep_audio = on),
            Msg::Compress(on) => return self.save_switch(|c| c.compress_audio = on),
            Msg::Language(Choice(v, _)) => (p.draft.language, p.draft_dirty) = (v.into(), true),
            Msg::Model(Choice(v, _)) => (p.draft.model, p.draft_dirty) = (v.into(), true),
            Msg::TitleProvider(TitleChoice(v)) => {
                if v != p.draft.title_provider {
                    // Another provider's model name would only fail, and its command run wrongly.
                    p.draft.title_model.clear();
                    p.draft.title_command.clear();
                }
                (p.draft.title_provider, p.draft_dirty) = (v, true);
            }
            Msg::TitleModel(v) => (p.draft.title_model, p.draft_dirty) = (v, true),
            Msg::TitleCommand(v) => (p.draft.title_command, p.draft_dirty) = (v, true),
            Msg::TitleUrl(v) => (p.draft.title_url, p.draft_dirty) = (v, true),
            Msg::TitleKey(v) => (p.draft.title_key, p.draft_dirty) = (v, true),
            Msg::NameMeeting(name) => {
                return self.relay_do(Section::List, move |r| {
                    r.title_meeting(&name)
                        .map(|()| String::new())
                        .map_err(|e| format!("{e:#}"))
                });
            }
            Msg::Settle(v)
            | Msg::Alone(v)
            | Msg::Quiet(v)
            | Msg::MinSpeech(v)
            | Msg::AudioDays(v)
                if v.chars().any(|c| !c.is_ascii_digit()) => {}
            Msg::Settle(v) => (p.draft.settle, p.draft_dirty) = (v, true),
            Msg::Alone(v) => (p.draft.alone, p.draft_dirty) = (v, true),
            Msg::Quiet(v) => (p.draft.quiet, p.draft_dirty) = (v, true),
            Msg::MinSpeech(v) => (p.draft.min_speech, p.draft_dirty) = (v, true),
            Msg::AudioDays(v) => (p.draft.audio_days, p.draft_dirty) = (v, true),
            Msg::SaveMeetings => {
                let Some(m) = p.snapshot.as_ref().and_then(|s| s.meetings.as_ref()) else {
                    return Task::none();
                };
                match p.draft.apply(&m.config) {
                    Ok(c) => {
                        // A switch pressed before the next snapshot saves over this.
                        if let Some(m) = p.snapshot.as_mut().and_then(|s| s.meetings.as_mut()) {
                            m.config = c.clone();
                        }
                        return self.save_meetings(c, Section::Draft);
                    }
                    Err(what) => p.meetings_note = Some((format!("Check {what}."), true)),
                }
            }
            Msg::DiscardMeetings => {
                if let Some(m) = p.snapshot.as_ref().and_then(|s| s.meetings.as_ref()) {
                    p.draft = MeetingsDraft::of(&m.config);
                }
                p.draft_dirty = false;
                p.meetings_note = None;
            }
            Msg::ChooseFolder => {
                let start = p
                    .snapshot
                    .as_ref()
                    .and_then(|s| s.meetings.as_ref())
                    .map_or_else(|| MeetingsConfig::default().folder(), |m| m.config.folder());
                return Task::perform(
                    async move {
                        kumo_relay::folder_picker::choose_folder(&start)
                            .await
                            .map(|f| f.map(|f| f.display().to_string()))
                            .map_err(|e| format!("{e:#}"))
                    },
                    |r| Msg::FolderChosen(r).into(),
                );
            }
            Msg::FolderChosen(Ok(None)) => {}
            Msg::FolderChosen(Ok(Some(folder))) => {
                return self.save_switch(|c| c.folder = Some(folder.into()));
            }
            Msg::FolderChosen(Err(e)) => p.meetings_note = Some((e, true)),
            Msg::DefaultFolder => return self.save_switch(|c| c.folder = None),
            Msg::OpenFolder => {
                return self.relay_open(Section::List, |r| {
                    r.open_meetings_folder()
                        .map(|()| String::new())
                        .map_err(|e| format!("{e:#}"))
                });
            }
            Msg::OpenMeeting(name, folder) => {
                return self.relay_open(Section::List, move |r| {
                    r.open_meeting(&name, folder)
                        .map(|()| String::new())
                        .map_err(|e| format!("{e:#}"))
                });
            }
            Msg::TranscribeRest => {
                return self.relay_do(Section::List, |r| {
                    r.transcribe_pending_meetings()
                        .map(|()| String::new())
                        .map_err(|e| format!("{e:#}"))
                });
            }
            Msg::Agents(on) => {
                if let Some(s) = p.snapshot.as_mut() {
                    s.agents_on = on;
                }
                return self.relay_do(Section::Agents, move |r| {
                    r.set_agents(on)
                        .map(|()| String::new())
                        .map_err(|e| format!("cannot save the agents setting: {e}"))
                });
            }
            Msg::NoteOn(on) => {
                if let Some(s) = p.snapshot.as_mut() {
                    s.ai_note.enabled = on;
                }
                // The text goes with it: as typed, so it is saved too.
                return self.save_note(Section::Note, None);
            }
            Msg::NoteText(t) => {
                p.note_text = t;
                p.note_text_dirty = true;
            }
            Msg::SaveNoteText => return self.save_note(Section::Note, None),
            Msg::DefaultNoteText => {
                p.note_text = kumo_core::desktop::DEFAULT_AI_NOTE.to_string();
                return self.save_note(Section::Note, None);
            }
            Msg::Query(search, q) => {
                match search {
                    Search::Note => p.note_query = q.clone(),
                    Search::Rule => p.rule.query = q.clone(),
                }
                return self.search(search, q);
            }
            Msg::Found(search, q, found) => match search {
                Search::Note if p.note_query == q => p.note_found = found,
                Search::Rule if p.rule.query == q => p.rule_found = found,
                _ => {}
            },
            Msg::Exclude(_) | Msg::Unexclude(_) => {
                let Some(s) = p.snapshot.as_mut() else {
                    return Task::none();
                };
                let list = &mut s.ai_note.exclude;
                match msg {
                    Msg::Exclude(who) if !list.iter().any(|w| w.user_id == who.user_id) => {
                        list.push(who);
                    }
                    Msg::Unexclude(id) => list.retain(|w| w.user_id != id),
                    _ => {}
                }
                let list = list.clone();
                p.note_query.clear();
                p.note_found.clear();
                return self.save_note(Section::Agents, Some(list));
            }
            Msg::RemoteOs(os) => p.remote_os = os,
            Msg::RemoteCodex(on) => p.remote_codex = on,
            Msg::RuleLabel(l) => p.rule.label = l,
            Msg::RuleKind(k, on) => {
                p.rule.kinds.retain(|x| *x != k);
                if on {
                    p.rule.kinds.push(k);
                }
            }
            Msg::RulePerson(who) => {
                if !p.rule.people.iter().any(|w| w.user_id == who.user_id) {
                    p.rule.people.push(who);
                }
                p.rule.query.clear();
                p.rule_found.clear();
            }
            Msg::RuleUnperson(id) => p.rule.people.retain(|w| w.user_id != id),
            Msg::RulePlace(place) => {
                if !p.rule.places.contains(&place) {
                    p.rule.places.push(place);
                }
            }
            Msg::RuleUnplace(place) => p.rule.places.retain(|x| *x != place),
            Msg::AddRule => {
                let Some(s) = p.snapshot.as_ref().filter(|_| !p.adding_rule) else {
                    return Task::none();
                };
                p.adding_rule = true;
                let d = &p.rule;
                let mut rules = s.watch.clone();
                rules.rules.push(WatchRule {
                    label: d.label.trim().to_string(),
                    kinds: EventKind::ALL
                        .into_iter()
                        .filter(|k| d.kinds.contains(k))
                        .collect(),
                    people: d.people.clone(),
                    places: d.places.iter().map(|c| c.place.clone()).collect(),
                });
                return self.save_rules(Section::AddRule, rules);
            }
            Msg::RemoveRule(rule) => {
                let Some(s) = p.snapshot.as_ref() else {
                    return Task::none();
                };
                let mut rules = s.watch.clone();
                if let Some(i) = rules.rules.iter().position(|r| *r == rule) {
                    rules.rules.remove(i);
                }
                return self.save_rules(Section::Watch, rules);
            }
            Msg::LogDays(v) | Msg::LogMb(v) if v.chars().any(|c| !c.is_ascii_digit()) => {}
            Msg::LogDays(v) => (p.log_days, p.logs_dirty) = (v, true),
            Msg::LogMb(v) => (p.log_mb, p.logs_dirty) = (v, true),
            Msg::SaveLogs => {
                let days = p
                    .log_days
                    .parse::<u64>()
                    .ok()
                    .filter(|d| (1..=365).contains(d));
                let mb = p
                    .log_mb
                    .parse::<u64>()
                    .ok()
                    .filter(|m| (1..=1000).contains(m));
                let (Some(keep_days), Some(max_mb)) = (days, mb) else {
                    p.storage_note = Some((
                        "Keep the log 1 to 365 days, at most 1 to 1000 MB.".into(),
                        true,
                    ));
                    return Task::none();
                };
                return self.relay_do(Section::Logs, move |r| {
                    r.set_logs_config(LogsConfig { keep_days, max_mb })
                        .map(|()| "Saved. Applies within 10 minutes.".into())
                        .map_err(|e| format!("{e:#}"))
                });
            }
            Msg::ConfirmDeleteAudio(on) => p.confirm_delete_audio = on,
            Msg::DeleteAudio => {
                p.confirm_delete_audio = false;
                // The folder shown: the Relay refuses if the setting changed since.
                let (Some(relay), Some(folder)) = (
                    relay,
                    p.snapshot
                        .as_ref()
                        .and_then(|s| s.sizes.audio_folder.clone()),
                ) else {
                    return Task::none();
                };
                p.edits += 1;
                p.pending += 1;
                return Task::perform(
                    async move {
                        relay
                            .delete_meeting_audio(folder.into())
                            .await
                            .map(|n| {
                                format!(
                                    "Deleted the audio of {n} meeting{}",
                                    if n == 1 { "" } else { "s" }
                                )
                            })
                            .map_err(|e| format!("{e:#}"))
                    },
                    |r| Msg::Done(Section::Storage, r).into(),
                );
            }
            Msg::ReportTitle(t) => p.report_title = t.chars().take(REPORT_TITLE).collect(),
            Msg::ReportBody(action) => p.report_body.perform(action),
            Msg::ReportInclude(on) => {
                p.report_include = on;
                p.report_log = None;
                p.log_reads += 1;
                if on {
                    let Some(relay) = relay else {
                        return Task::none();
                    };
                    let read = p.log_reads;
                    return Task::perform(async move { relay.redacted_log().await }, move |log| {
                        Msg::ReportLog(read, log).into()
                    });
                }
            }
            Msg::ReportLog(read, log) => {
                if read == p.log_reads && p.report_include {
                    p.report_log = Some(log);
                }
            }
            Msg::Report => {
                let title = p.report_title.clone();
                let body = p.report_body.text();
                // Exactly what was shown, and only with the switch on.
                let log = if p.report_include {
                    p.report_log.clone().unwrap_or_default()
                } else {
                    String::new()
                };
                if title.len() + body.len() > REPORT_TEXT {
                    p.report_note = Some(("The description is too long.".into(), true));
                    return Task::none();
                }
                if log.len() > REPORT_LOG {
                    p.report_note = Some(("The log is too long.".into(), true));
                    return Task::none();
                }
                return self.relay_open(Section::Report, move |_| {
                    kumo_relay::open_problem_report(&title, &body, &log)
                        .map(|()| {
                            "GitHub opened in the browser: add screenshots there and press Submit."
                                .into()
                        })
                        .map_err(|e| format!("{e:#}"))
                });
            }
            Msg::Opened(section, r) => match section {
                Section::Report => p.report_note = note(r),
                _ => p.list_note = note(r),
            },
            Msg::Done(section, r) => {
                p.pending = p.pending.saturating_sub(1);
                if section == Section::AddRule {
                    p.adding_rule = false;
                }
                if r.is_ok() {
                    match section {
                        Section::Draft => p.draft_dirty = false,
                        Section::MeetingNote => p.meeting_note.clear(),
                        Section::Note => p.note_text_dirty = false,
                        Section::AddRule => {
                            p.rule = RuleDraft::default();
                            p.rule_found.clear();
                        }
                        Section::Logs => p.logs_dirty = false,
                        Section::Rename => p.saving_name = None,
                        _ => {}
                    }
                }
                if section == Section::Rename
                    && r.is_err()
                    && let Some(failed) = p.saving_name.take()
                    && !p.unsaved_name()
                {
                    p.selected = Some(failed);
                }
                let n = note(r);
                match section {
                    Section::Module => p.module_note = n,
                    Section::Meetings | Section::Draft | Section::MeetingNote => {
                        p.meetings_note = n
                    }
                    Section::List | Section::Rename => p.list_note = n,
                    Section::Agents | Section::Note => p.agents_note = n,
                    Section::Watch | Section::AddRule => p.watch_note = n,
                    Section::Storage | Section::Logs => p.storage_note = n,
                    Section::Report => p.report_note = n,
                }
                // Sizes and the audio folder are read again too: the change may move them.
                p.polls = 0;
                // A poll that started while the action ran may predate its effect.
                p.edits += 1;
                return self.relay_poll();
            }
        }
        Task::none()
    }
}

/// The Relay's pages as a screenshot shows them, with nothing read from a Relay.
pub fn demo() -> RelayPane {
    use kumo_meetings::{Activity, MeetingState, ModuleState};
    use kumo_relay::mcp_setup::{AgentSetup, RemoteSetup, SaveCommands};
    let config: kumo_relay::Config = serde_json::from_value(serde_json::json!({
        "listen": "0.0.0.0:8787", "secret": "demo-secret", "space": "demo"
    }))
    .expect("a demo config");
    let addresses = [
        kumo_relay::network::PairAddress {
            label: "Tailscale",
            url: "http://100.64.0.7:8787".into(),
        },
        kumo_relay::network::PairAddress {
            label: "Same Wi-Fi",
            url: "http://192.168.1.20:8787".into(),
        },
    ];
    let codes = kumo_relay::pair_page::codes_for(&config, &addresses)
        .into_iter()
        .map(|c| PairCode {
            label: c.label,
            url: c.url,
            link: c.link,
            qr: svg::Handle::from_memory(c.svg.into_bytes()),
        })
        .collect();
    let now = kumo_core::platform::now_ms() as i64;
    let meeting =
        |name: &str, ago_min: i64, len_min: i64, state: MeetingState, done: bool| MeetingEntry {
            name: name.into(),
            title: done.then(|| "Sprint planning and the release date".into()),
            label: None,
            naming: false,
            dir: std::path::PathBuf::from("/tmp").join(name),
            started_ms: now - ago_min * 60_000,
            ended_ms: now - ago_min * 60_000 + len_min * 60_000,
            zones: vec!["Front End".into()],
            people: vec!["Amy".into(), "Bob".into()],
            state,
            transcript: done.then(|| std::path::PathBuf::from("/tmp/t.md")),
            percent: None,
            can_continue: done,
        };
    let config_m = MeetingsConfig::default();
    let status = MeetingsStatus {
        activity: Activity::Listening,
        module: ModuleState::Ready {
            version: "1.2.0".into(),
        },
        ..MeetingsStatus::default()
    };
    let snapshot = Snapshot {
        codes,
        addresses: 2,
        phone_seen: true,
        phones: 1,
        meetings: Some(Meetings {
            recording: false,
            paused: false,
            transcription_paused: false,
            summary: status.summary(now),
            folder: config_m.folder().display().to_string(),
            status,
            config: config_m.clone(),
        }),
        list: vec![
            meeting("review", 30, 41, MeetingState::NotTranscribed, false),
            MeetingEntry {
                label: Some("Weekly sync with design".into()),
                ..meeting("standup", 90, 14, MeetingState::Done, true)
            },
        ],
        agents_on: true,
        ai_note: AiNote {
            enabled: true,
            text: kumo_core::desktop::DEFAULT_AI_NOTE.into(),
            exclude: vec![Who {
                user_id: "u1".into(),
                name: "Amy".into(),
            }],
        },
        outdated: None,
        watch: WatchRules {
            rules: vec![WatchRule {
                label: "Amy writes".into(),
                kinds: vec![EventKind::Message],
                people: vec![Who {
                    user_id: "u1".into(),
                    name: "Amy".into(),
                }],
                places: vec![],
            }],
        },
        places: vec![],
        logs: LogsConfig::default(),
        sizes: Sizes {
            log_bytes: 3_400_000,
            audio: Some(AudioUsage {
                bytes: 210_000_000,
                meetings: 2,
            }),
            audio_folder: Some("/tmp".into()),
        },
    };
    let agent = |agent: &'static str, added: bool| AgentSetup {
        agent,
        added,
        runs: added.then(|| "/Applications/Better Kumo Desktop.app/Contents/MacOS/kumo-mcp".into()),
        how: added.then_some("command"),
        add: format!(
            "{} mcp add kumo -- /Applications/Better Kumo Desktop.app/Contents/MacOS/kumo-mcp",
            agent.to_lowercase()
        ),
        again: None,
        remove: String::new(),
    };
    let mcp = McpSetup {
        platform: "macos",
        binary: "/Applications/Better Kumo Desktop.app/Contents/MacOS/kumo-mcp".into(),
        watch: String::new(),
        agents: vec![agent("Claude Code", true), agent("Codex", false)],
        remote: RemoteSetup {
            network: Some("Tailscale"),
            serve: "kumo-mcp serve-http --listen 100.64.0.7:8788".into(),
            token: "kumo-mcp token".into(),
            rotate: "kumo-mcp token --new".into(),
            url: "http://100.64.0.7:8788/mcp".into(),
            claude: "claude mcp add --transport http kumo http://100.64.0.7:8788/mcp --header \"Authorization: Bearer <token>\"".into(),
            codex: "codex mcp add kumo --url http://100.64.0.7:8788/mcp".into(),
            save: SaveCommands {
                macos: "kumo-mcp save-remote http://100.64.0.7:8788".into(),
                windows: "kumo-mcp.exe save-remote http://100.64.0.7:8788".into(),
                linux: "kumo-mcp save-remote http://100.64.0.7:8788".into(),
                linux_install: "curl -fsSL … | sh".into(),
            },
            serving: false,
            listen: None,
        },
    };
    let draft = MeetingsDraft::of(&config_m);
    RelayPane {
        tab: Tab::Relay,
        log_days: snapshot.logs.keep_days.to_string(),
        log_mb: snapshot.logs.max_mb.to_string(),
        note_text: snapshot.ai_note.text.clone(),
        snapshot: Some(snapshot),
        mcp: Some(Arc::new(mcp)),
        local_mcp: Some(crate::local_mcp::Status {
            managed: true,
            keep_running: false,
            remote_listen: None,
            server: Some(kumo_core::desktop::LocalMcpServer {
                pid: 1,
                version: env!("CARGO_PKG_VERSION").into(),
                listen: kumo_core::desktop::LOCAL_MCP_LISTEN.into(),
                with_app: true,
                started: 0,
                exe: Default::default(),
                remote_listen: None,
            }),
            error: None,
        }),
        draft,
        pairing: Pairing::Shown,
        demo: true,
        ..RelayPane::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_changed_only_when_it_differs_from_the_shown_one() {
        let m = MeetingEntry {
            name: "m".into(),
            title: Some("Sprint planning".into()),
            label: None,
            dir: Default::default(),
            started_ms: 0,
            ended_ms: 0,
            zones: vec![],
            people: vec![],
            state: kumo_meetings::MeetingState::Done,
            transcript: None,
            naming: false,
            percent: None,
            can_continue: false,
        };
        assert_eq!(shown_name(&m), "Sprint planning");
        assert!(!name_changed(&m, " Sprint  planning "));
        assert!(name_changed(&m, "Release plan"));
        assert!(!name_changed(&m, ""), "no name of yours to take away");
        let named = MeetingEntry {
            label: Some("Release plan".into()),
            ..m
        };
        assert_eq!(shown_name(&named), "Release plan");
        assert!(!name_changed(&named, "Release  plan "));
        assert!(name_changed(&named, ""), "takes your name away");
        assert!(
            name_changed(&named, "Sprint planning"),
            "the AI title as your name"
        );
    }

    #[test]
    fn typing_through_a_text_that_names_nothing_keeps_the_field() {
        let m = MeetingEntry {
            name: "m".into(),
            title: Some("Sprint planning".into()),
            label: None,
            dir: Default::default(),
            started_ms: 1,
            ended_ms: 0,
            zones: vec![],
            people: vec![],
            state: kumo_meetings::MeetingState::Done,
            transcript: None,
            naming: false,
            percent: None,
            can_continue: false,
        };
        let list = vec![m.clone()];
        assert_eq!(typed_name(Some(&m), "Sprint planning".into()), None);
        let mut p = RelayPane::default();
        for v in ["", "R", "Release ", "Release plan"] {
            p.selected = Some(Selected {
                started_ms: 1,
                typed: typed_name(Some(&m), v.into()),
            });
            p.follow_list(Some(&list), &list, true);
            assert_eq!(p.selected.as_ref().unwrap().typed.as_deref(), Some(v));
        }
        // Saved: the Relay now shows it as the name, and the field is no longer an edit.
        let saved = vec![MeetingEntry {
            label: Some("Release plan".into()),
            ..m.clone()
        }];
        p.follow_list(Some(&list), &saved, true);
        assert_eq!(p.selected.as_ref().unwrap().typed, None);
    }

    #[test]
    fn a_new_recording_does_not_swap_the_shown_meeting() {
        let entry = |started_ms| MeetingEntry {
            name: format!("m{started_ms}"),
            title: None,
            label: None,
            dir: Default::default(),
            started_ms,
            ended_ms: 0,
            zones: vec![],
            people: vec![],
            state: kumo_meetings::MeetingState::Done,
            transcript: None,
            naming: false,
            percent: None,
            can_continue: false,
        };
        let one = vec![entry(1)];
        let two = vec![entry(2), entry(1)];
        let mut p = RelayPane::default();
        // Not looked at: the newest is shown when Recordings opens.
        p.follow_list(None, &one, false);
        p.follow_list(Some(&one), &two, false);
        assert!(p.selected.is_none());
        // Looked at: the meeting shown stays.
        p.follow_list(Some(&two), &one, true);
        p.follow_list(Some(&one), &two, true);
        assert_eq!(p.selected.as_ref().map(|s| s.started_ms), Some(1));
    }

    #[test]
    fn the_meetings_draft_checks_its_numbers() {
        let c = MeetingsConfig::default();
        let mut d = MeetingsDraft::of(&c);
        assert_eq!(d.apply(&c).unwrap(), c);
        d.quiet = "5".into();
        assert_eq!(d.apply(&c), Err("the silence (10–3600 s)"));
        d.quiet = "60".into();
        d.audio_days = "30".into();
        assert_eq!(d.apply(&c).unwrap().audio_days, 30);
    }
}
