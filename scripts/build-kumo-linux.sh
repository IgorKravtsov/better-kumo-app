#!/bin/bash
# Builds Kumo for Linux on Debian or Ubuntu: dist/Better-Kumo-Desktop-Linux-<arch>-<version>.tar.gz and dist/better-kumo-desktop_<version>_<arch>.deb.
#   scripts/build-kumo-linux.sh [version]
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
DIST="$ROOT/dist"
VERSION="${1:-$(sed -n 's/^version = "\(.*\)"/\1/p' "$ROOT/core/Cargo.toml" | head -1)}"
DEB_ARCH="$(dpkg --print-architecture)"
case "$DEB_ARCH" in amd64) ARCH=x64 ;; *) ARCH="$DEB_ARCH" ;; esac

# webrtc-sys must be built with clang 21+ (scripts/install-kumo-linux-build-deps.sh installs it).
command -v clang++-21 > /dev/null || { echo "clang++-21 not found: run scripts/install-kumo-linux-build-deps.sh" >&2; exit 1; }
CC=clang-21 CXX=clang++-21 cargo build --manifest-path "$ROOT/core/Cargo.toml" -p kumo-app -p kumo-mcp --release
BIN="${CARGO_TARGET_DIR:-$ROOT/core/target}/release/kumo"
MCP="$BIN-mcp"
mkdir -p "$DIST"

TAR="$(mktemp -d)/kumo-$VERSION"
mkdir -p "$TAR"
install -m 755 "$BIN" "$TAR/kumo"
install -m 755 "$MCP" "$TAR/kumo-mcp"
install -m 644 "$ROOT/packaging/linux/kumo.desktop" "$ROOT/LICENSE" "$TAR/"
install -m 644 "$ROOT/packaging/kumo/linux/kumo-256.png" "$TAR/kumo.png"
tar -C "$(dirname "$TAR")" -czf "$DIST/Better-Kumo-Desktop-Linux-$ARCH-$VERSION.tar.gz" "kumo-$VERSION"
echo "$DIST/Better-Kumo-Desktop-Linux-$ARCH-$VERSION.tar.gz"

ROOTFS="$(mktemp -d)/better-kumo-desktop_${VERSION}_$DEB_ARCH"
# The program lives in /usr/lib/kumo with kumo-mcp beside it (the built-in Relay sets AI agents up with
# the kumo-mcp next to the running program); /usr/bin/kumo-mcp belongs to the better-kumo package.
install -Dm755 "$BIN" "$ROOTFS/usr/lib/kumo/kumo"
install -Dm755 "$MCP" "$ROOTFS/usr/lib/kumo/kumo-mcp"
mkdir -p "$ROOTFS/usr/bin" && ln -s ../lib/kumo/kumo "$ROOTFS/usr/bin/kumo"
install -Dm644 "$ROOT/packaging/linux/kumo.desktop" "$ROOTFS/usr/share/applications/kumo.desktop"
for size in 32 48 64 128 256 512; do
  install -Dm644 "$ROOT/packaging/kumo/linux/kumo-$size.png" "$ROOTFS/usr/share/icons/hicolor/${size}x${size}/apps/kumo.png"
done
install -Dm644 "$ROOT/LICENSE" "$ROOTFS/usr/share/doc/kumo/copyright"
mkdir -p "$ROOTFS/DEBIAN"
# The program links only libc; winit and wgpu load the rest at run time (dlopen), so
# dpkg-shlibdeps can't see them. scripts/check-kumo-linux.sh checks that these bring every one.
# Vulkan or EGL drive the GPU; without them Kumo draws in software. ALSA and GLib name the real packages
# (t64 on Ubuntu 24.04+, versioned before): an unversioned `libasound2` lets apt pick liboss4-salsa-asound2,
# which lacks symbols Kumo links.
cat > "$ROOTFS/DEBIAN/control" <<CONTROL
Package: better-kumo-desktop
Version: $VERSION
Architecture: $DEB_ARCH
Maintainer: Igor Kravtsov <86327720+IgorKravtsov@users.noreply.github.com>
Depends: libc6, libgcc-s1, libglib2.0-0t64 | libglib2.0-0 (>= 2.56), libasound2t64 | libasound2 (>= 1.1), libxkbcommon0, libxkbcommon-x11-0, libwayland-client0, libx11-6, libx11-xcb1, libxcb1, libxcursor1, libxi6
Recommends: libvulkan1, libegl1, libwayland-egl1, mesa-vulkan-drivers, libegl-mesa0
Section: net
Priority: optional
Homepage: https://github.com/IgorKravtsov/better-kumo-app
Description: Native Kumospace desktop client
 Kumo shows your Kumospace office, chats and people in a native window,
 without a browser engine.
CONTROL
dpkg-deb --build --root-owner-group "$ROOTFS" "$DIST/better-kumo-desktop_${VERSION}_$DEB_ARCH.deb"
dpkg-deb --info "$DIST/better-kumo-desktop_${VERSION}_$DEB_ARCH.deb"
