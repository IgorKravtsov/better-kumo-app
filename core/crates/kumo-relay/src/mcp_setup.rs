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
    /// How the agent reaches kumo: "command" (it starts it), "url" (it connects to a server) or
    /// "missing" (it starts a program that is no longer there).
    pub how: Option<&'static str>,
    pub add: String,
    /// Replaces the registration with this computer's kumo-mcp, keeping its options; none when it
    /// starts kumo-mcp through another program (e.g. `env`), whose arguments can't be carried over.
    pub again: Option<String>,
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
    /// `kumo-mcp save-remote` for the other computer, whose system the page can't know.
    pub save: SaveCommands,
    pub serving: bool,
    #[serde(skip)]
    pub listen: Option<std::net::SocketAddrV4>,
}

/// scripts/kumo-mcp.sh, which the release workflow publishes to GitHub Pages.
const LINUX_INSTALL_SCRIPT: &str = "https://igorkravtsov.github.io/better-kumo-app/kumo-mcp.sh";

#[derive(Serialize, Debug, Clone, PartialEq)]
pub struct SaveCommands {
    pub macos: String,
    pub windows: String,
    pub linux: String,
    pub linux_install: String,
}

#[derive(Serialize, Debug)]
pub struct McpSetup {
    /// This computer's system, which the page words its own steps for: "macos", "windows" or "linux".
    pub platform: &'static str,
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
    let claude_config = read(&home.join(".claude.json"));
    let codex_config = read(&codex_home.join("config.toml"));
    let claude = claude_server(&claude_config);
    let codex = codex_server(&codex_config);
    let claude_command = claude_command(&claude_config);
    let codex_command = codex_command(&codex_config);
    let claude_add = format!("claude mcp add --scope user {SERVER} -- {quoted}");
    let claude_remove = format!("claude mcp remove --scope user {SERVER}");
    let codex_add = format!("codex mcp add {SERVER} -- {quoted}");
    let codex_remove = format!("codex mcp remove {SERVER}");
    McpSetup {
        agents: vec![
            AgentSetup {
                agent: "Claude Code",
                added: claude.is_some(),
                how: how(claude.as_deref(), claude_command.as_ref()),
                runs: claude,
                again: again(
                    &claude_remove,
                    &claude_add,
                    claude_command.as_ref(),
                    cfg!(windows),
                ),
                add: claude_add,
                remove: claude_remove,
            },
            AgentSetup {
                agent: "Codex",
                added: codex.is_some(),
                how: how(codex.as_deref(), codex_command.as_ref()),
                runs: codex,
                again: again(
                    &codex_remove,
                    &codex_add,
                    codex_command.as_ref(),
                    cfg!(windows),
                ),
                add: codex_add,
                remove: codex_remove,
            },
        ],
        platform: match std::env::consts::OS {
            "macos" => "macos",
            "windows" => "windows",
            _ => "linux",
        },
        watch: format!("{} watch", posix_quote(&binary)),
        remote: remote(
            &invocation(&binary, cfg!(windows)),
            crate::network::agent_address(),
        ),
        binary,
    }
}

/// [`current`] for a kumo-mcp that Better Kumo Desktop runs on `bind`: other computers reach it
/// there, not on the default port and address.
pub fn current_serving_on(bind: std::net::SocketAddr) -> McpSetup {
    let mut setup = current();
    let address = match bind.ip() {
        ip if ip.is_unspecified() => crate::network::agent_address(),
        std::net::IpAddr::V4(ip) => {
            Some((crate::network::classify(ip).unwrap_or("This address"), ip))
        }
        std::net::IpAddr::V6(_) => None,
    };
    setup.remote = remote_on(
        &invocation(&setup.binary, cfg!(windows)),
        address,
        bind.port(),
    );
    setup
}

