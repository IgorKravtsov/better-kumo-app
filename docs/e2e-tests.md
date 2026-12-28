# End-to-end tests

The apps are checked end to end against **kumo-fake** (`core/crates/kumo-fake`), a stand-in for
Kumospace on one local port: Firebase sign-in, Kumospace's REST API and office WebSocket, and
Sendbird's chat (REST and WebSocket). No account is needed, and every run starts from the same
office. Outside the override, a test copy still reaches a few fixed hosts: Firebase Storage
(profile pictures), `www.kumospace.com` and `assets.kumospace.com` (sounds, images) and Giphy;
it skips the background update check.

## How an app talks to the fake

`KUMO_BACKEND_URL=http://127.0.0.1:<port>` points those services at that server
(`KumoConfig::from_env`, paths in `KumoConfig::backend`). It is honoured only for a server on this
computer (`127.0.0.1`, `localhost`, `[::1]`) and together with `KUMO_DATA_DIR`, so a real
session never goes to it. The sign-in link
`kumospace://login?token=fake-login-token` (or `test@e2e.invalid` / `e2e-password`) signs in as
the fake's account. With a test backend Better Kumo Desktop does not start its bundled Relay.

The default world is `kumo_fake::World::default`: space `e2e-office` with the Floors Main and
Second, four colleagues, a direct message from Amy and `general`.

Try an app against it by hand:

```sh
cd core
cargo run -p kumo-fake -- 8790          # prints the variable and the sign-in link
KUMO_BACKEND_URL=http://127.0.0.1:8790 KUMO_DATA_DIR="$(mktemp -d)" \
  cargo run -p kumo-app -- 'kumospace://login?token=fake-login-token'
```

## The tests

| Where | What | Runs |
|---|---|---|
| `core/crates/kumo-fake/tests/kumo_core_clients.rs` | kumo-core's own clients against the fake: sign-in, spaces, the office (join, walk, colleagues, status), chat (history, send, thread, reaction, read, live message) | `cargo test` (CI `core`) |
| `core/crates/kumo-app/tests/desktop_e2e.rs` | the real `kumo` binary, driven through its control interface ([desktop-cli.md](desktop-cli.md)): sign in with the link, the office and its people, walking to rooms, people and Floors, status both ways, colleagues walking, arriving, leaving and changing Floor, chat (read, send, receive live, reply, react, mark read), a restart keeping the session and settings and showing missed messages | `scripts/kumo-desktop-e2e.sh`; CI `kumo-app` on Linux (xvfb) and Windows |

The desktop tests open the app's window, so plain `cargo test` skips them (`#[ignore]`). Each
one has its own fake server and data folder, and the developer's own `KUMO_*` variables are
left out. A failing test prints the app's log.

## Adding a scenario

Drive the app with `Desktop::ask` / `confirm` (control actions), act as colleagues with the
fake's methods (`send_message`, `reply`, `move_person`, `set_status`, `arrive`, `leave`, `nudge`,
`office_frame`), and check both sides: `Desktop::wait` on what the app answers, `fake_wait` on
the fake's world, `office_ops` and `sendbird_frames`.

When the app asks for an endpoint, office op or Sendbird command the fake does not play, the
test fails with it (`Fake::unhandled`): add it to kumo-fake. When
Kumospace's real protocol changes, change kumo-core first; `kumo_core_clients.rs` then shows
where the fake has to follow.

Not covered by the fake: calls (Daily), Broadcasts (Agora), uploads and attachments, admin and
build mode, invites, the calendar's content.
