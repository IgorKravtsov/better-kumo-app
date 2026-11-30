use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use anyhow::{Context, bail};
use base64::Engine as _;
use kumo_core::chat::{Attachment, MAX_ATTACHMENTS, MessageRow};
use serde_json::Value;

use crate::kumo::Kumo;

pub const MAX_INLINE_IMAGE_BYTES: usize = 3_700_000;
const MAX_DOWNLOAD_BYTES: u64 = 100 * 1024 * 1024;
pub const MAX_UPLOAD_BYTES: u64 = 25 * 1024 * 1024;
const MAX_UPLOADS_HELD_BYTES: usize = 256 * 1024 * 1024;
const MAX_UPLOADS_HELD: usize = 100;
const UPLOAD_TTL: Duration = Duration::from_secs(60 * 60);
const INLINE_IMAGE_TYPES: &[&str] = &["image/png", "image/jpeg", "image/gif", "image/webp"];

pub struct Downloaded {
    pub path: PathBuf,
    pub mime_type: String,
    pub size: usize,
    pub inline_image: Option<String>,
    pub data: Vec<u8>,
}

pub async fn download(kumo: &Kumo, message: &MessageRow) -> anyhow::Result<Downloaded> {
    if message.file_url.is_empty() {
        bail!("message {} has no file", message.id);
    }
    let url = kumo.engine.authorized_file_url(&message.file_url);
    let mut response = kumo
        .http
        .get(&url)
        .send()
        .await?
        .error_for_status()
        .with_context(|| format!("could not download the file of message {}", message.id))?;
    if response
        .content_length()
        .is_some_and(|len| len > MAX_DOWNLOAD_BYTES)
    {
        bail!(
            "the file of message {} is larger than {} MB",
            message.id,
            MAX_DOWNLOAD_BYTES / 1024 / 1024
        );
    }
    let header_type = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(|v| v.split(';').next().unwrap_or(v).trim().to_string());
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        if (bytes.len() + chunk.len()) as u64 > MAX_DOWNLOAD_BYTES {
            bail!(
                "the file of message {} is larger than {} MB",
                message.id,
                MAX_DOWNLOAD_BYTES / 1024 / 1024
            );
        }
        bytes.extend_from_slice(&chunk);
    }
    let mime_type = if message.file_type.is_empty() {
        header_type.unwrap_or_else(|| mime_from_name(&message.file_name).to_string())
    } else {
        message.file_type.clone()
    };
    let dir = kumo.data_dir.join("attachments");
    std::fs::create_dir_all(&dir)?;
    let path = dir.join(format!("{}-{}", message.id, safe_name(&message.file_name)));
    std::fs::write(&path, &bytes)?;
    let inline_image = (INLINE_IMAGE_TYPES.contains(&mime_type.as_str())
        && bytes.len() <= MAX_INLINE_IMAGE_BYTES)
        .then(|| base64::engine::general_purpose::STANDARD.encode(&bytes));
    Ok(Downloaded {
        path,
        mime_type,
        size: bytes.len(),
        inline_image,
        data: bytes,
    })
}

pub fn declared_type(message: &MessageRow) -> String {
    if message.file_type.is_empty() {
        mime_from_name(&message.file_name).to_string()
    } else {
        message.file_type.clone()
    }
}

/// Whether `get_attachment` may be able to return the file's content itself; over HTTP other files are only
/// downloaded when the agent fetches them, so they don't cross the network twice. An unknown type might turn
/// out to be text once the server's `Content-Type` is seen.
pub fn shown_inline(message: &MessageRow) -> bool {
    let mime_type = declared_type(message);
    mime_type == "application/octet-stream" && message.file_type.is_empty()
        || mime_type.starts_with("image/")
        || mime_type.starts_with("text/")
        || mime_type == "application/json"
}

pub fn is_image(message: &MessageRow) -> bool {
    message.kind == "FILE"
        && (message.file_type.starts_with("image/")
            || mime_from_name(&message.file_name).starts_with("image/"))
}

