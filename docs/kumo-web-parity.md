# Kumo in the browser vs the desktop Kumo

What the browser build (`scripts/build-kumo-web.sh`, wasm32, `--no-default-features --features daily`) lacks or
does differently, why, and a rough cost of closing each gap. Audited 2026-12-09.

## Calls (the browser has `daily`, not `calls`)

The browser is in the Floor's Daily call without media: it sees who is in the call and their microphones and
cameras (the mic-off markers; the Office WebSocket carries no mic state), and the speaking ring from Daily's active
speaker (one person, late; the desktop measures everyone's level). It hears no one and shows no video, screen share,
network quality, Broadcasts (Agora) or meeting audio, and never turns its own microphone, camera or screen on.

Already shared with the desktop: `kumo-core::call` (the call machine), `daily-sfu` (on `native-web-rt`),
`mediasoup-client-port` (mediasoup-client's Chrome111 handler, the browser's own) and the `webrtc-engine` interface
(`MaybeSend`/`MaybeSync`).

What is left:

| Piece | Why it is missing | Work |
|---|---|---|
| the media engine | `webrtc-engine-libwebrtc` is libwebrtc (C++) | a browser engine on `RTCPeerConnection` (web-sys) |
| capture | `cpal` (mic for meetings), `nokhwa` (camera) | `getUserMedia`, `getDisplayMedia` |
| `agora-audience` | tokio + tungstenite | `native-web-rt`, as `daily-sfu`; media through the browser engine |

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
| Office WebSocket from another origin | works from `http://localhost` (tried 2026-12-09) | try a deployed domain |
