//! The notification center: every card, notice and notification that came for you in a space,
//! kept after the pop-up goes, newest first. Kept on this computer per account and space in
//! `notifications/<key>.json` for 30 days, at most 500; in the browser in memory only.
#![cfg_attr(target_arch = "wasm32", allow(dead_code))]

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub const KEEP_DAYS: i64 = 30;
pub const KEEP_MAX: usize = 500;
const DAY_MS: i64 = 24 * 60 * 60 * 1000;

/// What a click on an entry does: what its card or prompt did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Action {
    /// A conversation, and the thread for a reply in one.
    Chat {
        channel_url: String,
        parent_id: Option<i64>,
    },
    /// The Floor's Public or Nearby chat.
    Floor { public: bool },
    /// The direct conversation with someone (by chat user id): a nudge.
    Direct { uid: String },
    /// Someone in the office (census key): a knock, a follow request.
    Person { key: String },
    /// A finished cloud recording, in Settings → Recordings.
    Recording { id: String },
    /// A meeting reminder's "Go to Room", "Go to" or "Join Meeting".
    Meeting(Meeting),
    /// Someone asking to join: People, where they are let in.
    People,
    /// A new version: Settings → This computer → Updates.
    Updates,
    /// Nothing more to open.
    None,
}

/// [`kumo_core::calendar::MeetingTarget`], kept on disk.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "to", rename_all = "snake_case")]
pub enum Meeting {
    Zone { floor: Option<String>, zone: String },
    Floor { floor: String },
    KumospaceUrl { url: String },
    Video { url: String },
}

impl From<kumo_core::calendar::MeetingTarget> for Meeting {
    fn from(t: kumo_core::calendar::MeetingTarget) -> Self {
        use kumo_core::calendar::MeetingTarget as T;
        match t {
            T::Zone { floor, zone } => Self::Zone { floor, zone },
            T::Floor(floor) => Self::Floor { floor },
            T::KumospaceUrl(url) => Self::KumospaceUrl { url },
            T::Video(url) => Self::Video { url },
        }
    }
}

impl From<Meeting> for kumo_core::calendar::MeetingTarget {
    fn from(m: Meeting) -> Self {
        match m {
            Meeting::Zone { floor, zone } => Self::Zone { floor, zone },
            Meeting::Floor { floor } => Self::Floor(floor),
            Meeting::KumospaceUrl { url } => Self::KumospaceUrl(url),
            Meeting::Video { url } => Self::Video(url),
        }
    }
}

/// The center's buttons.
#[derive(Debug, Clone)]
pub enum Msg {
    Open(u64),
    Remove(u64),
    /// A finished recording's Download.
    Download(u64),
    MarkAllRead,
    Clear,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub id: u64,
    /// Unix time, ms.
    pub at: i64,
    pub title: String,
    #[serde(default)]
    pub body: String,
    /// Whose avatar it shows (a census key or chat user id), when someone's.
    #[serde(default)]
    pub sender_id: String,
    #[serde(default)]
    pub avatar_url: String,
    pub action: Action,
    #[serde(default)]
    pub read: bool,
}

#[derive(Debug, Default)]
pub struct Inbox {
    entries: Vec<Entry>,
    next_id: u64,
    file: Option<PathBuf>,
}

/// The file an account's notifications in a space are kept in.
pub fn file(data_dir: &Path, user_uid: &str, space_uid: &str) -> Option<PathBuf> {
    if cfg!(target_arch = "wasm32") || space_uid.is_empty() || user_uid.is_empty() {
        return None;
    }
    let key = crate::drafts::file_key(&format!("{user_uid}/{space_uid}"));
    Some(root(data_dir).join(format!("{key}.json")))
}

fn root(data_dir: &Path) -> PathBuf {
    data_dir.join("notifications")
}

/// Signing out leaves none behind, as with drafts.
pub fn remove_all(data_dir: &Path) {
    writer::send(writer::Job::Remove(root(data_dir)));
}

impl Inbox {
    pub fn load(file: Option<PathBuf>) -> Self {
        let entries: Vec<Entry> = file
            .as_deref()
            .and_then(|f| std::fs::read(f).ok())
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        let mut inbox = Self {
            next_id: entries.iter().map(|e| e.id).max().unwrap_or(0) + 1,
            entries,
            file,
        };
        inbox.prune(kumo_core::platform::now_ms() as i64);
        inbox
    }

