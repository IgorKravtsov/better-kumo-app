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

// The browser build has one instance per tab and no command line: only the links remain.
#![cfg_attr(target_arch = "wasm32", allow(dead_code, clippy::forget_non_drop))]

use std::io::{BufReader, Read, Write};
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
    /// A trackpad pinch (macOS): AppKit's magnification, + to zoom in.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    Pinch(f32),
    /// Kumo became the active app (a click on it, ⌘Tab, the Dock).
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    Activated,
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
    /// `kumospace://chat/channel?channelUrl=…`: open a conversation, and with Kumo's own
    /// `parentMessageId=…` the thread a reply was written in.
    OpenChannel { url: String, parent_id: Option<i64> },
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
        "chat/channel" => match query("channelUrl") {
            Some(url) => LinkAction::OpenChannel {
                url,
                parent_id: query("parentMessageId")
                    .and_then(|p| p.parse().ok())
                    .filter(|p| *p > 0),
            },
            None => LinkAction::Show,
        },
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
///
/// Ownership is an OS lock on `instance.lock`, held until the process exits: two launches at
/// once (a double click) cannot both win, and a crashed owner's lock goes with its process.
pub fn claim(dir: &Path, args: &[String]) -> Instance {
    let _ = std::fs::create_dir_all(dir);
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join("instance.lock"));
    let lock = match lock {
        Ok(f) => f,
        Err(e) => {
            eprintln!("kumo: single instance: {e}");
            return Instance::First;
        }
    };
    match lock.try_lock() {
        Ok(()) => {
            // Held for the life of the process.
            std::mem::forget(lock);
            if let Err(e) = listen(dir) {
                // Kumo still works, only without forwarding.
                eprintln!("kumo: single instance: {e}");
            }
            Instance::First
        }
        Err(std::fs::TryLockError::WouldBlock) => {
            // The owner may still be starting and not yet listening.
            for _ in 0..20 {
                if let Ok(text) = std::fs::read_to_string(instance_file(dir))
                    && let Some((port, secret)) = parse_instance(&text)
                    && hand_over(port, secret, args).is_ok()
                {
                    break;
                }
                std::thread::sleep(Duration::from_millis(250));
            }
            Instance::Handed
        }
        Err(std::fs::TryLockError::Error(e)) => {
            eprintln!("kumo: single instance: {e}");
            Instance::First
        }
    }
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
    let secret = std::sync::Arc::new(secret);
    std::thread::Builder::new()
        .name("kumo-instance".into())
        .spawn(move || {
            // Each connection on its own thread, a few at once: a client that sends slowly
            // must not keep a real second launch from getting through.
            static OPEN: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
            use std::sync::atomic::Ordering::SeqCst;
            for stream in listener.incoming().flatten() {
                if OPEN.fetch_add(1, SeqCst) >= 4 {
                    OPEN.fetch_sub(1, SeqCst);
                    continue;
                }
                let secret = secret.clone();
                let spawned = std::thread::Builder::new()
                    .name("kumo-instance-conn".into())
                    .spawn(move || {
                        if let Some(args) = receive(stream, &secret) {
                            for link in links(args) {
                                send(DesktopEvent::Link(link));
                            }
                            send(DesktopEvent::Show);
                        }
                        OPEN.fetch_sub(1, SeqCst);
                    });
                if spawned.is_err() {
                    OPEN.fetch_sub(1, SeqCst);
                }
            }
        })?;
    Ok(())
}

fn receive(stream: TcpStream, secret: &str) -> Option<Vec<String>> {
    // The whole handshake, not each read, must finish within the deadline.
    let deadline = web_time::Instant::now() + Duration::from_secs(2);
    let mut reader = BufReader::new(stream.take(64 * 1024));
    let mut line = || {
        let mut s = Vec::new();
        loop {
            let left = deadline.checked_duration_since(web_time::Instant::now())?;
            reader
                .get_ref()
                .get_ref()
                .set_read_timeout(Some(left.max(Duration::from_millis(1))))
                .ok()?;
            let mut byte = [0u8; 1];
            match reader.read(&mut byte) {
                Ok(0) => return None,
                Ok(_) if byte[0] == b'\n' => break,
                Ok(_) => s.push(byte[0]),
                Err(_) => return None,
            }
        }
        let s = String::from_utf8(s).ok()?;
        Some(s.trim_end_matches('\r').to_string())
    };
    if line()? != HELLO || !same(&line()?, secret) {
        return None;
    }
    let args: Vec<String> = serde_json::from_str(&line()?).ok()?;
    let mut stream = reader.into_inner().into_inner();
    stream.write_all(b"ok\n").ok()?;
    Some(args)
}

/// No early exit, so the secret cannot be guessed byte by byte from response times.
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
                web_time::SystemTime::now()
                    .duration_since(web_time::UNIX_EPOCH)
                    .map(|d| d.as_nanos())
                    .unwrap_or_default(),
            );
            format!("{:016x}", h.finish())
        })
        .collect()
}

fn write_private(path: &Path, text: &str) -> std::io::Result<()> {
    let tmp = path.with_extension(format!("tmp-{}", std::process::id()));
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
            LinkAction::OpenChannel {
                url: "sendbird_group_1".into(),
                parent_id: None
            }
        );
        for (p, parent_id) in [("42", Some(42)), ("0", None), ("-3", None), ("x", None)] {
            assert_eq!(
                link_action(&format!(
                    "kumospace://chat/channel?channelUrl=c&parentMessageId={p}"
                )),
                LinkAction::OpenChannel {
                    url: "c".into(),
                    parent_id
                }
            );
        }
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

        let _ = std::fs::remove_dir_all(dir);

        // A stale file a crashed Kumo left (no lock held) does not stop the next launch.
        let stale = std::env::temp_dir().join(format!("kumo-stale-{}", std::process::id()));
        std::fs::create_dir_all(&stale).unwrap();
        std::fs::write(instance_file(&stale), "1\nsecret\n").unwrap();
        assert!(matches!(claim(&stale, &[]), Instance::First));
        let _ = std::fs::remove_dir_all(stale);
    }

    #[test]
    fn secrets_differ() {
        let (a, b) = (random_secret(), random_secret());
        assert_eq!(a.len(), 64);
        assert_ne!(a, b);
        assert!(same(&a, &a.clone()) && !same(&a, &b));
    }
}
