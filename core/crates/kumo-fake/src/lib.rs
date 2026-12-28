//! A stand-in for Kumospace, for end-to-end tests: Firebase's sign-in, Kumospace's REST API and
//! office WebSocket, and Sendbird's chat (REST and WebSocket), all on one local port, laid out
//! as `kumo_core::KumoConfig::backend` expects. Point an app at it with
//! `KUMO_BACKEND_URL=<Fake::url>` and sign in with [`Fake::login_link`].
//!
//! It plays only as much of each protocol as the apps use for everyday work: signing in, the
//! space and its Floors, people moving and changing status, conversations, messages, threads,
//! reactions and read marks. Calls (Daily), Broadcasts (Agora), uploads and admin are not
//! served. Requests, office ops and Sendbird commands it does not know are kept in
//! [`Fake::unhandled`], so a test can tell when the app started asking for something new.
//!
//! Tests drive the other side through its methods ([`Fake::send_message`],
//! [`Fake::move_person`], [`Fake::nudge`] …) and check what the app did with [`Fake::world`],
//! [`Fake::office_ops`] and [`Fake::wait_for`].

mod office;
mod rest;
mod sendbird;
pub mod world;

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::{Notify, mpsc};

pub use world::{Account, Channel, Floor, Message, Person, Room, Space, World, now_ms};

/// The custom token [`Fake::login_link`] carries.
pub const LOGIN_TOKEN: &str = "fake-login-token";

pub(crate) struct Shared {
    world: Mutex<World>,
    office: Mutex<Vec<mpsc::UnboundedSender<String>>>,
    sendbird: Mutex<Vec<mpsc::UnboundedSender<String>>>,
    office_ops: Mutex<Vec<Value>>,
    sendbird_frames: Mutex<Vec<(String, Value)>>,
    unhandled: Mutex<Vec<String>>,
    tokens: Mutex<Vec<String>>,
    changed: Notify,
}

impl Shared {
    pub(crate) fn world<T>(&self, f: impl FnOnce(&World) -> T) -> T {
        f(&self.world.lock().unwrap_or_else(|e| e.into_inner()))
    }

    pub(crate) fn update<T>(&self, f: impl FnOnce(&mut World) -> T) -> T {
        let out = f(&mut self.world.lock().unwrap_or_else(|e| e.into_inner()));
        self.changed.notify_waiters();
        out
    }

    pub(crate) fn note<T>(&self, list: &Mutex<Vec<T>>, item: T) {
        list.lock().unwrap_or_else(|e| e.into_inner()).push(item);
        self.changed.notify_waiters();
    }

    /// Sends an office frame `{op, data}` to every connected app.
    pub(crate) fn office_send(&self, op: &str, data: Value) {
        let frame = json!({ "op": op, "data": data }).to_string();
        self.office
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|tx| tx.send(frame.clone()).is_ok());
    }

    /// Sends a Sendbird frame (`CODE{json}\n`) to every connected chat socket.
    pub(crate) fn sendbird_send(&self, code: &str, payload: &Value) {
        let frame = format!("{code}{payload}\n");
        self.sendbird
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|tx| tx.send(frame.clone()).is_ok());
    }

    /// `MTHD`: the thread under `parent` has a new reply.
    pub(crate) fn thread_changed(&self, channel: &str, parent: i64) {
        let info = self.world(|w| {
            let c = w.channel(channel)?;
            let m = c.messages.iter().find(|m| m.id == parent)?;
            Some(w.sb_message(c, m)["thread_info"].clone())
        });
        if let Some(info) = info {
            self.sendbird_send(
                "MTHD",
                &json!({"channel_url": channel, "parent_message_id": parent, "thread_info": info}),
            );
        }
    }

    pub(crate) fn issue_token(&self) -> String {
        let mut tokens = self.tokens.lock().unwrap_or_else(|e| e.into_inner());
        let token = format!("fake-id-token-{}", tokens.len() + 1);
        tokens.push(token.clone());
        token
    }

    pub(crate) fn token_ok(&self, token: &str) -> bool {
        self.tokens
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .any(|t| t == token)
    }

    /// Tells the app that `key` changed: everyone hears the census, only the app's own Floor
    /// the entity, as the real server scopes `entities`. `left`: the Floor `key` just left.
    pub(crate) fn broadcast_person(&self, key: &str, left: Option<&str>) {
        let Some((entity, census_key, census, here, gone)) = self.world(|w| {
            let p = w.person(key)?;
            let mine = w.me.floor.as_deref();
            let here = p.key == w.me.key || (mine.is_some() && p.floor.as_deref() == mine);
            let gone = left.is_some() && left == mine && p.floor.as_deref() != mine;
            Some((
                w.entity_json(p),
                p.key.clone(),
                w.census_entry(p),
                here,
                gone,
            ))
        }) else {
            return;
        };
        self.office_send("census", json!({ census_key.clone(): census }));
        if here {
            self.office_send("entities", json!([entity]));
        } else if gone {
            self.office_send("entities", json!([{ "id": census_key, "isDeleted": true }]));
        }
    }

    /// Records what the fake does not play (`office <op>`, `sendbird <CODE>`, `GET /path`).
    pub(crate) fn unhandled(&self, what: String) {
        self.note(&self.unhandled, what);
    }
}

