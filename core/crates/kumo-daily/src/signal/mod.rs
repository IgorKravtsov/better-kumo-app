//! The signalling WebSocket: one connection carries Daily's own `sig-*` messages and the
//! mediasoup requests of the SFU (`tag: "soup"` answers).

pub mod client;
pub mod proto;

pub use client::{SignalClient, SignalConfig, SignalError, SignalEvent};
pub use proto::{Incoming, Presence, TrackUpdate};
