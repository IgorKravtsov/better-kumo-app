//! Unsent messages, one per conversation: the text (mentions included) and the files attached,
//! kept on this computer in `drafts/<account and space>/<conversation>/` (`draft.json` beside
//! the files, each named by its content). Sendbird, Kumospace's chat, has no drafts of its own.
//! In the browser they are kept in memory only.
#![cfg_attr(target_arch = "wasm32", allow(dead_code))]

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use iced::widget::text_editor::{self, Action, Motion};
use kumo_core::chat::Attachment;

use crate::composer::{Attached, Composer, Picked};

/// A conversation's unsent message.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Draft {
    pub text: String,
    pub picked: Vec<Picked>,
    pub files: Vec<DraftFile>,
}

/// A draft's file: in memory, or (for a draft read at start) only on disk until it is opened,
/// so entering a space does not read every attachment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DraftFile {
    Loaded(Attached),
    Saved {
        name: String,
        mime_type: String,
        path: PathBuf,
    },
}

impl DraftFile {
    fn signature(&self) -> FileSignature {
        match self {
            Self::Loaded(a) => (a.name.clone(), a.data.len() as u64, sample(&a.data)),
            Self::Saved { name, path, .. } => {
                let (len, hash) = sample_file(path).unwrap_or_default();
                (name.clone(), len, hash)
            }
        }
    }
}

/// A file's name, length and a hash of its start and end: whether the files changed since the
/// last save, told without hashing or copying every byte at each save.
type FileSignature = (String, u64, u64);
type Signature = Vec<FileSignature>;

/// How much of a file's start and of its end its signature reads.
const SAMPLE: usize = 64 * 1024;

fn sample(data: &[u8]) -> u64 {
    let head = &data[..data.len().min(SAMPLE)];
    let tail = &data[data.len().saturating_sub(SAMPLE)..];
    fnv(head) ^ fnv(tail).rotate_left(1)
}

fn sample_file(path: &Path) -> std::io::Result<(u64, u64)> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(path)?;
    let len = f.metadata()?.len();
    let mut head = vec![0; (len as usize).min(SAMPLE)];
    f.read_exact(&mut head)?;
    let tail_len = (len as usize).min(SAMPLE);
    let mut tail = vec![0; tail_len];
    f.seek(SeekFrom::Start(len - tail_len as u64))?;
    f.read_exact(&mut tail)?;
    Ok((len, fnv(&head) ^ fnv(&tail).rotate_left(1)))
}

fn signature(files: &[Attached]) -> Signature {
    files
        .iter()
        .map(|f| (f.name.clone(), f.data.len() as u64, sample(&f.data)))
        .collect()
}

fn text_and_mentions(c: &Composer) -> (String, Vec<Picked>) {
    let text = c.text();
    // Only the mentions still in the text.
    let picked = c
        .picked
        .iter()
        .filter(|p| text.contains(&format!("@{}", p.name)))
        .cloned()
        .collect();
    (text, picked)
}

impl Draft {
    /// Puts it in a (cleared) composer, the cursor at the end of the text. Files still on disk
    /// are read now; one that is gone is left out.
    pub fn restore(self, c: &mut Composer) {
        c.editor = text_editor::Content::with_text(&self.text);
        c.editor.perform(Action::Move(Motion::DocumentEnd));
        c.picked = self.picked;
        c.files = self
            .files
            .into_iter()
            .filter_map(|f| match f {
                DraftFile::Loaded(a) => Some(a),
                DraftFile::Saved {
                    name,
                    mime_type,
                    path,
                } => Some(Attached::new(Attachment {
                    name,
                    mime_type,
                    data: std::fs::read(path).ok()?,
                })),
            })
            .collect();
    }
}

/// The drafts of a space (for one account), except those in an open composer.
#[derive(Default)]
pub struct Drafts {
    /// Where they are saved; `None` keeps them in memory only (the browser, tests).
    dir: Option<PathBuf>,
    map: HashMap<String, Draft>,
    /// Conversations whose draft folder exists, open or not, with the files it holds.
    saved: HashMap<String, Signature>,
}