/// A running fake Kumospace. Dropping it stops accepting connections; open ones last as long as
/// the runtime.
pub struct Fake {
    shared: Arc<Shared>,
    addr: SocketAddr,
    server: tokio::task::JoinHandle<()>,
}

impl Drop for Fake {
    fn drop(&mut self) {
        self.server.abort();
    }
}

impl Fake {
    /// Serves `world` on a free loopback port, on the current tokio runtime.
    pub async fn start(world: World) -> std::io::Result<Self> {
        Self::start_on(world, SocketAddr::from(([127, 0, 0, 1], 0))).await
    }

    pub async fn start_on(world: World, addr: SocketAddr) -> std::io::Result<Self> {
        let shared = Arc::new(Shared {
            world: Mutex::new(world),
            office: Mutex::default(),
            sendbird: Mutex::default(),
            office_ops: Mutex::default(),
            sendbird_frames: Mutex::default(),
            unhandled: Mutex::default(),
            tokens: Mutex::default(),
            changed: Notify::new(),
        });
        let listener = tokio::net::TcpListener::bind(addr).await?;
        let addr = listener.local_addr()?;
        let app = rest::router(shared.clone())
            .merge(office::router(shared.clone()))
            .merge(sendbird::router(shared.clone()));
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        Ok(Self {
            shared,
            addr,
            server,
        })
    }

    /// The base URL for `KUMO_BACKEND_URL`.
    pub fn url(&self) -> String {
        format!("http://{}", self.addr)
    }

    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    /// `kumospace://login?token=…`: signs an app in as the world's account.
    pub fn login_link(&self) -> String {
        format!("kumospace://login?token={LOGIN_TOKEN}")
    }

    pub fn world<T>(&self, f: impl FnOnce(&World) -> T) -> T {
        self.shared.world(f)
    }

    /// Changes the world without telling connected apps (for setting up before they connect).
    pub fn update<T>(&self, f: impl FnOnce(&mut World) -> T) -> T {
        self.shared.update(f)
    }