    /// Newest first.
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    pub fn unread(&self) -> usize {
        self.entries.iter().filter(|e| !e.read).count()
    }

    pub fn get(&self, id: u64) -> Option<&Entry> {
        self.entries.iter().find(|e| e.id == id)
    }

    pub fn push(
        &mut self,
        title: impl Into<String>,
        body: impl Into<String>,
        sender_id: impl Into<String>,
        avatar_url: impl Into<String>,
        action: Action,
    ) {
        self.push_at(
            kumo_core::platform::now_ms() as i64,
            Entry {
                id: 0,
                at: 0,
                title: title.into(),
                body: body.into(),
                sender_id: sender_id.into(),
                avatar_url: avatar_url.into(),
                action,
                read: false,
            },
        );
    }

    fn push_at(&mut self, now: i64, mut entry: Entry) {
        let title = entry.title.trim();
        if title.is_empty() {
            return;
        }
        entry.title = title.to_string();
        entry.id = self.next_id;
        entry.at = now;
        self.next_id += 1;
        self.entries.insert(0, entry);
        self.prune(now);
        self.save();
    }

    /// Whether an entry with this action and body is kept already: a conversation still
    /// unread at the next start makes its card again, not a second entry.
    pub fn has(&self, action: &Action, body: &str) -> bool {
        self.entries
            .iter()
            .any(|e| e.action == *action && e.body == body)
    }

    pub fn mark_read(&mut self, id: u64) {
        self.change(|e| e.id == id);
    }

    /// Every entry `action` opens is read: its conversation was opened, its recording shown.
    pub fn mark_read_where(&mut self, opened: impl Fn(&Action) -> bool) {
        self.change(|e| opened(&e.action));
    }

    pub fn mark_all_read(&mut self) {
        self.change(|_| true);
    }

    fn change(&mut self, which: impl Fn(&Entry) -> bool) {
        let mut changed = false;
        for e in self.entries.iter_mut().filter(|e| !e.read && which(e)) {
            e.read = true;
            changed = true;
        }
        if changed {
            self.save();
        }
    }

    pub fn remove(&mut self, id: u64) {
        let before = self.entries.len();
        self.entries.retain(|e| e.id != id);
        if self.entries.len() != before {
            self.save();
        }
    }

    pub fn clear(&mut self) {
        if !self.entries.is_empty() {
            self.entries.clear();
            self.save();
        }
    }

    /// Drops what is older than [`KEEP_DAYS`] and beyond [`KEEP_MAX`].
    fn prune(&mut self, now: i64) {
        let oldest = now - KEEP_DAYS * DAY_MS;
        self.entries.retain(|e| e.at >= oldest);
        self.entries.truncate(KEEP_MAX);
    }

    fn save(&self) {
        let Some(file) = self.file.clone() else {
            return;
        };
        match serde_json::to_vec(&self.entries) {
            Ok(bytes) => writer::send(writer::Job::Save(file, bytes)),
            Err(e) => eprintln!("kumo: notifications not saved: {e}"),
        }
    }
}

/// Written by a thread of their own, in order, off the UI.
#[cfg(not(target_arch = "wasm32"))]
mod writer {
    use std::path::PathBuf;
    use std::sync::{LazyLock, Mutex, mpsc};

    pub enum Job {
        Save(PathBuf, Vec<u8>),
        Remove(PathBuf),
    }

    static QUEUE: LazyLock<Mutex<mpsc::Sender<Job>>> = LazyLock::new(|| {
        let (tx, rx) = mpsc::channel::<Job>();
        std::thread::Builder::new()
            .name("kumo-notifications".into())
            .spawn(move || {
                while let Ok(mut job) = rx.recv() {
                    // Of a burst of saves of one file, only the newest is worth writing.
                    while let Ok(next) = rx.try_recv() {
                        let same =
                            matches!((&job, &next), (Job::Save(a, _), Job::Save(b, _)) if a == b);
                        if !same {
                            run(job);
                        }
                        job = next;
                    }
                    run(job);
                }
            })
            .expect("start the notifications thread");
        Mutex::new(tx)
    });