/// The folder an account's drafts in a space are kept in.
pub fn dir(data_dir: &Path, user_uid: &str, space_uid: &str) -> Option<PathBuf> {
    if cfg!(target_arch = "wasm32") || space_uid.is_empty() || user_uid.is_empty() {
        return None;
    }
    Some(root(data_dir).join(file_key(&format!("{user_uid}/{space_uid}"))))
}

fn root(data_dir: &Path) -> PathBuf {
    data_dir.join("drafts")
}

/// Signing out leaves no drafts behind, as the chat's cache is cleared too.
pub fn remove_all(data_dir: &Path) {
    writer::send(writer::Job::Remove(root(data_dir)));
}

/// Waits (a little) for the drafts still being written, before Kumo quits.
pub fn flush() {
    writer::flush(std::time::Duration::from_secs(3));
}

impl Drafts {
    /// The drafts saved in `dir`: their text, and where their files are.
    pub fn load(dir: Option<PathBuf>) -> Self {
        let Some(folder) = dir.as_deref() else {
            return Self::default();
        };
        // A space left a moment ago may still have writes on their way.
        writer::flush(std::time::Duration::from_secs(1));
        let map = read_all(folder);
        Self {
            saved: map
                .iter()
                .map(|(url, d)| {
                    (
                        url.clone(),
                        d.files.iter().map(DraftFile::signature).collect(),
                    )
                })
                .collect(),
            dir,
            map,
        }
    }

    pub fn get(&self, url: &str) -> Option<&Draft> {
        self.map.get(url)
    }

    /// The draft to put in a composer opening `url`. It stays on disk until the composer
    /// is left (or sent) empty.
    pub fn take(&mut self, url: &str) -> Option<Draft> {
        self.map.remove(url)
    }

    /// Keeps the composer of a conversation being left; its files move here.
    pub fn stash(&mut self, url: &str, c: &mut Composer) {
        if c.is_empty() {
            return self.forget(url);
        }
        self.write(url, c);
        let (text, picked) = text_and_mentions(c);
        let files = std::mem::take(&mut c.files)
            .into_iter()
            .map(DraftFile::Loaded)
            .collect();
        self.map.insert(
            url.to_string(),
            Draft {
                text,
                picked,
                files,
            },
        );
    }

    /// Saves an open conversation's composer as it is now (in case Kumo stops before it is
    /// left).
    pub fn autosave(&mut self, url: &str, c: &Composer) {
        if c.is_empty() {
            return self.forget(url);
        }
        self.write(url, c);
    }

    /// The message was sent (or the draft thrown away): nothing is kept.
    pub fn forget(&mut self, url: &str) {
        self.map.remove(url);
        if self.saved.remove(url).is_some()
            && let Some(dir) = &self.dir
        {
            writer::send(writer::Job::Remove(dir.join(file_key(url))));
        }
    }

    /// Queues the composer's save: the text alone while its files are those saved already,
    /// so typing under a large file does not copy the file each time.
    fn write(&mut self, url: &str, c: &Composer) {
        let Some(dir) = &self.dir else { return };
        let folder = dir.join(file_key(url));
        let (text, picked) = text_and_mentions(c);
        let files = signature(&c.files);
        if self.saved.get(url) == Some(&files) {
            writer::send(writer::Job::SaveText(folder, url.to_string(), text, picked));
            return;
        }
        self.saved.insert(url.to_string(), files);
        writer::send(writer::Job::Save(
            folder,
            url.to_string(),
            text,
            picked,
            c.files.iter().map(|f| (*f.file).clone()).collect(),
        ));
    }
}

/// A file name for a key (a conversation's URL, an account and space): FNV-1a, stable across
/// builds.
pub(crate) fn file_key(s: &str) -> String {
    format!("{:016x}", fnv(s.as_bytes()))
}

