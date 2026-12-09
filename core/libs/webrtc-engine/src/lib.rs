//! A WebRTC engine interface: what a signalling client (an SFU's, a gateway's) needs from
//! PeerConnections, local capture and remote playback, so it runs on any implementation of it
//! (a native libwebrtc, or a browser's `RTCPeerConnection`). Also the SDP model the clients
//! exchange ([`sdp`]), and the RTP and ICE types the interface uses.

use std::future::Future;

pub mod ice;
pub mod rtp;
pub mod sdp;

pub use ice::{IceConfig, IceServer, Urls};
pub use rtp::{Direction, MediaKind, RtpEncodingParameters};

/// `Send` natively; nothing in the browser (wasm32), where an engine holds JavaScript objects
/// and runs on the page's one thread.
#[cfg(not(target_arch = "wasm32"))]
pub trait MaybeSend: Send {}
#[cfg(not(target_arch = "wasm32"))]
impl<T: Send + ?Sized> MaybeSend for T {}
/// `Send` natively; nothing in the browser (wasm32).
#[cfg(target_arch = "wasm32")]
pub trait MaybeSend {}
#[cfg(target_arch = "wasm32")]
impl<T: ?Sized> MaybeSend for T {}

/// `Sync` natively; nothing in the browser (wasm32).
#[cfg(not(target_arch = "wasm32"))]
pub trait MaybeSync: Sync {}
#[cfg(not(target_arch = "wasm32"))]
impl<T: Sync + ?Sized> MaybeSync for T {}
/// `Sync` natively; nothing in the browser (wasm32).
#[cfg(target_arch = "wasm32")]
pub trait MaybeSync {}
#[cfg(target_arch = "wasm32")]
impl<T: ?Sized> MaybeSync for T {}

/// A boxed future: `Send` natively, local in the browser.
#[cfg(not(target_arch = "wasm32"))]
pub type BoxFuture<'a, T> = std::pin::Pin<Box<dyn Future<Output = T> + Send + 'a>>;
/// A boxed future: `Send` natively, local in the browser.
#[cfg(target_arch = "wasm32")]
pub type BoxFuture<'a, T> = std::pin::Pin<Box<dyn Future<Output = T> + 'a>>;

#[derive(Debug, thiserror::Error, Clone, PartialEq, Eq)]
pub enum Error {
    #[error("webrtc: {0}")]
    Engine(String),
    #[error("{0}")]
    State(String),
    #[error("not supported by this engine")]
    Unsupported,
}

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SdpType {
    Offer,
    Answer,
}

/// The parts of `RTCPeerConnection` the clients use (mediasoup-client's Chrome111 handler, and
/// an offer-to-receive client such as Agora's).
/// Transceivers are addressed by the index `add_send_transceiver` returns, or by mid.
pub trait PeerConnection: MaybeSend + MaybeSync {
    type Track: Clone + MaybeSend + MaybeSync;
    type RemoteTrack: Clone + MaybeSend + MaybeSync;

    fn add_send_transceiver(
        &self,
        track: &Self::Track,
        stream_id: &str,
        encodings: Option<&[RtpEncodingParameters]>,
    ) -> Result<usize>;
    /// `addTransceiver(kind, {direction: "recvonly"})`, for clients that offer to receive
    /// (Agora's gateway); mediasoup's flow never needs it.
    fn add_recv_transceiver(&self, kind: MediaKind) -> Result<()> {
        let _ = kind;
        Err(Error::Unsupported)
    }
    fn create_offer(&self) -> impl Future<Output = Result<String>> + MaybeSend;
    fn create_answer(&self) -> impl Future<Output = Result<String>> + MaybeSend;
    fn set_local_description(
        &self,
        kind: SdpType,
        sdp: String,
    ) -> impl Future<Output = Result<()>> + MaybeSend;
    fn set_remote_description(
        &self,
        kind: SdpType,
        sdp: String,
    ) -> impl Future<Output = Result<()>> + MaybeSend;
    fn local_description(&self) -> Option<String>;
    fn transceiver_mid(&self, index: usize) -> Option<String>;
    fn remote_track(&self, mid: &str) -> Option<Self::RemoteTrack>;
    fn set_direction(&self, mid: &str, direction: Direction) -> Result<()>;
    /// `sender.replaceTrack(null)` and `pc.removeTrack(sender)`.
    fn remove_sender(&self, mid: &str) -> Result<()>;
    fn stop_transceiver(&self, mid: &str) -> Result<()>;
    fn close(&self);
    /// The connection failed (ICE or DTLS gave up); `false` when the engine cannot tell.
    fn failed(&self) -> bool {
        false
    }
    /// RTP counters summed over the connection's streams (`getStats()`), for the network
    /// quality; `None` when the engine has none.
    fn packet_counts(&self) -> impl Future<Output = Option<PacketCounts>> + MaybeSend {
        async { None }
    }
}

