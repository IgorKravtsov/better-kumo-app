# Outside services live in standalone crates

Code that talks to an **Outside service** (Daily, Agora, Sendbird, Firebase, Giphy, Chrome DevTools, ntfy, APNs) moves
out of the Kumo crates into **standalone crates** that know nothing about Kumo or Kumospace, so they can be reused and
later move to their own repositories. Until then they stay in this monorepo.

## Decisions

- **Where:** `core/libs/<name>`, in the same Cargo workspace as `core/crates/` (one lockfile, one CI run). Kumo's own
  crates stay in `core/crates/` and keep the `kumo-` prefix; nothing under `core/libs/` has it.
- **Names:** after the service or the generic job, never after Kumo, checked free on crates.io (2026-12-02):
  `webrtc-engine`, `webrtc-engine-libwebrtc`, `mediasoup-client-port`, `daily-sfu`, `agora-audience`, `sendbird-chat`,
  `firebase-auth-client`, `giphy-client`, `cdp-client`, `native-web-rt`, `ntfy-client`, `apns-client`. No personal
  prefix.
- **No Kumo inside:** a lib depends on no `kumo-*` crate (normal, dev or build) and holds no Kumo values. Whatever is
  Kumo's (keys scraped from Kumospace, Kumospace's Firebase project, the Sendbird app id, user agents, recording and
  simulcast settings, Meetings audio taps) is passed in by the Kumo crate that uses it.
- **Self-contained manifests:** no `workspace = true` inheritance, so a lib's `Cargo.toml` moves to its own repository
  unchanged. Each has its own semver from 0.1.0 (outside `scripts/bump-version.sh`), `license = "MIT"`, a
  `description`, and `publish = false` until the owner decides otherwise (see below). Ports carry the original
  project's notice (mediasoup-client's ISC licence in `mediasoup-client-port`, daily-js in `daily-sfu`).
- **Interfaces:** a lib takes a `reqwest::Client` rather than building one (Kumo's `HttpClient` alias goes) and leaves
  the TLS choice to the app, so wasm builds keep working. Each lib has its own error enum (`thiserror`); kumo-core
  converts them into its existing `CoreError` variants with `From`, so kumo-ffi and the phones see no change.
- **Guard:** `scripts/check-libs.sh` in CI's required `core` job fails when a lib depends on a `kumo-*` crate, a lib is
  named `kumo-*` or a Kumo crate is not, a lib's manifest inherits from the workspace or lacks `publish = false`,
  `description` or `license`, or a lib's source mentions Kumo or Kumospace. Each lib is also checked on its own
  (`cargo check -p <lib> --all-targets`) so it cannot lean on features another crate turns on.
- **Not every library is an Outside service:** Whisper transcription is a local library behind `SpeechToText` in its
  own process and stays in `kumo-meetings` / `kumo-transcriber`.

## Considered

- A second workspace for the libs: two lockfiles and two CI runs for code that changes together today.
- A personal prefix on the names: not needed while the plain names are free.
- `cargo-deny` bans: it can only list which crates may depend on `kumo-*`; it cannot check directories, names or
  strings.
- A runtime trait instead of the Platform shim crate for Sendbird: more surface for every caller than one small crate.

## Open (owner's call, not blocking)

Publishing to crates.io: whether, when and which. These are unofficial reimplementations of Sendbird's, Agora's and
Daily's SDK behaviour, and ADR 0003's question about using Kumospace's Agora project is open. Until the owner decides,
nothing is published; service-neutral crates (`webrtc-engine`, `mediasoup-client-port`, `cdp-client`,
`native-web-rt`) would be the first candidates.
