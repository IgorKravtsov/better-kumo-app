//! An audience member of one Agora channel, as Kumospace's web client is one for a Broadcast:
//! `createClient({mode: "live", codec: "vp8"})`, `setClientRole("audience")`,
//! `join(appId, channel, token, <census id>)`, `subscribe` on every `user-published` except
//! its own uid, `leave`.
//!
//! The media goes through a [`MediaEngine`] (kumo-daily's libwebrtc engine in the app): the
//! tracks are handed over with [`MediaEngine::remote_track_added`] under the peer id
//! `<peer_prefix><uid>` and the tags `cam-audio` / `cam-video`: frames and playout through the
//! one audio device module work as for Daily's tracks.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use kumo_daily::call::MediaEngine;
use kumo_daily::room::IceConfig;
use kumo_daily::rtp::MediaKind;
use kumo_daily::transport::{PeerConnection, SdpType};
use serde_json::Value;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio::time::Instant;

use crate::ap::{AccessPoints, ChooseServerRequest, Gateway};
use crate::caps::audience_capabilities;
use crate::proto::{self, Event, Uid, types};
use crate::sdp::{Kind, RemoteSdp, RemoteTransport, SendAttributes, SsrcSpec, sdp_token};
use crate::signal::{Signal, SignalError, SignalEvent};

/// The media tags tracks are handed to the engine with.
pub const AUDIO_TAG: &str = "cam-audio";
pub const VIDEO_TAG: &str = "cam-video";

/// A session up this long worked: the next loss starts the pauses and counts over.
const STABLE: Duration = Duration::from_secs(30);
/// A refused or unanswered subscription is asked again after this (times the refusals so far),
/// at most [`SUBSCRIBE_TRIES`] times for one SSRC.
const SUBSCRIBE_RETRY: Duration = Duration::from_secs(5);
const SUBSCRIBE_TRIES: u32 = 3;

/// How gateway sockets are addressed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Gateways {
    /// `wss://1-2-3-4.edge.agora.io:<port>` (then the `edge.sd-rtn.com` twin), as the SDK.
    #[default]
    Edge,
    /// `ws://<ip>:<port>`: for a local fake gateway in tests.
    PlainLocal,
}

#[derive(Clone)]
pub struct AudienceOptions {
    pub app_id: String,
    pub channel: String,
    /// The channel token from `broadcastStarted`. Never logged.
    pub token: String,
    /// The uid to join with. Kumospace passes the census id, a string uid.
    pub uid: String,
    /// Prefix of the engine peer ids, e.g. `agora:camera:`.
    pub peer_prefix: String,
    /// Sent as `browser` (the SDK sends `navigator.userAgent`).
    pub browser: String,
    pub access_points: AccessPoints,
    pub gateways: Gateways,
    /// Joins tried in a row before giving up.
    pub max_attempts: u32,
}

impl std::fmt::Debug for AudienceOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AudienceOptions")
            .field("uid", &self.uid)
            .field("peer_prefix", &self.peer_prefix)
            .finish_non_exhaustive()
    }
}

impl AudienceOptions {
    pub fn new(app_id: &str, channel: &str, token: &str, uid: &str, peer_prefix: &str) -> Self {
        AudienceOptions {
            app_id: app_id.into(),
            channel: channel.into(),
            token: token.into(),
            uid: uid.into(),
            peer_prefix: peer_prefix.into(),
            browser: default_browser(),
            access_points: AccessPoints::default(),
            gateways: Gateways::Edge,
            max_attempts: 8,
        }
    }
}

/// An honest user agent: what Kumo is, on which system.
pub fn default_browser() -> String {
    format!(
        "Kumo/{} ({}; libwebrtc) AgoraWebSDK-compatible/{}",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        crate::ap::SDK_VERSION
    )
}

