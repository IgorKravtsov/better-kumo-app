//! A Daily call over the SFU, as daily-js's `SoupSFU` runs it: room lookup, signalling,
//! `join-as-new-peer`, one send and one receive transport, producers for the local sources and
//! consumers only for the participants the caller subscribes to (Kumospace: earshot).
//!
//! Media is pluggable ([`MediaEngine`]); without an engine the call still joins signalling and
//! the SFU and reports participants and their tracks (see `examples/daily_probe.rs`).

use std::collections::{BTreeSet, HashMap};
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use futures_util::future::BoxFuture;
use serde_json::{Value, json};
use tokio::sync::mpsc;

use crate::device::{Device, local_rtp_capabilities};
use crate::room::{IceConfig, RoomClient, RoomError, RoomUrl};
use crate::roster::{Participant, Roster};
use crate::rtp::{DtlsParameters, MediaKind, RtpCapabilities, RtpEncodingParameters};
use crate::sdp;
use crate::sdp::remote::CodecOptions;
use crate::signal::proto::{self, soup, tags};
use crate::signal::{SignalClient, SignalConfig, SignalError, SignalEvent};
use crate::transport::{
    Connector, ConsumerParameters, PacketCounts, PeerConnection, ProduceOptions, RecvTransport,
    SendTransport, TransportError, TransportOptions,
};

/// A local media source.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum LocalSource {
    Microphone,
    Camera,
    Screen,
}

impl LocalSource {
    pub fn media_tag(self) -> &'static str {
        match self {
            LocalSource::Microphone => tags::CAM_AUDIO,
            LocalSource::Camera => tags::CAM_VIDEO,
            LocalSource::Screen => tags::SCREEN_VIDEO,
        }
    }

    pub fn kind(self) -> MediaKind {
        match self {
            LocalSource::Microphone => MediaKind::Audio,
            _ => MediaKind::Video,
        }
    }

    /// daily-js's `getCodecOptions`.
    fn codec_options(self) -> CodecOptions {
        match self {
            LocalSource::Microphone => CodecOptions {
                opus_fec: Some(true),
                ..Default::default()
            },
            LocalSource::Camera => CodecOptions {
                video_google_start_bitrate: Some(1000),
                ..Default::default()
            },
            LocalSource::Screen => CodecOptions::default(),
        }
    }
}

/// Media tags we consume from others.
pub const CONSUMED_TAGS: [&str; 4] = [
    tags::CAM_AUDIO,
    tags::CAM_VIDEO,
    tags::SCREEN_VIDEO,
    tags::SCREEN_AUDIO,
];

/// A WebRTC engine: PeerConnections, local capture and remote playback/rendering.
pub trait MediaEngine: Send + Sync + 'static {
    type Pc: PeerConnection + 'static;

    /// A recvonly and a sendonly offer with one audio and one video transceiver
    /// (Chrome111's `getNativeRtpCapabilities`).
    fn capability_offers(
        &self,
    ) -> impl Future<Output = Result<(String, String), TransportError>> + Send;
    fn create_peer_connection(&self, ice: &IceConfig) -> Result<Self::Pc, TransportError>;
    /// Opens a capture device (or the screen) and returns its track.
    fn open_source(
        &self,
        source: LocalSource,
    ) -> Result<<Self::Pc as PeerConnection>::Track, TransportError>;
    fn track_id(&self, track: &<Self::Pc as PeerConnection>::Track) -> String;
    /// Mutes a track [`Self::open_source`] opened without renegotiating (it sends silence /
    /// black). Tracks are addressed by id so that one call never touches another's.
    fn set_source_enabled(&self, track_id: &str, enabled: bool);
    /// Closes a track [`Self::open_source`] opened; unknown ids are ignored.
    fn close_source(&self, track_id: &str);
    fn remote_track_added(
        &self,
        peer_id: &str,
        media_tag: &str,
        track: <Self::Pc as PeerConnection>::RemoteTrack,
    );
    fn remote_track_removed(&self, peer_id: &str, media_tag: &str);
}

/// Placeholder engine for signalling-only calls.
pub enum NoMedia {}

/// Never constructed (see [`NoMedia`]).
pub enum NoPc {}

impl PeerConnection for NoPc {
    type Track = ();
    type RemoteTrack = ();
    fn add_send_transceiver(
        &self,
        _: &(),
        _: &str,
        _: Option<&[crate::rtp::RtpEncodingParameters]>,
    ) -> crate::transport::Result<usize> {
        match *self {}
    }
    async fn create_offer(&self) -> crate::transport::Result<String> {
        match *self {}
    }
    async fn create_answer(&self) -> crate::transport::Result<String> {
        match *self {}
    }
    async fn set_local_description(
        &self,
        _: crate::transport::SdpType,
        _: String,
    ) -> crate::transport::Result<()> {
        match *self {}
    }
    async fn set_remote_description(
        &self,
        _: crate::transport::SdpType,
        _: String,
    ) -> crate::transport::Result<()> {
        match *self {}
    }
    fn local_description(&self) -> Option<String> {
        match *self {}
    }
    fn transceiver_mid(&self, _: usize) -> Option<String> {
        match *self {}
    }
    fn remote_track(&self, _: &str) -> Option<()> {
        match *self {}
    }
    fn set_direction(&self, _: &str, _: crate::rtp::Direction) -> crate::transport::Result<()> {
        match *self {}
    }
    fn remove_sender(&self, _: &str) -> crate::transport::Result<()> {
        match *self {}
    }
    fn stop_transceiver(&self, _: &str) -> crate::transport::Result<()> {
        match *self {}
    }
    fn close(&self) {
        match *self {}
    }
}