fn fnv(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

const DRAFT_FILE: &str = "draft.json";

/// Only names this module writes: 16 hex digits and `.bin`, never a path out of the folder.
fn is_blob_name(name: &str) -> bool {
    name.strip_suffix(".bin")
        .is_some_and(|h| h.len() == 16 && h.bytes().all(|b| b.is_ascii_hexdigit()))
}

fn picked_json(picked: &[Picked]) -> serde_json::Value {
    picked
        .iter()
        .map(|p| serde_json::json!({ "name": p.name, "markup": p.markup }))
        .collect()
}

/// One saved draft: its conversation and itself, its files left on disk.
fn read_one(folder: &Path) -> Option<(String, Draft)> {
    let json: serde_json::Value =
        serde_json::from_slice(&std::fs::read(folder.join(DRAFT_FILE)).ok()?).ok()?;
    let s = |v: &serde_json::Value, k: &str| v[k].as_str().unwrap_or_default().to_string();
    let url = s(&json, "url");
    if url.is_empty() {
        return None;
    }
    let picked = json["picked"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|p| Picked {
            name: s(p, "name"),
            markup: s(p, "markup"),
        })
        .collect();
    let files = json["files"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|f| {
            let blob = s(f, "blob");
            let path = folder.join(&blob);
            (is_blob_name(&blob) && path.is_file()).then(|| DraftFile::Saved {
                name: s(f, "name"),
                mime_type: s(f, "mime_type"),
                path,
            })
        })
        .collect();
    let d = Draft {
        text: s(&json, "text"),
        picked,
        files,
    };
    (!d.text.trim().is_empty() || !d.files.is_empty()).then_some((url, d))
}

fn read_all(dir: &Path) -> HashMap<String, Draft> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return HashMap::new();
    };
    entries
        .flatten()
        .filter_map(|e| read_one(&e.path()))
        .collect()
}

fn write_json(folder: &Path, json: &serde_json::Value) -> std::io::Result<()> {
    let tmp = folder.join(format!("{DRAFT_FILE}.part"));
    std::fs::write(&tmp, serde_json::to_vec_pretty(json).unwrap_or_default())?;
    std::fs::rename(&tmp, folder.join(DRAFT_FILE))
}

/// Writes a draft's folder: its files not there yet, then `draft.json`, then drops the files
/// it no longer has.
fn save(
    folder: &Path,
    url: &str,
    text: &str,
    picked: &[Picked],
    files: &[Attachment],
) -> std::io::Result<()> {
    std::fs::create_dir_all(folder)?;
    let mut blobs = HashSet::new();
    let mut entries = Vec::new();
    for f in files {
        let blob = format!("{:016x}.bin", fnv(&f.data));
        let path = folder.join(&blob);
        if !std::fs::metadata(&path).is_ok_and(|m| m.len() == f.data.len() as u64) {
            let tmp = folder.join(format!("{blob}.part"));
            std::fs::write(&tmp, &f.data)?;
            std::fs::rename(&tmp, &path)?;
        }
        entries.push(serde_json::json!({ "name": f.name, "mime_type": f.mime_type, "blob": blob }));
        blobs.insert(blob);
    }
    write_json(
        folder,
        &serde_json::json!({ "url": url, "text": text, "picked": picked_json(picked), "files": entries }),
    )?;
    for e in std::fs::read_dir(folder)?.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if name != DRAFT_FILE && !blobs.contains(&name) {
            let _ = std::fs::remove_file(e.path());
        }
    }
    Ok(())
}

/// A new text for a saved draft, its files as they are.
fn save_text(folder: &Path, url: &str, text: &str, picked: &[Picked]) -> std::io::Result<()> {
    let files = std::fs::read(folder.join(DRAFT_FILE))
        .ok()
        .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
        .map(|j| j["files"].clone())
        .unwrap_or_else(|| serde_json::json!([]));
    std::fs::create_dir_all(folder)?;
    write_json(
        folder,
        &serde_json::json!({ "url": url, "text": text, "picked": picked_json(picked), "files": files }),
    )
}