pub fn load_local(path: &str) -> anyhow::Result<Attachment> {
    let path = expand_home(path);
    let meta =
        std::fs::metadata(&path).with_context(|| format!("cannot read {}", path.display()))?;
    if !meta.is_file() {
        bail!("{} is not a file", path.display());
    }
    if meta.len() > MAX_UPLOAD_BYTES {
        bail!(
            "{} is {} MB; the limit is {} MB",
            path.display(),
            meta.len() / 1024 / 1024,
            MAX_UPLOAD_BYTES / 1024 / 1024
        );
    }
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".into());
    Ok(Attachment {
        mime_type: mime_from_name(&name).to_string(),
        data: std::fs::read(&path)?,
        name,
    })
}

#[derive(Default)]
pub struct Uploads {
    held: Mutex<HashMap<String, (Instant, Attachment)>>,
}

impl Uploads {
    pub fn add(
        &self,
        name: &str,
        content_type: Option<&str>,
        data: Vec<u8>,
    ) -> anyhow::Result<Value> {
        if data.len() as u64 > MAX_UPLOAD_BYTES {
            bail!(
                "the file is larger than {} MB",
                MAX_UPLOAD_BYTES / 1024 / 1024
            );
        }
        let name = upload_name(name);
        let guessed = mime_from_name(&name);
        let mime_type = match content_type.map(|t| t.split(';').next().unwrap_or(t).trim()) {
            Some(given) if guessed == "application/octet-stream" && is_mime_type(given) => {
                given.to_ascii_lowercase()
            }
            _ => guessed.to_string(),
        };
        let mut id = [0u8; 12];
        getrandom::fill(&mut id).map_err(|e| anyhow::anyhow!("no system randomness: {e}"))?;
        let id: String = id.iter().map(|b| format!("{b:02x}")).collect();
        let size = data.len();
        let mut held = self.lock();
        held.retain(|_, (at, _)| at.elapsed() < UPLOAD_TTL);
        let total: usize = held.values().map(|(_, a)| a.data.len()).sum();
        if held.len() >= MAX_UPLOADS_HELD {
            bail!(
                "kumo-mcp already holds {MAX_UPLOADS_HELD} uploads that were not sent yet; send them or wait up to an hour"
            );
        }
        if total + size > MAX_UPLOADS_HELD_BYTES {
            bail!(
                "kumo-mcp already holds {} MB of uploads that were not sent yet; send them or wait up to an hour",
                total / 1024 / 1024
            );
        }
        held.insert(
            id.clone(),
            (
                Instant::now(),
                Attachment {
                    name: name.clone(),
                    mime_type: mime_type.clone(),
                    data,
                },
            ),
        );
        Ok(serde_json::json!({
            "upload": id,
            "name": name,
            "type": mime_type,
            "bytes": size,
            "expires_in_minutes": UPLOAD_TTL.as_secs() / 60,
        }))
    }

    /// Removes the uploads as it returns them, so two concurrent sends can't both attach one, and nothing is
    /// copied; a failed send therefore uses them up too.
    pub fn take(&self, ids: &[String], room: usize) -> anyhow::Result<Vec<Attachment>> {
        if ids.len() > room {
            bail!("at most {MAX_ATTACHMENTS} files per message");
        }
        let ids: Vec<&str> = ids.iter().map(|id| id.trim()).collect();
        let mut held = self.lock();
        held.retain(|_, (at, _)| at.elapsed() < UPLOAD_TTL);
        for (i, id) in ids.iter().enumerate() {
            if ids[..i].contains(id) {
                bail!("upload {id} is listed twice");
            }
            if !held.contains_key(*id) {
                bail!(
                    "no upload {id}: it was already sent (or used by a send that failed), expired after an hour, or kumo-mcp restarted; upload it again"
                );
            }
        }
        Ok(ids
            .iter()
            .filter_map(|id| held.remove(*id).map(|(_, a)| a))
            .collect())
    }

