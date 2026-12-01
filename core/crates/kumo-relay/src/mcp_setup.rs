use std::path::{Path, PathBuf};

use serde::Serialize;
use serde_json::Value;

const SERVER: &str = "kumo";
const HTTP_PORT: u16 = 8788;

#[derive(Serialize, Debug, Clone, PartialEq)]
pub struct AgentSetup {
    pub agent: &'static str,
    pub added: bool,
    pub runs: Option<String>,
    pub add: String,
    pub remove: String,
}

#[derive(Serialize, Debug, Clone, PartialEq)]
pub struct RemoteSetup {
    pub network: Option<&'static str>,
    pub serve: String,
    pub token: String,
    pub rotate: String,
    pub url: String,
    pub claude: String,
    pub codex: String,
    pub save: String,
}

#[derive(Serialize, Debug)]
pub struct McpSetup {
    pub binary: String,
    pub watch: String,
    pub agents: Vec<AgentSetup>,
    pub remote: RemoteSetup,
}

pub fn current() -> McpSetup {
    let home = std::env::home_dir().unwrap_or_default();
    let codex_home = std::env::var_os("CODEX_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".codex"));
    let binary = binary_path();
    let quoted = shell_quote(&binary);
    let claude = claude_server(&read(&home.join(".claude.json")));
    let codex = codex_server(&read(&codex_home.join("config.toml")));
    McpSetup {
        agents: vec![
            AgentSetup {
                agent: "Claude Code",
                added: claude.is_some(),
                runs: claude,
                add: format!("claude mcp add --scope user {SERVER} -- {quoted}"),
                remove: format!("claude mcp remove --scope user {SERVER}"),
            },
            AgentSetup {
                agent: "Codex",
                added: codex.is_some(),
                runs: codex,
                add: format!("codex mcp add {SERVER} -- {quoted}"),
                remove: format!("codex mcp remove {SERVER}"),
            },
        ],
        watch: format!("{} watch", posix_quote(&binary)),
        remote: remote(
            &invocation(&binary, cfg!(windows)),
            crate::network::agent_address(),
        ),
        binary,
    }
}

fn remote(program: &str, address: Option<(&'static str, std::net::Ipv4Addr)>) -> RemoteSetup {
    let (network, host) = match address {
        Some((label, ip)) => (Some(label), ip.to_string()),
        None => (None, "<this-computer>".into()),
    };
    let url = format!("http://{host}:{HTTP_PORT}/mcp");
    RemoteSetup {
        network,
        serve: format!("{program} serve-http --listen {host}:{HTTP_PORT}"),
        token: format!("{program} token"),
        rotate: format!("{program} token --rotate"),
        claude: format!(
            "claude mcp add --scope user --transport http {SERVER} {url} --header \"Authorization: Bearer <token>\""
        ),
        codex: format!("codex mcp add {SERVER} --url {url} --bearer-token-env-var KUMO_MCP_TOKEN"),
        save: format!("kumo-mcp save-remote --url {url}"),
        url,
    }
}

/// The program as PowerShell runs it on Windows: a quoted path needs `&`, and single quotes keep
/// `$` and backticks literal.
fn invocation(path: &str, windows: bool) -> String {
    if !windows {
        posix_quote(path)
    } else if !path.is_empty()
        && path
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "/._-:\\".contains(c))
    {
        path.into()
    } else {
        format!("& '{}'", path.replace('\'', "''"))
    }
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_default()
}

fn binary_path() -> String {
    let name = if cfg!(windows) {
        "kumo-mcp.exe"
    } else {
        "kumo-mcp"
    };
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|dir| dir.join(name)))
        .filter(|path| path.is_file())
        .map(|path| path.display().to_string())
        .unwrap_or_else(|| "kumo-mcp".into())
}

fn shell_quote(text: &str) -> String {
    let plain = text
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || "/._-:\\".contains(c));
    if plain {
        text.into()
    } else if cfg!(windows) {
        format!("\"{text}\"")
    } else {
        format!("'{}'", text.replace('\'', r"'\''"))
    }
}

/// The watch prompt runs in the agent's shell, which is POSIX even on Windows (Git Bash).
fn posix_quote(text: &str) -> String {
    if !text.is_empty()
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "/._-:".contains(c))
    {
        text.into()
    } else {
        format!("'{}'", text.replace('\'', r"'\''"))
    }
}

fn command_line(command: Option<&str>, args: &[String]) -> Option<String> {
    let command = command?;
    Some(
        std::iter::once(command)
            .chain(args.iter().map(String::as_str))
            .map(shell_quote)
            .collect::<Vec<_>>()
            .join(" "),
    )
}

fn claude_server(config: &str) -> Option<String> {
    let config: Value = serde_json::from_str(config).ok()?;
    let server = config.get("mcpServers")?.get(SERVER)?;
    let args: Vec<String> = server
        .get("args")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default();
    command_line(server.get("command").and_then(Value::as_str), &args)
        .or_else(|| server.get("url").and_then(Value::as_str).map(String::from))
}

