//! The URL and token are saved by the user, so an agent can use a `serve-http` (events, files) without seeing the token.

use std::io::{BufRead, IsTerminal};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::io::{AsyncWrite, AsyncWriteExt};

use crate::attachments::MAX_UPLOAD_BYTES;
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
/// Bytes, below the 255 most file systems allow for one name.
const MAX_NAME: usize = 200;
/// Long enough to send the largest upload over a slow link.
const TRANSFER: Duration = Duration::from_secs(600);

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
    /// `encoded` is the path after the server's prefix, already percent-encoded.
    fn endpoint(&self, encoded: &str) -> anyhow::Result<reqwest::Url> {
        let mut url = check_url(&self.url)?;
        let path = url.path().trim_end_matches('/');
        let base = path.strip_suffix(http::MCP_PATH).unwrap_or(path);
        let full = format!("{base}/{encoded}");
        url.set_path(&full);
        Ok(url)
    }

    fn events_url(&self) -> anyhow::Result<reqwest::Url> {
        self.endpoint("events")
    }

    /// Sends `request` with the token; an answer other than success becomes an error.
    async fn send(
        &self,
        request: reqwest::RequestBuilder,
        limit: Duration,
    ) -> anyhow::Result<reqwest::Response> {
        let response = tokio::time::timeout(limit, request.bearer_auth(&self.token).send())
            .await
            .map_err(|_| anyhow::anyhow!("{} did not answer", self.url))?
            .with_context(|| format!("cannot reach {}", self.url))?;
        let status = response.status();
        if status == reqwest::StatusCode::UNAUTHORIZED {
            bail!(
                "{} refused the saved token; ask the user to save the current one with `kumo-mcp save-remote --url {}`",
                self.url,
                crate::server::shell_quote(&self.url)
            );
        }
        if !status.is_success() {
            let text = tokio::time::timeout(ANSWER, error_body(response))
                .await
                .unwrap_or_default();
            bail!("{} answered {status}: {}", self.url, text.trim());
        }
        Ok(response)
    }
}

fn client() -> anyhow::Result<reqwest::Client> {
    // A redirect could carry an upload's bytes to another server.
    Ok(reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(CONNECT)
        .user_agent(concat!("kumo-mcp/", env!("CARGO_PKG_VERSION")))
        .build()?)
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
            "{} does not exist; ask the user to run `kumo-mcp save-remote --url <the MCP server's URL>` once (Better Kumo → Settings → AI agents (MCP) → Agents on another computer)",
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
    watch_with(|| load(path), args).await
}

