# The WebRTC engine seam

ADR 0003 decided Kumo's calls and Broadcasts run on our own Daily and Agora clients over LiveKit's prebuilt libwebrtc,
one engine per process. That stays. This ADR splits the code into **standalone crates** (ADR 0004) along one seam: the
**WebRTC engine**.

## Decisions

- **`webrtc-engine`:** the engine interface (`MediaEngine`, `PeerConnection`, RTP parameters, ICE config) and the SDP
  model. No libwebrtc in it; the clients and tests build without the download.
- **`webrtc-engine-libwebrtc`:** the implementation on LiveKit's libwebrtc (until then kumo-daily's `media` feature),
  with capture and playback for the whole process. A browser implementation (roadmap D5, `RTCPeerConnection`) will be
  the second adapter of the same interface; two adapters make the seam real.
- **`mediasoup-client-port`:** the mediasoup-client port (Device, transports, handler), on `webrtc-engine` only.
- **`daily-sfu`:** Daily's room lookup, signalling and call on mediasoup-client-port, with its own roster and stats
  types. **`agora-audience`:** the Agora audience client on `webrtc-engine`; it no longer depends on Daily.
- **Kumo's side:** `DailyMedia` (implements `kumo_core::call::MediaPort`), network quality averaging, the recording
  layout, simulcast layers, user agents, and the Meetings audio taps (16 kHz PCM, the second microphone capture) live
  in Kumo crates and are injected or wrapped there. The engine only offers a neutral audio tap (`AudioTap`: PCM of
  the remote tracks a tap wants, while it is active); kumo-app's `calls/heard.rs` turns it into Meetings' chunks with
  `kumo_meetings::pcm` and opens the microphone a second time itself.
- **`Send` stays** on the engine traits until the browser engine is built; relaxing it then is part of D5.
- **Builds:** `webrtc-engine-libwebrtc` depends on libwebrtc unconditionally (it is the whole crate); the `media`
  features of the clients disappear, and kumo-app's `calls` feature pulls the engine in. The libwebrtc tests live with
  that crate (one `build.rs` with `-ObjC`); kumo-app keeps its own link flags, since a dependency's link arguments do
  not reach dependents.
