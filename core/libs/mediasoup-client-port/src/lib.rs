//! A port of mediasoup-client 3.21.0 (ISC License, Copyright © 2015, Iñaki Baz Castillo; see
//! NOTICE): capability matching ([`ortc`], [`device`]), the SDP it synthesises for the SFU's side
//! ([`sdp`]), and its send and receive transport logic ([`transport`]) over any WebRTC engine
//! ([`webrtc_engine::PeerConnection`]).

pub mod device;
pub mod h264;
pub mod ortc;
pub mod rtp;
pub mod sdp;
pub mod transport;