    pub fn prune(&self) {
        self.lock().retain(|_, (at, _)| at.elapsed() < UPLOAD_TTL);
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, (Instant, Attachment)>> {
        self.held.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// Unlike [`safe_name`], keeps leading dots: the name only labels the file in the chat, it is never a path.
fn upload_name(name: &str) -> String {
    let cleaned: String = name
        .trim()
        .chars()
        .map(|c| {
            if c == '/' || c == '\\' || c.is_control() {
                '_'
            } else {
                c
            }
        })
        .collect();
    match cleaned.as_str() {
        "" | "." | ".." => "file".into(),
        _ => cleaned,
    }
}

fn is_mime_type(text: &str) -> bool {
    let token = |part: &str| {
        !part.is_empty()
            && part
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "!#$&-^_.+".contains(c))
    };
    text.split_once('/')
        .is_some_and(|(kind, sub)| token(kind) && token(sub))
}

fn expand_home(path: &str) -> PathBuf {
    match path.strip_prefix("~/") {
        Some(rest) => std::env::home_dir().unwrap_or_default().join(rest),
        None => Path::new(path).to_path_buf(),
    }
}

fn safe_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| {
            if c == '/' || c == '\\' || c.is_control() {
                '_'
            } else {
                c
            }
        })
        .collect();
    let trimmed = cleaned.trim_start_matches('.');
    if trimmed.is_empty() {
        "file".into()
    } else {
        trimmed.to_string()
    }
}

pub fn mime_from_name(name: &str) -> &'static str {
    let ext = name
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "heic" => "image/heic",
        "svg" => "image/svg+xml",
        "pdf" => "application/pdf",
        "txt" | "log" => "text/plain",
        "md" => "text/markdown",
        "csv" => "text/csv",
        "json" => "application/json",
        "html" | "htm" => "text/html",
        "zip" => "application/zip",
        "mp4" => "video/mp4",
        "mov" => "video/quicktime",
        "mp3" => "audio/mpeg",
        "m4a" => "audio/mp4",
        "doc" => "application/msword",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "xls" => "application/vnd.ms-excel",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "ppt" => "application/vnd.ms-powerpoint",
        "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guesses_types_and_sanitizes_names() {
        assert_eq!(mime_from_name("Shot.PNG"), "image/png");
        assert_eq!(mime_from_name("noext"), "application/octet-stream");
        assert_eq!(safe_name("../../etc/passwd"), "_.._etc_passwd");
        assert_eq!(safe_name(""), "file");
    }

    #[test]
    fn an_upload_is_attached_once_and_typed_by_name_first() {
        let uploads = Uploads::default();
        let pdf = uploads
            .add("../Report.pdf", Some("text/plain"), b"%PDF".to_vec())
            .unwrap();
        assert_eq!(pdf["name"], ".._Report.pdf");
        let dotfile = uploads
            .add(".gitignore", Some("application/"), Vec::new())
            .unwrap();
        assert_eq!(dotfile["name"], ".gitignore");
        assert_eq!(dotfile["type"], "application/octet-stream");
        assert_eq!(uploads.add("..", None, Vec::new()).unwrap()["name"], "file");
        assert_eq!(pdf["type"], "application/pdf");
        let raw = uploads
            .add("blob", Some("video/webm; codecs=vp9"), Vec::new())
            .unwrap();
        assert_eq!(raw["type"], "video/webm");
        let id = |v: &Value| v["upload"].as_str().unwrap().to_string();
        let both = vec![id(&pdf), id(&raw)];
        assert!(uploads.take(&both, 1).is_err());
        assert!(uploads.take(&[id(&pdf), id(&pdf)], 10).is_err());
        assert!(uploads.take(&[id(&pdf), "nope".into()], 10).is_err());
        let files = uploads.take(&both, 10).unwrap();
        assert_eq!(files[0].data, b"%PDF");
        assert!(files[1].data.is_empty());
        assert!(uploads.take(&both[..1], 10).is_err());
        for _ in 0..MAX_UPLOADS_HELD - 2 {
            uploads.add("a.txt", None, Vec::new()).unwrap();
        }
        assert!(uploads.add("a.txt", None, Vec::new()).is_err());
        assert_eq!(uploads.lock().len(), MAX_UPLOADS_HELD);
    }
}
