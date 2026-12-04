//! Settings → Phones and agents: what the bundled Relay's own Settings page did (pairing a
//! phone, meetings, their recordings, AI agents, storage, a problem report), drawn by Kumo in
//! its Settings dialog. It calls the Relay running in this process directly; the page's HTTP
//! calls were only for a browser.

use std::sync::Arc;

use iced::Task;
use iced::widget::{svg, text_editor};
use kumo_core::desktop::AiNote;
use kumo_core::events::{EventKind, Place, WatchRule, WatchRules, Who};
use kumo_meetings::{AudioUsage, MeetingEntry, MeetingsConfig, MeetingsStatus};
use kumo_relay::Relay;
use kumo_relay::diagnostics::LogsConfig;
use kumo_relay::mcp_setup::McpSetup;

use crate::app::{App, Message};

/// The Settings dialog's tabs.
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

#[derive(Debug, Clone)]
pub struct PairCode {
    pub label: &'static str,
    pub url: String,
    pub link: String,
    pub qr: svg::Handle,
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
    pub places: Vec<Place>,
    pub logs: LogsConfig,
    pub log_bytes: u64,
    pub audio: Option<AudioUsage>,
    pub audio_folder: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Meetings {
    pub recording: bool,
    pub summary: String,
    pub status: MeetingsStatus,
    pub config: MeetingsConfig,
    pub folder: String,
}

/// The meetings settings being edited: numbers as typed.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MeetingsDraft {
    pub settle: String,
    pub alone: String,
    pub quiet: String,
    pub min_speech: String,
    pub audio_days: String,
}

impl MeetingsDraft {
    fn of(c: &MeetingsConfig) -> Self {
        Self {
            settle: c.settle_seconds.to_string(),
            alone: c.alone_stop_seconds.to_string(),
            quiet: c.quiet_stop_seconds.to_string(),
            min_speech: c.min_speech_seconds.to_string(),
            audio_days: c.audio_days.to_string(),
        }
    }

    /// The config with these numbers, or which one is not a number in range.
    pub fn apply(&self, c: &MeetingsConfig) -> Result<MeetingsConfig, &'static str> {
        let num = |s: &str, lo: u64, hi: u64, what: &'static str| {
            s.trim()
                .parse::<u64>()
                .ok()
                .filter(|n| (lo..=hi).contains(n))
                .ok_or(what)
        };
        let mut c = c.clone();
        c.settle_seconds = num(&self.settle, 0, 600, "the wait before recording")?;
        c.alone_stop_seconds = num(&self.alone, 0, 600, "the time alone")?;
        c.quiet_stop_seconds = num(&self.quiet, 10, 3600, "the silence")?;
        c.min_speech_seconds = num(&self.min_speech, 0, 600, "the least speech")?;
        c.audio_days = num(&self.audio_days, 0, 3650, "the days to keep audio")?;
        Ok(c)
    }
}

/// A watch rule being made.
#[derive(Debug, Clone, Default)]
pub struct RuleDraft {
    pub label: String,
    pub kinds: Vec<EventKind>,
    pub people: Vec<Who>,
    pub places: Vec<Place>,
    pub query: String,
}

#[derive(Default)]
pub struct RelayPane {
    pub tab: Tab,
    pub snapshot: Option<Snapshot>,
    pub mcp: Option<Arc<McpSetup>>,
    pub load_error: Option<String>,
    /// Pairing was asked for in this run of the dialog (the Relay goes onto the network).
    pub pairing_opened: bool,
    pub draft: MeetingsDraft,
    /// The draft is ahead of the saved settings.
    pub draft_dirty: bool,
    pub module_note: Note,
    pub meetings_note: Note,
    pub list_note: Note,
    pub confirm_remove: bool,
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
    pub storage_note: Note,
    pub report_title: String,
    pub report_body: text_editor::Content,
    pub report_include: bool,
    pub report_log: Option<String>,
    pub report_note: Note,
    /// The relay the shown state came from: another run starts afresh.
    relay: Option<usize>,
    /// Made-up state for screenshots (`KUMO_DEMO_SHOW=relay`): nothing is read.
    demo: bool,
}

