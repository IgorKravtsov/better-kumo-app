//! kumo-mcp for this computer's agents, run by Better Kumo Desktop: `kumo-mcp serve-http --local`
//! on the loopback, started and stopped with the app (or left running when the user keeps it).
//! A stdio kumo-mcp started by an agent passes its calls on to it instead of connecting itself.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::agents::{config_path, save_atomically};
use crate::error::Result;

/// Written by Better Kumo Desktop.
pub const LOCAL_MCP_FILE: &str = "mcp-local.json";
/// Written by the server itself while it listens.
pub const LOCAL_MCP_SERVER_FILE: &str = "mcp-local-server.json";
/// Not 8788, where a `kumo-mcp serve-http` for other computers may run.
pub const LOCAL_MCP_LISTEN: &str = "127.0.0.1:8789";

/// Better Kumo Desktop serves this computer's agents. Saved on every start of the app.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalMcp {
    pub listen: String,
    /// The app's program: once it is gone (uninstalled), kumo-mcp works on its own again.
    pub app: PathBuf,
    /// The server keeps running after the app quits (a background service starts it at login).
    #[serde(default)]
    pub keep_running: bool,
}

impl LocalMcp {
    pub fn default_path() -> PathBuf {
        config_path(LOCAL_MCP_FILE)
    }

    /// Missing or malformed: the app does not serve agents.
    pub fn load(path: &Path) -> Option<Self> {
        let text = std::fs::read_to_string(path).ok()?;
        serde_json::from_str(&text).ok()
    }

    /// The app still serves agents: the file is there and so is the app.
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

/// The running server: which process and which version, so the app can replace an older one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalMcpServer {
    pub pid: u32,
    pub version: String,
    pub listen: String,
    /// Started by the app and ends with it, or left running on its own.
    #[serde(default)]
    pub with_app: bool,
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

    /// Removes the file if it still names process `pid`: a newer server may have replaced it.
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
        };
        server.save(&path).unwrap();
        LocalMcpServer::remove_if(&path, 8);
        assert_eq!(LocalMcpServer::load(&path), Some(server));
        LocalMcpServer::remove_if(&path, 7);
        assert!(!path.exists());
    }
}