/// A remote track the engine has, as the UI wants it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteTrack {
    /// The publisher's uid (a census id in Kumospace).
    pub user: String,
    pub kind: Kind,
    /// The engine's peer id (`<peer_prefix><user>`).
    pub peer_id: String,
    pub media_tag: &'static str,
    /// Muted or disabled by the publisher: no frames come.
    pub muted: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum AudienceEvent {
    Connecting,
    Connected,
    /// The connection was lost; joining again after a pause.
    Reconnecting {
        attempt: u32,
        reason: String,
    },
    /// Every subscribed track, after each change.
    Tracks(Vec<RemoteTrack>),
    TokenWillExpire,
    /// Gave up: left, the token expired, banned, or too many failed joins.
    Ended {
        reason: String,
    },
}

enum Cmd {
    Leave,
}

/// A running audience member. Dropping it leaves the channel.
pub struct Audience {
    cmds: mpsc::UnboundedSender<Cmd>,
    task: Option<JoinHandle<()>>,
}

impl Audience {
    /// Starts joining on the current Tokio runtime.
    pub fn join<E: MediaEngine>(
        engine: Arc<E>,
        options: AudienceOptions,
    ) -> (Audience, mpsc::UnboundedReceiver<AudienceEvent>)
    where
        <E::Pc as PeerConnection>::RemoteTrack: Send,
    {
        let (cmds, cmd_rx) = mpsc::unbounded_channel();
        let (events, events_rx) = mpsc::unbounded_channel();
        let task = tokio::spawn(run(engine, options, cmd_rx, events));
        (
            Audience {
                cmds,
                task: Some(task),
            },
            events_rx,
        )
    }

    /// Leaves (the gateway's `leave`, at most 3 s) and frees the tracks.
    pub fn leave(&self) {
        let _ = self.cmds.send(Cmd::Leave);
    }

    /// Waits for the client to finish (after [`Self::leave`] or when it gave up).
    pub async fn finished(mut self) {
        if let Some(t) = self.task.take() {
            let _ = t.await;
        }
    }
}

impl Drop for Audience {
    fn drop(&mut self) {
        let _ = self.cmds.send(Cmd::Leave);
    }
}

/// Join refusals that another try would not fix (the SDK's `quit` actions, bad or expired
/// tokens, bans).
pub fn fatal_join_code(code: i64) -> bool {
    matches!(
        code,
        2..=8 | 14..=16 | 109 | 110 | 117..=120 | 2003 | 2012..=2015 | 2027 | 32769..=32783
    )
}

enum End {
    Left,
    Lost(String),
    /// libwebrtc refused the gateway's description: likely to happen again.
    Refused(String),
    Fatal(String),
}

