//! An unofficial native Agora audience client: watching and hearing a live channel the way
//! AgoraRTC Web SDK 4.19.2 does as `audience`, on any WebRTC engine
//! ([`webrtc_engine::MediaEngine`]). No Agora binaries. The caller has the app id, channel and
//! token.
//!
//! - [`ap`]: the access points (string uid → uint uid, choose server → gateways).
//! - [`signal`], [`proto`]: the gateway WebSocket and its JSON messages.
//! - [`caps`], [`sdp`]: RTP capabilities in Agora's shape and the gateway-side SDP the SDK
//!   synthesises (the gateway is ICE-lite and never sends SDP).
//! - [`client`]: [`client::Audience`], over any `webrtc_engine::MediaEngine`.

pub mod ap;
pub mod caps;
pub mod client;
pub mod proto;
pub mod sdp;
pub mod signal;

pub use client::{Audience, AudienceEvent, AudienceOptions, RemoteTrack};
pub use sdp::Kind;
