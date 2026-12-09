#!/bin/bash
# Builds Kumo for the browser: dist/kumo-web/ (index.html, kumo.js, kumo_bg.wasm), a static
# folder any web server can serve (the page calls Kumospace's APIs directly; no server part).
#   scripts/build-kumo-web.sh [--dev]
# Needs: rustup target add wasm32-unknown-unknown; rustup component add llvm-tools (llvm-ar: the
# chat cache's SQLite is C compiled to wasm, and Apple's ar cannot index wasm objects); clang;
# cargo install wasm-bindgen-cli --version <the wasm-bindgen in core/Cargo.lock>. wasm-opt
# (binaryen) shrinks the result when installed. curl, and sha256sum or shasum, for the emoji font
# (downloaded once into the target folder).
# Open it: python3 -m http.server -d dist/kumo-web 8080, then http://localhost:8080/ (or
# http://localhost:8080/?demo for the offline demo Floor).
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
OUT="$ROOT/dist/kumo-web"
PROFILE=release
[ "${1:-}" = "--dev" ] && PROFILE=dev
TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/core/target}"

WANT="$(grep -A1 '^name = "wasm-bindgen"$' "$ROOT/core/Cargo.lock" | sed -n 's/^version = "\(.*\)"/\1/p')"
HAVE="$(wasm-bindgen --version 2>/dev/null | awk '{print $2}')"
if [ "$HAVE" != "$WANT" ]; then
  echo "wasm-bindgen $WANT is needed (found: ${HAVE:-none}): cargo install wasm-bindgen-cli --version $WANT --locked" >&2
  exit 1
fi

# An archiver that understands wasm objects, for the C in the build (SQLite).
if [ -z "${AR_wasm32_unknown_unknown:-}" ]; then
  LLVM_AR="$(command -v llvm-ar || true)"
  if [ -z "$LLVM_AR" ]; then
    LLVM_AR="$(rustc --print sysroot)/lib/rustlib/$(rustc -vV | sed -n 's/^host: //p')/bin/llvm-ar"
  fi
  [ -x "$LLVM_AR" ] || { echo "llvm-ar not found: rustup component add llvm-tools" >&2; exit 1; }
  export AR_wasm32_unknown_unknown="$LLVM_AR"
fi

# Not the default `calls` (its WebRTC engine is libwebrtc): `daily`, the Floor's call without media.
cargo build --manifest-path "$ROOT/core/Cargo.toml" -p kumo-app --no-default-features --features daily \
  --target wasm32-unknown-unknown --profile "$PROFILE"
DIR="$([ "$PROFILE" = dev ] && echo debug || echo release)"

rm -rf "$OUT" && mkdir -p "$OUT"
wasm-bindgen --target web --no-typescript --out-dir "$OUT" --out-name kumo \
  "$TARGET_DIR/wasm32-unknown-unknown/$DIR/kumo.wasm"
if [ "$PROFILE" = release ] && command -v wasm-opt > /dev/null; then
  wasm-opt -Oz --enable-bulk-memory --enable-nontrapping-float-to-int --enable-sign-ext \
    --enable-mutable-globals -o "$OUT/kumo_bg.wasm" "$OUT/kumo_bg.wasm"
fi
cp "$ROOT/packaging/kumo/web/index.html" "$ROOT/packaging/kumo/web/boot.js" "$OUT/"
cp "$ROOT/packaging/kumo/linux/kumo-64.png" "$OUT/"

# Colour emoji: a canvas gets no system fonts. Noto Color Emoji (OFL), pinned and checked,
# downloaded once into the build cache; the page loads it after it starts (web.rs).
EMOJI_URL="https://raw.githubusercontent.com/googlefonts/noto-emoji/v2026-09-24-unicode18_0/2D/fonts/NotoColorEmoji.ttf"
EMOJI_SHA256="15671215ab769fdc7162a045d56fd7d7e477c51b04e6b3c761d914d8fdd6cc44"
EMOJI="$TARGET_DIR/kumo-web-cache/NotoColorEmoji.ttf"
sha256() { if command -v sha256sum > /dev/null; then sha256sum "$1"; else shasum -a 256 "$1"; fi | cut -d' ' -f1; }
if [ ! -f "$EMOJI" ] || [ "$(sha256 "$EMOJI")" != "$EMOJI_SHA256" ]; then
  mkdir -p "$(dirname "$EMOJI")"
  curl -fsSL --retry 3 --retry-all-errors -o "$EMOJI.part" "$EMOJI_URL"
  [ "$(sha256 "$EMOJI.part")" = "$EMOJI_SHA256" ] || { echo "NotoColorEmoji.ttf: checksum mismatch" >&2; rm -f "$EMOJI.part"; exit 1; }
  mv "$EMOJI.part" "$EMOJI"
fi
cp "$EMOJI" "$OUT/"
ls -l "$OUT"