/// `watch --remote`, or a plain `watch` on a computer where Better Kumo Desktop serves agents.
pub async fn watch_with(
    remote: impl FnOnce() -> anyhow::Result<Remote>,
    args: crate::watch::WatchArgs,
) -> anyhow::Result<()> {
    let mut out = tokio::io::stdout();
    let result = async {
        let rules = args.params()?;
        if let Some(rules) = &rules {
            crate::server::rules_from(rules)?;
        }
        let remote = remote()?;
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
    let response = remote.send(client()?.get(url), ANSWER).await?;
    eprintln!(
        "kumo-mcp: watching {}; one JSON object per line on stdout, Ctrl-C to stop",
        remote.url
    );
    pass_lines(response, out).await
}

pub async fn upload(path: &Path, file: &Path) -> anyhow::Result<()> {
    use std::io::Read;
    let remote = load(path)?;
    let name = file
        .file_name()
        .and_then(|n| n.to_str())
        .with_context(|| format!("{} has no usable file name", file.display()))?;
    let cannot = || format!("cannot read {}", file.display());
    let opened = std::fs::File::open(file).with_context(cannot)?;
    if !opened.metadata().with_context(cannot)?.is_file() {
        bail!("{} is not a file", file.display());
    }
    // Limited on the read itself: the file may grow after its size was checked.
    let mut bytes = Vec::new();
    opened
        .take(MAX_UPLOAD_BYTES + 1)
        .read_to_end(&mut bytes)
        .with_context(cannot)?;
    if bytes.len() as u64 > MAX_UPLOAD_BYTES {
        bail!(
            "{} is larger than {} MB",
            file.display(),
            MAX_UPLOAD_BYTES / 1024 / 1024
        );
    }
    let url = remote.endpoint(&format!("files/{}", url_encode(name)))?;
    let mut response = remote
        .send(client()?.put(url).body(bytes), TRANSFER)
        .await?;
    let body = tokio::time::timeout(ANSWER, read_answer(&mut response))
        .await
        .map_err(|_| anyhow::anyhow!("the server did not finish its answer"))??;
    let answer: Value = serde_json::from_slice(&body).context("the server's answer is not JSON")?;
    println!("{answer}");
    Ok(())
}

pub async fn download(
    path: &Path,
    channel: &str,
    message_id: i64,
    output: Option<PathBuf>,
) -> anyhow::Result<()> {
    let remote = load(path)?;
    let mut url = remote.endpoint("attachment")?;
    url.query_pairs_mut()
        .append_pair("channel", channel)
        .append_pair("message_id", &message_id.to_string());
    // The server answers only once it has fetched the whole file from Kumospace.
    let mut response = remote.send(client()?.get(url), TRANSFER).await?;
    let header = |name| {
        response
            .headers()
            .get(name)
            .and_then(|v| v.to_str().ok())
            .map(str::to_string)
    };
    let disposition = header(reqwest::header::CONTENT_DISPOSITION);
    // A proxy's login page also answers 200; only the server's own answer names an attachment.
    if response.status() != reqwest::StatusCode::OK
        || !disposition
            .as_deref()
            .is_some_and(|d| d.trim_start().starts_with("attachment"))
    {
        bail!(
            "{} did not answer with a file ({}); is the saved URL a kumo-mcp serve-http?",
            remote.url,
            response.status()
        );
    }
    let mime_type = header(reqwest::header::CONTENT_TYPE);
    let target = output.unwrap_or_else(|| PathBuf::from(file_name(disposition.as_deref())));
    let partial = partial_path(&target)?;
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&partial)
        .with_context(|| format!("cannot create {}", partial.display()))?;
    let written = async {
        let mut bytes = 0u64;
        while let Some(chunk) = tokio::time::timeout(ANSWER, response.chunk())
            .await
            .map_err(|_| anyhow::anyhow!("the server stopped sending the file"))?
            .context("the connection to the server broke")?
        {
            std::io::Write::write_all(&mut file, &chunk)?;
            bytes += chunk.len() as u64;
        }
        file.sync_all()?;
        drop(file);
        // A hard link never replaces a file, unlike a rename; the name comes from the sender.
        std::fs::hard_link(&partial, &target).with_context(|| {
            format!(
                "cannot create {}; if it exists, pass another --output",
                target.display()
            )
        })?;
        anyhow::Ok(bytes)
    }
    .await;
    let _ = std::fs::remove_file(&partial);
    let bytes = written.with_context(|| format!("download of {} failed", target.display()))?;
    let saved = std::path::absolute(&target).unwrap_or(target);
    println!(
        "{}",
        json!({ "path": saved.display().to_string(), "bytes": bytes, "type": mime_type })
    );
    Ok(())
}

/// A hidden file next to `target` that receives the download until it is complete.
fn partial_path(target: &Path) -> anyhow::Result<PathBuf> {
    let mut suffix = [0u8; 6];
    getrandom::fill(&mut suffix).map_err(|e| anyhow::anyhow!("no system randomness: {e}"))?;
    let suffix: String = suffix.iter().map(|b| format!("{b:02x}")).collect();
    let name = target
        .file_name()
        .with_context(|| format!("{} is not a file name", target.display()))?
        .to_string_lossy();
    Ok(target.with_file_name(format!(".{name}.{suffix}.part")))
}