fn remote(program: &str, address: Option<(&'static str, std::net::Ipv4Addr)>) -> RemoteSetup {
    remote_on(program, address, HTTP_PORT)
}

fn remote_on(
    program: &str,
    address: Option<(&'static str, std::net::Ipv4Addr)>,
    port: u16,
) -> RemoteSetup {
    let (network, host, listen) = match address {
        Some((label, ip)) => (
            Some(label),
            ip.to_string(),
            Some(std::net::SocketAddrV4::new(ip, port)),
        ),
        None => (None, "<this-computer>".into(), None),
    };
    let url = format!("http://{host}:{port}/mcp");
    RemoteSetup {
        network,
        serve: format!("{program} serve-http --listen {host}:{port}"),
        token: format!("{program} token"),
        rotate: format!("{program} token --rotate"),
        claude: format!(
            "claude mcp add --scope user --transport http {SERVER} {url} --header \"Authorization: Bearer <token>\""
        ),
        codex: format!("codex mcp add {SERVER} --url {url} --bearer-token-env-var KUMO_MCP_TOKEN"),
        save: save_commands(&url, App::this()),
        url,
        serving: false,
        listen,
    }
}

/// The app whose kumo-mcp the other computer most likely has: the one this Relay runs in.
#[derive(Clone, Copy, Debug, PartialEq)]
enum App {
    BetterKumo,
    /// The native client, which runs the Relay inside itself.
    Kumo,
}

impl App {
    fn this() -> App {
        let stem = std::env::current_exe()
            .ok()
            .and_then(|exe| exe.file_stem().map(|s| s.to_string_lossy().into_owned()));
        match stem {
            Some(s) if s.eq_ignore_ascii_case("kumo") => App::Kumo,
            _ => App::BetterKumo,
        }
    }
}

/// Whether this Relay runs inside Kumo (not Better Kumo).
pub(crate) fn runs_in_kumo() -> bool {
    App::this() == App::Kumo
}

fn save_commands(url: &str, app: App) -> SaveCommands {
    let (mac, win, linux) = match app {
        App::BetterKumo => ("Better Kumo", "Better Kumo", "kumo-mcp"),
        // The kumo package keeps its kumo-mcp beside the program: /usr/bin/kumo-mcp is better-kumo's.
        App::Kumo => ("Better Kumo Desktop", "Kumo", "/usr/lib/kumo/kumo-mcp"),
    };
    let macos = match app {
        // Kumo.app becomes Better Kumo Desktop.app only once it first quits.
        App::Kumo => format!(
            "k='/Applications/{mac}.app/Contents/MacOS/kumo-mcp'; [ -x \"$k\" ] || k=/Applications/Kumo.app/Contents/MacOS/kumo-mcp; \"$k\" save-remote --url {url}"
        ),
        App::BetterKumo => {
            format!("'/Applications/{mac}.app/Contents/MacOS/kumo-mcp' save-remote --url {url}")
        }
    };
    SaveCommands {
        macos,
        windows: format!(
            "& \"$env:LOCALAPPDATA\\Programs\\{win}\\kumo-mcp.exe\" save-remote --url '{url}'"
        ),
        linux: format!("{linux} save-remote --url {url}"),
        linux_install: format!("curl -fsSL {LINUX_INSTALL_SCRIPT} | sh -s -- --url {url}"),
    }
}

/// Call it off the async workers: it can block for up to a second.
pub fn probe(remote: &mut RemoteSetup) {
    remote.serving = remote.listen.is_some_and(answers_as_kumo_mcp);
}

/// Another program may hold the port, so only kumo-mcp's own refusal of a request without its
/// token counts.
fn answers_as_kumo_mcp(addr: std::net::SocketAddrV4) -> bool {
    use std::io::{Read, Write};
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(900);
    let left = || {
        deadline
            .checked_duration_since(std::time::Instant::now())
            .filter(|d| !d.is_zero())
    };
    let Some(Ok(mut stream)) =
        left().map(|t| std::net::TcpStream::connect_timeout(&addr.into(), t))
    else {
        return false;
    };
    let _ = stream.set_write_timeout(left());
    if stream
        .write_all(format!("GET /mcp HTTP/1.0\r\nHost: {addr}\r\n\r\n").as_bytes())
        .is_err()
    {
        return false;
    }
    let mut reply = Vec::new();
    let mut chunk = [0u8; 1024];
    while reply.len() < 4096 {
        let Some(t) = left() else { break };
        if stream.set_read_timeout(Some(t)).is_err() {
            break;
        }
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => break,
            Ok(n) => reply.extend_from_slice(&chunk[..n]),
        }
        if is_kumo_refusal(&reply) {
            return true;
        }
    }
    is_kumo_refusal(&reply)
}

fn is_kumo_refusal(reply: &[u8]) -> bool {
    let reply = String::from_utf8_lossy(reply);
    let Some((head, body)) = reply.split_once("\r\n\r\n") else {
        return false;
    };
    let status = head.lines().next().unwrap_or_default();
    status.starts_with("HTTP/1.")
        && status.split(' ').nth(1) == Some("401")
        && body.starts_with(KUMO_MCP_REFUSAL)
}

const KUMO_MCP_REFUSAL: &str = "missing or wrong bearer token";

type Command = (String, Vec<String>);

/// "missing" only when the path is known to be gone: an unreachable network drive is not.
fn how(runs: Option<&str>, command: Option<&Command>) -> Option<&'static str> {
    runs?;
    Some(match command {
        None => "url",
        Some((c, _))
            if Path::new(c).is_absolute() && Path::new(c).try_exists().ok() == Some(false) =>
        {
            "missing"
        }
        Some(_) => "command",
    })
}

