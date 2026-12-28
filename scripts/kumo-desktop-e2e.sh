#!/usr/bin/env bash
# Better Kumo Desktop end to end (core/crates/kumo-app/tests/desktop_e2e.rs): the real app in a
# throwaway data folder against kumo-fake, a stand-in Kumospace. Windows open and close meanwhile.
#
#   scripts/kumo-desktop-e2e.sh              # every scenario
#   scripts/kumo-desktop-e2e.sh chat         # the scenarios whose name contains "chat"
#
# On Linux without a display it runs under xvfb-run when that is installed.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT/core"
run=(cargo test -p kumo-app --test desktop_e2e -- --ignored --test-threads=1 "$@")
if [ "$(uname)" = Linux ] && [ -z "${DISPLAY:-}${WAYLAND_DISPLAY:-}" ] && command -v xvfb-run > /dev/null; then
  run=(xvfb-run -a -s "-screen 0 1600x1000x24" "${run[@]}")
fi
exec "${run[@]}"