impl std::fmt::Debug for RelayPane {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RelayPane").field("tab", &self.tab).finish()
    }
}

#[derive(Debug, Clone)]
pub enum Msg {
    Tab(Tab),
    Poll,
    Loaded(Result<Box<Snapshot>, String>),
    McpLoaded(Arc<McpSetup>),
    StartPairing,
    Paired,
    Copy(String),
    // Meetings
    InstallModule,
    RemoveModule,
    ConfirmRemove(bool),
    Record,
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
    SaveMeetings,
    DiscardMeetings,
    ChooseFolder,
    FolderChosen(Result<Option<String>, String>),
    OpenFolder,
    OpenMeeting(String, bool),
    TranscribeRest,
    // AI agents
    Agents(bool),
    NoteOn(bool),
    NoteText(String),
    SaveNoteText,
    DefaultNoteText,
    NoteQuery(String),
    Exclude(Who),
    Unexclude(usize),
    RemoteOs(Os),
    RemoteCodex(bool),
    RuleLabel(String),
    RuleKind(EventKind, bool),
    RuleQuery(String),
    RulePerson(Who),
    RuleUnperson(usize),
    RulePlace(PlaceChoice),
    RuleUnplace(usize),
    AddRule,
    RemoveRule(usize),
    // Storage
    LogDays(String),
    LogMb(String),
    SaveLogs,
    DeleteAudio,
    // Report
    ReportTitle(String),
    ReportBody(text_editor::Action),
    ReportInclude(bool),
    ReportLog(String),
    Report,
    /// A section's action finished: refresh and show its note.
    Done(Section, Result<String, String>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Section {
    Module,
    Meetings,
    List,
    Agents,
    Watch,
    Storage,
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

/// A floor or room for a watch rule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaceChoice(pub Place);

impl std::fmt::Display for PlaceChoice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(if self.0.name.is_empty() {
            &self.0.id
        } else {
            &self.0.name
        })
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

pub fn describe(rule: &WatchRule) -> String {
    let named = |w: &Who| {
        if w.name.is_empty() {
            w.user_id.clone()
        } else {
            w.name.clone()
        }
    };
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
            rule.people.iter().map(named).collect::<Vec<_>>().join(", ")
        )
    };
    let mut parts = vec![what, who];
    if !rule.places.is_empty() {
        parts.push(format!(
            "in {}",
            rule.places
                .iter()
                .map(|p| PlaceChoice(p.clone()).to_string())
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    parts.join(" · ")
}

impl From<Msg> for Message {
    fn from(m: Msg) -> Self {
        Message::RelayPane(Box::new(m))
    }
}

fn snapshot(relay: &Arc<Relay>, old: Option<Vec<PairCode>>) -> Snapshot {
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
    let status = relay.meetings();
    let config = relay.meetings_config();
    let meetings = status.zip(config.clone()).map(|(status, config)| Meetings {
        recording: relay.meeting_recording(),
        summary: status.summary(kumo_core::platform::now_ms() as i64),
        folder: config.folder().display().to_string(),
        status,
        config,
    });
    let places = relay.places();
    let log = kumo_relay::diagnostics::log_path();
    Snapshot {
        codes,
        addresses: port.map_or(0, |p| kumo_relay::network::pair_addresses(p).len()),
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
        places: places.floors.into_iter().chain(places.rooms).collect(),
        logs: relay.logs_config(),
        log_bytes: kumo_relay::diagnostics::log_bytes(&log),
        audio: relay.meeting_audio_usage(),
        audio_folder: config.map(|c| c.folder().display().to_string()),
    }
}

fn note(r: Result<String, String>) -> Note {
    Some(match r {
        Ok(s) => (s, false),
        Err(e) => (e, true),
    })
    .filter(|(s, _)| !s.is_empty())
}

impl App {
    fn relay(&self) -> Option<Arc<Relay>> {
        self.backend.bundled.relay()
    }

    /// Runs `work` on the Relay off the UI thread, then refreshes with its note in `section`.
    fn relay_do<F>(&self, section: Section, work: F) -> Task<Message>
    where
        F: FnOnce(Arc<Relay>) -> Result<String, String> + Send + 'static,
    {
        let Some(relay) = self.relay() else {
            return Task::none();
        };
        Task::perform(
            async move {
                tokio::task::spawn_blocking(move || work(relay))
                    .await
                    .unwrap_or_else(|e| Err(e.to_string()))
            },
            move |r| Msg::Done(section, r).into(),
        )
    }

    pub fn relay_poll(&self) -> Task<Message> {
        let Some(relay) = self.relay() else {
            return Task::done(Msg::Loaded(Err(crate::bundled::NOT_RUNNING.into())).into());
        };
        let old = self.relay_pane.snapshot.as_ref().map(|s| s.codes.clone());
        Task::perform(
            async move {
                tokio::task::spawn_blocking(move || Box::new(snapshot(&relay, old)))
                    .await
                    .map_err(|e| e.to_string())
            },
            |r| Msg::Loaded(r).into(),
        )
    }

    fn relay_mcp(&self) -> Task<Message> {
        Task::perform(
            async {
                tokio::task::spawn_blocking(|| {
                    let mut setup = kumo_relay::mcp_setup::current();
                    kumo_relay::mcp_setup::probe(&mut setup.remote);
                    setup
                })
                .await
                .unwrap_or_else(|_| kumo_relay::mcp_setup::current())
            },
            |s| Msg::McpLoaded(Arc::new(s)).into(),
        )
    }

    fn save_meetings(&self, config: MeetingsConfig, section: Section) -> Task<Message> {
        self.relay_do(section, move |r| {
            r.set_meetings_config(config)
                .map(|()| "Saved".into())
                .map_err(|e| format!("{e:#}"))
        })
    }

    fn save_note(&self, enabled: bool, text: String, exclude: Option<Vec<Who>>) -> Task<Message> {
        self.relay_do(Section::Agents, move |r| {
            let note = AiNote {
                enabled,
                text,
                exclude: Vec::new(),
            };
            r.set_ai_note(note, exclude)
                .map(|_| String::new())
                .map_err(|e| format!("cannot save the AI note: {e}"))
        })
    }

    fn save_rules(&self, rules: WatchRules) -> Task<Message> {
        self.relay_do(Section::Watch, move |r| {
            r.set_watch_rules(&rules)
                .map(|_| String::new())
                .map_err(|e| format!("cannot save the watch rules: {e}"))
        })
    }

    pub fn on_relay_pane(&mut self, msg: Msg) -> Task<Message> {
        let relay = self.relay();
        let p = &mut self.relay_pane;
        match msg {
            Msg::Poll | Msg::Tab(_) if p.demo => {
                if let Msg::Tab(tab) = msg {
                    p.tab = tab;
                }
            }
            Msg::Tab(tab) => {
                p.tab = tab;
                if tab == Tab::Relay {
                    p.copied = None;
                    return Task::batch([self.relay_poll(), self.relay_mcp()]);
                }
            }
            Msg::Poll => return self.relay_poll(),
            Msg::Loaded(Err(e)) => {
                p.snapshot = None;
                p.load_error = Some(e);
            }
            Msg::Loaded(Ok(s)) => {
                let run = relay.clone().map(|r| Arc::as_ptr(&r) as usize);
                if run != p.relay {
                    // Another Relay (another space or account): nothing typed carries over.
                    let tab = p.tab;
                    *p = RelayPane {
                        tab,
                        relay: run,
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
                if p.log_days.is_empty() {
                    p.log_days = s.logs.keep_days.to_string();
                    p.log_mb = s.logs.max_mb.to_string();
                }
                p.snapshot = Some(*s);
            }
            Msg::McpLoaded(setup) => p.mcp = Some(setup),
            Msg::StartPairing => {
                let Some(relay) = relay.clone() else {
                    return Task::none();
                };
                p.pairing_opened = true;
                return Task::perform(
                    async move {
                        if let Some(config) = relay.config().cloned() {
                            relay.open_for_pairing(&config).await;
                        }
                    },
                    |()| Msg::Paired.into(),
                );
            }
            Msg::Paired => return self.relay_poll(),
            Msg::Copy(text) => {
                p.copied = Some(text.clone());
                return iced::clipboard::write(text);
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
                let Some(relay) = relay.clone() else {
                    return Task::none();
                };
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
                    .is_some_and(|m| m.recording);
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
            Msg::AutoStart(_)
            | Msg::Announce(_)
            | Msg::KeepAudio(_)
            | Msg::Compress(_)
            | Msg::Language(_)
            | Msg::Model(_) => {
                // A switch saves only itself over the saved settings, so numbers still being
                // typed are not applied with it.
                let Some(mut c) = p
                    .snapshot
                    .as_ref()
                    .and_then(|s| s.meetings.as_ref())
                    .map(|m| m.config.clone())
                else {
                    return Task::none();
                };
                match msg {
                    Msg::AutoStart(on) => c.auto_start = on,
                    Msg::Announce(on) => c.announce = on,
                    Msg::KeepAudio(on) => c.keep_audio = on,
                    Msg::Compress(on) => c.compress_audio = on,
                    Msg::Language(Choice(v, _)) => c.language = v.into(),
                    Msg::Model(Choice(v, _)) => c.model = v.into(),
                    _ => {}
                }
                if let Some(m) = p.snapshot.as_mut().and_then(|s| s.meetings.as_mut()) {
                    m.config = c.clone();
                }
                return self.save_meetings(c, Section::Meetings);
            }
            Msg::Settle(v) | Msg::Alone(v) | Msg::Quiet(v) | Msg::MinSpeech(v)
                if v.chars().any(|c| !c.is_ascii_digit()) => {}
            Msg::Settle(v) => (p.draft.settle, p.draft_dirty) = (v, true),
            Msg::Alone(v) => (p.draft.alone, p.draft_dirty) = (v, true),
            Msg::Quiet(v) => (p.draft.quiet, p.draft_dirty) = (v, true),
            Msg::MinSpeech(v) => (p.draft.min_speech, p.draft_dirty) = (v, true),
            Msg::AudioDays(v) if v.chars().all(|c| c.is_ascii_digit()) => {
                (p.draft.audio_days, p.draft_dirty) = (v, true);
            }
            Msg::AudioDays(_) => {}
            Msg::SaveMeetings => {
                let Some(m) = p.snapshot.as_ref().and_then(|s| s.meetings.as_ref()) else {
                    return Task::none();
                };
                match p.draft.apply(&m.config) {
                    Ok(c) => {
                        p.draft_dirty = false;
                        return self.save_meetings(c, Section::Meetings);
                    }
                    Err(what) => {
                        p.meetings_note = Some((format!("Check {what}."), true));
                    }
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
                if let Some(mut c) = p
                    .snapshot
                    .as_ref()
                    .and_then(|s| s.meetings.as_ref())
                    .map(|m| m.config.clone())
                {
                    c.folder = Some(folder.into());
                    return self.save_meetings(c, Section::Meetings);
                }
            }
            Msg::FolderChosen(Err(e)) => p.meetings_note = Some((e, true)),
            Msg::OpenFolder => {
                return self.relay_do(Section::List, |r| {
                    let folder = r
                        .meetings_folder()
                        .ok_or("meetings need Kumo's calls".to_string())?;
                    std::fs::create_dir_all(&folder)
                        .map_err(|e| format!("cannot create {}: {e}", folder.display()))?;
                    if !folder.is_dir() {
                        return Err(format!("{} is not a folder", folder.display()));
                    }
                    open::that_detached(&folder)
                        .map(|()| String::new())
                        .map_err(|e| format!("cannot open {}: {e}", folder.display()))
                });
            }
            Msg::OpenMeeting(name, folder) => {
                return self.relay_do(Section::List, move |r| {
                    let m = r
                        .meeting_list()
                        .map_err(|e| format!("{e:#}"))?
                        .into_iter()
                        .find(|m| m.name == name)
                        .ok_or(format!("no meeting named \u{201c}{name}\u{201d}"))?;
                    let path = match m.transcript {
                        Some(t) if !folder => t,
                        _ => m.dir,
                    };
                    open::that_detached(&path)
                        .map(|()| String::new())
                        .map_err(|e| format!("cannot open {}: {e}", path.display()))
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
                let text = p.note_text.clone();
                if let Some(s) = p.snapshot.as_mut() {
                    s.ai_note.enabled = on;
                }
                p.note_text_dirty = false;
                return self.save_note(on, text, None);
            }
            Msg::NoteText(t) => {
                p.note_text = t;
                p.note_text_dirty = true;
            }
            Msg::SaveNoteText | Msg::DefaultNoteText => {
                if matches!(msg, Msg::DefaultNoteText) {
                    p.note_text = kumo_core::desktop::DEFAULT_AI_NOTE.to_string();
                }
                p.note_text_dirty = false;
                let on = p.snapshot.as_ref().is_some_and(|s| s.ai_note.enabled);
                let text = p.note_text.clone();
                return self.save_note(on, text, None);
            }
            Msg::NoteQuery(q) => {
                p.note_found = match relay.clone() {
                    Some(r) if q.trim().len() >= 2 => r.find_people(&q),
                    _ => Vec::new(),
                };
                p.note_query = q;
            }
            Msg::Exclude(_) | Msg::Unexclude(_) => {
                let Some(s) = p.snapshot.as_mut() else {
                    return Task::none();
                };
                let mut list = s.ai_note.exclude.clone();
                match msg {
                    Msg::Exclude(who) if !list.iter().any(|w| w.user_id == who.user_id) => {
                        list.push(who);
                    }
                    Msg::Unexclude(i) if i < list.len() => {
                        list.remove(i);
                    }
                    _ => {}
                }
                s.ai_note.exclude = list.clone();
                p.note_query.clear();
                p.note_found.clear();
                let (on, text) = (s.ai_note.enabled, p.note_text.clone());
                return self.save_note(on, text, Some(list));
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
            Msg::RuleQuery(q) => {
                p.rule_found = match relay.clone() {
                    Some(r) if q.trim().len() >= 2 => r.find_people(&q),
                    _ => Vec::new(),
                };
                p.rule.query = q;
            }
            Msg::RulePerson(who) => {
                if !p.rule.people.iter().any(|w| w.user_id == who.user_id) {
                    p.rule.people.push(who);
                }
                p.rule.query.clear();
                p.rule_found.clear();
            }
            Msg::RuleUnperson(i) if i < p.rule.people.len() => {
                p.rule.people.remove(i);
            }
            Msg::RulePlace(PlaceChoice(place)) => {
                if !p.rule.places.contains(&place) {
                    p.rule.places.push(place);
                }
            }
            Msg::RuleUnplace(i) if i < p.rule.places.len() => {
                p.rule.places.remove(i);
            }
            Msg::RuleUnperson(_) | Msg::RuleUnplace(_) => {}
            Msg::AddRule => {
                let Some(s) = p.snapshot.as_ref() else {
                    return Task::none();
                };
                let mut rules = s.watch.clone();
                let d = std::mem::take(&mut p.rule);
                p.rule_found.clear();
                rules.rules.push(WatchRule {
                    label: d.label.trim().to_string(),
                    kinds: EventKind::ALL
                        .into_iter()
                        .filter(|k| d.kinds.contains(k))
                        .collect(),
                    people: d.people,
                    places: d.places,
                });
                return self.save_rules(rules);
            }
            Msg::RemoveRule(i) => {
                let Some(s) = p.snapshot.as_ref() else {
                    return Task::none();
                };
                let mut rules = s.watch.clone();
                if i < rules.rules.len() {
                    rules.rules.remove(i);
                }
                return self.save_rules(rules);
            }
            Msg::LogDays(v) if v.chars().all(|c| c.is_ascii_digit()) => p.log_days = v,
            Msg::LogMb(v) if v.chars().all(|c| c.is_ascii_digit()) => p.log_mb = v,
            Msg::LogDays(_) | Msg::LogMb(_) => {}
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
                return self.relay_do(Section::Storage, move |r| {
                    r.set_logs_config(LogsConfig { keep_days, max_mb })
                        .map(|()| "Saved".into())
                        .map_err(|e| format!("{e:#}"))
                });
            }
            Msg::DeleteAudio => {
                let (Some(relay), Some(folder)) = (
                    relay.clone(),
                    p.snapshot.as_ref().and_then(|s| s.audio_folder.clone()),
                ) else {
                    return Task::none();
                };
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
            Msg::ReportTitle(t) => p.report_title = t,
            Msg::ReportBody(action) => p.report_body.perform(action),
            Msg::ReportInclude(on) => {
                p.report_include = on;
                if on && p.report_log.is_none() {
                    let Some(relay) = relay.clone() else {
                        return Task::none();
                    };
                    return Task::perform(async move { relay.redacted_log().await }, |log| {
                        Msg::ReportLog(log).into()
                    });
                }
            }
            Msg::ReportLog(log) => p.report_log = Some(log),
            Msg::Report => {
                let title = p.report_title.clone();
                let body = p.report_body.text();
                let log = if p.report_include {
                    p.report_log.clone().unwrap_or_default()
                } else {
                    String::new()
                };
                return self.relay_do(Section::Report, move |_| {
                    kumo_relay::open_problem_report(&title, &body, &log)
                        .map(|()| {
                            "GitHub opened in the browser: add screenshots there and press Submit."
                                .into()
                        })
                        .map_err(|e| format!("{e:#}"))
                });
            }
            Msg::Done(section, r) => {
                let n = note(r);
                match section {
                    Section::Module => p.module_note = n,
                    Section::Meetings => p.meetings_note = n,
                    Section::List => p.list_note = n,
                    Section::Agents => p.agents_note = n,
                    Section::Watch => p.watch_note = n,
                    Section::Storage => p.storage_note = n,
                    Section::Report => p.report_note = n,
                }
                return self.relay_poll();
            }
        }
        Task::none()
    }
}

/// Phones and agents as a screenshot shows them, with nothing read from a Relay.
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
            dir: std::path::PathBuf::from("/tmp").join(name),
            started_ms: now - ago_min * 60_000,
            ended_ms: now - ago_min * 60_000 + len_min * 60_000,
            zones: vec!["Front End".into()],
            people: vec!["Amy".into(), "Bob".into()],
            state,
            transcript: done.then(|| std::path::PathBuf::from("/tmp/t.md")),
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
            summary: status.summary(now),
            folder: config_m.folder().display().to_string(),
            status,
            config: config_m.clone(),
        }),
        list: vec![
            meeting("standup", 90, 14, MeetingState::Done, true),
            meeting("review", 30, 41, MeetingState::NotTranscribed, false),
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
        log_bytes: 3_400_000,
        audio: Some(AudioUsage {
            bytes: 210_000_000,
            meetings: 2,
        }),
        audio_folder: Some("/tmp".into()),
    };
    let agent = |agent: &'static str, added: bool| AgentSetup {
        agent,
        added,
        runs: added.then(|| "/Applications/Kumo.app/Contents/MacOS/kumo-mcp".into()),
        how: added.then_some("command"),
        add: format!(
            "{} mcp add kumo -- /Applications/Kumo.app/Contents/MacOS/kumo-mcp",
            agent.to_lowercase()
        ),
        again: None,
        remove: String::new(),
    };
    let mcp = McpSetup {
        platform: "macos",
        binary: "/Applications/Kumo.app/Contents/MacOS/kumo-mcp".into(),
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
        draft,
        demo: true,
        ..RelayPane::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_meetings_draft_checks_its_numbers() {
        let c = MeetingsConfig::default();
        let mut d = MeetingsDraft::of(&c);
        assert_eq!(d.apply(&c).unwrap(), c);
        d.quiet = "5".into();
        assert_eq!(d.apply(&c), Err("the silence"));
        d.quiet = "60".into();
        d.audio_days = "30".into();
        assert_eq!(d.apply(&c).unwrap().audio_days, 30);
    }
}
