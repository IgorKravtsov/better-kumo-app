# Controlling Better Kumo Desktop from the terminal

`kumo-cli desktop …` asks the **running** Better Kumo Desktop to do what its window does —
settings, status, moving around the office, the call, chat — and prints what actually happened.
The app checks every request with the window's own rules and applies it with the window's own
logic, then saves its settings itself. The CLI never reads or edits `settings.json`, never clicks
in the window, never starts or restarts the app, and never opens a second Kumospace session.

> **Two kinds of `kumo-cli` commands.** `kumo-cli desktop …` acts in the app's session (your
> avatar, your window). The older commands (`kumo-cli login`, `channels`, `tail-chat`,
> `join-test`, `*-probe` …) open a session of their own for development: those can put a
> second "you" in the office. Use `desktop` for everyday automation.
>
> **Which `kumo`?** The app's binary is called `kumo` (inside `Better Kumo Desktop.app`); this
> CLI is `kumo-cli`. Only `kumo-cli desktop` talks to the app.

## Build and run (macOS)

```sh
cd core
cargo build --release -p kumo-cli            # → core/target/release/kumo-cli
cargo install --path crates/kumo-cli --locked   # or: installs kumo-cli to ~/.cargo/bin
```

The app must be a build that has the control interface (this branch or later). To try it
without touching your own install, run a development copy on the offline demo Floor in a
throwaway data folder:

```sh
cd core
cargo build -p kumo-app -p kumo-cli
export KUMO_DATA_DIR="$(mktemp -d)"           # the copy's own data folder
KUMO_DEMO_FLOOR=builtin target/debug/kumo &   # demo Floor: no sign-in, nothing is sent
target/debug/kumo-cli desktop whoami          # finds the copy through KUMO_DATA_DIR
```

`kumo-cli desktop` finds the app through its data folder: `--data-dir DIR`, else
`KUMO_DATA_DIR`, else the app's default (`~/Library/Application Support/Kumo` on macOS,
`%APPDATA%\Kumo` on Windows, `~/.local/share/kumo` on Linux).

The whole demo scenario, with a restart in the middle, is `scripts/kumo-desktop-cli-e2e.sh`.

## The five camera and screen settings

```sh
kumo-cli desktop settings get own_camera screen_quality camera_background open_nearby_screens watch_broadcasts
# own_camera=low
# screen_quality=full
# camera_background=off
# open_nearby_screens=on
# watch_broadcasts=on

kumo-cli desktop settings set own_camera=high screen_quality=1080p camera_background=blur \
  open_nearby_screens=off watch_broadcasts=off
# own_camera=high (was low)
# screen_quality=1080p (was full)
# camera_background=blur (was off)
# open_nearby_screens=off (was on)
# watch_broadcasts=off (was on)
# saved

kumo-cli desktop settings set camera_background off     # one key: `key value` works too
kumo-cli desktop settings list                          # every setting, value, choices
```

| Key | Values | What it does |
|---|---|---|
| `own_camera` | `low`, `medium`, `high` | How sharp **your own** camera looks to you; others see the same either way. Never turns the camera on. |
| `screen_quality` | `full`, `1080p`, `720p` (`1080`, `720`, `original` are read too) | The resolution your shared screen is sent at, now and from now on. |
| `camera_background` | `off`, `blur`, `picture` (`none`, `blurred` read too) | Behind you on your camera. `picture` only once a picture was chosen in Settings → Calls; never turns the camera on. |
| `open_nearby_screens` | `on`, `off` (`true/false`, `yes/no`, `1/0`) | A share starting in your earshot opens over the window; with Gallery open it opens there either way. |
| `watch_broadcasts` | `on`, `off` | See and hear Broadcasts (viewers are not shown to anyone). |

Other settings in the list: screen sharpening, mirrored video, names and room names, the Map
window, the place card, walking and shortcuts, the tray, every alert and sound switch,
`sound_volume` (0–100), `away_when_idle_minutes` (0, 5, 10, 15, 30), `notice_seconds` (0, 5,
10, 30, 60), `chat_text_size` (12, 14, 16, 18, 20), `emoji_picker_size` (20, 24, 28, 32, 40) and
`theme`. Left out on purpose: being in the call (`call join`/`leave`, it shows you
to colleagues), system notifications (the system asks), others' privacy (a hidden page),
devices (`call devices`), sign-in and anything secret.

**A set is all or nothing.** Every key and value is checked first; one unknown key, bad value
or repeated key rejects the whole call, lists every problem, and changes nothing:

