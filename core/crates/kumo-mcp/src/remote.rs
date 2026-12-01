//! The URL and token are saved by the user, so an agent can watch a `serve-http` without seeing the token.

use std::io::{BufRead, IsTerminal};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::io::{AsyncWrite, AsyncWriteExt};

use crate::http;
use crate::server::{RuleParams, url_encode};

const REMOTE_FILE: &str = "mcp-remote.toml";
/// The server sends a heartbeat every minute; this long without a line means the link is gone.
const SILENCE: Duration = Duration::from_secs(150);
const CONNECT: Duration = Duration::from_secs(10);
const ANSWER: Duration = Duration::from_secs(30);
const LAST_LINE: Duration = Duration::from_secs(1);
const MAX_LINE: usize = 1 << 20;
const MAX_ERROR_BODY: usize = 4096;

pub fn default_path() -> PathBuf {
    http::default_token_path().with_file_name(REMOTE_FILE)
}

// No Debug: it would print the token.
#[derive(Serialize, Deserialize)]
pub struct Remote {
    pub url: String,
    pub token: String,
}

fn check_url(url: &str) -> anyhow::Result<reqwest::Url> {
    let parsed = reqwest::Url::parse(url)
        .ok()
        .filter(|u| matches!(u.scheme(), "http" | "https") && u.host().is_some())
        // Not quoting the input: a malformed URL may still hold a password.
        .context("the URL is not an http:// or https:// URL like http://100.84.12.7:8788/mcp")?;
    if parsed.query().is_some()
        || parsed.fragment().is_some()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
    {
        bail!(
            "the URL must not have a query, a fragment or a user name; give the MCP server's URL as the agent uses it"
        );
    }
    Ok(parsed)
}

impl Remote {
    fn events_url(&self) -> anyhow::Result<reqwest::Url> {
        let mut url = check_url(&self.url)?;
        let path = url.path().trim_end_matches('/');
        let base = path.strip_suffix(http::MCP_PATH).unwrap_or(path);
        let events = format!("{base}/events");
        url.set_path(&events);
        Ok(url)
    }
}

pub fn save(path: &Path, url: &str) -> anyhow::Result<()> {
    let url = url.trim();
    check_url(url)?;
    let stdin = std::io::stdin();
    let token = if stdin.is_terminal() {
        rpassword::prompt_password(
            "Paste the token (run `kumo-mcp token` on the computer that runs serve-http), then press Enter: ",
        )?
    } else {
        let mut token = String::new();
        stdin.lock().read_line(&mut token)?;
        token
    };
    let token = token
        .trim()
        .trim_start_matches("Bearer ")
        .trim()
        .to_string();
    if token.len() < http::MIN_TOKEN_LEN {
        bail!(
            "that is not a kumo-mcp token (shorter than {} characters)",
            http::MIN_TOKEN_LEN
        );
    }
    let remote = Remote {
        url: url.to_string(),
        token,
    };
    http::write_private(path, &toml::to_string(&remote)?)?;
    eprintln!(
        "kumo-mcp: saved {} in {}; agents can now run `kumo-mcp watch --remote`",
        remote.url,
        path.display()
    );
    Ok(())
}

pub fn load(path: &Path) -> anyhow::Result<Remote> {
    let text = http::read_private(path)?.with_context(|| {
        format!(
            "{} does not exist; ask the user to run `kumo-mcp save-remote --url <the MCP server's URL>` once (Better Kumo → Settings → AI agents → Agents on another computer)",
            path.display()
        )
    })?;
    // The parser's error quotes the damaged line, which may hold the token.
    toml::from_str(&text).map_err(|_| {
        anyhow::anyhow!(
            "{} is damaged; ask the user to run `kumo-mcp save-remote` again",
            path.display()
        )
    })
}

// One rule goes as plain parameters, which older servers understand too, unless a value has
// a comma: the server splits the plain lists on commas.
fn query(rules: Option<&[RuleParams]>) -> anyhow::Result<String> {
    let Some(rules) = rules else {
        return Ok(String::new());
    };
    let has_comma = |rule: &RuleParams| {
        [&rule.people, &rule.kinds, &rule.places]
            .into_iter()
            .flatten()
            .flatten()
            .any(|v| v.contains(','))
    };
    if let [rule] = rules
        && !has_comma(rule)
    {
        // The label is always sent: an empty query would mean the saved rules.
        let label = rule
            .label
            .clone()
            .filter(|l| !l.trim().is_empty())
            .unwrap_or_else(|| "rule 1".into());
        let mut parts = vec![format!("label={}", url_encode(&label))];
        for (name, list) in [
            ("people", &rule.people),
            ("kinds", &rule.kinds),
            ("places", &rule.places),
        ] {
            if let Some(list) = list.as_ref().filter(|l| !l.is_empty()) {
                let values: Vec<String> = list.iter().map(|v| url_encode(v)).collect();
                parts.push(format!("{name}={}", values.join(",")));
            }
        }
        return Ok(format!("?{}", parts.join("&")));
    }
    Ok(format!(
        "?rules={}",
        url_encode(&serde_json::to_string(rules)?)
    ))
}

