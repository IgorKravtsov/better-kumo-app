//! An unofficial native client for Daily's SFU (daily.co), written from daily-js 0.92.2 and its
//! call machine (see NOTICE). No browser engine involved:
//!
//! - [`room`]: room lookup (`gs.daily.co/rooms/check`).
//! - [`signal`]: the signalling WebSocket (`join-for-sig`, presence, `sig-*` events and the
//!   mediasoup requests correlated by `_sendTs`).
//! - [`call`]: a call over the SFU through `mediasoup-client-port`, on any WebRTC engine
//!   ([`webrtc_engine::MediaEngine`]).
//! - [`roster`]: participants and their tracks, as the call machine tracks them.
//! - [`recording`]: cloud recordings over the SFU.

pub mod call;
pub mod recording;
pub mod room;
pub mod roster;
pub mod signal;
mod ticker;