```console
$ kumo-cli desktop settings set own_camera=ultra screen_quality=4k bogus=1
error (unknown_key): own_camera: "ultra" is not one of low, medium, high (and 2 more)
  - own_camera: "ultra" is not one of low, medium, high
  - screen_quality: "4k" is not one of full, 1080p, 720p
  - unknown setting "bogus"; `kumo-cli desktop settings list` shows them
$ echo $?
2
```

After applying, the app reads its settings back and reports the values it now has (not the
ones asked for), then saves; a save that fails is an error (`save_failed`), never a success.

## When the app is not running

```console
$ kumo-cli desktop settings get own_camera; echo $?
error (not_running): Better Kumo Desktop is not running for /Users/me/Library/Application Support/Kumo. Open it and try again; the CLI never starts it or reads its files instead.
3
```

A stale `instance` file of a quit app reads the same. An app that answers on the port but not as
a control interface (an older version) is `no_answer`, also exit code 3.

## JSON for automation

`--json` prints the app's answer as one object:

```console
$ kumo-cli desktop --json settings set screen_quality=720p
{
  "ok": true,
  "status": "done",
  "result": {
    "saved": true,
    "settings": [
      { "key": "screen_quality", "value": "720p", "previous": "1080p", "changed": true }
    ]
  }
}
$ kumo-cli desktop --json settings set screen_quality=480p
{
  "ok": false,
  "status": "failed",
  "error": {
    "code": "invalid_value",
    "message": "screen_quality: \"480p\" is not one of full, 1080p, 720p",
    "details": { "errors": [ { "code": "invalid_value", "key": "screen_quality",
      "value": "480p", "allowed": ["full", "1080p", "720p"], "message": "…" } ] }
  }
}
```

`status` is `done` (it is so now, or already was: then `"changed": false`), `accepted` (asked for
and under way, not yet confirmed: sent to the office server, as a walk, a Floor change or a
status, or to the call, as the microphone or the camera; such results say `…_requested`),
`needs_user` (the system or the window asks you: microphone consent, the screen picker) or
`failed`.