/// Drafts are written by one thread of their own, in the order they were made, off the UI.
#[cfg(not(target_arch = "wasm32"))]
mod writer {
    use std::path::PathBuf;
    use std::sync::{LazyLock, Mutex, mpsc};

    use kumo_core::chat::Attachment;

    use crate::composer::Picked;

    pub enum Job {
        Save(PathBuf, String, String, Vec<Picked>, Vec<Attachment>),
        SaveText(PathBuf, String, String, Vec<Picked>),
        Remove(PathBuf),
        /// Answers once every job before it is done.
        Flush(mpsc::Sender<()>),
    }

    static QUEUE: LazyLock<Mutex<mpsc::Sender<Job>>> = LazyLock::new(|| {
        let (tx, rx) = mpsc::channel::<Job>();
        std::thread::Builder::new()
            .name("kumo-drafts".into())
            .spawn(move || {
                for job in rx {
                    let done = match job {
                        Job::Save(folder, url, text, picked, files) => {
                            super::save(&folder, &url, &text, &picked, &files)
                        }
                        Job::SaveText(folder, url, text, picked) => {
                            super::save_text(&folder, &url, &text, &picked)
                        }
                        Job::Remove(folder) => match std::fs::remove_dir_all(folder) {
                            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
                            _ => Ok(()),
                        },
                        Job::Flush(done) => {
                            let _ = done.send(());
                            Ok(())
                        }
                    };
                    if let Err(e) = done {
                        eprintln!("kumo: draft not saved: {e}");
                    }
                }
            })
            .expect("start the drafts thread");
        Mutex::new(tx)
    });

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
    pub enum Job {
        Save(
            std::path::PathBuf,
            String,
            String,
            Vec<crate::composer::Picked>,
            Vec<kumo_core::chat::Attachment>,
        ),
        SaveText(
            std::path::PathBuf,
            String,
            String,
            Vec<crate::composer::Picked>,
        ),
        Remove(std::path::PathBuf),
    }

    pub fn send(_: Job) {}

    pub fn flush(_: std::time::Duration) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flush() {
        writer::flush(std::time::Duration::from_secs(10));
    }

    fn loaded(a: Attachment) -> DraftFile {
        DraftFile::Loaded(Attached::new(a))
    }

    fn composer(text: &str, files: Vec<Attachment>) -> Composer {
        let mut c = Composer::default();
        c.paste(text);
        c.files = files.into_iter().map(Attached::new).collect();
        c
    }

    fn file(name: &str, data: &[u8]) -> Attachment {
        Attachment {
            name: name.into(),
            mime_type: "text/plain".into(),
            data: data.to_vec(),
        }
    }