impl MediaEngine for NoMedia {
    type Pc = NoPc;
    async fn capability_offers(&self) -> Result<(String, String), TransportError> {
        match *self {}
    }
    fn create_peer_connection(&self, _: &IceConfig) -> Result<NoPc, TransportError> {
        match *self {}
    }
    fn open_source(&self, _: LocalSource) -> Result<(), TransportError> {
        match *self {}
    }
    fn track_id(&self, _: &()) -> String {
        match *self {}
    }
    fn set_source_enabled(&self, _: &str, _: bool) {
        match *self {}
    }
    fn close_source(&self, _: &str) {
        match *self {}
    }
    fn remote_track_added(&self, _: &str, _: &str, _: ()) {
        match *self {}
    }
    fn remote_track_removed(&self, _: &str, _: &str) {
        match *self {}
    }
}

#[derive(Debug, Clone)]
pub struct JoinOptions {
    /// `dailyUrl`, e.g. `https://kumospace.daily.co/<id>`.
    pub url: String,
    /// `dailyToken`.
    pub token: String,
    pub mic: bool,
    pub camera: bool,
    /// `https://gs.daily.co` unless testing.
    pub lookup_base: Option<String>,
    /// daily-js's `getEncodings`: the camera's simulcast layers (low→high), as the room's
    /// simulcast settings give them; `None` sends one encoding read from the SDP, as audio and
    /// the screen are always sent.
    pub camera_encodings: Option<Vec<RtpEncodingParameters>>,
    /// How often the transports' counters are read ([`CallEvent::Stats`]).
    pub stats_every: Duration,
}

/// Builds `start-cloud-recording`'s settings (size, fps, layout, `instanceId`, …) for the Daily
/// session ids to record; the call adds the meeting token.
pub type RecordingSettings = Box<dyn FnOnce(&[String]) -> Value + Send>;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{code}: {message}")]
pub struct JoinError {
    /// `exp-token`, `nbf-token`, `no-room`, `exp-room`, `connection`, …
    pub code: String,
    pub message: String,
}

impl JoinError {
    fn new(code: &str, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
        }
    }
}