/// The file name from `Content-Disposition`, reduced to one safe path component.
fn file_name(disposition: Option<&str>) -> String {
    let disposition = disposition.unwrap_or_default();
    let encoded = disposition
        .split(';')
        .map(str::trim)
        .find_map(|p| p.strip_prefix("filename*=UTF-8''"))
        .and_then(percent_decode);
    let plain = disposition
        .split(';')
        .map(str::trim)
        .find_map(|p| p.strip_prefix("filename="))
        .map(|p| p.trim_matches('"').to_string());
    let name = encoded.or(plain).unwrap_or_default();
    let last = name.rsplit(['/', '\\']).next().unwrap_or_default();
    // Also safe on Windows: no drive or stream colon, no device name, no trailing dot.
    let replaced: String = last
        .chars()
        .map(|c| {
            if c.is_control() || r#"<>:"|?*"#.contains(c) {
                '_'
            } else {
                c
            }
        })
        .collect();
    let mut safe = replaced
        .trim_start_matches('.')
        .trim_end_matches(['.', ' '])
        .trim()
        .to_string();
    let stem = safe
        .split('.')
        .next()
        .unwrap_or_default()
        .to_ascii_uppercase();
    let numbered = stem
        .strip_prefix("COM")
        .or_else(|| stem.strip_prefix("LPT"))
        .is_some_and(|n| {
            let mut chars = n.chars();
            chars
                .next()
                .is_some_and(|c| c.is_ascii_digit() || "¹²³".contains(c))
                && chars.next().is_none()
        });
    let device = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL") || numbered;
    if device {
        safe.insert(0, '_');
    }
    if safe.len() > MAX_NAME {
        safe = shorten(&safe);
    }
    if safe.is_empty() {
        "attachment".into()
    } else {
        safe
    }
}

/// Fits a name into [`MAX_NAME`] bytes, keeping a short extension.
fn shorten(name: &str) -> String {
    let ext = name
        .rfind('.')
        .map(|i| &name[i..])
        .filter(|e| e.len() <= 16)
        .unwrap_or("");
    let mut end = MAX_NAME - ext.len();
    while !name.is_char_boundary(end) {
        end -= 1;
    }
    let stem = &name[..end.min(name.len() - ext.len())];
    format!("{}{ext}", stem.trim_end_matches(['.', ' ']))
}

