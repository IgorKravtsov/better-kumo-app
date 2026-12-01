#!/bin/bash
# Renders Kumo's icon files from packaging/kumo/icon.svg. Run on macOS with `brew install librsvg imagemagick`.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
DIR="$ROOT/packaging/kumo"
SVG="$DIR/icon.svg"
for tool in rsvg-convert magick iconutil; do
  command -v "$tool" > /dev/null || { echo "$tool not found (brew install librsvg imagemagick; iconutil comes with macOS)" >&2; exit 1; }
done
png() { rsvg-convert -w "$1" -h "$1" "$SVG" -o "$2"; }

TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT

png 1024 "$DIR/kumo-1024.png"
# Linux: the hicolor theme sizes the .deb installs.
for size in 32 48 64 128 256 512; do png "$size" "$DIR/linux/kumo-$size.png"; done

ICONSET="$TMP/Kumo.iconset"
mkdir -p "$ICONSET"
for size in 16 32 128 256 512; do
  png "$size" "$ICONSET/icon_${size}x${size}.png"
  png $((size * 2)) "$ICONSET/icon_${size}x${size}@2x.png"
done
iconutil -c icns "$ICONSET" -o "$DIR/Kumo.icns"

for size in 16 24 32 48 64 128 256; do png "$size" "$TMP/ico-$size.png"; done
magick "$TMP"/ico-{16,24,32,48,64,128,256}.png "$DIR/kumo.ico"