/// Cumulative RTP counters of a connection (WebRTC's `inbound-rtp`, `outbound-rtp` and
/// `remote-inbound-rtp` stats summed over its streams).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PacketCounts {
    pub received: u64,
    /// Lost on the way to us (may go negative with duplicates, as in WebRTC).
    pub lost: i64,
    pub sent: u64,
    /// Lost on the way from us, as the far end reports it.
    pub remote_lost: i64,
}

/// How loud the audio is now (WebRTC's `audioLevel` stats: 0..1, linear, the peak of the
/// last moments), for showing who speaks without decoding anything twice.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AudioLevels {
    /// The microphone, while an open microphone track is on; 0 otherwise.
    pub microphone: f32,
    /// Each remote audio track, as [`MediaEngine::remote_track_added`] named it. Tracks the
    /// engine plays silently (turned down to nothing) read 0.
    pub remote: Vec<RemoteAudioLevel>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RemoteAudioLevel {
    pub peer_id: String,
    pub media_tag: String,
    pub level: f32,
}

/// A local media source.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum LocalSource {
    Microphone,
    Camera,
    Screen,
}

impl LocalSource {
    pub fn kind(self) -> MediaKind {
        match self {
            LocalSource::Microphone => MediaKind::Audio,
            _ => MediaKind::Video,
        }
    }
}

/// A WebRTC engine: PeerConnections, local capture and remote playback/rendering.
pub trait MediaEngine: MaybeSend + MaybeSync + 'static {
    type Pc: PeerConnection + 'static;

    /// A recvonly and a sendonly offer with one audio and one video transceiver
    /// (Chrome111's `getNativeRtpCapabilities`).
    fn capability_offers(&self) -> impl Future<Output = Result<(String, String)>> + MaybeSend;
    fn create_peer_connection(&self, ice: &IceConfig) -> Result<Self::Pc>;
    /// Opens a capture device (or the screen) and returns its track.
    fn open_source(&self, source: LocalSource) -> Result<<Self::Pc as PeerConnection>::Track>;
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
    /// The audio levels of every connection on the engine; `None` when the engine cannot
    /// measure them.
    fn audio_levels(&self) -> impl Future<Output = Option<AudioLevels>> + MaybeSend {
        async { None }
    }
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
        _: Option<&[RtpEncodingParameters]>,
    ) -> Result<usize> {
        match *self {}
    }
    async fn create_offer(&self) -> Result<String> {
        match *self {}
    }
    async fn create_answer(&self) -> Result<String> {
        match *self {}
    }
    async fn set_local_description(&self, _: SdpType, _: String) -> Result<()> {
        match *self {}
    }
    async fn set_remote_description(&self, _: SdpType, _: String) -> Result<()> {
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
    fn set_direction(&self, _: &str, _: Direction) -> Result<()> {
        match *self {}
    }
    fn remove_sender(&self, _: &str) -> Result<()> {
        match *self {}
    }
    fn stop_transceiver(&self, _: &str) -> Result<()> {
        match *self {}
    }
    fn close(&self) {
        match *self {}
    }
}

impl MediaEngine for NoMedia {
    type Pc = NoPc;
    async fn capability_offers(&self) -> Result<(String, String)> {
        match *self {}
    }
    fn create_peer_connection(&self, _: &IceConfig) -> Result<NoPc> {
        match *self {}
    }
    fn open_source(&self, _: LocalSource) -> Result<()> {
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
