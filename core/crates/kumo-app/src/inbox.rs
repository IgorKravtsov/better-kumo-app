//! The notification center: every card, notice and notification that came for you in a space,
//! kept after the pop-up goes, newest first. Kept on this computer per account and space in
//! `notifications/<key>.json` for 30 days, at most 500; in the browser in memory only.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub const KEEP_DAYS: i64 = 30;
pub const KEEP_MAX: usize = 500;
const DAY_MS: i64 = 24 * 60 * 60 * 1000;
/// Keys of removed entries, so an unread message's card at the next start does not bring
/// them back.
const REMOVED_MAX: usize = 1000;

/// What a click on an entry does: what its card or prompt did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Action {
    /// A conversation, and the thread for a reply in one.
    Chat {
        channel_url: String,
        parent_id: Option<i64>,
    },
    /// The Floor's chat (`public`, `nearby` or `private`) on the Floor it came on.
    Floor {
        chat: FloorChat,
        #[serde(default)]
        floor: Option<String>,
    },
    /// The direct conversation with someone (by chat user id): a nudge.
    Direct { uid: String },
    /// Someone in the office (census key): a knock, a follow request.
    Person { key: String },
    /// A finished cloud recording, in Settings → Recordings.
    Recording { id: String },
    /// A meeting reminder's "Go to Room", "Go to" or "Join Meeting" (none for a meeting with
    /// no place), until it ends (Unix ms).
    Meeting {
        event: String,
        #[serde(default)]
        target: Option<Meeting>,
        #[serde(default)]
        ends: Option<i64>,
    },
    /// Someone asking to join: People, where they are let in.
    People,
    /// A new version: Settings → This computer → Updates.
    Updates,
    /// Nothing more to open.
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FloorChat {
    Public,
    Nearby,
    Private,
}

impl From<kumo_core::space::SessionChat> for FloorChat {
    fn from(c: kumo_core::space::SessionChat) -> Self {
        use kumo_core::space::SessionChat as S;
        match c {
            S::Public => Self::Public,
            S::Nearby => Self::Nearby,
            S::Private => Self::Private,
        }
    }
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
    /// For the avatar's initials.
    #[serde(default)]
    pub sender_name: String,
    #[serde(default)]
    pub avatar_url: String,
    pub action: Action,
    #[serde(default)]
    pub read: bool,
    /// What it is about (a message, a recording, a version), when it can be told again.
    #[serde(default)]
    pub key: Option<String>,
}

/// What a caller hands to `push`.
#[derive(Debug, Clone, Default)]
pub struct Item {
    pub title: String,
    pub body: String,
    pub sender_id: String,
    pub sender_name: String,
    pub avatar_url: String,
    pub action: Option<Action>,
    /// Dedupe key: an item whose key is already kept, or was removed, is dropped.
    pub key: Option<String>,
    /// When it happened (Unix ms), if not now.
    pub at: Option<i64>,
    /// Takes the place of an unread entry with the same action, as one card per Floor chat
    /// does, so a busy chat does not push everything else out.
    pub replaces: bool,
}

impl Item {
    pub fn new(title: impl Into<String>, action: Action) -> Self {
        Self {
            title: title.into(),
            action: Some(action),
            ..Self::default()
        }
    }

    pub fn body(mut self, body: impl Into<String>) -> Self {
        self.body = body.into();
        self
    }

    pub fn sender(
        mut self,
        id: impl Into<String>,
        name: impl Into<String>,
        avatar: impl Into<String>,
    ) -> Self {
        self.sender_id = id.into();
        self.sender_name = name.into();
        self.avatar_url = avatar.into();
        self
    }

    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    pub fn at(mut self, at: i64) -> Self {
        self.at = Some(at);
        self
    }