    /// Every office frame the apps sent, `{op, data}`, oldest first.
    pub fn office_ops(&self) -> Vec<Value> {
        self.shared
            .office_ops
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// The office frames the apps sent with this `op`.
    pub fn office_ops_named(&self, op: &str) -> Vec<Value> {
        self.office_ops()
            .into_iter()
            .filter(|f| f["op"] == op)
            .map(|f| f["data"].clone())
            .collect()
    }

    /// Every Sendbird frame the apps sent (code, payload), oldest first.
    pub fn sendbird_frames(&self) -> Vec<(String, Value)> {
        self.shared
            .sendbird_frames
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// What the apps asked for that the fake does not play: `METHOD /path`, `office <op>`,
    /// `sendbird <CODE>`.
    pub fn unhandled(&self) -> Vec<String> {
        self.shared
            .unhandled
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn office_connections(&self) -> usize {
        let mut list = self.shared.office.lock().unwrap_or_else(|e| e.into_inner());
        list.retain(|tx| !tx.is_closed());
        list.len()
    }

    pub fn chat_connections(&self) -> usize {
        let mut list = self
            .shared
            .sendbird
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        list.retain(|tx| !tx.is_closed());
        list.len()
    }

    /// Waits until `done` holds for the world, checking on every change; false after `limit`.
    pub async fn wait_for(&self, limit: Duration, mut done: impl FnMut(&Fake) -> bool) -> bool {
        let deadline = tokio::time::Instant::now() + limit;
        loop {
            let changed = self.shared.changed.notified();
            if done(self) {
                return true;
            }
            let left = deadline.saturating_duration_since(tokio::time::Instant::now());
            if left.is_zero() {
                return false;
            }
            // Also polls: a closed socket's sender reads closed only after its writer task is
            // gone, later than the last notify.
            let _ = tokio::time::timeout(left.min(Duration::from_millis(200)), changed).await;
        }
    }

    // ---- The other side: what colleagues do ----

    /// `from` (a person's key or uid) writes `text` in `channel`; returns the message id.
    pub fn send_message(&self, channel: &str, from: &str, text: &str) -> Option<i64> {
        self.post(channel, from, text, None)
    }

    /// `from` replies to message `parent` in its thread.
    pub fn reply(&self, channel: &str, parent: i64, from: &str, text: &str) -> Option<i64> {
        self.post(channel, from, text, Some(parent))
    }

    fn post(&self, channel: &str, from: &str, text: &str, parent: Option<i64>) -> Option<i64> {
        let payload = self.shared.update(|w| {
            let uid = w.person(from).map_or(from.to_string(), |p| p.uid.clone());
            let m = w.add_message(channel, &uid, text, now_ms(), parent)?;
            let c = w.channel(channel)?;
            Some((m.id, w.sb_message(c, &m)))
        });
        let (id, payload) = payload?;
        self.shared.sendbird_send("MESG", &payload);
        if let Some(parent) = parent {
            self.shared.thread_changed(channel, parent);
        }
        Some(id)
    }

    /// `who` walks to `x`, `y` on their Floor (or onto `floor`).
    pub fn move_person(&self, who: &str, floor: Option<&str>, x: f64, y: f64) {
        let moved = self.shared.update(|w| {
            let p = w.person_mut(who)?;
            let was = p.floor.clone();
            if let Some(f) = floor {
                p.floor = Some(f.into());
            }
            p.x = x;
            p.y = y;
            Some((p.key.clone(), was))
        });
        if let Some((key, was)) = moved {
            self.shared.broadcast_person(&key, was.as_deref());
        }
    }

    pub fn set_status(&self, who: &str, availability: &str, message: &str) {
        let key = self.shared.update(|w| {
            let p = w.person_mut(who)?;
            p.availability = availability.into();
            p.message = message.into();
            Some(p.key.clone())
        });
        if let Some(key) = key {
            self.shared.broadcast_person(&key, None);
        }
    }

    pub fn arrive(&self, person: Person) {
        let key = person.key.clone();
        self.shared.update(|w| w.others.push(person));
        self.shared.broadcast_person(&key, None);
    }

    pub fn leave(&self, who: &str) {
        let key = self.shared.update(|w| {
            let i = w.others.iter().position(|p| p.key == who || p.uid == who)?;
            Some(w.others.remove(i).key)
        });
        if let Some(key) = key {
            self.shared
                .office_send("census", json!({ key.clone(): null }));
            self.shared
                .office_send("entities", json!([{ "id": key, "isDeleted": true }]));
        }
    }

    pub fn nudge(&self, who: &str) {
        let key = self.shared.world(|w| w.person(who).map(|p| p.key.clone()));
        if let Some(key) = key {
            self.shared
                .office_send("notification", json!({ "type": "nudge", "senderId": key }));
        }
    }

    /// Sends any office frame (for what the methods above do not cover).
    pub fn office_frame(&self, op: &str, data: Value) {
        self.shared.office_send(op, data);
    }
}
