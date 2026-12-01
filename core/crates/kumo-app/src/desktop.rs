//! Kumo and the desktop around it: one running copy, `kumospace://` links handed over by the
//! system, and the tray menu. Everything the system tells Kumo outside its window arrives here
//! as a [`DesktopEvent`] and reaches the app through the [`events`] subscription.
//!
//! **One copy.** The first Kumo listens on a loopback port and writes the port and a random
//! secret to `instance` in its data folder (readable by the user only). A later launch reads
//! it, sends the secret and its arguments, and quits; the running Kumo shows its window and
//! acts on any `kumospace://` link among them. Windows and Linux open links by starting
//! `kumo <link>`, so they arrive this way. macOS sends a running app an Apple Event instead
//! (see `macos.rs`). Another data folder (`KUMO_DATA_DIR`) is another copy.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use iced::futures::Stream;
use kumo_core::ws::Availability;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

#[derive(Debug, Clone, PartialEq)]
pub enum DesktopEvent {
    /// Show the window and bring it to the front.
    Show,
    /// A `kumospace://` link from the browser or another launch.
    Link(String),
    /// A status picked in the tray menu.
    SetStatus(Availability),
    Quit,
}

type Channel = (
    UnboundedSender<DesktopEvent>,
    Mutex<Option<UnboundedReceiver<DesktopEvent>>>,
);

fn channel() -> &'static Channel {
    static CHANNEL: std::sync::OnceLock<Channel> = std::sync::OnceLock::new();
    CHANNEL.get_or_init(|| {
        let (tx, rx) = unbounded_channel();
        (tx, Mutex::new(Some(rx)))
    })
}

/// From any thread: the tray, the instance listener, Apple Events.
pub fn send(event: DesktopEvent) {
    let _ = channel().0.send(event);
}

pub fn events() -> impl Stream<Item = DesktopEvent> {
    let rx = channel().1.lock().ok().and_then(|mut r| r.take());
    iced::futures::stream::unfold(rx, |rx| async move {
        let mut rx = rx?;
        let event = rx.recv().await?;
        Some((event, Some(rx)))
    })
}

/// The `kumospace://` links among command-line arguments.
pub fn links(args: impl IntoIterator<Item = String>) -> Vec<String> {
    args.into_iter()
        .filter(|a| {
            a.get(..12)
                .is_some_and(|s| s.eq_ignore_ascii_case("kumospace://"))
        })
        .collect()
}

/// What a link asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkAction {
    /// `kumospace://login?token=…`: the browser hand-off after signing in on the web.
    SignIn,
    /// `kumospace://chat/channel?channelUrl=…`: open a conversation.
    OpenChannel(String),
    /// Anything else only brings Kumo to the front.
    Show,
}

pub fn link_action(link: &str) -> LinkAction {
    let Ok(url) = url::Url::parse(link.trim()) else {
        return LinkAction::Show;
    };
    if !url.scheme().eq_ignore_ascii_case("kumospace") {
        return LinkAction::Show;
    }
    let path = format!("{}{}", url.host_str().unwrap_or_default(), url.path());
    let query = |key: &str| {
        url.query_pairs()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.into_owned())
            .filter(|v| !v.is_empty())
    };
    match path.trim_end_matches('/') {
        "login" if query("token").is_some() => LinkAction::SignIn,
        "chat/channel" => query("channelUrl").map_or(LinkAction::Show, LinkAction::OpenChannel),
        _ => LinkAction::Show,
    }
}

/// Whether this process is the one Kumo, or handed its arguments over to it.
pub enum Instance {
    First,
    Handed,
}

const HELLO: &str = "kumo-instance 1";

fn instance_file(dir: &Path) -> PathBuf {
    dir.join("instance")
}

/// Hands `args` to a running Kumo, or becomes the running Kumo.
pub fn claim(dir: &Path, args: &[String]) -> Instance {
    if let Ok(text) = std::fs::read_to_string(instance_file(dir))
        && let Some((port, secret)) = parse_instance(&text)
        && hand_over(port, secret, args).is_ok()
    {
        return Instance::Handed;
    }
    if let Err(e) = listen(dir) {
        // Kumo still works, only without forwarding.
        eprintln!("kumo: single instance: {e}");
    }
    Instance::First
}

fn parse_instance(text: &str) -> Option<(u16, &str)> {
    let mut lines = text.lines();
    let port = lines.next()?.trim().parse().ok()?;
    let secret = lines.next()?.trim();
    (!secret.is_empty()).then_some((port, secret))
}

fn hand_over(port: u16, secret: &str, args: &[String]) -> std::io::Result<()> {
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_secs(1))?;
    stream.set_read_timeout(Some(Duration::from_secs(3)))?;
    let body = serde_json::to_string(args).unwrap_or_else(|_| "[]".into());
    write!(stream, "{HELLO}\n{secret}\n{body}\n")?;
    stream.flush()?;
    let mut answer = String::new();
    stream.read_to_string(&mut answer)?;
    if answer.trim() == "ok" {
        Ok(())
    } else {
        Err(std::io::Error::other("another program holds Kumo's port"))
    }
}

