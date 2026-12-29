# A native desktop client (Kumo) replaces the Kumospace desktop app

_Superseded in part by [0004](0004-outside-services-in-standalone-crates.md) (where adapter code lives) and
[0005](0005-webrtc-engine-seam.md) (the crate layout of the media stack); the decisions below stand._

Kumo (`core/crates/kumo-app`, binary `kumo`) is a Kumospace client for macOS, Windows and Linux written in Rust with
the iced UI toolkit. It is not a layer over the official Electron app: it signs in, holds the Office socket and the
chat itself, and draws the Floor on a GPU canvas. Everything that talks to a backend stays in `kumo-core`, as for the
phones; `kumo-app` is UI and glue.

## Decisions

- **UI: iced 0.14** (wgpu). Mature on all three systems, Elm-style state that suits a protocol-driven app, a canvas
  for the Floor, and no browser engine in the process. GPUI was faster but not yet stable on Linux and Windows; Slint
  and egui fit a custom map and rich chat less well.
- **The Office over the web protocol.** `Platform::Web` connects without a `platform` parameter, as the web client
  does, and the server sends the full Floor: `config` (all Floors), `zones` (`{created, updated, deleted}` with
  geometry and wall segments), `furniture` (`{furniture: [...]}`) and entities with positions. `kumo_core::space::floor`
  turns these into a `FloorMap` (pure, unit-tested); `SpaceState.map` carries it. Walking is server-side: arrow keys
  and WASD send `command {action: north|south|east|west, isActive}` on key down and up, a double-click sends
  `command destination`, and the server's pathfinding answers with entity frames. Those come every ~100 ms with
  ~75 px steps (measured with `KUMO_WALK_LOG=1`, which prints each move of yours and the time since the click);
  `glide.rs` covers each step at an even pace over the measured interval, and a click draws the official app's
  ripple at once. A Floor is shown once its pictures are in (at most 4 s), not as bare floor.
- **Drawing the Floor.** Sprites are placed the way the web client's Phaser scene does: centred on `(x, y)` at
  `imgWidth × imgHeight`, sorted by `floor(H·elevation + y + h/2)`; wall segments are relative to their Zone. Three
  stacked canvases (Floor, people, overhead furniture), because iced draws all meshes of a layer before its images.
  The static Floor is cached and redrawn only when the camera or the Floor changes; avatars glide toward the
  server's positions on animation frames, and frames stop when nobody moves.
- **Memory.** Textures are decoded off the UI thread and downscaled to half their world size (`TEXTURE_SCALE`):
  a Floor with ~350 furniture items has ~170 unique sprites, ~130 MB as full-size RGBA, ~32 MB at half size.
  Downloads are cached on disk, Sendbird's per-session `auth` key stripped from the cache key.
  Shrinking uses `imageops::thumbnail` (integer area averaging, allocates only the result). Kumo runs on mimalloc
  with an immediate purge: the macOS allocator kept ~425 MB of freed decode buffers resident (user uploads can be
  6000×4000). MSAA is off (`antialiasing(false)`): iced's 4× buffer is ~100 MB on a retina window. Measured on a real
  Floor (≈350 furniture items, 18 people, retina, release build): ~170 MB footprint, 0% CPU when idle; the Electron
  app on another Mac with the same space: ~300 MB RSS over its processes.
  On the real account (chat synced, ~50 profile photos) the images dominated: full-size camera photos and
  uploads were decoded whole before shrinking (peaks over 500 MB, ~200 MB left resident). Now JPEGs are decoded
  already shrunk (`jpeg-decoder` IDCT scaling), the prepared image is cached on disk as a small PNG (later launches
  never touch the original), and handles hold that PNG rather than raw RGBA: ~150 MB on a normal launch, ~8 MB of
  it images (~110 MB measured with image loading disabled). `KUMO_MEM_LOG=1` prints the image counts and bytes.
