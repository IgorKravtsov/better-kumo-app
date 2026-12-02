//! Kumo's WebRTC engine on LiveKit's libwebrtc (feature `media`), and call audio as meetings
//! read it ([`pcm`]: 16 kHz mono chunks; with `media`, `media::WebRtcEngine::listen` produces it).

#[cfg(feature = "media")]
pub mod media;
pub mod pcm;