pub async fn watch(path: &Path, args: crate::watch::WatchArgs) -> anyhow::Result<()> {
    let mut out = tokio::io::stdout();
    let result = async {
        let rules = args.params()?;
        if let Some(rules) = &rules {
            crate::server::rules_from(rules)?;
        }
        let remote = load(path)?;
        let url = format!("{}{}", remote.events_url()?, query(rules.as_deref())?);
        tokio::select! {
            result = stream(&remote, &url, &mut out) => result,
            _ = tokio::signal::ctrl_c() => Ok(()),
        }
    }
    .await;
    // Returning would drop the runtime, which waits for a stdout write a stalled reader never takes.
    let Err(e) = result else {
        std::process::exit(0)
    };
    let line = json!({ "kind": "error", "text": format!("{e:#}") });
    let _ = tokio::time::timeout(LAST_LINE, write(&mut out, &line)).await;
    std::process::exit(1);
}

async fn stream(
    remote: &Remote,
    url: &str,
    out: &mut (impl AsyncWrite + Unpin),
) -> anyhow::Result<()> {
    let client = reqwest::Client::builder()
        .connect_timeout(CONNECT)
        .user_agent(concat!("kumo-mcp/", env!("CARGO_PKG_VERSION")))
        .build()?;
    let response = tokio::time::timeout(ANSWER, client.get(url).bearer_auth(&remote.token).send())
        .await
        .map_err(|_| anyhow::anyhow!("{} did not answer", remote.url))?
        .with_context(|| format!("cannot reach {}", remote.url))?;
    let status = response.status();
    if status == reqwest::StatusCode::UNAUTHORIZED {
        bail!(
            "{} refused the saved token; ask the user to save the current one with `kumo-mcp save-remote --url {}`",
            remote.url,
            crate::server::shell_quote(&remote.url)
        );
    }
    if !status.is_success() {
        let text = tokio::time::timeout(ANSWER, error_body(response))
            .await
            .unwrap_or_default();
        bail!("{} answered {status}: {}", remote.url, text.trim());
    }
    eprintln!(
        "kumo-mcp: watching {}; one JSON object per line on stdout, Ctrl-C to stop",
        remote.url
    );
    pass_lines(response, out).await
}

async fn error_body(mut response: reqwest::Response) -> String {
    let mut body = Vec::new();
    while body.len() < MAX_ERROR_BODY {
        match response.chunk().await {
            Ok(Some(chunk)) => body.extend_from_slice(&chunk),
            _ => break,
        }
    }
    body.truncate(MAX_ERROR_BODY);
    String::from_utf8_lossy(&body).into_owned()
}

async fn pass_lines(
    mut response: reqwest::Response,
    out: &mut (impl AsyncWrite + Unpin),
) -> anyhow::Result<()> {
    let mut pending = Vec::new();
    // Counted from the last whole line: bytes without a newline don't prove the stream is alive.
    let mut deadline = tokio::time::Instant::now() + SILENCE;
    loop {
        let chunk = tokio::time::timeout_at(deadline, response.chunk())
            .await
            .map_err(|_| anyhow::anyhow!("the server went silent; the connection is lost"))?
            .context("the connection to the server broke")?;
        let Some(chunk) = chunk else {
            bail!("the server ended the event stream");
        };
        pending.extend_from_slice(&chunk);
        if pending.len() > MAX_LINE && !pending.contains(&b'\n') {
            bail!("the server sent a line longer than {MAX_LINE} bytes");
        }
        while let Some(end) = pending.iter().position(|b| *b == b'\n') {
            deadline = tokio::time::Instant::now() + SILENCE;
            let line: Vec<u8> = pending.drain(..=end).collect();
            let Ok(value) = serde_json::from_slice::<Value>(&line) else {
                continue;
            };
            if value["kind"] == "heartbeat" {
                continue;
            }
            if value["kind"] == "error" {
                bail!(
                    "{}",
                    value["text"]
                        .as_str()
                        .unwrap_or("the server reported an error")
                );
            }
            write(out, &value).await?;
        }
    }
}