- **Look and motion follow T3 Code** (`apps/web/src/index.css` of pingdotgg/t3code): black canvas, `#111` sidebar
  and cards, hairlines in white at 8 %, muted grey secondary text, blue primary `oklch(0.571 0.21 264)`, 8 px
  control radius, Inter at 13 px (bundled: Regular, Italic, Medium, SemiBold; OFL), lucide icons (bundled SVGs; ISC).
  Layout: a sidebar with the conversation list in collapsible groups, a 52 px top bar, a centred 736 px chat column
  with a floating composer card, glass controls over the map. Panels, menus and toasts move on T3's "drawer" curve
  `cubic-bezier(0.32, 0.72, 0, 1)` (`anim::drawer`); the camera glides to zoom and "center on me" goals.
- **The office never closes; the controls sit where the official app has them.** The Floor is always on screen.
  Chat (the conversation list, then the open conversation, then a thread) slides in as columns to its left; the
  Chat button at the bottom left shows and hides them. The conversation and thread columns are resized by dragging
  their right edge (320–960 px, saved in settings). A message's actions (quick reactions, any emoji through a
  searchable picker, reply in thread, open in side panel, edit, delete) float over its top right corner on hover
  and never move its text. A thread opens under its message with a reply box; "Open in side panel" moves it to its
  own column for long threads. Reactions are Unicode emoji: Sendbird keys, as the official app sends them (no
  workspace emoji found in its chat). The call dock (Camera, Mic, status, React, Present,
  Record, Gallery, Pop-out; icon over label, icons only on a narrow map) is at the bottom centre, view controls
  (floors, people, center on me, zoom) run down the top right, Settings is a dialog over the office.
- **Avatars match the official app:** 160 × 160 world px with a 40 px corner radius (measured on the live app's
  `div._avatar`, 2026-12-01), a one-letter tile when there is no photo, a dark name plate over the bottom edge.
  Everyone has a name plate, your sessions on other devices too (yours says "You"); plates and room names stay
  solid down to zoom 0.11 / 0.10 and then fade, so they are still faintly there at the farthest zoom. One status
  badge at a time on the top right: sound off, hand, mic off, away. Mic off is known only from Kumo's own call
  (Daily presence), so it shows only for people in that call; outside it there is no badge rather than a guess.
- **Map input like the official app:** two-finger scroll and the mouse wheel pan (Shift: sideways); Ctrl/Cmd +
  wheel and a trackpad pinch zoom around the cursor. iced 0.14 drops winit's `PinchGesture`, so on macOS an
  `NSEvent` local monitor for magnify events feeds pinches in (`macos.rs`); browsers send a pinch as Ctrl + wheel.
  Popovers (status, reactions, floors, share picker) close on a click outside them or Escape. The reactions menu
  has the quick six and a search of every emoji (`emote {emoji}` carries any emoji as text). The top-left place
  card (Floor, room, online count) is off by default (Settings → Office → "Where you are").
- **Themes: pick one or make your own** (Settings → Theme). System follows the OS between Kumo Light and Kumo
  Dark (T3 Code's palettes, changes followed live); six more are built in (Office, Paper, Forest, Midnight,
  Arctic, Rose). A custom theme is four colours (background, panels, text, accent) plus light or dark, saved in
  `settings.json`; every other token is derived from them (`Tokens::derive`: hairlines and fills are the text at
  low alpha, secondary text is the text mixed into the background, text on the accent picks white or near-black
  by WCAG contrast). The editor shows the draft on the whole app while it is open.