async fn run<E: MediaEngine>(
    engine: Arc<E>,
    options: AudienceOptions,
    mut cmds: mpsc::UnboundedReceiver<Cmd>,
    events: mpsc::UnboundedSender<AudienceEvent>,
) where
    <E::Pc as PeerConnection>::RemoteTrack: Send,
{
    let mut failures = 0u32;
    let mut refusals = 0u32;
    loop {
        let _ = events.send(AudienceEvent::Connecting);
        let mut joined_at = None;
        let end = session(&*engine, &options, &mut cmds, &events, &mut joined_at).await;
        // A join that is lost again at once counts as a failure, or a gateway that drops us
        // right after each join would be joined again every second.
        if joined_at.is_some_and(|t: Instant| t.elapsed() >= STABLE) {
            failures = 0;
            refusals = 0;
        }
        let reason = match end {
            End::Left => {
                let _ = events.send(AudienceEvent::Ended {
                    reason: "left".into(),
                });
                return;
            }
            End::Fatal(reason) => {
                let _ = events.send(AudienceEvent::Ended { reason });
                return;
            }
            End::Refused(reason) => {
                refusals += 1;
                if refusals >= 2 {
                    let _ = events.send(AudienceEvent::Ended {
                        reason: format!("gave up: {reason}"),
                    });
                    return;
                }
                reason
            }
            End::Lost(reason) => reason,
        };
        failures += 1;
        if failures >= options.max_attempts {
            let _ = events.send(AudienceEvent::Ended {
                reason: format!("gave up: {reason}"),
            });
            return;
        }
        let _ = events.send(AudienceEvent::Reconnecting {
            attempt: failures,
            reason,
        });
        let pause = Duration::from_secs(1 << (failures - 1).min(5)).min(Duration::from_secs(30));
        tokio::select! {
            _ = tokio::time::sleep(pause) => {}
            cmd = cmds.recv() => match cmd {
                Some(Cmd::Leave) | None => {
                    let _ = events.send(AudienceEvent::Ended { reason: "left".into() });
                    return;
                }
            }
        }
    }
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// One published track of a remote user.
#[derive(Debug, Clone, Default)]
struct Stream {
    added: bool,
    muted: bool,
    disabled: bool,
    ssrc: Option<u32>,
    rtx: Option<u32>,
    ortc: Option<Value>,
    /// The mid it is received on, once subscribed (and the SSRC subscribed to).
    mid: Option<(String, u32)>,
    /// Subscriptions to `ssrc` refused (or unanswered) so far, and when to ask again.
    refused: u32,
    retry_at: Option<Instant>,
}

impl Stream {
    /// `hasAudio` / `hasVideo`.
    fn published(&self) -> bool {
        self.added && !self.muted && !self.disabled
    }

    /// A new SSRC: earlier refusals were for another.
    fn set_ssrc(&mut self, ssrc: u32) {
        if self.ssrc != Some(ssrc) {
            self.refused = 0;
            self.retry_at = None;
        }
        self.ssrc = Some(ssrc);
    }

    fn may_subscribe(&self, now: Instant) -> bool {
        self.refused < SUBSCRIBE_TRIES && self.retry_at.is_none_or(|t| now >= t)
    }
}

/// The PeerConnection, closed however the session ends.
struct Closing<P: PeerConnection> {
    pc: P,
    closed: AtomicBool,
}

impl<P: PeerConnection> Closing<P> {
    fn new(pc: P) -> Self {
        Closing {
            pc,
            closed: AtomicBool::new(false),
        }
    }

    fn close(&self) {
        if !self.closed.swap(true, Ordering::SeqCst) {
            self.pc.close();
        }
    }
}

impl<P: PeerConnection> std::ops::Deref for Closing<P> {
    type Target = P;
    fn deref(&self) -> &P {
        &self.pc
    }
}

impl<P: PeerConnection> Drop for Closing<P> {
    fn drop(&mut self) {
        self.close();
    }
}

#[derive(Debug, Clone)]
struct User {
    uid: Uid,
    uint_id: Option<u64>,
    audio: Stream,
    video: Stream,
}

impl User {
    fn new(uid: Uid) -> Self {
        User {
            uid,
            uint_id: None,
            audio: Stream::default(),
            video: Stream::default(),
        }
    }

    fn stream(&mut self, kind: Kind) -> &mut Stream {
        match kind {
            Kind::Audio => &mut self.audio,
            Kind::Video => &mut self.video,
        }
    }
}

/// The connected state of one session.
struct Live<'a, E: MediaEngine> {
    engine: &'a E,
    options: &'a AudienceOptions,
    pc: Closing<E::Pc>,
    signal: Signal,
    remote: RemoteSdp,
    users: BTreeMap<String, User>,
    /// What the engine was handed, as `(peer id, tag)`: a user is out of `users` while it is
    /// synced, and leaving can cancel that.
    handed: BTreeSet<(String, &'static str)>,
    events: &'a mpsc::UnboundedSender<AudienceEvent>,
    last_tracks: Vec<RemoteTrack>,
}

fn tag(kind: Kind) -> &'static str {
    match kind {
        Kind::Audio => AUDIO_TAG,
        Kind::Video => VIDEO_TAG,
    }
}