| Exit code | Meaning |
|---|---|
| 0 | done or accepted |
| 1 | refused or failed: `not_found`, `ambiguous`, `unavailable`, `not_allowed`, `failed`, `save_failed` |
| 2 | bad usage: `bad_request`, `unknown_action`, `unknown_key`, `invalid_value` (clap's own usage errors too) |
| 3 | the app is not running (`not_running`), did not answer as one (`no_answer`), or quit during a `watch` |
| 4 | needs `--yes` (`needs_confirmation`) |
| 5 | waiting for you (`needs_user`) |
| 6 | no answer in time (`timeout`): with `"started": false` the app was busy and the request is dropped undone; with `"started": true` whether it happened is unknown. Nothing is retried |

`kumo-cli desktop capabilities` lists every action with `available` and the `reason` it is not
available now (no space open, not in the call, chat not connected, a build without calls).
`kumo-cli desktop snapshot` returns you, the office, the call, chat and settings at once.

### Watching for changes

```console
$ kumo-cli desktop watch --events presence,me,chat --count 10
{"at_ms":1797600135699,"event":"me.status","me":{"availability":"available", …}}
{"at_ms":1797600137702,"event":"presence.moved","person":{"id":"amy","name":"Amy Lee","room":"Rose Office", …},"from":{…}}
{"at_ms":1797600140711,"event":"chat.message","channel":{"url":"…","title":"general","unread":1, …}}
```

One JSON object per line until Ctrl-C, `--count N` or `--duration SECONDS`. Kinds: `presence`
(`online`, `offline`, `moved`, `status`), `me` (`status`, `place`, `following`, `hand`), `call`
(`phase`, `mic_on`, `camera_on`, `sharing_screen`, `joined`, `left`), `chat` (`message`,
`unread`), `settings` (`changed`), `app` (`screen`). The app compares snapshots every
`--interval-ms` (default 1000, 500–10000); a quiet stream gets a heartbeat every 15 s (not
printed), and `--duration` ends it on time either way. Disconnecting (Ctrl-C, a closed pipe)
stops it on the app's side. When the app quits the stream ends and the CLI exits with code 3. A
busy app skips a tick; after three snapshots in a row it could not take, the stream ends with
`{"event":"closed","reason":…}` first and the CLI prints that reason (exit code 3, though the
app still runs). The app serves up to 4
watchers and 8 other requests at once and answers more with `unavailable` ("busy"); second
launches handing over `kumospace://` links never wait behind them.

## Commands

```sh
kumo-cli desktop whoami | snapshot | capabilities | spaces | watch …
kumo-cli desktop settings list | get KEY… | set KEY=VALUE…
kumo-cli desktop status get | set [available|away|focusing] [--note TEXT]
kumo-cli desktop status saved | apply N | save TEXT [--availability A] | remove N
kumo-cli desktop office floors | rooms [--floor F] | people [--floor F] [--room R] [--query Q] | person WHO
kumo-cli desktop office go-floor F | go-room R | move X Y | home | go-person WHO
kumo-cli desktop office follow WHO | unfollow | follow-request WHO | follower-remove WHO
kumo-cli desktop office door open|close [--room R] | knock ROOM | emote 👍 | hand up|down | nudge WHO
kumo-cli desktop call status | join | leave | mic on|off | camera on|off | participants | mute WHO
kumo-cli desktop call devices | device-set [--mic NAME] [--speaker NAME]
kumo-cli desktop call share start|stop | broadcasts mute|unmute | pip on|off | gallery on|off
kumo-cli desktop chat channels [--unread] [--query Q] | history CH [--limit N] [--thread ID] | search Q [--channel CH]
kumo-cli desktop chat send TEXT (--channel CH [--reply-to ID] | --user WHO) | edit CH ID TEXT | delete CH ID
kumo-cli desktop chat react CH ID EMOJI on|off | mark-read CH | floor-send nearby|public TEXT
kumo-cli desktop window show | hide | settings | center
```

People, rooms, Floors, conversations and devices are given by id or by name: an exact id first,
then an exact name (ignoring case), then a unique part of a name. A name that matches several is
refused as `ambiguous` with the candidates and their ids; use an id. With `--yes` a target that
reaches someone (a person, a conversation, a room to knock on, a participant) must be an id or a
whole name: part of a name could mean whoever matches at that moment. Stable ids: people by
account id (`id`, or the session `key` for people without one), Floors and rooms by their ids,
conversations by their URL, messages by number.

### Safety

- Anything running as your user can use the CLI, as it can read your files, and the app
  shows no sign that an action came from the CLI. The secret travels in clear over loopback: on a computer shared
  with other accounts, a program of another user that takes the port of a quit app could read
  one request.
- Local only: the app listens on 127.0.0.1, and every request carries the secret from the app's
  `instance` file (readable by your user only). Requests are capped at 128 KiB, the handshake at
  2 seconds, an answer at 30 seconds. A request the app did not get to within those 30 seconds
  is dropped, never done later.
- **`--yes`** is required, after the target was checked, for anything that reaches other people
  or cannot be undone: `nudge`, `knock`, `follow-request`, `follower-remove`, `call join`, `mic on`,
  `camera on`, `share start`, `mute`, every chat write except `mark-read`, `floor-send`.
- **Camera and microphone** are never turned on by a setting. `mic on` and `camera on` need the
  call and `--yes`, and keep the system's consent: an unanswered macOS microphone prompt is
  `needs_user`, a refused one `not_allowed`. `mic off` also withdraws a pending macOS prompt, so
  a later Allow does not turn it on; `mic off` and `camera off` need no call.
- **Screen sharing**: `share start --yes` never picks a screen itself. macOS asks in its own
  picker; on Windows and Linux the window shows its list of screens and windows. `sharing_screen`
  turns true once pictures flow (from the second share of a session it can read true a moment
  early); until then `share_waiting` is true, and `share start`
  again answers `needs_user` without asking again. `share stop` also withdraws a waiting share.
- **Status**: each availability keeps its own message, as the tray's picks do: `status set away`
  without `--note` brings back Away's own message (perhaps none) and keeps the current one for when
  you come back. Commands read the status the server last confirmed, so give availability and
  message in one command (`status set away --note lunch`) or check `status get` before the next.
- Turning things off is explicit, never a toggle: `on`/`off`, `up`/`down`, `open`/`close`.
  Asking for the state that already is answers `"changed": false` and does nothing.
- A send whose answer is lost (`timeout`) is not retried: check with `chat history` first.
- Only your own messages can be edited or deleted; muting others needs the member role or higher,
  as in the window.
- `window hide` is refused when it would quit the app.

## What is covered

Run by `scripts/kumo-desktop-cli-e2e.sh` on the demo Floor: ✅. Implemented with the window's
logic and unit-tested, but not run by the script, because the demo cannot show the effect (no
call, no chat server) or the action needs a real account: ☑️.
Not offered: ⛔, with the reason.

| Window action | Command | Needs | State |
|---|---|---|---|
| Settings switches, choices, volume, idle, notices, theme | `settings list/get/set` | — | ✅ (all five main keys, atomic sets, restart) |
| Camera background picture | `settings set camera_background=picture` | a chosen picture | ☑️ (refused without one: ✅) |
| System notifications, others' privacy, sounds per alert, alert speakers | — | — | ⛔ OS prompt / hidden page / file pickers; not in the allowlist |
| Status and message | `status set/get` | space open | ✅ |
| Saved statuses | `status saved/apply/save/remove` | — | ✅ |
| Who am I, role, place | `whoami`, `snapshot` | — | ✅ |
| Floors, rooms, people, search a person | `office floors/rooms/people/person` | space open | ✅ (ambiguous and unknown names ✅) |
| Change Floor | `office go-floor` | space open | ☑️ (the demo has one Floor; a password Floor asks in the window) |
| Walk to a room, to x,y, Home, to a person | `office go-room/move/home/go-person` | space open; a room on your Floor | ✅ (Home: "no Home set" on the demo) |
| Follow, stop, request, remove follower | `office follow/unfollow/follow-request/follower-remove` | same Floor | ✅ (request: up to the confirmation; remove: "not following you") |
| Doors and knocking | `office door/knock` | your Floor | ✅ (refusals and confirmation; the demo server does not knock) |
| Reactions over the avatar, raise hand, nudge | `office emote/hand/nudge` | space open | ✅ |
| Answer a follow request or a knock prompt | — | — | ⛔ not yet: prompts have no stable id outside the window |
| Join / leave the call | `call join/leave` | — | ✅ (the demo has no call media) |
| Microphone, camera | `call mic/camera` | the call | ☑️ (off: ✅; on outside the call refused: ✅) |
| Devices | `call devices/device-set` | calls build | ☑️ (reads the real device list) |
| Share screen / stop | `call share start/stop` | the call | ☑️ start is `needs_user`: you choose in macOS's picker or the window's list |
| Broadcasts mute, PiP, Gallery | `call broadcasts/pip/gallery` | space open; PiP and Gallery open in the call | ✅ (PiP and Gallery: refused outside the call) |
| Participants, mute someone | `call participants/mute` | the call, member+ | ☑️ |
| Watch someone's shared screen, Broadcast window size | — | — | ⛔ not yet (window layout) |
| Conversations, unread, history, threads | `chat channels/history` | space open | ✅ on demo data (threads ☑️); ☑️ live store and server page |
| Search | `chat search` | chat connected | ☑️ (local message store, as kumo-mcp does) |
| Send, reply, message a person | `chat send` | chat connected, `--yes` | ☑️ (never sent during development; refused on the demo ✅) |
| Edit, delete, react, mark read | `chat edit/delete/react/mark-read` | chat, own messages | ☑️ |
| Nearby / Public Chat | `chat floor-send` | space open, `--yes` | ✅ (demo: nothing leaves the computer) |
| Attachments: send, download | — | — | ⛔ not yet: needs file transfer through the app (history shows `file`) |
| GIFs, emoji picker, drafts, pop-out windows | — | — | ⛔ window-only helpers |
| Window show/hide, Settings, center map | `window …` | — | ✅ (hide ☑️: it would leave the test app without a window) |
| Switch space, sign in/out, invites | — | — | ⛔ change the whole session or need secrets; do them in the window |
| Meetings, recordings, transcription | — | — | ⛔ not yet: recording needs the participants' consent in the window |
| Calendar, profile, avatar look, invite links | — | — | ⛔ not yet (profile and invites reach the real account) |
| Space admin, build mode, furniture | — | — | ⛔ admin changes to the office: window only |
| Updates, start at login | — | — | ⛔ install and system changes |

## How it works

`kumo_core::desktop::control` holds the protocol (`Action`, `Reply`, error codes, the client);
`kumo-app/src/desktop.rs` serves it on the app's single-instance port; `kumo-app/src/control.rs`
has the settings allowlist, name matching and the watch diff; `kumo-app/src/app/control.rs` does
each action with the `Message` handlers the window's buttons send, the functions those handlers
share (a saved status, Nearby and Public Chat) or the chat engine calls the window makes. See [architecture](architecture.md).