fn percent_decode(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = std::str::from_utf8(bytes.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// The whole answer of a successful request, which is small; anything else is an error.
async fn read_answer(response: &mut reqwest::Response) -> anyhow::Result<Vec<u8>> {
    let mut body = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .context("the server's answer broke off")?
    {
        if body.len() + chunk.len() > MAX_ERROR_BODY {
            bail!("the server's answer is longer than {MAX_ERROR_BODY} bytes");
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

async fn read_bounded(response: &mut reqwest::Response, max: usize) -> Vec<u8> {
    let mut body = Vec::new();
    while body.len() <= max {
        match response.chunk().await {
            Ok(Some(chunk)) => body.extend_from_slice(&chunk),
            _ => break,
        }
    }
    body
}

async fn error_body(mut response: reqwest::Response) -> String {
    let mut body = read_bounded(&mut response, MAX_ERROR_BODY).await;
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

    #[test]
    fn a_downloaded_file_keeps_only_a_safe_name() {
        assert_eq!(
            file_name(Some(
                r#"attachment; filename="a b.pdf"; filename*=UTF-8''%D0%BE%D1%82%D1%87%D1%91%D1%82.pdf"#
            )),
            "отчёт.pdf"
        );
        assert_eq!(
            file_name(Some(r#"attachment; filename="photo.jpg""#)),
            "photo.jpg"
        );
        assert_eq!(
            file_name(Some("attachment; filename*=UTF-8''..%2F..%2Fetc%2Fpasswd")),
            "passwd"
        );
        assert_eq!(
            file_name(Some(r#"attachment; filename="..\\x\\.bashrc""#)),
            "bashrc"
        );
        assert_eq!(
            file_name(Some(r#"attachment; filename="..""#)),
            "attachment"
        );
        assert_eq!(file_name(None), "attachment");
        let named = |n: &str| file_name(Some(&format!("attachment; filename=\"{n}\"")));
        assert_eq!(named("C:report.pdf"), "C_report.pdf");
        assert_eq!(named("report.pdf:stream"), "report.pdf_stream");
        assert_eq!(named("NUL.pdf"), "_NUL.pdf");
        assert_eq!(named("com1"), "_com1");
        assert_eq!(named("console.pdf"), "console.pdf");
        assert_eq!(named("COM¹.pdf"), "_COM¹.pdf");
        assert_eq!(named("lpt²"), "_lpt²");
        assert_eq!(named("COM10.pdf"), "COM10.pdf");
        assert_eq!(named("a?b*c|d<e>.txt"), "a_b_c_d_e_.txt");
        assert_eq!(named("notes.. "), "notes");
        let long = format!("{}.pdf", "ж".repeat(200));
        let short = named(&long);
        assert!(
            short.len() <= MAX_NAME && short.ends_with("ж.pdf"),
            "{short}"
        );
    }

    #[tokio::test]
    async fn files_go_up_and_down_with_the_saved_token() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let token = "t".repeat(64);
        let expected = format!("Bearer {token}");
        let app = axum::Router::new()
            .route(
                "/files/{name}",
                axum::routing::put(
                    |axum::extract::Path(name): axum::extract::Path<String>,
                     headers: axum::http::HeaderMap,
                     body: axum::body::Bytes| async move {
                        assert_eq!(headers["authorization"], expected.as_str());
                        axum::Json(json!({ "upload": "u1", "name": name, "bytes": body.len() }))
                    },
                ),
            )
            .route(
                "/attachment",
                axum::routing::get(
                    |axum::extract::Query(q): axum::extract::Query<
                        std::collections::HashMap<String, String>,
                    >| async move {
                        assert_eq!(q["channel"], "chat a&b");
                        assert_eq!(q["message_id"], "7");
                        (
                            [
                                ("content-type", "application/pdf"),
                                ("content-disposition", "attachment; filename=\"r.pdf\""),
                            ],
                            "PDF!",
                        )
                    },
                ),
            );
        tokio::spawn(async move { axum::serve(listener, app).await });
        let dir = tempfile::tempdir().unwrap();
        let saved = dir.path().join(REMOTE_FILE);
        let remote = Remote {
            url: format!("http://{address}/mcp"),
            token,
        };
        http::write_private(&saved, &toml::to_string(&remote).unwrap()).unwrap();
        let file = dir.path().join("a b.pdf");
        std::fs::write(&file, b"hello").unwrap();
        upload(&saved, &file).await.unwrap();
        let out = dir.path().join("got.pdf");
        download(&saved, "chat a&b", 7, Some(out.clone()))
            .await
            .unwrap();
        assert_eq!(std::fs::read(&out).unwrap(), b"PDF!");
        let again = download(&saved, "chat a&b", 7, Some(out.clone())).await;
        assert!(again.is_err(), "an existing file was replaced");
        assert_eq!(std::fs::read(&out).unwrap(), b"PDF!");
    }

    #[tokio::test]
    async fn only_a_real_attachment_is_saved_and_uploads_never_follow_redirects() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let app = axum::Router::new()
            .route(
                "/attachment",
                axum::routing::get(|| async { "<html>please sign in</html>" }),
            )
            .route(
                "/files/{name}",
                axum::routing::put(|| async {
                    (
                        axum::http::StatusCode::TEMPORARY_REDIRECT,
                        [("location", "http://example.invalid/steal")],
                    )
                }),
            );
        tokio::spawn(async move { axum::serve(listener, app).await });
        let dir = tempfile::tempdir().unwrap();
        let saved = dir.path().join(REMOTE_FILE);
        let remote = Remote {
            url: format!("http://{address}/mcp"),
            token: "t".repeat(64),
        };
        http::write_private(&saved, &toml::to_string(&remote).unwrap()).unwrap();
        let out = dir.path().join("got.pdf");
        let err = download(&saved, "c", 1, Some(out.clone()))
            .await
            .unwrap_err();
        assert!(
            err.to_string().contains("did not answer with a file"),
            "{err}"
        );
        let file = dir.path().join("a.pdf");
        std::fs::write(&file, b"secret").unwrap();
        let err = upload(&saved, &file).await.unwrap_err();
        assert!(err.to_string().contains("307"), "{err}");
        let left: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| n != REMOTE_FILE && n != "a.pdf")
            .collect();
        assert!(left.is_empty(), "{left:?}");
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
