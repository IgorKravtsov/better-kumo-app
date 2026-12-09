//! Files shared by Better Kumo Desktop, its `kumo-mcp serve-http --local` and the stdio kumo-mcp
//! that passes an agent's calls on to it (docs/architecture.md, kumo-mcp).

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::agents::{config_path, save_atomically};
use crate::error::Result;

pub const LOCAL_MCP_FILE: &str = "mcp-local.json";
pub const LOCAL_MCP_SERVER_FILE: &str = "mcp-local-server.json";
/// Not 8788, where a `kumo-mcp serve-http` for other computers may run.
pub const LOCAL_MCP_LISTEN: &str = "127.0.0.1:8789";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalMcp {
    pub listen: String,
    /// An uninstalled app must not leave agents in proxy mode for good.
    pub app: PathBuf,
    #[serde(default)]
    pub keep_running: bool,
    /// Where the server also serves agents on other computers, if it does.
    #[serde(default)]
    pub remote_listen: Option<String>,
}

impl LocalMcp {
    pub fn default_path() -> PathBuf {
        config_path(LOCAL_MCP_FILE)
    }

    pub fn load(path: &Path) -> Option<Self> {
        let text = std::fs::read_to_string(path).ok()?;
        serde_json::from_str(&text).ok()
    }

    pub fn in_use(path: &Path) -> Option<Self> {
        Self::load(path).filter(|m| m.app.exists())
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        let text = serde_json::to_string_pretty(self)
            .map_err(|e| crate::error::CoreError::Storage(e.to_string()))?;
        save_atomically(path, &text)
    }

    pub fn url(&self) -> String {
        format!("http://{}/mcp", self.listen)
    }
}

/// Lets the app replace a server left running across an update or a move of the app, and tell
/// it from another process that got its pid.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalMcpServer {
    pub pid: u32,
    pub version: String,
    pub listen: String,
    #[serde(default)]
    pub with_app: bool,
    /// Seconds since the Unix epoch.
    #[serde(default)]
    pub started: u64,
    #[serde(default)]
    pub exe: PathBuf,
    #[serde(default)]
    pub remote_listen: Option<String>,
}

impl LocalMcpServer {
    pub fn default_path() -> PathBuf {
        config_path(LOCAL_MCP_SERVER_FILE)
    }

    pub fn path_beside(local_mcp_path: &Path) -> PathBuf {
        local_mcp_path.with_file_name(LOCAL_MCP_SERVER_FILE)
    }

    pub fn load(path: &Path) -> Option<Self> {
        let text = std::fs::read_to_string(path).ok()?;
        serde_json::from_str(&text).ok()
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        let text = serde_json::to_string(self)
            .map_err(|e| crate::error::CoreError::Storage(e.to_string()))?;
        save_atomically(path, &text)
    }

    /// A newer server may already have replaced the file.
    pub fn remove_if(path: &Path, pid: u32) {
        if Self::load(path).is_some_and(|s| s.pid == pid) {
            let _ = std::fs::remove_file(path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "kumo-local-mcp-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn in_use_only_while_the_app_is_there() {
        let dir = temp_dir("in-use");
        let path = dir.join(LOCAL_MCP_FILE);
        assert_eq!(LocalMcp::in_use(&path), None, "no file");
        let app = dir.join("kumo");
        let marker = LocalMcp {
            listen: LOCAL_MCP_LISTEN.into(),
            app: app.clone(),
            keep_running: false,
            remote_listen: None,
        };
        marker.save(&path).unwrap();
        assert_eq!(LocalMcp::in_use(&path), None, "the app is gone");
        std::fs::write(&app, "").unwrap();
        assert_eq!(LocalMcp::in_use(&path), Some(marker.clone()));
        assert_eq!(marker.url(), "http://127.0.0.1:8789/mcp");
        std::fs::write(&path, "{").unwrap();
        assert_eq!(LocalMcp::in_use(&path), None, "malformed");
    }

    #[test]
    fn a_server_removes_only_its_own_file() {
        let dir = temp_dir("server");
        let path = LocalMcpServer::path_beside(&dir.join(LOCAL_MCP_FILE));
        let server = LocalMcpServer {
            pid: 7,
            version: "1.2.3".into(),
            listen: LOCAL_MCP_LISTEN.into(),
            with_app: true,
            started: 1,
            exe: "/bin/kumo-mcp".into(),
            remote_listen: None,
        };
        server.save(&path).unwrap();
        LocalMcpServer::remove_if(&path, 8);
        assert_eq!(LocalMcpServer::load(&path), Some(server));
        LocalMcpServer::remove_if(&path, 7);
        assert!(!path.exists());
    }
}