- **Calls: our own Daily client in Rust (milestone D3)**, not daily-js in a hidden WebView: `core/crates/kumo-daily`,
  written from daily-js 0.92.2's call machine (protocol in `docs/kumospace-api.md` §5).
  - **Layers.** `room` (lookup, ICE), `signal` (the signalling socket and mediasoup requests), a port of the
    mediasoup-client 3.21.0 inside daily-js (`ortc`, `sdp`, `device`, `transport`), `roster`, `call` (`DailyCall`:
    the SFU join, producers, proximity consumers) and `port` (`DailyMedia`, which implements the existing
    `kumo_core::call::MediaPort`, so the call state machine and the phones' FFI are unchanged).
  - **mediasoup-client is ported, not reimplemented**, and checked against the real thing: a Node script drives
    mediasoup-client 3.21.0's Device, Transport and Chrome111 handler with a scripted RTCPeerConnection, and the Rust
    port must produce the same capabilities, produce parameters and remote SDPs byte for byte
    (`tests/data/gen-mediasoup-fixtures.cjs`). Its quirks are kept on purpose (H.264 negotiation rewriting the
    router's capabilities, header extensions keyed by id, `a=rtcp-fb:… transport-cc ` with a trailing space), since
    the SFU expects what Chrome sends. The SDP model is shaped like sdp-transform's objects; local descriptions are
    parsed for what mediasoup-client reads and edited as text (Opus `stereo`), never rewritten wholesale.
  - **WebRTC: LiveKit's `libwebrtc` crate (0.4.2)**, i.e. Google's libwebrtc, prebuilt and downloaded at build time,
    behind the `media` feature (off by default; the phones never download it, but CI does, through kumo-app's default
    `calls` feature). It brings what a call needs
    and `webrtc-rs` lacks: codecs incl. hardware ones, the platform audio device module with libwebrtc's audio
    processing (echo cancellation, noise suppression, gain control) on the microphone and playout of remote audio,
    device enumeration and selection, and a desktop capturer for screen share. Costs: ~2 min and a large download
    on a clean build, a binary that grows by tens of MB, and `-ObjC` at link time on Apple targets (kumo-daily's
    `build.rs` does it for its tests; `kumo-app` must add the same when it enables `media`). It has no camera capture:
    the app feeds camera frames (`WebRtcEngine::push_camera_frame`), and no transceiver `direction`, so muting pauses
    the producer (`pause-producer`, track disabled) and leaving earshot closes the consumer instead of renegotiating.
  - **Engine-agnostic orchestration.** `DailyCall` is generic over a `MediaEngine` (PeerConnections, sources, remote
    tracks); without one (`NoMedia`) it still joins signalling and the SFU and reports participants and tracks
    (`examples/daily_probe.rs`). The microphone producer is paused when muted (as daily-js does); camera and screen
    producers are closed so the device is released.
  - **Verified offline only**: unit tests, the mediasoup fixtures, mock lookup and signalling servers, a whole call
    against a mock SFU (`tests/call_mock.rs`), and libwebrtc accepting every synthesised description
    (`tests/media_libwebrtc.rs`, `--features media`). Nothing has joined a real Daily room: a join is visible to the
    user's colleagues. Until `kumo-app` wires `DailyMedia` in, its mic, camera and share buttons stay disabled.
  - **Call extras, as the web client** (`docs/kumospace-api.md` "Calls on the Floor"). Volume is all or nothing, as
    there: everyone in earshot at full volume, nobody while Sound is off (`deafenSelf`; remote audio tracks disabled
    through `WebRtcEngine::set_audio_rules`, alert sounds silent too), and not the presenters of a camera Broadcast.
    Present lists screens and windows from libwebrtc's `DesktopCapturer` (on macOS also the system picker). Network
    quality is packet loss from libwebrtc's stats every 2 s, sent as `setNetworkThreshold`. Broadcasts are Agora
    media, watched with Kumo's own Agora client (below); Kumo cannot start one.
  - **Pop-out (the official app's Picture-in-Picture)**: a second, always-on-top window with the call's tiles and
    its camera, microphone and Sound buttons. Kumo is an `iced::daemon` for it: `App::boot` opens the main window,
    `view`/`title` take the window id, and focus events from the pop-out leave the main window's state alone.

- **Call extras** (`present.rs`, `ui/present.rs`; wire formats in `docs/kumospace-api.md`). Pinned people are
  local, as in the web client: first in the gallery, larger, in pin order. Someone's screen share (Daily
  `screen-video`, already consumed in earshot) is the Gallery's focus: watched, it fills Kumo's window with
  everyone's cameras beside it (a Gallery opened for it closes with it), or sits in its window over the map
  with the Gallery off; full screen is the Gallery's, with a share or only the cameras. Pointers, drawings and
  stamps are a canvas over the picture in its own coordinates, the pointer sent as fractions through
  `kumo_core::space::pointer`'s throttle. Record is a Daily cloud recording asked of the SFU
  (`kumo_daily::recording`), then registered with Kumospace's API; the list and downloads are in Settings. The
  dock's Record opens a choice: that Kumospace recording, or a local one by the bundled Relay's meetings service
  (Better Kumo's recorder and Whisper transcription), started and stopped in-process
  (`Relay::start_meeting_now`/`stop_meeting_now`, as its Settings → Recordings does) with its phase, time and
  automatic recording shown; without the meetings module it links to Settings → Recordings, where the Relay's
  meeting recording is. Calls are on by default (`join_calls`), as the official app is always in the Floor's call
  with the microphone and camera off; installs that had saved them off are turned on once (`calls_on_by_default`,
  the user's decision), and switching them off afterwards sticks. With them off, Present and Record offer to join
  the call in one click ("Colleagues will see you in the call"). Camera simulcast sends Kumospace's three layers,
  checked against mediasoup-client and libwebrtc offline.
- **Pictures and videos from links** (`images.rs`): any member can put an image link in a message and every reader
  fetches it, so they are fetched only over https from public hosts, with a client of their own: every redirect
  is checked the same way (at most 5), its resolver refuses names that resolve to this computer or its network,
  and it never uses a proxy (through a proxy the target is resolved out of reach of that check), so on a network
  that only lets a proxy out, pictures from other hosts do not load. Kumospace's own hosts and its services'
  (Floor art, avatars, chat files, GIFs: `kumospace.com`, `sendbird.com`, `giphy.com`, Google storage) use the
  general client, proxies included, since a message cannot point them at your network. If the restricted client
  cannot be built, no other picture is fetched.
  Bodies are capped (32 MB, video key frames by Range), and GIFs are held to an animation budget.
- **Message cards** (`cards.rs`, `ui/cards.rs`): a direct or group message, a mention or a Floor chat line (per the
  notification settings) shows a card at the top right, left of the map's buttons: sender, conversation, a one-line
  preview, Reply (an inline field; Enter sends through `ChatEngine::send`, or the Floor chat's own send) and Go to.
  At most three, one reply at a time; a card leaves after 8 s unless hovered or replied in. A Floor chat card keeps
  the space and Floor it arrived on and its sender: Reply sends only from there and, for Nearby, while the sender
  is still in earshot (Floor chat reaches whoever is around you when you send). In the background the system
  notification stays; clicking it opens the conversation (macOS, Linux).
- **Test switches**: `KUMO_START_FLOOR=<Floor name>` enters that Floor on the first entry instead of the home spot
  (test copies kept away from colleagues); `KUMO_DEMO_SHOT=<png>` (after `KUMO_DEMO_SHOT_AFTER` seconds, 6 by
  default) saves the demo's window as Kumo draws it, which needs no screen-recording permission.
- **Status messages**: the status shortcuts (3, 4, 5) change the status at once, keeping its message, and open a
  small input with the keyboard in it: Enter sends `setUserStatus {availability, message}`, Escape closes it. The
  status menu edits the message too (Enter saves it). Everyone's message is shown under their name plate on the
  map (one line, cut to fit), in the people list and in their card.
- **Guests** join with an invite link from the sign-in or spaces screen: an anonymous Firebase account when nobody
  is signed in, the invitation's token on the socket and every `join`; a guest session is signed out at the next
  launch instead of being kept.
- **Broadcasts (Agora): watched with Kumo's own audience client (decided and built 2026-12-02; a live camera
  Broadcast played once).** The web client plays and starts Broadcasts with the AgoraRTC Web SDK 4.19.2;
  `broadcastStarted` hands every client the channel's `appId`, `channel` and `token`, and viewers join as
  `audience` in `live` mode with VP8, with their census id as a string uid. Of the alternatives researched on
  2026-12-01 — (a) re-implement Agora's web protocol on the libwebrtc Kumo ships, (b) a WebView running the official
  SDK, (c) leave Broadcasts to the official app, or bindings over Agora's closed native SDK (no official Rust SDK;
  old unofficial `agorartc-sys`; tens of MB per platform; a second audio device module fighting libwebrtc's; its
  licence binds whoever accepts it) — the user chose **(a)**.
  - **`kumo-agora`** (new crate) re-implements what the SDK does as audience (`docs/kumospace-api.md`, "Agora
    audience protocol"): the string-uid and choose-server access points, the gateway WebSocket (`join_v3` with
    ORTC-like parameters, `subscribe`/`unsubscribe`, `ping`/`ping_back`, `leave`), and the gateway-side SDP the SDK
    synthesises (the gateway is ICE-lite and never sends SDP). No Agora binaries.
  - **A separate crate on kumo-daily's engine**, not a module of kumo-daily: Agora's protocol shares nothing with
    Daily's but the WebRTC plumbing, and that is shared through kumo-daily's `MediaEngine`/`PeerConnection` traits,
    so one `WebRtcEngine` serves both: one libwebrtc factory and **one audio device module** (Broadcast audio is
    mixed and echo-cancelled with the call's), frames by `(peer, tag)` and the meetings' PCM taps (meetings name a
    Broadcast's chunks after the presenter, `meetings.rs`). Broadcast tracks
    are peers `agora:camera:<generation>:<census id>` / `agora:screen:<generation>:<census id>` with the tags
    `cam-video`/`cam-audio`; the generation is the viewer's client, so a retiring client's teardown cannot remove
    its replacement's tracks. A viewer takes events only from the client generation it was made with.
    kumo-daily gained a recvonly transceiver (`add_recv_transceiver`), offers that keep recvonly directions
    (LiveKit's `OfferOptions::default()` sets the legacy `offerToReceive*: false`, which made them `inactive`), and
    group muting (`set_group_muted`).
  - **Deviations from the SDK**, each forced or harmless for an audience: capabilities come from the PeerConnection
    in use, not a throwaway one (LiveKit's libwebrtc numbers header extensions per PeerConnection, and a reassigned
    id fails the answer); no cloud-proxy/TURN fallback, no `rejoin_v3` (a lost socket joins again from the access
    points, backing off 1–30 s, at most 8 tries in a row; the count starts over only after 30 s up, and a description
    libwebrtc refuses twice in a row ends it), no `traffic_stats`, config or event reports; `browser` names Kumo
    instead of a browser.
  - **In Kumo** (`broadcast.rs`, `ui/broadcast.rs`, `calls.rs`): with the "Watch Broadcasts" setting on (its own
    setting, on by default; it does not need "Join calls"), while you are on a Floor, the first Broadcast of each type
    is joined (as the web client: one client per type) and left when it ends, on sign-out, and on a Floor change for
    Floor-wide (`range: "room"`) ones; an office reconnect of up to 20 s keeps it. A draggable window over the map
    shows the presenter's picture, "Broadcasting now" / "Presenting now", a mute button and, when it cannot be
    played, Try again. A camera presenter is silenced in the Daily call only while their Broadcast plays here with
    their audio. **Limitation:** libwebrtc's binding has no per-track volume, so there is mute instead of the
    official 0–100 slider. The browser build keeps the banner.
  - **Verified**: unit tests from the SDK's code, whole sessions against a fake access point and gateway
    (`tests/audience_mock.rs`: re-joins back off, refused subscriptions and descriptions are bounded, leaving is
    immediate), libwebrtc accepting every synthesised description including recycled sections
    (`tests/media_libwebrtc.rs`, `--features media`); and once live: a camera Broadcast's video played.
  - **Consent**: the question stands. Kumo uses Kumospace's Agora project with the tokens Kumospace hands every
    client for exactly this; it is still a third-party client of it.
  - **TODO**: presenting (`set_client_role` host, `publish`) is not built.
- **Composer.** An iced `text_editor`: Enter sends, Shift+Enter breaks the line. `@` opens a list of the
  conversation's members, then the rest of the space (`@here` / `@channel` in channels); the editor shows `@Name` and
  the message carries `@mention(type=user&id=…&name=…)`, as the official composer writes it (`kumo_core::chat::markdown::mention_markup`).
  The emoji picker uses `kumo_core::chat::emoji` (groups and search). Files dropped on the window, files copied in the
  file manager and copied pictures (as PNG) become attachments (up to 10, 25 MB each) sent through
  `ChatEngine::send`; Cmd/Ctrl+V reads the clipboard off the UI thread with `arboard` and pastes text otherwise.
- **Sounds** follow the official app's Settings → Alerts (`playSoundWhenNudge`, `…DoorKnock`, `…ChatMessage` for
  Floor messages, `…PrivateMessage`, the enter chime under 30 people), plus mentions and a switch for all of them.
  The sounds are synthesized in `sound.rs` (decaying tones written for Kumo; no audio files, nothing to license) and
  played with `rodio` (playback only, no decoders) at the official 20 % volume. The output device is opened for each
  sound and closed after it, so nothing runs while Kumo is quiet.

- **On the desktop** (`desktop.rs`, `macos.rs`, `tray.rs`, `idle.rs`, `updater.rs`):
  - *One copy per data folder.* The first Kumo listens on a loopback port and writes the port and a random secret to
    `instance` in its data folder (user-only); a later launch sends the secret and its arguments and quits, and the
    running one shows its window and acts on any `kumospace://` link among them. Loopback TCP rather than a Unix socket
    or a named pipe: one implementation on all three systems, from `std`.
  - *`kumospace://` links.* Windows (installer registry entry) and Linux (`MimeType=x-scheme-handler/kumospace`) start
    `kumo <link>`, which reaches the running Kumo as above. macOS sends a running app an Apple Event instead, and winit
    0.30 (under iced) implements neither `application:openURLs:` nor the reopen event, so Kumo installs its own
    `NSAppleEventManager` handlers: `GURL` before the event loop starts (AppKit delivers the link that launched the app
    right after launching) and `rapp` (a Dock click) once running, since AppKit installs its own while launching. Both
    were tested with a bundle: a cold launch by URL, a URL to the running app, a second launch and a Dock reopen.
    `login?token=` signs in from the sign-in screen; `chat/channel?channelUrl=` opens the conversation.
  - *Tray.* macOS and Windows: `tray-icon`, as Better Kumo uses, created on the main thread once the window opens.
    Linux: a StatusNotifierItem over D-Bus (`ksni`, on the zbus iced already pulls in), so no GTK or libappindicator
    is linked or loaded and the package's dependencies stay. Closing the window hides it while a tray shows
    (`exit_on_close_request: false`, `close_requests`).
  - *Idle.* Away with `setBy: "idle"` after the chosen minutes without input (system idle time: the Relay's reader on
    macOS and Windows, Mutter's IdleMonitor or `org.freedesktop.ScreenSaver` on Linux), Available on the next input;
    only Available turns Away and only an idle Away turns back. The official app's own threshold was not read
    **(inferred: 10 minutes as the default)**.
  - *Updates* as Better Kumo's updater does them (GitHub's `releases/latest` redirect, minisign signatures in the
    `release-files` prerelease, the file name bound in the trusted comment): macOS swaps Kumo.app and starts the new
    one with `--after-update <pid>`, Windows runs Setup with `/SILENT /relaunch=1`; Homebrew and APT get their command.
  - *Meetings* (ADR 0002) record Kumo's own call: `meetings.rs` answers the meetings script's `tick(capture)` from
    the call's tiles and kumo-daily's 16 kHz taps (each remote track, and the microphone opened a second time).
    Verified offline only (`meetings_e2e.rs`): the Relay's meetings service and settings routes against a fake call
    whose audio runs through kumo-daily's resampler and chunker; one ignored test runs the real Whisper transcriber
    over `say` clips and gets each line under the right name. Differences from the official app: the people heard
    are the call's tiles in earshot rather than Daily's subscribed audio tracks; a muted microphone sends no audio
    (gaps become silence) rather than a silent track.
    Broadcast presenters (Agora) are not heard or recorded.

## Considered options

- **daily-js in a hidden system WebView for media only**: ready sooner and robust to Daily's changes, at roughly
  60–120 MB more while in a call. Rejected by the owner in favour of a fully native client; it remains the fallback
  if the native signalling proves impossible to keep working.
- **Reuse the official web bundle in a WebView** (a lighter Electron): rejected; it keeps the slow chat and the
  memory use this project exists to fix.

## Consequences

- Kumo appears in the Office as its own session (platform `web`), like a browser tab. Running it next to the
  official app shows the user twice.
- Sign-in uses Kumospace's own flows (password, `kumospace://login` links, or the session Better Kumo / `kumo-cli`
  saved); the browser hand-off comes back through the `kumospace://` handler. On Windows Kumo's installer takes the
  scheme over from the Kumospace app for the user.
- `KUMO_DEMO_FLOOR=<dir>` draws a Floor from Redux store dumps without connecting, with a made-up chat, for UI work.
  `KUMO_DEMO_OPEN=demo-general` opens a conversation, `KUMO_DEMO_SHOW=status,thread,settings` opens panels (`inline` expands a thread under its message, `react` opens the reaction picker) (`avatars`, `desktop` scroll Settings there; `chatpage` opens Settings → Chat, `quickreact` with its emoji picker) (`emoji`, `mention`, `attach` put the composer in those states; `attachview` opens the attached picture in the viewer, `viewermenu` with its right-click menu). `build` opens build mode (with `rooms`, `place`, `selected`), `note` shows a note or text from furniture, `quickstatus` the status message input, `recordmenu` Record's choice with a local recording, `joinoffer` Present's offer to join the call, `reactions` the map's reactions menu, `whereabouts` the top-left place card, `cards` plays four incoming messages as message cards (`cards-hold` keeps them, `cards-reply` opens Reply); `gallery` with `pinned`, `present`, `recording` (yours and a colleague's), `recordings`, `tilecard` (a colleague's card on their tile) shows the
call extras (`KUMO_DEMO_CARD=present:other` or `people:me` rests the pointer on someone in the share's People panel or the People list; `inbox` fills and opens the notification center; `present` with `camerapanel` opens the People panel beside it, `panelleft` on its left); build-mode edits apply to the demo Floor.

## Addendum (2026-12): the same Kumo in a web browser

The owner wants Kumo to open in a browser too, from the same code rather than a second web app. kumo-core and
kumo-app now also build for `wasm32-unknown-unknown`; iced draws on WebGL2 (wgpu), with tiny-skia on a 2D canvas
as its fallback.

**The platform split.** `kumo_core::platform` is the only place that differs:

| | Native | Browser |
|---|---|---|
| Tasks | `tokio::spawn` (Send) | `wasm_bindgen_futures::spawn_local` |
| Timers, `Instant` | tokio (pausable in tests) | `setTimeout` (gloo-timers), `performance.now()` (web-time) |
| WebSocket | tokio-tungstenite + rustls | the browser's `WebSocket` (gloo-net) |
| HTTPS | reqwest + rustls, webpki roots | reqwest on `fetch` |
| Session | `FileSessionStore` | `LocalStorageSessionStore` |
| Chat cache | SQLite file | the same SQLite (sqlite-wasm-rs), in memory |

`MaybeSend`, `MaybeSync` and `platform::BoxFuture` are `Send`/`Sync` natively and unbounded on the web, where
futures hold JavaScript objects; the ports whose futures cross that line (chat transport, call ports, listeners)
use them. In kumo-app, `os.rs` (open a link, blocking work, settings from the environment or the query string)
and `web.rs` (notifications, Web Audio, title, localStorage) stand in for the system; the tray, updater and Better
Kumo's Relay have browser versions in `web_stubs/` that do nothing or say why.

**Trade-offs.**
- The chat cache stays SQLite rather than a second store on IndexedDB: the store's 1 000 lines of SQL and their
  tests are shared as they are, for about 1 MB of wasm. In memory it is lost on reload and Sendbird syncs it again;
  sqlite-wasm-rs' OPFS VFS can make it persistent later without touching the store.
- Building SQLite's C for wasm needs clang and an `ar` that indexes wasm objects (`llvm-ar` from rustup's
  `llvm-tools`; Apple's `ar` writes an empty index and the link fails).
- One download of ~17 MB (6 MB gzip) before anything shows; the native app's start is instant.
- **Calls are not in the browser yet.** kumo-daily's signalling and SDP are pure Rust and portable, but its media
  engine is libwebrtc. A browser `MediaEngine` on `RTCPeerConnection` fits the existing `MediaEngine` /
  `PeerConnection` seams; it was left out because it can only be verified in a real call. Mic and Camera say so.
- **The Office from another origin.** Kumospace's API answers CORS preflights with `*` and allows `authorization`,
  so `fetch` works from any page. The Office socket authenticates with the ID token in its URL; the official clients
  never set a header, and the desktop Kumo (no `Origin` at all) is accepted. A page always sends its `Origin`; nothing
  in the clients' code says the server checks it, and it was not probed with a real account. The browser's
  `WebSocket` needs nothing else from the client side.
- Sign-in with Google/Microsoft/SSO goes through kumospace.com and comes back as a `kumospace://` link, which a page
  cannot receive: the browser build signs in with a password, a pasted link, or as a guest.
