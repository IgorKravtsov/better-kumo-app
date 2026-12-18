#!/usr/bin/env bash
# End-to-end check of `kumo-cli desktop` against a real Better Kumo Desktop on the offline demo
# Floor, in a throwaway data folder: nothing is signed in, sent or recorded, and your own
# install and settings are not touched. Builds both binaries, starts the app, drives it through
# the CLI, quits it, starts it again and checks that the settings were kept.
#
#   scripts/kumo-desktop-cli-e2e.sh            # debug build
#   KEEP=1 scripts/kumo-desktop-cli-e2e.sh     # leave the data folder for a look
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT/core"
cargo build -q -p kumo-app -p kumo-cli
APP="$ROOT/core/target/debug/kumo"
CLI="$ROOT/core/target/debug/kumo-cli"
DATA="$(mktemp -d "${TMPDIR:-/tmp}/kumo-cli-e2e.XXXXXX")"
PID=""
FAILED=0

stop_app() {
  if [ -n "$PID" ] && kill -0 "$PID" 2>/dev/null; then
    kill "$PID"
    wait "$PID" 2>/dev/null || true
  fi
  PID=""
}
cleanup() {
  stop_app
  [ -n "${KEEP:-}" ] && echo "data folder kept: $DATA" || rm -rf "$DATA"
}
trap cleanup EXIT

start_app() {
  KUMO_DATA_DIR="$DATA" KUMO_DEMO_FLOOR=builtin "$APP" >>"$DATA/app.log" 2>&1 &
  PID=$!
  for _ in $(seq 100); do
    k --json whoami 2>/dev/null | grep -q '"screen": "office"' && return 0
    sleep 0.2
  done
  echo "the app did not open the demo Floor"; exit 1
}

k() { "$CLI" desktop --data-dir "$DATA" "$@"; }

# expect <exit code> <text the output must contain> -- <cli args…>
expect() {
  local code="$1" want="$2"; shift 3
  local out rc=0
  out="$(k "$@" 2>&1)" || rc=$?
  if [ "$rc" != "$code" ] || ! grep -qF -- "$want" <<<"$out"; then
    echo "FAIL: kumo-cli desktop $* → exit $rc (want $code), output:"; echo "$out" | head -20
    FAILED=1
  else
    echo "ok:   $* → $rc"
  fi
}

echo "== the app is closed"
expect 3 '"not_running"' -- --json settings get own_camera
[ ! -e "$DATA/settings.json" ] || { echo "FAIL: the CLI wrote settings"; FAILED=1; }

