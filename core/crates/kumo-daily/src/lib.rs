//! A native client for Daily's SFU (daily.co, the call backend Kumospace uses), written from
//! daily-js 0.92.2 and its call machine. No browser engine involved:
//!
//! - [`room`]: room lookup (`gs.daily.co/rooms/check`) and ICE servers.
//! - [`signal`]: the signalling WebSocket (`join-for-sig`, presence, `sig-*` events and the
//!   mediasoup requests correlated by `_sendTs`).
//! - [`ortc`], [`sdp`], [`device`], [`transport`]: a port of mediasoup-client 3.21.0
//!   (the version inside daily-js) — capability matching, the SDP it synthesises for the SFU's
//!   side, and its send/receive transport logic over any WebRTC engine ([`transport::PeerConnection`]).
//! - [`roster`]: participants and their tracks, as the call machine tracks them.
//! - [`pcm`]: call audio as meetings read it (16 kHz mono chunks); with `media`,
//!   `media::WebRtcEngine::listen` produces it.

pub mod call;
pub mod device;
pub mod h264;
#[cfg(feature = "media")]
pub mod media;
pub mod ortc;
pub mod pcm;
pub mod port;
pub mod recording;
pub mod room;
pub mod roster;
pub mod rtp;
pub mod sdp;
pub mod signal;
pub mod transport;
