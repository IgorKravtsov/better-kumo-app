use std::fs;
use std::io::Write;
use std::path::PathBuf;

use firebase_auth_client::{AuthSession, Error, Result, SessionStore};

pub struct FileSessionStore {
    path: PathBuf,
}

impl FileSessionStore {
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    pub fn default_path() -> PathBuf {
        let home = std::env::home_dir().unwrap_or_default();
        home.join(".config").join("kumowatch").join("session.json")
    }

    pub fn path(&self) -> &PathBuf {
        &self.path
    }
}

impl SessionStore for FileSessionStore {
    fn load(&self) -> Option<AuthSession> {
        let text = fs::read_to_string(&self.path).ok()?;
        serde_json::from_str(&text).ok()
    }

    fn save(&self, session: &AuthSession) -> Result<()> {
        let storage = |e: std::io::Error| Error::Storage(e.to_string());
        if let Some(dir) = self.path.parent() {
            fs::create_dir_all(dir).map_err(storage)?;
        }
        // Unique per save: kumo-mcp processes sharing this file may refresh the token at once.
        // Created exclusively, so a file or symlink planted at that name is never written through.
        static SAVES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = SAVES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.subsec_nanos())
            .unwrap_or_default();
        let tmp = self
            .path
            .with_extension(format!("{}-{n}-{nanos}.tmp", std::process::id()));
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&tmp).map_err(storage)?;
        let written = file
            .write_all(serde_json::to_string_pretty(session)?.as_bytes())
            .and_then(|()| fs::rename(&tmp, &self.path));
        if written.is_err() {
            let _ = fs::remove_file(&tmp);
        }
        written.map_err(storage)
    }

    fn clear(&self) -> Result<()> {
        match fs::remove_file(&self.path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(Error::Storage(e.to_string())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A session file written by an earlier release still signs the user in.
    #[test]
    fn loads_a_session_file_saved_by_an_earlier_release() {
        let dir = std::env::temp_dir().join(format!("session-file-compat-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("session.json");
        fs::write(
            &path,
            r#"{
  "uid": "u1",
  "email": "a@b.c",
  "display_name": "Amy",
  "api_key": "KEY",
  "refresh_token": "r1",
  "id_token": "t1",
  "expires_at_ms": 1700000000000
}"#,
        )
        .unwrap();
        let store = FileSessionStore::new(path.clone());
        let session = store.load().expect("the saved session loads");
        assert_eq!(session.uid, "u1");
        assert_eq!(session.display_name.as_deref(), Some("Amy"));
        assert_eq!(session.refresh_token, "r1");
        store.save(&session).unwrap();
        assert_eq!(store.load(), Some(session));
        store.clear().unwrap();
        assert_eq!(store.load(), None);
        let _ = fs::remove_dir_all(dir);
    }
}