async fn write(out: &mut (impl AsyncWrite + Unpin), value: &Value) -> anyhow::Result<()> {
    out.write_all(format!("{value}\n").as_bytes()).await?;
    out.flush().await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(label: Option<&str>, people: &[&str]) -> RuleParams {
        RuleParams {
            label: label.map(Into::into),
            kinds: Some(vec!["message".into()]),
            people: Some(people.iter().map(|p| p.to_string()).collect()),
            places: None,
        }
    }

    #[test]
    fn the_events_url_sits_next_to_the_mcp_url() {
        let at = |url: &str| {
            Remote {
                url: url.into(),
                token: String::new(),
            }
            .events_url()
            .map(|u| u.to_string())
        };
        assert_eq!(
            at("http://100.1.2.3:8788/mcp").unwrap(),
            "http://100.1.2.3:8788/events"
        );
        assert_eq!(at("http://h:8788/mcp/").unwrap(), "http://h:8788/events");
        assert_eq!(at("https://h/kumo/mcp").unwrap(), "https://h/kumo/events");
        assert_eq!(at("http://h:8788").unwrap(), "http://h:8788/events");
        for bad in [
            "http://h/mcp?x=1",
            "http://h/mcp#x",
            "http://me:pw@h/mcp",
            "ftp://h/mcp",
            "http://user:SECRET@h:bad/mcp",
            "h:8788/mcp",
        ] {
            let err = format!("{:#}", at(bad).unwrap_err());
            assert!(!err.contains("SECRET"), "{err}");
        }
    }

    #[test]
    fn one_rule_uses_plain_parameters_and_several_use_json() {
        assert_eq!(query(None).unwrap(), "");
        assert_eq!(
            query(Some(&[rule(Some("Amy's"), &["Amy Smith"])])).unwrap(),
            "?label=Amy%27s&people=Amy%20Smith&kinds=message"
        );
        let any = RuleParams {
            label: None,
            kinds: None,
            people: None,
            places: None,
        };
        assert_eq!(query(Some(&[any])).unwrap(), "?label=rule%201");
        let comma = query(Some(&[rule(None, &["Smith, Amy"])])).unwrap();
        assert!(comma.starts_with("?rules=%5B"), "{comma}");
        let several = query(Some(&[rule(None, &["a"]), rule(None, &["b"])])).unwrap();
        assert!(several.starts_with("?rules=%5B"), "{several}");
    }

    #[tokio::test]
    async fn heartbeats_are_dropped_and_a_server_error_ends_the_watch() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let app = axum::Router::new().route(
            "/events",
            axum::routing::get(|headers: axum::http::HeaderMap| async move {
                assert_eq!(
                    headers["authorization"],
                    format!("Bearer {}", "t".repeat(64))
                );
                concat!(
                    "{\"kind\":\"heartbeat\"}\n",
                    "{\"kind\":\"message\",\"text\":\"hi\"}\n",
                    "{\"kind\":\"error\",\"text\":\"access off\"}\n",
                )
            }),
        );
        tokio::spawn(async move { axum::serve(listener, app).await });
        let remote = Remote {
            url: format!("http://{address}/mcp"),
            token: "t".repeat(64),
        };
        let mut out = Vec::new();
        let err = stream(&remote, remote.events_url().unwrap().as_str(), &mut out)
            .await
            .unwrap_err();
        assert_eq!(err.to_string(), "access off");
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "{\"kind\":\"message\",\"text\":\"hi\"}\n"
        );
        let wrong = Remote {
            token: "x".repeat(64),
            ..remote
        };
        let refused = Remote {
            url: format!("http://{address}/none/mcp"),
            ..wrong
        };
        let err = stream(
            &refused,
            refused.events_url().unwrap().as_str(),
            &mut Vec::new(),
        )
        .await
        .unwrap_err();
        assert!(err.to_string().contains("404"), "{err}");
    }

    #[tokio::test]
    async fn a_line_without_end_is_refused_once_too_long() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let app = axum::Router::new().route(
            "/events",
            axum::routing::get(|| async { "a".repeat(MAX_LINE + 10) }),
        );
        tokio::spawn(async move { axum::serve(listener, app).await });
        let remote = Remote {
            url: format!("http://{address}/mcp"),
            token: "t".repeat(64),
        };
        let err = stream(
            &remote,
            remote.events_url().unwrap().as_str(),
            &mut Vec::new(),
        )
        .await
        .unwrap_err();
        assert!(err.to_string().contains("longer than"), "{err}");
    }

    #[test]
    fn the_saved_remote_is_private_and_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(REMOTE_FILE);
        let remote = Remote {
            url: "http://h:8788/mcp".into(),
            token: "t".repeat(64),
        };
        http::write_private(&path, &toml::to_string(&remote).unwrap()).unwrap();
        let loaded = load(&path).unwrap();
        assert_eq!(loaded.url, remote.url);
        assert!(loaded.token == remote.token);
        let secret = "s3cret-".repeat(8);
        std::fs::write(
            &path,
            format!("url = \"http://h/mcp\"\ntoken = \"{secret}\n"),
        )
        .unwrap();
        let damaged = format!("{:#}", load(&path).err().unwrap());
        assert!(!damaged.contains("s3cret"), "{damaged}");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
            assert!(load(&path).is_err());
        }
        let missing = load(&dir.path().join("none.toml"))
            .err()
            .unwrap()
            .to_string();
        assert!(missing.contains("kumo-mcp save-remote"), "{missing}");
    }
}
