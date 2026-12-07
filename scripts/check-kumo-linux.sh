#!/bin/bash
# Checks on a system with the kumo package installed that the program finds every library it links and every one
# it loads at run time (winit's X11/Wayland/keyboard libraries, found with `grep -ao "lib[^ ]*\.so[.0-9]*"`), which ldd can't see,
# and that kumo-mcp sits beside it.
#   scripts/check-kumo-linux.sh /usr/bin/kumo
set -euo pipefail

BIN="${1:-/usr/bin/kumo}"
out="$(ldd -r "$BIN" 2>&1)" || { echo "$out"; exit 1; }
if echo "$out" | grep -E "not found|undefined symbol"; then exit 1; fi

# The built-in Relay sets AI agents up with the kumo-mcp next to the program itself (not the /usr/bin link).
MCP="$(dirname "$(readlink -f "$BIN")")/kumo-mcp"
"$MCP" --version

missing=0
for lib in libxkbcommon.so.0 libxkbcommon-x11.so.0 libwayland-client.so.0 libX11.so.6 libX11-xcb.so.1 libxcb.so.1 libXcursor.so.1 libXi.so.6; do
  if ! ldconfig -p | grep -qF "$lib "; then echo "missing: $lib"; missing=1; fi
done
exit "$missing"