/// Windows PowerShell 5 has no `&&`.
fn again(remove: &str, add: &str, command: Option<&Command>, windows: bool) -> Option<String> {
    let args = match command {
        None => &[][..],
        Some((program, args)) => {
            let name = Path::new(program.rsplit(['/', '\\']).next().unwrap_or(program));
            if name.file_stem().and_then(|s| s.to_str()) != Some("kumo-mcp") {
                return None;
            }
            &args[..]
        }
    };
    let options: String = args
        .iter()
        .map(|a| format!(" {}", literal(a, windows)))
        .collect();
    let then = if windows { ";" } else { " &&" };
    Some(format!("{remove}{then} {add}{options}"))
}

/// An argument the shell passes on unchanged: PowerShell expands `$` inside double quotes.
fn literal(arg: &str, windows: bool) -> String {
    if windows {
        let plain = !arg.is_empty()
            && arg
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "/._-:\\=".contains(c));
        if plain {
            arg.into()
        } else {
            format!("'{}'", arg.replace('\'', "''"))
        }
    } else {
        posix_quote(arg)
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

fn claude_command(config: &str) -> Option<Command> {
    let config: Value = serde_json::from_str(config).ok()?;
    let server = config.get("mcpServers")?.get(SERVER)?;
    let args = server
        .get("args")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default();
    Some((server.get("command")?.as_str()?.into(), args))
}

fn codex_command(config: &str) -> Option<Command> {
    let config: toml::Table = toml::from_str(config).ok()?;
    let server = config.get("mcp_servers")?.get(SERVER)?;
    let args = server
        .get("args")
        .and_then(toml::Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default();
    Some((server.get("command")?.as_str()?.into(), args))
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
    fn remote_agents_use_the_port_kumo_serves_on() {
        let r = remote_on(
            "kumo-mcp",
            Some(("This address", std::net::Ipv4Addr::new(10, 1, 2, 3))),
            9000,
        );
        assert_eq!(r.url, "http://10.1.2.3:9000/mcp");
        assert_eq!(
            r.listen,
            Some(std::net::SocketAddrV4::new(
                std::net::Ipv4Addr::new(10, 1, 2, 3),
                9000
            ))
        );
        assert!(
            r.claude.contains("http://10.1.2.3:9000/mcp"),
            "{}",
            r.claude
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
            r.save.linux,
            "kumo-mcp save-remote --url http://100.84.12.7:8788/mcp"
        );
        assert_eq!(
            r.save.linux_install,
            "curl -fsSL https://igorkravtsov.github.io/better-kumo-app/kumo-mcp.sh | sh -s -- --url http://100.84.12.7:8788/mcp"
        );
        assert_eq!(
            r.save.macos,
            "'/Applications/Better Kumo.app/Contents/MacOS/kumo-mcp' save-remote --url http://100.84.12.7:8788/mcp"
        );
        assert_eq!(
            r.save.windows,
            r#"& "$env:LOCALAPPDATA\Programs\Better Kumo\kumo-mcp.exe" save-remote --url 'http://100.84.12.7:8788/mcp'"#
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
    fn kumo_s_relay_points_the_other_computer_at_kumo_s_kumo_mcp() {
        let save = save_commands("http://h:8788/mcp", App::Kumo);
        assert_eq!(
            save.macos,
            r#"k='/Applications/Better Kumo Desktop.app/Contents/MacOS/kumo-mcp'; [ -x "$k" ] || k=/Applications/Kumo.app/Contents/MacOS/kumo-mcp; "$k" save-remote --url http://h:8788/mcp"#
        );
        assert_eq!(
            save.windows,
            r#"& "$env:LOCALAPPDATA\Programs\Kumo\kumo-mcp.exe" save-remote --url 'http://h:8788/mcp'"#
        );
        assert_eq!(
            save.linux,
            "/usr/lib/kumo/kumo-mcp save-remote --url http://h:8788/mcp"
        );
        assert_eq!(
            save_commands("u", App::BetterKumo).linux,
            "kumo-mcp save-remote --url u"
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
        assert_eq!(r.listen, None);
    }

    fn answering(reply: &'static str) -> (std::net::SocketAddrV4, std::thread::JoinHandle<()>) {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let thread = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0u8; 512];
            let _ = stream.read(&mut request);
            let _ = stream.write_all(reply.as_bytes());
        });
        (
            std::net::SocketAddrV4::new(std::net::Ipv4Addr::LOCALHOST, port),
            thread,
        )
    }

    #[test]
    fn only_kumo_mcp_counts_as_the_running_server() {
        let mut r = remote(
            "kumo-mcp",
            Some(("Same Wi-Fi", std::net::Ipv4Addr::LOCALHOST)),
        );
        let (addr, thread) = answering(
            "HTTP/1.0 401 Unauthorized\r\nwww-authenticate: Bearer\r\n\r\nmissing or wrong bearer token\n",
        );
        r.listen = Some(addr);
        probe(&mut r);
        thread.join().unwrap();
        assert!(r.serving);

        let (addr, thread) = answering(
            "HTTP/1.0 200 OK\r\nx-note: 401 \r\n\r\nnot a missing or wrong bearer token page\n",
        );
        r.listen = Some(addr);
        probe(&mut r);
        thread.join().unwrap();
        assert!(!r.serving, "another program on the port");

        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        r.listen = Some(match listener.local_addr().unwrap() {
            std::net::SocketAddr::V4(a) => a,
            _ => unreachable!(),
        });
        let drip = std::thread::spawn(move || {
            use std::io::Write;
            let (mut stream, _) = listener.accept().unwrap();
            for _ in 0..40 {
                if stream.write_all(b"x").is_err() {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
        });
        let started = std::time::Instant::now();
        probe(&mut r);
        assert!(!r.serving, "a program that answers slowly");
        assert!(started.elapsed() < std::time::Duration::from_secs(2));
        drip.join().unwrap();

        let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        r.listen = Some(match free.local_addr().unwrap() {
            std::net::SocketAddr::V4(a) => a,
            _ => unreachable!(),
        });
        drop(free);
        probe(&mut r);
        assert!(!r.serving, "nothing listening");

        let mut none = remote("kumo-mcp", None);
        probe(&mut none);
        assert!(!none.serving);
    }

    #[test]
    fn tells_how_an_agent_reaches_kumo() {
        let cmd = |c: &str| (c.to_string(), Vec::new());
        assert_eq!(how(None, None), None);
        assert_eq!(how(Some("http://x:8788/mcp"), None), Some("url"));
        assert_eq!(
            how(Some("kumo-mcp"), Some(&cmd("kumo-mcp"))),
            Some("command")
        );
        let gone = std::env::temp_dir()
            .join("better-kumo-no-such-dir")
            .join("kumo-mcp");
        let gone = gone.to_str().unwrap();
        assert_eq!(how(Some(gone), Some(&cmd(gone))), Some("missing"));
        let here = std::env::current_exe().unwrap();
        let here = here.to_str().unwrap();
        assert_eq!(how(Some(here), Some(&cmd(here))), Some("command"));
        let config = r#"{"mcpServers":{"kumo":{"type":"http","url":"http://x:8788/mcp"}}}"#;
        assert_eq!(claude_command(config), None);
        assert_eq!(claude_server(config).as_deref(), Some("http://x:8788/mcp"));
        assert_eq!(
            codex_command(
                "[mcp_servers.kumo]\ncommand = \"/usr/bin/kumo-mcp\"\nargs = [\"--read-only\"]\n"
            ),
            Some(("/usr/bin/kumo-mcp".into(), vec!["--read-only".into()]))
        );
    }

    #[test]
    fn adding_again_keeps_the_options() {
        let command = ("/old/kumo-mcp".to_string(), vec!["--read-only".to_string()]);
        assert_eq!(
            again(
                "codex mcp remove kumo",
                "codex mcp add kumo -- /new/kumo-mcp",
                Some(&command),
                false
            ),
            Some("codex mcp remove kumo && codex mcp add kumo -- /new/kumo-mcp --read-only".into())
        );
        assert_eq!(again("r", "a", None, false).as_deref(), Some("r && a"));
        assert_eq!(again("r", "a", None, true).as_deref(), Some("r; a"));
        let windows = (
            r"C:\Old\kumo-mcp.exe".to_string(),
            vec!["--self-only".to_string()],
        );
        assert_eq!(
            again("r", "a", Some(&windows), true).as_deref(),
            Some("r; a --self-only")
        );
        let launcher = (
            "/usr/bin/env".to_string(),
            vec!["kumo-mcp".to_string(), "--read-only".to_string()],
        );
        assert_eq!(again("r", "a", Some(&launcher), false), None);
    }

    #[test]
    fn carried_over_arguments_stay_literal() {
        assert_eq!(literal("--read-only", true), "--read-only");
        assert_eq!(
            literal(r"C:\Users\a$b\s.json", true),
            r"'C:\Users\a$b\s.json'"
        );
        assert_eq!(literal("it's", true), "'it''s'");
        assert_eq!(literal("/a b/$x", false), "'/a b/$x'");
    }

    #[test]
    fn paths_with_spaces_are_quoted_for_the_shell() {
        assert_eq!(shell_quote("/usr/bin/kumo-mcp"), "/usr/bin/kumo-mcp");
        if !cfg!(windows) {
            assert_eq!(shell_quote("/A B/it's"), r"'/A B/it'\''s'");
        }
    }
}