fn codex_server(config: &str) -> Option<String> {
    let config: toml::Table = toml::from_str(config).ok()?;
    let server = config.get("mcp_servers")?.get(SERVER)?;
    if server.get("enabled").and_then(toml::Value::as_bool) == Some(false) {
        return None;
    }
    let args: Vec<String> = server
        .get("args")
        .and_then(toml::Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default();
    command_line(server.get("command").and_then(toml::Value::as_str), &args).or_else(|| {
        server
            .get("url")
            .and_then(toml::Value::as_str)
            .map(String::from)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claude_code_shows_the_command_it_runs() {
        let config = r#"{"mcpServers":{"kumo":{"type":"stdio","command":"/Applications/Better Kumo.app/Contents/MacOS/kumo-mcp","args":["--read-only"]}}}"#;
        assert_eq!(
            claude_server(config).as_deref(),
            Some("'/Applications/Better Kumo.app/Contents/MacOS/kumo-mcp' --read-only")
        );
    }

    #[test]
    fn claude_code_without_kumo_is_not_added() {
        assert_eq!(
            claude_server(r#"{"mcpServers":{"other":{"command":"x"}}}"#),
            None
        );
        assert_eq!(claude_server(""), None);
    }

    #[test]
    fn codex_shows_the_command_it_runs() {
        let config = "[mcp_servers.kumo]\ncommand = \"/usr/bin/kumo-mcp\"\nargs = []\n";
        assert_eq!(codex_server(config).as_deref(), Some("/usr/bin/kumo-mcp"));
    }

    #[test]
    fn a_disabled_codex_server_is_not_added() {
        let config = "[mcp_servers.kumo]\ncommand = \"kumo-mcp\"\nenabled = false\n";
        assert_eq!(codex_server(config), None);
    }

    #[test]
    fn the_watch_command_is_quoted_for_a_posix_shell() {
        assert_eq!(posix_quote("/usr/bin/kumo-mcp"), "/usr/bin/kumo-mcp");
        assert_eq!(
            posix_quote(r"C:\Program Files\Better Kumo\kumo-mcp.exe"),
            r"'C:\Program Files\Better Kumo\kumo-mcp.exe'"
        );
        assert_eq!(
            posix_quote(r"C:\kumo\kumo-mcp.exe"),
            r"'C:\kumo\kumo-mcp.exe'"
        );
    }

    #[test]
    fn remote_agents_use_the_tailscale_address() {
        let r = remote(
            "/usr/bin/kumo-mcp",
            Some(("Tailscale", std::net::Ipv4Addr::new(100, 84, 12, 7))),
        );
        assert_eq!(r.network, Some("Tailscale"));
        assert_eq!(
            r.serve,
            "/usr/bin/kumo-mcp serve-http --listen 100.84.12.7:8788"
        );
        assert_eq!(r.token, "/usr/bin/kumo-mcp token");
        assert_eq!(r.url, "http://100.84.12.7:8788/mcp");
        assert_eq!(
            r.save,
            "kumo-mcp save-remote --url http://100.84.12.7:8788/mcp"
        );
        assert!(
            r.claude
                .contains("--transport http kumo http://100.84.12.7:8788/mcp"),
            "{}",
            r.claude
        );
        assert!(
            r.codex.contains("--url http://100.84.12.7:8788/mcp"),
            "{}",
            r.codex
        );
    }

    #[test]
    fn a_windows_program_with_spaces_is_run_with_the_call_operator() {
        let program = invocation(r"C:\Users\a$b\Better Kumo\kumo-mcp.exe", true);
        assert_eq!(program, r"& 'C:\Users\a$b\Better Kumo\kumo-mcp.exe'");
        let r = remote(&program, None);
        assert!(r.serve.starts_with("& 'C:"), "{}", r.serve);
        assert!(r.token.starts_with("& 'C:"), "{}", r.token);
        assert!(r.rotate.starts_with("& 'C:"), "{}", r.rotate);
        assert_eq!(
            invocation(r"C:\kumo\kumo-mcp.exe", true),
            r"C:\kumo\kumo-mcp.exe"
        );
        assert_eq!(
            invocation(r"C:\it's\kumo-mcp.exe", true),
            r"& 'C:\it''s\kumo-mcp.exe'"
        );
        assert_eq!(invocation(r"/a\b/kumo-mcp", false), r"'/a\b/kumo-mcp'");
    }

    #[test]
    fn without_a_network_address_remote_agents_get_a_placeholder() {
        let r = remote("kumo-mcp", None);
        assert_eq!(r.network, None);
        assert_eq!(r.serve, "kumo-mcp serve-http --listen <this-computer>:8788");
        assert_eq!(r.url, "http://<this-computer>:8788/mcp");
    }

    #[test]
    fn paths_with_spaces_are_quoted_for_the_shell() {
        assert_eq!(shell_quote("/usr/bin/kumo-mcp"), "/usr/bin/kumo-mcp");
        if !cfg!(windows) {
            assert_eq!(shell_quote("/A B/it's"), r"'/A B/it'\''s'");
        }
    }
}
