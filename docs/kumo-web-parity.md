# Kumo in the browser vs the desktop Kumo

What the browser build (`scripts/build-kumo-web.sh`, wasm32, `--no-default-features`) lacks or does differently,
why, and a rough cost of closing each gap. Audited 2026-12-09 on `feat/web-calls`.

## Calls (the `calls` feature is off in the browser)

Without calls nothing of the Floor's Daily call reaches the page: no mic-off markers on plates (they come only from
Daily presence, `audioState`; the Office WebSocket carries no mic state), no one heard, no video, no screen share,
no speaking rings, no network quality, no Broadcasts (Agora), no meeting audio.

What already runs in the browser:

- `kumo-core::call` (the call state machine, `CallSession`, the ports) is on `native-web-rt` and `MaybeSend`.
- `webrtc-engine` (the engine interface, SDP model) and `mediasoup-client-port` (mediasoup-client's Chrome111
  handler, which is the browser's own handler) compile for wasm32 as they are.
- `daily-sfu` already joins without an engine (`engine: None`: signalling and roster only).

What blocks it:

| Piece | Why it does not build for wasm32 | Work |
|---|---|---|
| `daily-sfu` | `tokio::spawn`, `tokio::time`, `tokio-tungstenite` | move to `native-web-rt` (spawn, time, WebSocket), as kumo-core did; reqwest already runs on fetch |
| `webrtc-engine` traits | `Send + Sync` bounds and `+ Send` futures; browser objects are not `Send` | `MaybeSend`/`MaybeSync` as in `native-web-rt` |
| the media engine | `webrtc-engine-libwebrtc` is libwebrtc (C++) | a new browser engine on `RTCPeerConnection` (web-sys) |
| capture | `cpal` (mic for meetings), `nokhwa` (camera) | `getUserMedia`, `getDisplayMedia` |
| `agora-audience` | tokio + tungstenite, as `daily-sfu` | same port; media through the browser engine |
| `kumo-app` | the `calls` feature pulls all of the above | split: call machine + Daily (both targets) vs libwebrtc/cpal/nokhwa (native) |

Plan, each step its own build:

1. `daily-sfu` and `webrtc-engine` on `native-web-rt`; `kumo-app` gets calls in the browser with `engine: None`
   → the roster arrives: mic-off markers, who is in the call, camera/screen flags. **Joins the Floor's call
   (visible to colleagues, as the desktop Kumo and the official app are on entry, mic and camera off).** Done: the
   `daily` feature (`calls` = `daily` + the media); `Calls` never turns the mic, camera or screen on without media.
2. Browser engine: `RTCPeerConnection`, remote audio through `<audio>`/`MediaStream` → hear people; speaking from
   `getStats` `audioLevel`. ~2–3 days.
3. Microphone: `getUserMedia({audio})`, mute by `track.enabled`. ~1 day.
4. Camera out and video in: `getUserMedia({video})`; remote frames into iced (a `<video>` drawn to a canvas,
   `getImageData`, or WebCodecs `VideoFrame.copyTo`). ~2–3 days.
5. Screen share out/in: `getDisplayMedia`. ~1–2 days.
6. Broadcasts: `agora-audience` on `native-web-rt` and the browser engine. ~1–2 days.
7. Devices: `enumerateDevices`, output via `setSinkId` (Chromium). ~0.5 day.

Chromium first (the Chrome111 handler matches its SDP); Firefox and Safari may need mediasoup's other handlers.

## Everything else

| Gap | Why | Can it be closed? Cost |
|---|---|---|
| Better Kumo's Relay (phones, AI agents, webhooks, meeting recording) | a local server and processes | no (desktop only) |
| Tray, start at login, single instance, updater | the OS | no; the tab title stands in for the tray, the page is the update |
| Idle detection | a page does not see input outside it | partly: input inside the page + `visibilitychange`; ~0.5 day |
| Choosing a photo/file, pasting files and pictures | no file dialog/clipboard files yet | yes: `<input type=file>`, `paste` event files; ~1 day |
| Own backdrop picture | needs a file (above) | with the above; ~0.5 day |
| Copy an attachment (picture to clipboard), Reveal in Finder | — | Copy: `navigator.clipboard.write`; ~0.5 day. Reveal: no |
| Chat video previews | OpenH264 is native | yes: `<video>` + canvas, or WebCodecs; ~1 day |
| Picked sound files, output device choice | file pick, no device list | with file pick; `setSinkId` (Chromium); ~0.5 day |
| Name fonts from the system | the browser cannot list fonts | Local Font Access API (Chromium, permission); ~0.5 day |
| Sign in with the browser (Google, Microsoft, SSO) | the redirect cannot come back to this page | no (Kumospace's Firebase knows only its own domains); `kumospace://login` link instead |
| Chat cache | SQLite in memory, synced again on reload | OPFS-backed SQLite; ~1–2 days |
| Notification click | plain Web Notification | `onclick` → focus the tab and open the chat; ~0.5 day |
| Office WebSocket from another origin | untested | check with a real account |