/// Errors that end the session: the socket is gone, or the PeerConnection refused a
/// description.
fn lost(e: impl std::fmt::Display) -> End {
    End::Lost(e.to_string())
}

async fn session<E: MediaEngine>(
    engine: &E,
    options: &AudienceOptions,
    cmds: &mut mpsc::UnboundedReceiver<Cmd>,
    events: &mpsc::UnboundedSender<AudienceEvent>,
    joined_at: &mut Option<Instant>,
) -> End
where
    <E::Pc as PeerConnection>::RemoteTrack: Send,
{
    // Leaving while joining is answered between the steps.
    macro_rules! step {
        ($fut:expr) => {
            tokio::select! {
                r = $fut => r,
                cmd = cmds.recv() => match cmd { Some(Cmd::Leave) | None => return End::Left },
            }
        };
    }
    let sid = crate::ap::session_id();
    let ap = &options.access_points;
    let uint_uid = match step!(ap.string_uid(&sid, &options.app_id, &options.uid)) {
        Ok(u) => u,
        Err(e) => return lost(e),
    };
    let request = ChooseServerRequest {
        app_id: &options.app_id,
        sid: &sid,
        channel: &options.channel,
        token: &options.token,
        uid: uint_uid,
        string_uid: Some(&options.uid),
        opid: (now_ms() % 1_000_000_000_000).max(1),
        client_ts: now_ms(),
    };
    let chosen = match step!(ap.choose_server(&request)) {
        Ok(c) => c,
        Err(crate::ap::ApError::Refused { code }) if fatal_join_code(code) => {
            return End::Fatal(format!("access point refused the join ({code})"));
        }
        Err(e) => return lost(e),
    };

    // `P2PConnection.establish`: recvonly video and audio, offered.
    let pc = match engine.create_peer_connection(&IceConfig {
        ice_servers: Vec::new(),
        ice_transport_policy: None,
        exp: None,
    }) {
        Ok(pc) => Closing::new(pc),
        Err(e) => return End::Fatal(format!("webrtc: {e}")),
    };
    let offer = async {
        pc.add_recv_transceiver(MediaKind::Video)?;
        pc.add_recv_transceiver(MediaKind::Audio)?;
        pc.create_offer().await
    };
    let offer = match step!(offer) {
        Ok(o) => o,
        Err(e) => return End::Fatal(format!("webrtc: {e}")),
    };
    let transport = match crate::sdp::local_transport(&offer) {
        Ok(t) => t,
        Err(e) => return End::Fatal(format!("offer: {e}")),
    };
    let caps = match audience_capabilities(&offer) {
        Ok(c) => c,
        Err(e) => return End::Fatal(format!("capabilities: {e}")),
    };
    let local_merged = match caps.merged() {
        Ok(m) => m,
        Err(e) => return End::Fatal(e),
    };

    // A gateway that opens: each edge in turn, then its twin domain.
    let mut opened = None;
    for (i, g) in chosen.gateways.iter().enumerate() {
        for url in gateway_urls(g, &options.gateways) {
            if let Ok(s) = step!(Signal::connect(&url)) {
                opened = Some((i, s));
                break;
            }
        }
        if opened.is_some() {
            break;
        }
    }
    let Some((index, (signal, mut signal_events))) = opened else {
        return End::Lost("no gateway answered".into());
    };
    let gateway = &chosen.gateways[index];
    let process_id = format!(
        "process-{}-{}-{}-{}-{}",
        crate::ap::random_hex(8),
        crate::ap::random_hex(4),
        crate::ap::random_hex(4),
        crate::ap::random_hex(4),
        crate::ap::random_hex(12)
    );
    let join = proto::join_message(&proto::JoinParams {
        session_id: &sid,
        app_id: &options.app_id,
        token: &options.token,
        channel: &options.channel,
        string_uid: Some(&options.uid),
        ap_response: chosen.ap_response(index),
        transport,
        rtp_capabilities: serde_json::to_value(&caps).unwrap_or(Value::Null),
        process_id: &process_id,
        browser: &options.browser,
        join_ts: now_ms(),
    });
    let answer = match step!(signal.request(types::JOIN, Some(join))) {
        Ok(a) => a,
        Err(SignalError::Refused { code: Some(c), .. }) if fatal_join_code(c) => {
            return End::Fatal(format!("the gateway refused the join ({c})"));
        }
        Err(e) => return lost(e),
    };
    signal.start_pings();
    let edge = gateway
        .ip
        .as_deref()
        .map(|ip| (ip, gateway.port, gateway.ip6.as_deref()));
    let remote_transport =
        match RemoteTransport::from_ortc(answer.get("ortc").unwrap_or(&Value::Null), edge) {
            Ok(t) => t,
            Err(e) => return End::Fatal(format!("join answer: {e}")),
        };
    let remote = RemoteSdp::new(remote_transport, &local_merged);
    // `P2PConnection.connect`: our offer (Opus in stereo), the gateway's answer.
    let connect = async {
        pc.set_local_description(SdpType::Offer, crate::sdp::local_opus_stereo(&offer, None))
            .await?;
        pc.set_remote_description(SdpType::Answer, remote.to_sdp())
            .await
    };
    if let Err(e) = step!(connect) {
        return End::Fatal(format!("webrtc: {e}"));
    }
    *joined_at = Some(Instant::now());
    let _ = events.send(AudienceEvent::Connected);

    let mut live = Live {
        engine,
        options,
        pc,
        signal,
        remote,
        users: BTreeMap::new(),
        handed: BTreeSet::new(),
        events,
        last_tracks: Vec::new(),
    };
    let mut retry = tokio::time::interval(Duration::from_secs(1));
    retry.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    // Leaving is read while an event is handled too: a subscription may wait 10 s for the
    // gateway.
    let end = loop {
        let work = tokio::select! {
            ev = signal_events.recv() => match ev {
                Some(SignalEvent::Event(e)) => Some(e),
                Some(SignalEvent::Closed(reason)) => break End::Lost(format!("gateway: {reason}")),
                None => break End::Lost("gateway: closed".into()),
            },
            _ = retry.tick() => None,
            cmd = cmds.recv() => match cmd { Some(Cmd::Leave) | None => break End::Left },
        };
        if live.pc.failed() {
            break End::Lost("media connection failed".into());
        }
        if work.is_none() && !live.retry_due() {
            continue;
        }
        let handled = tokio::select! {
            r = live.handle(work) => r,
            cmd = cmds.recv() => match cmd { Some(Cmd::Leave) | None => Some(End::Left) },
        };
        if let Some(end) = handled {
            break end;
        }
    };
    // Silent at once; the gateway's `leave` (at most 3 s) after.
    live.teardown();
    if matches!(end, End::Left) {
        let _ = tokio::time::timeout(
            Duration::from_secs(3),
            live.signal.request(types::LEAVE, None),
        )
        .await;
    }
    live.signal.close();
    end
}