    fn run(job: Job) {
        let done = match job {
            Job::Save(file, bytes) => save(&file, &bytes),
            Job::Remove(dir) => match std::fs::remove_dir_all(dir) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
                _ => Ok(()),
            },
        };
        if let Err(e) = done {
            eprintln!("kumo: notifications not saved: {e}");
        }
    }

    /// Through a temporary file, so a crash mid-write keeps the last whole list.
    fn save(file: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
        if let Some(dir) = file.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = file.with_extension("json.tmp");
        std::fs::write(&tmp, bytes)?;
        std::fs::rename(tmp, file)
    }

    pub fn send(job: Job) {
        if let Ok(q) = QUEUE.lock() {
            let _ = q.send(job);
        }
    }
}

#[cfg(target_arch = "wasm32")]
mod writer {
    pub enum Job {
        Save(std::path::PathBuf, Vec<u8>),
        Remove(std::path::PathBuf),
    }

    pub fn send(_: Job) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(title: &str, action: Action) -> Entry {
        Entry {
            id: 0,
            at: 0,
            title: title.into(),
            body: String::new(),
            sender_id: String::new(),
            avatar_url: String::new(),
            action,
            read: false,
        }
    }

    #[test]
    fn newest_first_and_only_a_month_and_500_kept() {
        let mut inbox = Inbox::default();
        let now = 100 * DAY_MS;
        inbox.push_at(now - 31 * DAY_MS, entry("old", Action::None));
        inbox.push_at(now - DAY_MS, entry("yesterday", Action::None));
        inbox.push_at(now, entry("now", Action::None));
        let titles: Vec<_> = inbox.entries().iter().map(|e| e.title.as_str()).collect();
        assert_eq!(titles, ["now", "yesterday"]);
        for i in 0..KEEP_MAX + 5 {
            inbox.push_at(now, entry(&format!("n{i}"), Action::None));
        }
        assert_eq!(inbox.entries().len(), KEEP_MAX);
        assert_eq!(inbox.entries()[0].title, format!("n{}", KEEP_MAX + 4));
    }

    #[test]
    fn opening_a_conversation_reads_its_entries() {
        let mut inbox = Inbox::default();
        let chat = |url: &str| Action::Chat {
            channel_url: url.into(),
            parent_id: None,
        };
        inbox.push_at(1, entry("a", chat("a")));
        inbox.push_at(2, entry("b", chat("b")));
        inbox.push_at(3, entry("a again", chat("a")));
        assert_eq!(inbox.unread(), 3);
        inbox.mark_read_where(
            |a| matches!(a, Action::Chat { channel_url, .. } if channel_url == "a"),
        );
        assert_eq!(inbox.unread(), 1);
        let b = inbox.entries().iter().find(|e| e.title == "b").unwrap().id;
        inbox.mark_read(b);
        assert_eq!(inbox.unread(), 0);
        inbox.remove(b);
        assert_eq!(inbox.entries().len(), 2);
        inbox.clear();
        assert!(inbox.entries().is_empty());
    }

    #[test]
    fn an_empty_title_is_not_kept() {
        let mut inbox = Inbox::default();
        inbox.push_at(1, entry("  ", Action::None));
        assert!(inbox.entries().is_empty());
    }

    #[test]
    fn survives_a_restart() {
        let dir = std::env::temp_dir().join(format!("kumo-inbox-{}", std::process::id()));
        let file = dir.join("n.json");
        let _ = std::fs::remove_dir_all(&dir);
        let mut inbox = Inbox::load(Some(file.clone()));
        inbox.push(
            "Your recording is ready",
            "",
            "",
            "",
            Action::Recording { id: "r".into() },
        );
        inbox.push(
            "Amy nudged you",
            "",
            "amy",
            "",
            Action::Direct {
                uid: "u-amy".into(),
            },
        );
        let first = inbox.entries()[1].id;
        inbox.mark_read(first);
        // The writer thread runs the jobs in order; wait for the file to reflect them.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        let again = loop {
            let again = Inbox::load(Some(file.clone()));
            if again.entries() == inbox.entries() || std::time::Instant::now() > deadline {
                break again;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        };
        assert_eq!(again.entries(), inbox.entries());
        assert_eq!(again.unread(), 1);
        assert!(again.next_id > inbox.entries()[0].id);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