fn listen(dir: &Path) -> std::io::Result<()> {
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    let port = listener.local_addr()?.port();
    let secret = random_secret();
    std::fs::create_dir_all(dir)?;
    write_private(&instance_file(dir), &format!("{port}\n{secret}\n"))?;
    std::thread::Builder::new()
        .name("kumo-instance".into())
        .spawn(move || {
            for stream in listener.incoming().flatten() {
                if let Some(args) = receive(stream, &secret) {
                    for link in links(args) {
                        send(DesktopEvent::Link(link));
                    }
                    send(DesktopEvent::Show);
                }
            }
        })?;
    Ok(())
}

fn receive(stream: TcpStream, secret: &str) -> Option<Vec<String>> {
    stream.set_read_timeout(Some(Duration::from_secs(3))).ok()?;
    let mut reader = BufReader::new(stream.take(64 * 1024));
    let mut line = || {
        let mut s = String::new();
        reader.read_line(&mut s).ok()?;
        Some(s.trim_end_matches(['\r', '\n']).to_string())
    };
    if line()? != HELLO || !same(&line()?, secret) {
        return None;
    }
    let args: Vec<String> = serde_json::from_str(&line()?).ok()?;
    let mut stream = reader.into_inner().into_inner();
    stream.write_all(b"ok\n").ok()?;
    Some(args)
}

/// Compares without stopping at the first difference.
fn same(a: &str, b: &str) -> bool {
    a.len() == b.len()
        && a.bytes()
            .zip(b.bytes())
            .fold(0, |acc, (x, y)| acc | (x ^ y))
            == 0
}

fn random_secret() -> String {
    use std::hash::{BuildHasher, Hasher};
    // RandomState is seeded from the system's random source on every platform.
    (0..4)
        .map(|i| {
            let mut h = std::collections::hash_map::RandomState::new().build_hasher();
            h.write_u64(i);
            h.write_u128(
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_nanos())
                    .unwrap_or_default(),
            );
            format!("{:016x}", h.finish())
        })
        .collect()
}

fn write_private(path: &Path, text: &str) -> std::io::Result<()> {
    let tmp = path.with_extension("tmp");
    let _ = std::fs::remove_file(&tmp);
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(&tmp)?.write_all(text.as_bytes())?;
    std::fs::rename(tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_out_kumospace_links() {
        let args = [
            "kumo",
            "--x",
            "kumospace://login?token=a",
            "KUMOSPACE://chat/channel",
        ];
        assert_eq!(
            links(args.map(String::from)),
            vec!["kumospace://login?token=a", "KUMOSPACE://chat/channel"]
        );
        assert!(links(["https://kumospace.com".to_string()]).is_empty());
    }

    #[test]
    fn tells_what_a_link_asks_for() {
        assert_eq!(
            link_action("kumospace://login?token=abc.def&linkedPath=/x"),
            LinkAction::SignIn
        );
        assert_eq!(link_action("kumospace://login"), LinkAction::Show);
        assert_eq!(
            link_action("kumospace://chat/channel?channelUrl=sendbird_group_1"),
            LinkAction::OpenChannel("sendbird_group_1".into())
        );
        assert_eq!(link_action("kumospace://"), LinkAction::Show);
        assert_eq!(
            link_action("https://evil.example/login?token=x"),
            LinkAction::Show
        );
    }

    #[test]
    fn a_second_launch_hands_its_arguments_to_the_first() {
        let dir = std::env::temp_dir().join(format!("kumo-instance-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        // The channel's receiver is the app's; this test reads it in its place.
        let mut rx = channel().1.lock().unwrap().take().unwrap();
        assert!(matches!(claim(&dir, &[]), Instance::First));
        let args = vec!["kumo".to_string(), "kumospace://login?token=t".to_string()];
        assert!(matches!(claim(&dir, &args), Instance::Handed));
        let got = |rx: &mut UnboundedReceiver<DesktopEvent>| {
            for _ in 0..100 {
                if let Ok(e) = rx.try_recv() {
                    return Some(e);
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            None
        };
        assert_eq!(
            got(&mut rx),
            Some(DesktopEvent::Link("kumospace://login?token=t".into()))
        );
        assert_eq!(got(&mut rx), Some(DesktopEvent::Show));

        // A wrong secret is turned away and changes nothing.
        let text = std::fs::read_to_string(instance_file(&dir)).unwrap();
        let (port, _) = parse_instance(&text).unwrap();
        assert!(hand_over(port, "wrong", &args).is_err());
        assert_eq!(rx.try_recv().ok(), None);

        // A stale file (nobody listening) makes the new launch the first.
        std::fs::write(instance_file(&dir), "1\nsecret\n").unwrap();
        assert!(matches!(claim(&dir, &[]), Instance::First));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn secrets_differ() {
        let (a, b) = (random_secret(), random_secret());
        assert_eq!(a.len(), 64);
        assert_ne!(a, b);
        assert!(same(&a, &a.clone()) && !same(&a, &b));
    }
}