fn gateway_urls(g: &Gateway, mode: &Gateways) -> Vec<String> {
    match mode {
        Gateways::Edge => std::iter::once(g.url())
            .chain(g.other_domain().map(|o| o.url()))
            .collect(),
        Gateways::PlainLocal => {
            g.ip.iter()
                .map(|ip| format!("ws://{ip}:{}", g.port))
                .collect()
        }
    }
}

impl<E: MediaEngine> Live<'_, E> {
    fn peer_id(&self, uid: &Uid) -> String {
        format!("{}{}", self.options.peer_prefix, uid.as_str())
    }

    fn user(&mut self, uid: &Uid) -> &mut User {
        self.users
            .entry(uid.as_str().to_string())
            .or_insert_with(|| User::new(uid.clone()))
    }

    /// Whether a refused subscription may be asked for again now.
    fn retry_due(&self) -> bool {
        let now = Instant::now();
        self.users.values().any(|u| {
            [&u.audio, &u.video]
                .into_iter()
                .any(|s| s.mid.is_none() && s.published() && s.refused > 0 && s.may_subscribe(now))
        })
    }

    /// Applies an event (or none, for a retry), then subscribes to what is published and drops
    /// what is gone.
    async fn handle(&mut self, e: Option<Event>) -> Option<End> {
        let Some(e) = e else {
            return self.sync_all().await;
        };
        match e {
            Event::UserOnline { uid, uint_id } => {
                let u = self.user(&uid);
                if uint_id.is_some() {
                    u.uint_id = uint_id;
                }
            }
            Event::UserOffline { uid, .. } => {
                if let Some(mut u) = self.users.remove(uid.as_str()) {
                    for kind in [Kind::Audio, Kind::Video] {
                        u.stream(kind).added = false;
                    }
                    if let Err(end) = self.sync_user(&mut u).await {
                        return Some(end);
                    }
                }
                self.emit_tracks();
                return None;
            }
            Event::AddStream {
                kind,
                uid,
                uint_id,
                ssrc,
                rtx,
                ortc,
            } => {
                let u = self.user(&uid);
                if u.uint_id.is_none() {
                    u.uint_id = uint_id;
                }
                let s = u.stream(kind);
                s.added = true;
                if let Some(ssrc) = ssrc {
                    s.set_ssrc(ssrc);
                }
                if kind == Kind::Video && rtx.is_some() {
                    s.rtx = rtx;
                }
                if ortc.is_some() {
                    s.ortc = ortc;
                }
            }
            Event::RemoveStream { uid } => {
                let u = self.user(&uid);
                for kind in [Kind::Audio, Kind::Video] {
                    let s = u.stream(kind);
                    s.added = false;
                }
            }
            Event::Mute { kind, uid, muted } => self.user(&uid).stream(kind).muted = muted,
            Event::LocalEnabled { kind, uid, enabled } => {
                self.user(&uid).stream(kind).disabled = !enabled
            }
            Event::PublishedUsers(list) => {
                for p in list {
                    let u = self.user(&p.uid);
                    if u.uint_id.is_none() {
                        u.uint_id = p.uint_id;
                    }
                    if let Some(ssrc) = p.audio {
                        u.audio.added = true;
                        u.audio.set_ssrc(ssrc);
                    }
                    if let Some(ssrc) = p.video {
                        u.video.added = true;
                        u.video.set_ssrc(ssrc);
                        u.video.rtx = p.video_rtx;
                    }
                }
            }
            Event::TokenWillExpire => {
                let _ = self.events.send(AudienceEvent::TokenWillExpire);
            }
            Event::TokenDidExpire => return Some(End::Fatal("the token expired".into())),
            Event::Banned { code } => return Some(End::Fatal(format!("banned ({code:?})"))),
            // `_handleP2PLost`: `requestReconnect` when it is ours.
            Event::P2pLost { p2p_id } => {
                if p2p_id.is_none_or(|p| p == u64::from(proto::P2P_ID)) {
                    return Some(End::Lost("the gateway lost the media path".into()));
                }
            }
            Event::Notification { .. } | Event::Other(_) => {}
        }
        self.sync_all().await
    }

    async fn sync_all(&mut self) -> Option<End> {
        let keys: Vec<String> = self.users.keys().cloned().collect();
        for k in keys {
            let Some(mut u) = self.users.remove(&k) else {
                continue;
            };
            let r = self.sync_user(&mut u).await;
            self.users.insert(k, u);
            if let Err(end) = r {
                return Some(end);
            }
        }
        self.emit_tracks();
        None
    }

    /// Subscribes to `u`'s published tracks and unsubscribes from removed ones.
    async fn sync_user(&mut self, u: &mut User) -> Result<(), End> {
        if u.uid.as_str() == self.options.uid {
            return Ok(());
        }
        let mut gone = Vec::new();
        for kind in [Kind::Audio, Kind::Video] {
            let s = u.stream(kind).clone();
            match &s.mid {
                // Unpublished (not merely muted: the SDK keeps those), or its SSRC changed.
                Some((mid, ssrc)) if !s.added || s.ssrc != Some(*ssrc) => {
                    gone.push((kind, mid.clone(), *ssrc));
                }
                _ => {}
            }
        }
        if !gone.is_empty() {
            let peer = self.peer_id(&u.uid);
            for (kind, _, _) in &gone {
                self.engine.remote_track_removed(&peer, tag(*kind));
                self.handed.remove(&(peer.clone(), tag(*kind)));
                u.stream(*kind).mid = None;
            }
            let mids: Vec<String> = gone.iter().map(|(_, m, _)| m.clone()).collect();
            self.remote.stop_sending(&mids);
            self.renegotiate(None).await?;
            let streams: Vec<(Kind, u32)> = gone.iter().map(|(k, _, s)| (*k, *s)).collect();
            match self
                .signal
                .request(
                    types::UNSUBSCRIBE,
                    Some(proto::unsubscribe_message(&u.uid, &streams)),
                )
                .await
            {
                Ok(_) | Err(SignalError::Refused { .. }) | Err(SignalError::Timeout(_)) => {}
                Err(e) => return Err(lost(e)),
            }
        }
        let now = Instant::now();
        for kind in [Kind::Audio, Kind::Video] {
            let s = u.stream(kind).clone();
            if s.mid.is_some() || !s.published() || !s.may_subscribe(now) {
                continue;
            }
            let Some(ssrc) = s.ssrc else { continue };
            self.subscribe(u, kind, ssrc).await?;
        }
        Ok(())
    }

    async fn subscribe(&mut self, u: &mut User, kind: Kind, ssrc: u32) -> Result<(), End> {
        let s = u.stream(kind).clone();
        // The gateway's ORTC for this stream, when it sent one; else the SSRC (and RTX).
        let from_ortc = s.ortc.as_ref().and_then(|o| {
            o.as_array()?
                .iter()
                .find(|x| x.get("stream_type").and_then(Value::as_str) == Some(kind.as_str()))
                .cloned()
        });
        let (specs, attrs) = match &from_ortc {
            Some(o) => {
                let specs: Vec<SsrcSpec> = o
                    .get("ssrcs")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(|x| {
                        Some(SsrcSpec {
                            ssrc: x.get("ssrcId")?.as_u64()? as u32,
                            rtx: x.get("rtx").and_then(Value::as_u64).map(|r| r as u32),
                        })
                    })
                    .collect();
                let a = o.get("attributes");
                let flag = |k: &str| a.and_then(|a| a.get(k)).and_then(Value::as_bool);
                (
                    specs,
                    a.map(|_| SendAttributes {
                        twcc: flag("twcc"),
                        remb: flag("remb"),
                    }),
                )
            }
            None => (vec![SsrcSpec { ssrc, rtx: s.rtx }], None),
        };
        if specs.is_empty() {
            return Ok(());
        }
        let mslabel = u
            .uint_id
            .map(|n| n.to_string())
            .unwrap_or_else(|| u.uid.as_str().to_string());
        if !sdp_token(&mslabel) {
            // It would break the description: this stream is not watched, the others are.
            u.stream(kind).refused = SUBSCRIBE_TRIES;
            return Ok(());
        }
        if s.refused > 0 {
            // `tryUnsubBeforeResub`: the gateway may still hold the unanswered one.
            match self
                .signal
                .request(
                    types::UNSUBSCRIBE,
                    Some(proto::unsubscribe_message(&u.uid, &[(kind, ssrc)])),
                )
                .await
            {
                Ok(_) | Err(SignalError::Refused { .. }) | Err(SignalError::Timeout(_)) => {}
                Err(e) => return Err(lost(e)),
            }
        }
        let mid = self.remote.send(kind, &specs, &mslabel, attrs);
        self.renegotiate(Some((&mid, kind))).await?;
        match self
            .signal
            .request(
                types::SUBSCRIBE,
                Some(proto::subscribe_message(&u.uid, kind, ssrc)),
            )
            .await
        {
            Ok(_) => {}
            Err(SignalError::Refused { .. }) | Err(SignalError::Timeout(_)) => {
                let s = u.stream(kind);
                s.refused += 1;
                s.retry_at = Some(Instant::now() + SUBSCRIBE_RETRY * s.refused);
                // `p2pChannel.unsubscribe` after a refused subscribe.
                self.remote.stop_sending(std::slice::from_ref(&mid));
                self.renegotiate(None).await?;
                return Ok(());
            }
            Err(e) => return Err(lost(e)),
        }
        u.stream(kind).mid = Some((mid.clone(), ssrc));
        if let Some(track) = self.pc.remote_track(&mid) {
            let peer = self.peer_id(&u.uid);
            self.engine.remote_track_added(&peer, tag(kind), track);
            self.handed.insert((peer, tag(kind)));
        }
        Ok(())
    }

    /// The gateway's new description as an offer, our answer (`P2PConnection.receive` /
    /// `stopReceiving`); Opus in stereo in a new audio section.
    async fn renegotiate(&mut self, added: Option<(&str, Kind)>) -> Result<(), End> {
        let r: kumo_daily::transport::Result<()> = async {
            self.pc
                .set_remote_description(SdpType::Offer, self.remote.to_sdp())
                .await?;
            let mut answer = self.pc.create_answer().await?;
            if let Some((mid, Kind::Audio)) = added {
                answer = crate::sdp::local_opus_stereo(&answer, Some(mid));
            }
            self.pc.set_local_description(SdpType::Answer, answer).await
        }
        .await;
        r.map_err(|e| End::Refused(format!("webrtc: {e}")))
    }

    fn tracks(&self) -> Vec<RemoteTrack> {
        let mut out = Vec::new();
        for u in self.users.values() {
            for (kind, s) in [(Kind::Video, &u.video), (Kind::Audio, &u.audio)] {
                if s.mid.is_some() {
                    out.push(RemoteTrack {
                        user: u.uid.as_str().to_string(),
                        kind,
                        peer_id: self.peer_id(&u.uid),
                        media_tag: tag(kind),
                        muted: s.muted || s.disabled,
                    });
                }
            }
        }
        out
    }

    fn emit_tracks(&mut self) {
        let tracks = self.tracks();
        if tracks != self.last_tracks {
            self.last_tracks = tracks.clone();
            let _ = self.events.send(AudienceEvent::Tracks(tracks));
        }
    }

    /// The tracks go and the PeerConnection closes; the socket stays for a `leave`.
    fn teardown(&mut self) {
        for (peer, tag) in std::mem::take(&mut self.handed) {
            self.engine.remote_track_removed(&peer, tag);
        }
        if !self.last_tracks.is_empty() {
            self.last_tracks.clear();
            let _ = self.events.send(AudienceEvent::Tracks(Vec::new()));
        }
        self.pc.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fatal_codes_are_the_ones_retrying_cannot_fix() {
        for c in [109, 110, 118, 2003, 2012, 14, 32769] {
            assert!(fatal_join_code(c), "{c}");
        }
        for c in [9, 10, 2002, 2016, 2021] {
            assert!(!fatal_join_code(c), "{c}");
        }
    }

    #[test]
    fn options_never_show_the_channel_or_token() {
        let o = AudienceOptions::new("APPID", "CHAN", "SECRET", "census", "agora:camera:");
        let shown = format!("{o:?}");
        assert!(!shown.contains("SECRET") && !shown.contains("CHAN") && !shown.contains("APPID"));
    }
}