    pub fn replacing(mut self) -> Self {
        self.replaces = true;
        self
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Saved {
    entries: Vec<serde_json::Value>,
    #[serde(default)]
    removed: Vec<String>,
}

#[derive(Debug, Default)]
pub struct Inbox {
    entries: Vec<Entry>,
    removed: Vec<String>,
    next_id: u64,
    file: Option<PathBuf>,
}

pub fn message_key(channel_url: &str, message_id: i64) -> String {
    format!("chat:{channel_url}:{message_id}")
}

/// The file an account's notifications in a space are kept in.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub fn file(data_dir: &Path, user_uid: &str, space_uid: &str) -> Option<PathBuf> {
    if cfg!(target_arch = "wasm32") || space_uid.is_empty() || user_uid.is_empty() {
        return None;
    }
    let key = crate::drafts::file_key(&format!("{user_uid}/{space_uid}"));
    Some(root(data_dir).join(format!("{key}.json")))
}

#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
fn root(data_dir: &Path) -> PathBuf {
    data_dir.join("notifications")
}

/// Signing out leaves none behind, as with drafts.
pub fn remove_all(data_dir: &Path) {
    writer::send(writer::Job::Remove(root(data_dir)));
}

/// Waits (a little) for the lists still being written, before Kumo quits.
pub fn flush() {
    writer::flush(std::time::Duration::from_secs(3));
}

impl Inbox {
    pub fn load(file: Option<PathBuf>) -> Self {
        let Some(path) = file else {
            return Self::default();
        };
        // A space left a moment ago may still have its list on the way.
        writer::flush(std::time::Duration::from_secs(1));
        let mut file = Some(path.clone());
        let saved = match std::fs::read(&path).map(|b| serde_json::from_slice::<Saved>(&b)) {
            Ok(Ok(saved)) => saved,
            Ok(Err(e)) => {
                // Set aside, not overwritten by the next entry: a newer Kumo's list.
                eprintln!("kumo: notifications not read: {e}");
                let _ = std::fs::rename(&path, path.with_extension("json.bad"));
                Saved::default()
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Saved::default(),
            Err(e) => {
                // A list that may be whole is not written over: this session keeps its own.
                eprintln!("kumo: notifications not read: {e}");
                file = None;
                Saved::default()
            }
        };
        // An entry this Kumo cannot read (a newer kind) is dropped alone.
        let entries: Vec<Entry> = saved
            .entries
            .into_iter()
            .filter_map(|v| serde_json::from_value(v).ok())
            .collect();
        let mut inbox = Self {
            next_id: entries.iter().map(|e| e.id).max().unwrap_or(0) + 1,
            entries,
            removed: saved.removed,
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

    /// The entry that keeps `new`: a new one, or the one already kept with its key; `None`
    /// when it is not kept (no title, a removed key, or already too old).
    pub fn push(&mut self, new: Item) -> Option<u64> {
        self.push_at(kumo_core::platform::now_ms() as i64, new)
    }

    fn push_at(&mut self, now: i64, new: Item) -> Option<u64> {
        let title = new.title.trim();
        if title.is_empty() {
            return None;
        }
        if let Some(key) = &new.key {
            if self.removed.contains(key) {
                return None;
            }
            if let Some(e) = self.entries.iter().find(|e| e.key.as_ref() == Some(key)) {
                return Some(e.id);
            }
        }
        let action = new.action.unwrap_or(Action::None);
        if new.replaces {
            self.entries.retain(|e| e.read || e.action != action);
        }
        let at = new.at.unwrap_or(now);
        let i = self
            .entries
            .iter()
            .position(|e| e.at <= at)
            .unwrap_or(self.entries.len());
        self.entries.insert(
            i,
            Entry {
                id: self.next_id,
                at,
                title: title.to_string(),
                body: new.body,
                sender_id: new.sender_id,
                sender_name: new.sender_name,
                avatar_url: new.avatar_url,
                action,
                read: false,
                key: new.key,
            },
        );
        let id = self.next_id;
        self.next_id += 1;
        self.prune(now);
        self.save();
        self.get(id).map(|e| e.id)
    }

    pub fn mark_read(&mut self, id: u64) {
        self.change(|e| e.id == id);
    }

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
        let Some(i) = self.entries.iter().position(|e| e.id == id) else {
            return;
        };
        let gone = self.entries.remove(i);
        self.forget(gone.key);
        self.save();
    }

    pub fn clear(&mut self) {
        if self.entries.is_empty() {
            return;
        }
        for e in std::mem::take(&mut self.entries) {
            self.forget(e.key);
        }
        self.save();
    }

    fn forget(&mut self, key: Option<String>) {
        if let Some(key) = key {
            self.removed.push(key);
            let over = self.removed.len().saturating_sub(REMOVED_MAX);
            self.removed.drain(..over);
        }
    }

    fn prune(&mut self, now: i64) {
        let oldest = now - KEEP_DAYS * DAY_MS;
        self.entries.retain(|e| e.at >= oldest);
        self.entries.truncate(KEEP_MAX);
    }

    fn save(&self) {
        let Some(file) = self.file.clone() else {
            return;
        };
        let saved = serde_json::json!({ "entries": self.entries, "removed": self.removed });
        match serde_json::to_vec(&saved) {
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
        /// Answers once every job before it is done.
        Flush(mpsc::Sender<()>),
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
            Job::Flush(done) => {
                let _ = done.send(());
                Ok(())
            }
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

    pub fn flush(wait: std::time::Duration) {
        let (tx, rx) = mpsc::channel();
        send(Job::Flush(tx));
        let _ = rx.recv_timeout(wait);
    }
}

#[cfg(target_arch = "wasm32")]
mod writer {
    #[allow(dead_code)]
    pub enum Job {
        Save(std::path::PathBuf, Vec<u8>),
        Remove(std::path::PathBuf),
    }

    pub fn send(_: Job) {}

    pub fn flush(_: std::time::Duration) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    fn new(title: &str) -> Item {
        Item::new(title, Action::None)
    }

    fn titles(inbox: &Inbox) -> Vec<&str> {
        inbox.entries().iter().map(|e| e.title.as_str()).collect()
    }

    #[test]
    fn newest_first_and_only_a_month_and_500_kept() {
        let mut inbox = Inbox::default();
        let now = 100 * DAY_MS;
        inbox.push_at(now - 31 * DAY_MS, new("old"));
        inbox.push_at(now - DAY_MS, new("yesterday"));
        inbox.push_at(now, new("now"));
        assert_eq!(titles(&inbox), ["now", "yesterday"]);
        for i in 0..KEEP_MAX + 5 {
            inbox.push_at(now, new(&format!("n{i}")));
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
        inbox.push_at(1, Item::new("a", chat("a")));
        inbox.push_at(2, Item::new("b", chat("b")));
        inbox.push_at(3, Item::new("a again", chat("a")));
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
    fn a_message_told_again_or_removed_is_kept_once() {
        let mut inbox = Inbox::default();
        inbox.push_at(1, new("Amy").body("ok").key("chat:c:1"));
        inbox.push_at(2, new("Amy").body("ok").key("chat:c:1"));
        // The same words in a new message are a new entry.
        inbox.push_at(3, new("Amy").body("ok").key("chat:c:2"));
        assert_eq!(inbox.entries().len(), 2);
        let first = inbox.entries()[1].id;
        inbox.remove(first);
        inbox.push_at(4, new("Amy").body("ok").key("chat:c:1"));
        assert_eq!(inbox.entries().len(), 1);
        inbox.clear();
        inbox.push_at(5, new("Amy").body("ok").key("chat:c:2"));
        assert!(inbox.entries().is_empty());
    }

    #[test]
    fn push_returns_the_entry_that_keeps_it() {
        let mut inbox = Inbox::default();
        let a = inbox.push_at(1, new("Amy").key("chat:c:1")).unwrap();
        assert_eq!(inbox.get(a).unwrap().title, "Amy");
        // Told again: the entry already kept, so its card still reads it.
        assert_eq!(inbox.push_at(2, new("Amy").key("chat:c:1")), Some(a));
        assert_eq!(inbox.push_at(3, new("  ")), None);
        inbox.remove(a);
        assert_eq!(inbox.push_at(4, new("Amy").key("chat:c:1")), None);
        let now = 40 * DAY_MS;
        assert_eq!(inbox.push_at(now, new("old").at(now - 31 * DAY_MS)), None);
    }

    #[test]
    fn a_busy_floor_chat_keeps_one_unread_entry() {
        let mut inbox = Inbox::default();
        let public = Action::Floor {
            chat: FloorChat::Public,
            floor: Some("f".into()),
        };
        inbox.push_at(1, Item::new("Amy", public.clone()).replacing());
        inbox.push_at(2, new("nudge"));
        inbox.push_at(3, Item::new("Bob", public.clone()).replacing());
        assert_eq!(titles(&inbox), ["Bob", "nudge"]);
        inbox.mark_all_read();
        inbox.push_at(4, Item::new("Cy", public).replacing());
        assert_eq!(titles(&inbox), ["Cy", "Bob", "nudge"]);
    }

    #[test]
    fn an_older_message_goes_in_its_place() {
        let mut inbox = Inbox::default();
        inbox.push_at(10, new("new"));
        inbox.push_at(20, new("old").at(5));
        assert_eq!(titles(&inbox), ["new", "old"]);
        assert_eq!(inbox.entries()[1].at, 5);
    }

    #[test]
    fn only_the_newest_removed_keys_are_remembered() {
        let mut inbox = Inbox::default();
        for i in 0..REMOVED_MAX + 2 {
            inbox.push_at(1, new("x").key(i.to_string()));
            inbox.remove(inbox.entries()[0].id);
        }
        assert_eq!(inbox.removed.len(), REMOVED_MAX);
        assert_eq!(inbox.removed[0], "2");
    }

    #[test]
    fn an_empty_title_is_not_kept() {
        let mut inbox = Inbox::default();
        inbox.push_at(1, new("  "));
        assert!(inbox.entries().is_empty());
    }

    #[test]
    fn every_action_is_kept_as_written() {
        let actions = [
            Action::Chat {
                channel_url: "c".into(),
                parent_id: Some(4),
            },
            Action::Floor {
                chat: FloorChat::Nearby,
                floor: Some("f".into()),
            },
            Action::Direct { uid: "u".into() },
            Action::Person { key: "k".into() },
            Action::Recording { id: "r".into() },
            Action::Meeting {
                event: "e".into(),
                target: Some(Meeting::Zone {
                    floor: None,
                    zone: "z".into(),
                }),
                ends: Some(9),
            },
            Action::People,
            Action::Updates,
            Action::None,
        ];
        for a in actions {
            let json = serde_json::to_string(&a).unwrap();
            assert_eq!(serde_json::from_str::<Action>(&json).unwrap(), a, "{json}");
        }
        assert_eq!(
            serde_json::from_str::<Action>(
                r#"{"kind":"meeting","event":"e","target":{"to":"video","url":"https://meet"}}"#
            )
            .unwrap(),
            Action::Meeting {
                event: "e".into(),
                target: Some(Meeting::Video {
                    url: "https://meet".into()
                }),
                ends: None,
            }
        );
    }

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("kumo-inbox-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn survives_a_restart() {
        let dir = temp("restart");
        let file = dir.join("n.json");
        let mut inbox = Inbox::load(Some(file.clone()));
        inbox.push(Item::new(
            "Your recording is ready",
            Action::Recording { id: "r".into() },
        ));
        inbox.push(new("Amy nudged you").sender("amy", "Amy", "").key("x"));
        let first = inbox.entries()[1].id;
        inbox.mark_read(first);
        inbox.remove(inbox.entries()[0].id);
        let again = Inbox::load(Some(file.clone()));
        assert_eq!(again.entries(), inbox.entries());
        assert_eq!(again.removed, ["x"]);
        assert!(again.next_id > inbox.entries()[0].id);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_unreadable_entry_drops_alone_and_a_bad_file_is_set_aside() {
        let dir = temp("bad");
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("n.json");
        std::fs::write(
            &file,
            r#"{"entries":[{"id":1,"at":1,"title":"new kind","action":{"kind":"future"}},
                {"id":2,"at":9999999999999,"title":"kept","action":{"kind":"none"}}]}"#,
        )
        .unwrap();
        let inbox = Inbox::load(Some(file.clone()));
        assert_eq!(titles(&inbox), ["kept"]);
        std::fs::write(&file, "not json").unwrap();
        assert!(Inbox::load(Some(file.clone())).entries().is_empty());
        assert!(file.with_extension("json.bad").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_save_queued_before_sign_out_leaves_nothing() {
        let dir = temp("signout");
        let mut inbox = Inbox::load(Some(dir.join("n.json")));
        inbox.push(new("a"));
        inbox.push(new("b"));
        writer::send(writer::Job::Remove(dir.clone()));
        flush();
        assert!(!dir.exists());
    }
}