    #[test]
    fn a_left_conversation_keeps_its_text_mentions_and_files() {
        let dir = tempfile::tempdir().unwrap();
        let mut drafts = Drafts::load(Some(dir.path().to_path_buf()));
        let mut c = composer("hi @Ann, see", vec![file("a.txt", b"one")]);
        c.picked.push(Picked {
            name: "Ann".into(),
            markup: "@mention(type=user&id=u2&name=Ann)".into(),
        });
        // Not in the text any more: not kept.
        c.picked.push(Picked {
            name: "Bob".into(),
            markup: "@mention(type=user&id=u3&name=Bob)".into(),
        });
        drafts.stash("sendbird_group_channel_1", &mut c);
        assert!(c.files.is_empty(), "the files moved to the draft");
        assert_eq!(
            drafts.get("sendbird_group_channel_1").unwrap().files,
            vec![loaded(file("a.txt", b"one"))]
        );
        flush();

        // After a restart: the text at once, the file read when it is opened.
        let mut again = Drafts::load(Some(dir.path().to_path_buf()));
        let d = again.take("sendbird_group_channel_1").unwrap();
        assert_eq!(d.text, "hi @Ann, see");
        assert_eq!(d.picked.len(), 1);
        assert!(matches!(d.files.as_slice(), [DraftFile::Saved { .. }]));
        let mut back = Composer::default();
        d.restore(&mut back);
        assert_eq!(
            back.wire_text(),
            "hi @mention(type=user&id=u2&name=Ann), see"
        );
        assert_eq!(back.files, vec![file("a.txt", b"one")]);
        // Taken into a composer, it is still on disk until the composer is left.
        assert!(
            Drafts::load(Some(dir.path().to_path_buf()))
                .get("sendbird_group_channel_1")
                .is_some()
        );

        // Typing on under the same file saves the text alone, the file kept.
        back.paste(" now");
        again.autosave("sendbird_group_channel_1", &back);
        flush();
        let mut third = Drafts::load(Some(dir.path().to_path_buf()));
        let mut c3 = Composer::default();
        third
            .take("sendbird_group_channel_1")
            .unwrap()
            .restore(&mut c3);
        assert_eq!(c3.text(), "hi @Ann, see now");
        assert_eq!(c3.files, vec![file("a.txt", b"one")]);

        // Left empty: gone, from disk too.
        again.stash("sendbird_group_channel_1", &mut Composer::default());
        assert!(
            Drafts::load(Some(dir.path().to_path_buf()))
                .get("sendbird_group_channel_1")
                .is_none()
        );
    }

    #[test]
    fn a_file_taken_off_leaves_the_folder() {
        let dir = tempfile::tempdir().unwrap();
        let mut drafts = Drafts::load(Some(dir.path().to_path_buf()));
        drafts.stash(
            "c",
            &mut composer("", vec![file("a", b"1"), file("b", b"22")]),
        );
        assert_eq!(drafts.get("c").unwrap().files.len(), 2);
        drafts.autosave("c", &composer("x", vec![file("b", b"22")]));
        flush();
        let folder = dir.path().join(file_key("c"));
        assert_eq!(
            std::fs::read_dir(&folder).unwrap().count(),
            2,
            "draft.json and b"
        );
        let d = Drafts::load(Some(dir.path().to_path_buf()))
            .take("c")
            .unwrap();
        assert_eq!((d.text.as_str(), d.files.len()), ("x", 1));
    }

    #[test]
    fn a_file_swapped_for_one_of_the_same_name_and_size_is_saved() {
        let dir = tempfile::tempdir().unwrap();
        let mut drafts = Drafts::load(Some(dir.path().to_path_buf()));
        drafts.autosave("c", &composer("x", vec![file("a.png", b"old")]));
        drafts.autosave("c", &composer("x", vec![file("a.png", b"new")]));
        flush();
        let mut back = Composer::default();
        Drafts::load(Some(dir.path().to_path_buf()))
            .take("c")
            .unwrap()
            .restore(&mut back);
        assert_eq!(back.files, vec![file("a.png", b"new")]);
        let big: Vec<u8> = (0..300_000u32).map(|i| i as u8).collect();
        let path = dir.path().join("big");
        std::fs::write(&path, &big).unwrap();
        assert_eq!(
            sample_file(&path).unwrap(),
            (big.len() as u64, sample(&big))
        );
    }

    #[test]
    fn drafts_are_kept_per_account_and_space() {
        let data = Path::new("/data");
        assert_ne!(dir(data, "amy", "space"), dir(data, "bob", "space"));
        assert_eq!(dir(data, "", "space"), None);
        assert!(is_blob_name("00ff00ff00ff00ff.bin"));
        for bad in [
            "../x.bin",
            "C:x.bin",
            "00ff00ff00ff00f.bin",
            "00ff00ff00ff00ffbin",
        ] {
            assert!(!is_blob_name(bad), "{bad}");
        }
    }

    #[test]
    fn in_memory_only_without_a_folder() {
        let mut drafts = Drafts::load(None);
        drafts.stash("c", &mut composer("later", Vec::new()));
        assert_eq!(drafts.take("c").unwrap().text, "later");
        assert!(drafts.take("c").is_none());
    }
}
