#!/bin/bash
# Points the PKGBUILD at a release: sets pkgver, resets pkgrel and fills in the checksums.
#   packaging/arch/update.sh 0.2.29 dist/Better-Kumo-Linux-x64-0.2.29-webkit.tar.gz
# The tarball is the release's own file; the .desktop file, the icon and the license come from this
# checkout, which must be the release's tag (the PKGBUILD downloads them from that tag).
set -euo pipefail

version="$1" tarball="$2"
[[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || { echo "Not a version: $version" >&2; exit 1; }
root="$(cd "$(dirname "$0")/../.." && pwd)"
pkgbuild="$root/packaging/arch/PKGBUILD"
sum() { sha256sum "$1" | cut -d' ' -f1; }
sums=("$(sum "$tarball")" "$(sum "$root/packaging/linux/better-kumo.desktop")"
      "$(sum "$root/packaging/linux/better-kumo.png")" "$(sum "$root/LICENSE")")

awk -v version="$version" -v s1="${sums[0]}" -v s2="${sums[1]}" -v s3="${sums[2]}" -v s4="${sums[3]}" '
  /^pkgver=/ { print "pkgver=" version; next }
  /^pkgrel=/ { print "pkgrel=1"; next }
  /^sha256sums=\(/ {
    print "sha256sums=(\x27" s1 "\x27"
    print "            \x27" s2 "\x27"
    print "            \x27" s3 "\x27"
    print "            \x27" s4 "\x27)"
    skipping = 1
  }
  skipping { if (/\)$/) skipping = 0; next }
  { print }
' "$pkgbuild" > "$pkgbuild.tmp"
mv "$pkgbuild.tmp" "$pkgbuild"
grep -E '^(pkgver|pkgrel)=' "$pkgbuild"