impl From<RoomError> for JoinError {
    fn from(e: RoomError) -> Self {
        match e {
            RoomError::NoRoom => JoinError::new("no-room", e.to_string()),
            RoomError::Refused(code) => {
                JoinError::new(&code, format!("room lookup refused: {code}"))
            }
            other => JoinError::new("connection", other.to_string()),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum CallEvent {
    Joined {
        local_id: String,
    },
    /// Everyone in the call, the local participant first.
    Participants(Vec<Participant>),
    /// The SFU's loudest participant and its volume.
    ActiveSpeaker {
        peer_id: String,
        volume: f64,
    },
    Reconnecting,
    Reconnected,
    /// The transports' RTP counters, read every [`JoinOptions::stats_every`]: cumulative since
    /// `transports` were made (it grows each time the call makes new ones, which count from zero).
    Stats {
        counts: PacketCounts,
        transports: u64,
    },
    /// A cloud recording started, stopped or failed (anyone's).
    Recording(crate::recording::RecordingEvent),
    /// A non-fatal problem (a track could not be sent or received).
    Error(String),
    /// The call ended (left, or the connection could not be kept).
    Left {
        reason: Option<String>,
    },
}

enum Command {
    SetInputs { mic: bool, camera: bool },
    SetScreen(bool),
    Subscribe(Vec<String>),
    StartRecording(String, RecordingSettings),
    StopRecording(String),
    Leave,
}

/// A joined call. Dropping every handle leaves the call.
#[derive(Clone)]
pub struct DailyCall {
    commands: mpsc::UnboundedSender<Command>,
    local_id: String,
}

impl DailyCall {
    /// Looks the room up, joins signalling, then (in the background) joins the SFU and
    /// publishes the requested inputs.
    pub async fn join<E: MediaEngine>(
        options: JoinOptions,
        engine: Option<Arc<E>>,
        http: reqwest::Client,
    ) -> Result<(Self, mpsc::UnboundedReceiver<CallEvent>), JoinError> {
        let url =
            RoomUrl::parse(&options.url).map_err(|e| JoinError::new("bad-url", e.to_string()))?;
        let rooms = match &options.lookup_base {
            Some(base) => RoomClient::with_base(http, base.clone()),
            None => RoomClient::new(http),
        };
        let session_id = uuid::Uuid::new_v4().to_string();
        let info = rooms.check(&url, &session_id, &options.token).await?;
        if let Some(err) = info.token_error() {
            return Err(JoinError::new(
                err,
                format!("meeting token rejected: {err}"),
            ));
        }
        if info.need_to_request == Some(true) && info.access_level.as_deref() == Some("none") {
            return Err(JoinError::new(
                "unauthorized",
                "not allowed to join this room",
            ));
        }
        let ice = match info.ice_config.clone() {
            Some(ice) => ice,
            None => rooms
                .ice(&url)
                .await
                .unwrap_or_else(|_| IceConfig::google_stun()),
        };
        let props = info.join_props.clone().unwrap_or_default();
        let presence = proto::local_presence(
            &session_id,
            props.u.as_deref(),
            props.ud.as_deref(),
            options.mic,
            options.camera,
        );
        let worker = info
            .worker
            .clone()
            .ok_or_else(|| JoinError::new("connection", "no signalling worker"))?;
        let (signal, signal_events) = SignalClient::connect(SignalConfig {
            wss_uri: worker.wss_uri,
            mtg_str: info.mtg_str(&url),
            session_id: session_id.clone(),
            sig_authz: info.sig_authz.clone().unwrap_or_default(),
            presence,
        })
        .await
        .map_err(|e| JoinError::new("connection", e.to_string()))?;

        let (events, events_rx) = mpsc::unbounded_channel();
        let (commands, commands_rx) = mpsc::unbounded_channel();
        let local = Participant {
            id: session_id.clone(),
            user_id: props.ud.clone(),
            name: props.u.clone(),
            is_local: true,
            audio_on: options.mic,
            video_on: options.camera,
            ..Default::default()
        };
        let task = CallTask {
            engine,
            connector: Arc::new(SignalConnector(signal.clone())),
            signal,
            roster: Roster::new(local),
            mic: options.mic,
            camera: options.camera,
            screen: false,
            wanted: BTreeSet::new(),
            ice,
            sig_authz: info.sig_authz.clone().unwrap_or_default(),
            sfu: None,
            events,
            transports: 0,
            camera_encodings: options.camera_encodings.clone(),
            join_token: options.token.clone(),
        };
        tokio::spawn(task.run(options.stats_every, signal_events, commands_rx));
        Ok((
            Self {
                commands,
                local_id: session_id,
            },
            events_rx,
        ))
    }

    /// Our Daily session id.
    pub fn local_id(&self) -> &str {
        &self.local_id
    }

    pub fn set_inputs(&self, mic: bool, camera: bool) {
        let _ = self.commands.send(Command::SetInputs { mic, camera });
    }

    pub fn set_screen_share(&self, on: bool) {
        let _ = self.commands.send(Command::SetScreen(on));
    }

    /// Receive media only from these participants (Daily session ids).
    pub fn subscribe(&self, participant_ids: Vec<String>) {
        let _ = self.commands.send(Command::Subscribe(participant_ids));
    }

    /// Starts a cloud recording of you and the people you hear, under `instance_id`, with the
    /// settings `settings` makes for their session ids.
    pub fn start_recording(&self, instance_id: String, settings: RecordingSettings) {
        let _ = self
            .commands
            .send(Command::StartRecording(instance_id, settings));
    }

    pub fn stop_recording(&self, instance_id: String) {
        let _ = self.commands.send(Command::StopRecording(instance_id));
    }

    pub fn leave(&self) {
        let _ = self.commands.send(Command::Leave);
    }
}

struct SignalConnector(SignalClient);

impl Connector for SignalConnector {
    fn connect(
        &self,
        transport_id: String,
        dtls: DtlsParameters,
    ) -> BoxFuture<'static, crate::transport::Result<()>> {
        let signal = self.0.clone();
        Box::pin(async move {
            signal
                .request(
                    soup::CONNECT_TRANSPORT,
                    json!({ "transportId": transport_id, "dtlsParameters": dtls }),
                )
                .await
                .map(|_| ())
                .map_err(|e| TransportError::Signal(e.to_string()))
        })
    }
}

struct Producer {
    id: String,
    local_id: String,
    /// The engine's track (see [`MediaEngine::close_source`]).
    track_id: String,
    paused: bool,
}

struct Consumer {
    id: String,
    local_id: String,
}

struct Sfu<P: PeerConnection> {
    device: Device,
    send: Option<SendTransport<P>>,
    recv: Option<RecvTransport<P>>,
    producers: HashMap<LocalSource, Producer>,
    consumers: HashMap<(String, String), Consumer>,
    /// Consumers that failed: how often, and not before when to try again.
    failed: HashMap<(String, String), (u32, tokio::time::Instant)>,
    /// A consumer pass left consumers to make: the next pass is due at once, after whatever
    /// commands came meanwhile.
    more: bool,
}

impl<P: PeerConnection> Sfu<P> {
    /// When consumers are next to be made: at once after a partial pass, else when the first
    /// failed one may be tried again.
    fn next_retry(&self) -> Option<tokio::time::Instant> {
        if self.more {
            return Some(tokio::time::Instant::now());
        }
        self.failed.values().map(|(_, at)| *at).min()
    }
}

/// A failed consumer is tried again after 2 s, doubling up to [`CONSUME_RETRY_MAX`].
const CONSUME_RETRY_BASE: std::time::Duration = std::time::Duration::from_secs(2);
const CONSUME_RETRY_MAX: std::time::Duration = std::time::Duration::from_secs(30);

struct CallTask<E: MediaEngine> {
    engine: Option<Arc<E>>,
    connector: Arc<SignalConnector>,
    signal: SignalClient,
    roster: Roster,
    mic: bool,
    camera: bool,
    screen: bool,
    wanted: BTreeSet<String>,
    ice: IceConfig,
    sig_authz: String,
    sfu: Option<Sfu<E::Pc>>,
    events: mpsc::UnboundedSender<CallEvent>,
    /// Sets of transports made so far (see [`CallEvent::Stats`]).
    transports: u64,
    camera_encodings: Option<Vec<RtpEncodingParameters>>,
    /// The meeting token, for `start-cloud-recording`.
    join_token: String,
}

/// Retries of a failed SFU join, [`SFU_RETRY_BASE`] apart and doubling.
const SFU_RETRIES: u32 = 3;
const SFU_RETRY_BASE: std::time::Duration = std::time::Duration::from_secs(2);

#[derive(Default)]
struct SfuRetry {
    failures: u32,
    at: Option<tokio::time::Instant>,
}

/// Waits until `at`, or forever without one.
async fn sleep_until(at: Option<tokio::time::Instant>) {
    match at {
        Some(at) => tokio::time::sleep_until(at).await,
        None => std::future::pending().await,
    }
}

fn sig_err(e: SignalError) -> String {
    e.to_string()
}

/// Why joining the SFU failed, and whether because the signalling socket was lost.
#[derive(Debug)]
struct JoinFailure {
    lost: bool,
    message: String,
}

impl std::fmt::Display for JoinFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl From<String> for JoinFailure {
    fn from(message: String) -> Self {
        Self {
            lost: false,
            message,
        }
    }
}

impl From<SignalError> for JoinFailure {
    fn from(e: SignalError) -> Self {
        Self {
            lost: e == SignalError::Lost,
            message: e.to_string(),
        }
    }
}

impl<E: MediaEngine> CallTask<E> {
    async fn run(
        mut self,
        stats_every: Duration,
        mut signal_events: mpsc::UnboundedReceiver<SignalEvent>,
        mut commands: mpsc::UnboundedReceiver<Command>,
    ) {
        let mut stats =
            tokio::time::interval_at(tokio::time::Instant::now() + stats_every, stats_every);
        stats.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut sfu_retry = SfuRetry::default();
        let reason = loop {
            // Commands first: a leave or a mute does not wait behind retries.
            tokio::select! {
                biased;
                cmd = commands.recv() => match cmd {
                    Some(Command::SetInputs { mic, camera }) => {
                        (self.mic, self.camera) = (mic, camera);
                        self.update_presence();
                        self.sync_producers().await;
                    }
                    Some(Command::SetScreen(on)) => {
                        self.screen = on;
                        self.update_presence();
                        self.sync_producers().await;
                    }
                    Some(Command::Subscribe(ids)) => {
                        self.wanted = ids.into_iter().collect();
                        self.sync_consumers().await;
                    }
                    Some(Command::StartRecording(instance, settings)) => {
                        self.start_recording(&instance, settings).await
                    }
                    Some(Command::StopRecording(instance)) => {
                        if let Err(e) = self
                            .request(
                                crate::recording::STOP_CLOUD_RECORDING,
                                crate::recording::stop_request(&instance),
                            )
                            .await
                        {
                            let _ = self.events.send(CallEvent::Error(format!("stopping the recording: {e}")));
                        }
                    }
                    Some(Command::Leave) | None => {
                        self.close_sfu();
                        self.signal.leave().await;
                        break None;
                    }
                },
                ev = signal_events.recv() => match ev {
                    Some(SignalEvent::Joined(ack)) => {
                        if let Some(authz) = ack.sig_authz {
                            self.sig_authz = authz;
                        }
                        let _ = self.events.send(CallEvent::Joined { local_id: self.roster.local().id.clone() });
                        self.emit_participants();
                        if let Some(reason) = self.try_join_sfu(&mut sfu_retry).await {
                            self.signal.leave().await;
                            break Some(reason);
                        }
                    }
                    Some(SignalEvent::Presence { peer_id, presence, .. }) => {
                        if self.roster.apply_presence(&peer_id, presence.as_ref()) {
                            self.emit_participants();
                        }
                        if presence.is_none() {
                            self.drop_consumers_of(&peer_id).await;
                        }
                        self.sync_consumers().await;
                    }
                    Some(SignalEvent::Soup(s)) => {
                        if let Some(update) = &s.tracks
                            && self.roster.apply_tracks(update)
                        {
                            self.emit_participants();
                        }
                        for id in &s.consumers_closed {
                            self.drop_consumer_by_id(id).await;
                        }
                        if let Some(news) = crate::recording::parse(&s.data) {
                            let _ = self.events.send(CallEvent::Recording(news));
                        }
                        if let Some((peer_id, volume)) = s.active_speaker.clone() {
                            let _ = self.events.send(CallEvent::ActiveSpeaker { peer_id, volume });
                        }
                        if s.tracks.is_some() || !s.consumers_closed.is_empty() {
                            self.sync_consumers().await;
                        }
                    }
                    Some(SignalEvent::AppMessage { .. }) => {}
                    Some(SignalEvent::Reconnecting) => {
                        let _ = self.events.send(CallEvent::Reconnecting);
                        // The rejoin after the reconnect joins the SFU afresh.
                        sfu_retry = SfuRetry::default();
                        self.close_sfu();
                    }
                    Some(SignalEvent::Reconnected(ack)) => {
                        if let Some(authz) = ack.sig_authz {
                            self.sig_authz = authz;
                        }
                        let _ = self.events.send(CallEvent::Reconnected);
                        // Also here: not every reconnect is announced by `Reconnecting` first.
                        sfu_retry = SfuRetry::default();
                        self.roster.replace_remote(ack.presences.iter().map(|(id, p)| (id.as_str(), p)));
                        self.emit_participants();
                        if let Some(reason) = self.try_join_sfu(&mut sfu_retry).await {
                            self.signal.leave().await;
                            break Some(reason);
                        }
                    }
                    Some(SignalEvent::Ended(reason)) => break Some(reason),
                    None => break Some("signalling ended".into()),
                },
                _ = sleep_until(sfu_retry.at) => {
                    if let Some(reason) = self.try_join_sfu(&mut sfu_retry).await {
                        self.signal.leave().await;
                        break Some(reason);
                    }
                }
                _ = sleep_until(self.sfu.as_ref().and_then(Sfu::next_retry)) => self.sync_consumers().await,
                _ = stats.tick() => self.sample_network().await,
            }
        };
        self.close_sfu();
        let _ = self.events.send(CallEvent::Left { reason });
    }

    /// `start-cloud-recording` for you and everyone you receive (the web client records the
    /// people in earshot, by Daily session id).
    async fn start_recording(&mut self, instance: &str, settings: RecordingSettings) {
        let mut ids = vec![self.roster.local().id.clone()];
        ids.extend(
            self.wanted
                .iter()
                .filter(|id| self.roster.get(id).is_some())
                .cloned(),
        );
        let body = crate::recording::start_request(&self.join_token, settings(&ids));
        if let Err(e) = self
            .request(crate::recording::START_CLOUD_RECORDING, body)
            .await
        {
            let _ = self.events.send(CallEvent::Recording(
                crate::recording::RecordingEvent::Error {
                    instance_id: Some(instance.to_string()),
                    message: e,
                },
            ));
        }
    }

    /// Reads the transports' counters.
    async fn sample_network(&mut self) {
        let Some(sfu) = &self.sfu else {
            return;
        };
        let send = match &sfu.send {
            Some(t) => t.pc().packet_counts().await,
            None => None,
        };
        let recv = match &sfu.recv {
            Some(t) => t.pc().packet_counts().await,
            None => None,
        };
        if send.is_none() && recv.is_none() {
            return;
        }
        let (send, recv) = (send.unwrap_or_default(), recv.unwrap_or_default());
        let counts = PacketCounts {
            received: send.received + recv.received,
            lost: send.lost + recv.lost,
            sent: send.sent + recv.sent,
            remote_lost: send.remote_lost + recv.remote_lost,
        };
        let _ = self.events.send(CallEvent::Stats {
            counts,
            transports: self.transports,
        });
    }

    fn emit_participants(&self) {
        let _ = self
            .events
            .send(CallEvent::Participants(self.roster.snapshot()));
    }

    fn update_presence(&mut self) {
        let local = self.roster.local_mut();
        local.audio_on = self.mic;
        local.video_on = self.camera;
        local.screen_on = self.screen;
        let mut presence = proto::local_presence(
            &local.id,
            local.name.as_deref(),
            local.user_id.as_deref(),
            self.mic,
            self.camera,
        );
        if self.screen {
            presence["screenVideo"] = json!(true);
        }
        self.signal.set_presence(presence);
        self.emit_participants();
    }

    async fn request(&self, msg: &str, data: Value) -> Result<Value, String> {
        self.signal.request(msg, data).await.map_err(sig_err)
    }

    /// [`Self::join_sfu`], and after a failure a clean slate and a retry 2, 4 and 8 s later;
    /// then the call ends (`Some(reason)`) so the call machine recovers it. A failure because
    /// the socket was lost does not count: the rejoin after the reconnect starts afresh.
    async fn try_join_sfu(&mut self, retry: &mut SfuRetry) -> Option<String> {
        retry.at = None;
        let Err(e) = self.join_sfu().await else {
            retry.failures = 0;
            return None;
        };
        self.close_sfu();
        let _ = self
            .events
            .send(CallEvent::Error(format!("joining the SFU: {e}")));
        if !e.lost {
            retry.failures += 1;
        }
        if retry.failures > SFU_RETRIES {
            return Some(format!("could not join the SFU: {e}"));
        }
        retry.at =
            Some(tokio::time::Instant::now() + SFU_RETRY_BASE * (1 << (retry.failures.max(1) - 1)));
        None
    }

    /// `joinRoom`: `join-as-new-peer`, load the device, publish, open the receive transport.
    async fn join_sfu(&mut self) -> Result<(), JoinFailure> {
        let answer = self
            .signal
            .request(
                soup::JOIN_AS_NEW_PEER,
                json!({ "sigAuthz": self.sig_authz }),
            )
            .await?;
        let Some(engine) = self.engine.clone() else {
            return Ok(());
        };
        let router: RtpCapabilities = serde_json::from_value(
            answer
                .get("routerRtpCapabilities")
                .cloned()
                .unwrap_or_default(),
        )
        .map_err(|e| format!("routerRtpCapabilities: {e}"))?;
        let (recv_offer, send_offer) = engine
            .capability_offers()
            .await
            .map_err(|e| e.to_string())?;
        let native_recv =
            local_rtp_capabilities(&sdp::parse(&recv_offer), &[]).map_err(|e| e.to_string())?;
        let native_send =
            local_rtp_capabilities(&sdp::parse(&send_offer), &[]).map_err(|e| e.to_string())?;
        let device = Device::load(&router, native_recv, native_send).map_err(|e| e.to_string())?;
        self.sfu = Some(Sfu {
            device,
            send: None,
            recv: None,
            producers: HashMap::new(),
            consumers: HashMap::new(),
            failed: HashMap::new(),
            more: false,
        });
        self.sync_producers().await;
        let options = self.create_transport("recv").await?;
        let pc = engine
            .create_peer_connection(&self.ice)
            .map_err(|e| e.to_string())?;
        if let Some(sfu) = self.sfu.as_mut() {
            sfu.recv = Some(RecvTransport::new(options, pc));
        }
        self.sync_consumers().await;
        Ok(())
    }

    async fn create_transport(&self, direction: &str) -> Result<TransportOptions, JoinFailure> {
        let answer = self
            .signal
            .request(soup::CREATE_TRANSPORT, json!({ "direction": direction }))
            .await?;
        serde_json::from_value(answer.get("transportOptions").cloned().unwrap_or_default())
            .map_err(|e| format!("transportOptions: {e}").into())
    }

    fn close_sfu(&mut self) {
        // New transports count from zero.
        self.transports += 1;
        if let Some(sfu) = self.sfu.take() {
            if let Some(engine) = &self.engine {
                for (peer, tag) in sfu.consumers.keys() {
                    engine.remote_track_removed(peer, tag);
                }
                for p in sfu.producers.values() {
                    engine.close_source(&p.track_id);
                }
            }
            if let Some(t) = &sfu.send {
                t.close();
            }
            if let Some(t) = &sfu.recv {
                t.close();
            }
        }
    }

    fn wants(&self, source: LocalSource) -> bool {
        match source {
            LocalSource::Microphone => self.mic,
            LocalSource::Camera => self.camera,
            LocalSource::Screen => self.screen,
        }
    }

    /// Creates, pauses, resumes or closes producers to match the inputs. A send transport a
    /// failed `produce` left broken is replaced, with everything it carried, and the pass run
    /// once more on the new one.
    async fn sync_producers(&mut self) {
        for _ in 0..2 {
            self.replace_broken_send();
            self.sync_producers_once().await;
            let broken = self
                .sfu
                .as_ref()
                .and_then(|s| s.send.as_ref())
                .is_some_and(|t| t.is_broken());
            if !broken {
                return;
            }
        }
    }

    /// Closes a broken send transport and its producers; the next `produce` makes a new one.
    fn replace_broken_send(&mut self) {
        let Some(sfu) = self.sfu.as_mut() else {
            return;
        };
        if !sfu.send.as_ref().is_some_and(|t| t.is_broken()) {
            return;
        }
        for (_, p) in std::mem::take(&mut sfu.producers) {
            self.signal
                .send(soup::CLOSE_PRODUCER, json!({ "producerId": p.id }));
            if let Some(engine) = &self.engine {
                engine.close_source(&p.track_id);
            }
        }
        if let Some(t) = sfu.send.take() {
            t.close();
        }
    }

    async fn sync_producers_once(&mut self) {
        let Some(engine) = self.engine.clone() else {
            return;
        };
        for source in [
            LocalSource::Microphone,
            LocalSource::Camera,
            LocalSource::Screen,
        ] {
            let wanted = self.wants(source);
            let Some(sfu) = self.sfu.as_mut() else {
                return;
            };
            match (sfu.producers.get_mut(&source), wanted) {
                (None, true) => {
                    if let Err(e) = self.produce(&engine, source).await {
                        let _ = self.events.send(CallEvent::Error(format!(
                            "sending {}: {e}",
                            source.media_tag()
                        )));
                    }
                }
                (Some(p), true) if p.paused => {
                    p.paused = false;
                    let id = p.id.clone();
                    engine.set_source_enabled(&p.track_id, true);
                    self.signal
                        .send(soup::RESUME_PRODUCER, json!({ "producerId": id }));
                }
                (Some(p), false) if source == LocalSource::Microphone && !p.paused => {
                    // daily-js keeps the microphone producer and pauses it.
                    p.paused = true;
                    let id = p.id.clone();
                    engine.set_source_enabled(&p.track_id, false);
                    self.signal
                        .send(soup::PAUSE_PRODUCER, json!({ "producerId": id }));
                }
                (Some(_), false) if source != LocalSource::Microphone => {
                    // Cameras and screens are released so the device indicator goes off.
                    let p = sfu.producers.remove(&source).expect("present");
                    self.signal
                        .send(soup::CLOSE_PRODUCER, json!({ "producerId": p.id }));
                    if let Some(send) = sfu.send.as_mut() {
                        let _ = send.stop(&p.local_id).await;
                    }
                    engine.close_source(&p.track_id);
                }
                _ => {}
            }
        }
    }

    async fn produce(&mut self, engine: &Arc<E>, source: LocalSource) -> Result<(), String> {
        if self.sfu.as_ref().is_some_and(|s| s.send.is_none()) {
            let options = self.create_transport("send").await.map_err(|e| e.message)?;
            let pc = engine
                .create_peer_connection(&self.ice)
                .map_err(|e| e.to_string())?;
            if let Some(sfu) = self.sfu.as_mut() {
                sfu.send = Some(SendTransport::new(
                    options,
                    pc,
                    uuid::Uuid::new_v4().to_string(),
                ));
            }
        }
        let track = engine.open_source(source).map_err(|e| e.to_string())?;
        let track_id = engine.track_id(&track);
        let result = self.send_track(source, &track, &track_id).await;
        match result {
            Ok((id, local_id)) => {
                if let Some(sfu) = self.sfu.as_mut() {
                    sfu.producers.insert(
                        source,
                        Producer {
                            id,
                            local_id,
                            track_id,
                            paused: false,
                        },
                    );
                }
                Ok(())
            }
            Err(e) => {
                engine.close_source(&track_id);
                Err(e)
            }
        }
    }

    /// Adds `track` to the send transport and announces it (`send-track`): the producer's id
    /// and the sender's local id. A refused `send-track` takes the sender out again, so a
    /// retry does not pile up dead transceivers.
    async fn send_track(
        &mut self,
        source: LocalSource,
        track: &<E::Pc as PeerConnection>::Track,
        track_id: &str,
    ) -> Result<(String, String), String> {
        let connector = self.connector.clone();
        let sfu = self.sfu.as_mut().ok_or("not in the SFU")?;
        let send = sfu.send.as_mut().ok_or("no send transport")?;
        let produced = send
            .produce(
                &mut sfu.device,
                ProduceOptions {
                    track,
                    track_id,
                    kind: source.kind(),
                    encodings: (source == LocalSource::Camera)
                        .then(|| self.camera_encodings.clone())
                        .flatten(),
                    codec_options: Some(source.codec_options()),
                    codec: None,
                },
                connector.as_ref(),
            )
            .await
            .map_err(|e| e.to_string())?;
        let transport_id = send.id().to_string();
        let local = self.roster.local();
        let answer = self
            .signal
            .request(
                soup::SEND_TRACK,
                json!({
                    "transportId": transport_id,
                    "kind": source.kind(),
                    "rtpParameters": produced.rtp_parameters,
                    "paused": false,
                    "appData": {
                        "mediaTag": source.media_tag(),
                        "is_owner": false,
                        "user_id": local.user_id.clone().unwrap_or_default(),
                        "user_name": local.name.clone().unwrap_or_default(),
                        "paused": false,
                    },
                }),
            )
            .await
            .map_err(sig_err)
            .and_then(|answer| {
                answer
                    .pointer("/producerInfo/id")
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .ok_or_else(|| "send-track answer without producerInfo.id".to_string())
            });
        match answer {
            Ok(id) => Ok((id, produced.local_id)),
            Err(e) => {
                if let Some(send) = self.sfu.as_mut().and_then(|s| s.send.as_mut()) {
                    let _ = send.stop(&produced.local_id).await;
                }
                Err(e)
            }
        }
    }

    /// `updateTrackSubscriptions`: consume what wanted participants publish, close the rest.
    async fn sync_consumers(&mut self) {
        let Some(engine) = self.engine.clone() else {
            return;
        };
        let Some(sfu) = self.sfu.as_ref() else {
            return;
        };
        if sfu.recv.is_none() {
            return;
        }
        let mut desired: BTreeSet<(String, String)> = BTreeSet::new();
        for p in self.roster.remote().filter(|p| self.wanted.contains(&p.id)) {
            for tag in p
                .tracks
                .iter()
                .filter(|t| CONSUMED_TAGS.contains(&t.as_str()))
            {
                desired.insert((p.id.clone(), tag.clone()));
            }
        }
        let stale: Vec<(String, String)> = sfu
            .consumers
            .keys()
            .filter(|k| !desired.contains(*k))
            .cloned()
            .collect();
        let now = tokio::time::Instant::now();
        // New ones first, then failed ones that are due.
        let mut missing: Vec<(String, String)> = desired
            .iter()
            .filter(|k| !sfu.consumers.contains_key(*k))
            .filter(|k| sfu.failed.get(*k).is_none_or(|(_, at)| *at <= now))
            .cloned()
            .collect();
        missing.sort_by_key(|k| sfu.failed.contains_key(k));
        if let Some(sfu) = self.sfu.as_mut() {
            sfu.failed.retain(|k, _| desired.contains(k));
            // One consumer per pass (each may wait out request timeouts): the call loop
            // handles a leave or a mute before the next one.
            sfu.more = missing.len() > 1;
        }
        for key in stale {
            self.close_consumer(&engine, &key).await;
        }
        for key in missing.into_iter().take(1) {
            let result = self.consume(&engine, &key.0, &key.1).await;
            let Some(sfu) = self.sfu.as_mut() else {
                return;
            };
            match result {
                Ok(()) => {
                    sfu.failed.remove(&key);
                }
                Err(e) => {
                    let failures = sfu.failed.get(&key).map_or(0, |(n, _)| *n) + 1;
                    let wait = CONSUME_RETRY_BASE
                        .saturating_mul(1 << (failures - 1).min(8))
                        .min(CONSUME_RETRY_MAX);
                    sfu.failed
                        .insert(key.clone(), (failures, tokio::time::Instant::now() + wait));
                    let (peer, tag) = &key;
                    let _ = self
                        .events
                        .send(CallEvent::Error(format!("receiving {tag} of {peer}: {e}")));
                }
            }
        }
    }

    async fn consume(&mut self, engine: &Arc<E>, peer: &str, tag: &str) -> Result<(), String> {
        let caps = self
            .sfu
            .as_ref()
            .ok_or("not in the SFU")?
            .device
            .rtp_capabilities()
            .clone();
        let answer = self
            .request(
                soup::RECV_TRACK,
                json!({ "mediaTag": tag, "mediaPeerId": peer, "rtpCapabilities": caps }),
            )
            .await?;
        let params: ConsumerParameters = serde_json::from_value(
            answer
                .get("consumerParameters")
                .cloned()
                .unwrap_or_default(),
        )
        .map_err(|e| format!("consumerParameters: {e}"))?;
        let connector = self.connector.clone();
        let sfu = self.sfu.as_mut().ok_or("not in the SFU")?;
        let recv = sfu.recv.as_mut().ok_or("no receive transport")?;
        let consumed = match recv.consume(&sfu.device, &params, connector.as_ref()).await {
            Ok(c) => c,
            Err(e) => {
                self.signal
                    .send(soup::CLOSE_CONSUMER, json!({ "consumerId": params.id }));
                return Err(e.to_string());
            }
        };
        sfu.consumers.insert(
            (peer.to_string(), tag.to_string()),
            Consumer {
                id: params.id.clone(),
                local_id: consumed.local_id,
            },
        );
        if let Some(track) = consumed.track {
            engine.remote_track_added(peer, tag, track);
        }
        if let Err(e) = self
            .request(soup::RESUME_CONSUMER, json!({ "consumerId": params.id }))
            .await
        {
            // A consumer left paused would never play: close it so a retry starts afresh.
            self.close_consumer(engine, &(peer.to_string(), tag.to_string()))
                .await;
            return Err(e);
        }
        Ok(())
    }

    async fn close_consumer(&mut self, engine: &Arc<E>, key: &(String, String)) {
        let Some(sfu) = self.sfu.as_mut() else {
            return;
        };
        let Some(c) = sfu.consumers.remove(key) else {
            return;
        };
        self.signal
            .send(soup::CLOSE_CONSUMER, json!({ "consumerId": c.id }));
        if let Some(recv) = sfu.recv.as_mut() {
            let _ = recv.stop(&c.local_id).await;
        }
        engine.remote_track_removed(&key.0, &key.1);
    }

    async fn drop_consumers_of(&mut self, peer: &str) {
        let Some(engine) = self.engine.clone() else {
            return;
        };
        let keys: Vec<_> = self
            .sfu
            .iter()
            .flat_map(|s| s.consumers.keys())
            .filter(|(p, _)| p == peer)
            .cloned()
            .collect();
        for key in keys {
            self.close_consumer(&engine, &key).await;
        }
    }

    /// The SFU closed a consumer (its producer went away).
    async fn drop_consumer_by_id(&mut self, id: &str) {
        let Some(engine) = self.engine.clone() else {
            return;
        };
        let Some(sfu) = self.sfu.as_mut() else {
            return;
        };
        let Some(key) = sfu
            .consumers
            .iter()
            .find(|(_, c)| c.id == id)
            .map(|(k, _)| k.clone())
        else {
            return;
        };
        let c = sfu.consumers.remove(&key).expect("present");
        if let Some(recv) = sfu.recv.as_mut() {
            let _ = recv.stop(&c.local_id).await;
        }
        engine.remote_track_removed(&key.0, &key.1);
    }
}
