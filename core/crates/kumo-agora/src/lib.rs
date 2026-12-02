//! A native Agora audience client: watching and hearing a live channel the way AgoraRTC Web
//! SDK 4.19.2 (the SDK inside Kumospace's web client) does as `audience`, on the libwebrtc
//! kumo-daily already ships. No Agora binaries. Kumospace Broadcasts are Agora channels; their
//! `broadcastStarted` gives the app id, channel and token.
//!
//! - [`ap`]: the access points (string uid → uint uid, choose server → gateways).
//! - [`signal`], [`proto`]: the gateway WebSocket and its JSON messages.
//! - [`caps`], [`sdp`]: RTP capabilities in Agora's shape and the gateway-side SDP the SDK
//!   synthesises (the gateway is ICE-lite and never sends SDP).
//! - [`client`]: [`client::Audience`], over any `kumo_daily::call::MediaEngine`.
//!
//! The wire protocol, and what of it is verified, is in `docs/kumospace-api.md` ("Agora
//! audience protocol").

pub mod ap;
pub mod caps;
pub mod client;
pub mod proto;
pub mod sdp;
pub mod signal;

pub use client::{Audience, AudienceEvent, AudienceOptions, RemoteTrack};
pub use sdp::Kind;