start_app
echo "== settings"
expect 0 'own_camera=low' -- settings get own_camera
expect 0 'screen_quality           full' -- settings list
expect 0 'watch_broadcasts=off (was on)' -- settings set own_camera=high screen_quality=1080p camera_background=blur open_nearby_screens=off watch_broadcasts=off
expect 2 'invalid_value' -- --json settings set own_camera=medium screen_quality=480p
expect 0 'own_camera=high' -- settings get own_camera
expect 2 'unknown_key' -- --json settings set join_calls=off
expect 2 'no picture chosen' -- settings set camera_background=picture
expect 0 'camera_background=off (was blur)' -- settings set camera_background=off
expect 0 'camera_background=blur (was off)' -- settings set camera_background blur
echo "== status and office"
expect 0 '"status_message": "e2e"' -- status set focusing --note e2e
expect 0 '"availability": "focusing"' -- status get
# Each availability keeps its own message, as the tray's picks do.
expect 0 '"status_message": ""' -- status set away
expect 0 '"status_message": "e2e"' -- status set focusing
expect 0 '"status_message": "e2e"' -- status get
expect 0 '"changed": true' -- status save Lunch --availability away
expect 0 '"Lunch"' -- status saved
expect 0 '"applied": 0' -- status apply 0
# The message remembered for the status left is the one set, not an old text in the menu.
expect 0 '"status_message": "e2e"' -- status set focusing
expect 0 '"status_message": "back"' -- status set available --note back
expect 0 '"status_message": "e2e"' -- status set focusing
expect 1 '"not_found"' -- --json status remove 5
expect 0 '"saved": []' -- status remove 0
expect 2 'longer than 500' -- status set --note "$(printf 'x%.0s' $(seq 501))"
expect 0 '"Demo floor"' -- office floors
expect 0 '"Amy Lee"' -- office people --room Rose
expect 0 '"name": "Amy Lee"' -- snapshot
expect 1 '"ambiguous"' -- --json office person e
expect 1 '"not_found"' -- --json office person nobody
expect 4 '"needs_confirmation"' -- --json office nudge Amy
expect 0 'accepted' -- --yes office nudge "Amy Lee"
expect 1 'only part of a person' -- --yes office nudge Amy
expect 2 'is you' -- --yes office nudge demo-me
expect 2 'outside the Floor' -- office move 99999 5
expect 0 'accepted' -- office move 900 700
expect 0 '"hand_raised": true' -- office hand up
expect 0 '"changed": false' -- office hand up
expect 0 'accepted' -- office follow Bob
expect 0 'accepted' -- office unfollow
expect 4 'needs_confirmation' -- --json office knock Oak
expect 1 'use `knock`' -- office door open --room Oak
expect 0 '"rooms"' -- office rooms
expect 0 'walking_to' -- office go-room Pine
expect 0 'accepted' -- office go-person Eve
expect 1 'no Home set' -- office home
expect 4 'needs_confirmation' -- --json office follow-request Finn
expect 0 '"following_you": false' -- office follower-remove Finn
expect 0 '"emoji": "👍"' -- office emote 👍
expect 2 'one emoji' -- office emote ok
expect 4 'needs_confirmation' -- --json chat floor-send nearby hello
expect 0 '"sent_to": "nearby"' -- --yes chat floor-send nearby hello
echo "== calls (the demo has no call)"
expect 1 'not connected yet' -- call mic on --yes
expect 0 '"changed": false' -- call mic off
expect 0 '"changed": false' -- call camera off
expect 0 '"join_calls": false' -- call leave
expect 4 'needs_confirmation' -- --json call join
expect 0 '"join_calls": true' -- --yes call join
expect 0 '"changed": false' -- --yes call join
expect 1 'not connected yet' -- call pip on
expect 0 '"changed": false' -- call pip off
expect 1 'only in the call' -- call gallery on
expect 0 '"broadcasts_muted": true' -- call broadcasts mute
expect 0 '"changed": false' -- call broadcasts mute
expect 0 '"broadcasts_muted": false' -- call broadcasts unmute
echo "== chat (the demo has no chat server: reads only)"
expect 0 '"demo-general"' -- chat channels
expect 0 '"messages"' -- chat history general --limit 2
expect 0 '"channels"' -- chat channels --unread
expect 1 'chat is not connected' -- --yes chat send hi --channel general
expect 2 'exactly one of' -- chat send hi
echo "== watch"
( sleep 1.5; k settings set sound_volume=35 >/dev/null ) &
SETTER=$!
expect 0 '"settings.changed"' -- watch --events settings --count 1 --duration 10
wait "$SETTER"
# A quiet stream still ends at --duration.
expect 0 '' -- watch --events chat --duration 2
expect 2 'unknown event kind' -- --json watch --events nonsense --count 1
expect 0 '"actions"' -- capabilities
echo "== window"
expect 0 '"window": "shown"' -- window show
expect 0 '"centered": true' -- window center
expect 0 '"settings": "open"' -- window settings

echo "== restart: the settings were saved by the app"
stop_app
start_app
expect 0 'screen_quality=1080p' -- settings get screen_quality
expect 0 'own_camera=high' -- settings get own_camera
expect 0 'open_nearby_screens=off' -- settings get open_nearby_screens
expect 0 'watch_broadcasts=off' -- settings get watch_broadcasts
expect 0 'sound_volume=35' -- settings get sound_volume

[ "$FAILED" = 0 ] && echo "all passed" || { echo "some checks failed"; exit 1; }
