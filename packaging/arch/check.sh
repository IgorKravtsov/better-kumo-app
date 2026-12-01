#!/bin/bash
# Builds the PKGBUILD in a clean Arch Linux, checks it with namcap, installs both packages and
# checks that every library the programs need is there. Writes .SRCINFO next to the PKGBUILD.
#   docker run --rm --platform linux/amd64 -v "$PWD/packaging/arch:/pkg" archlinux:base-devel /pkg/check.sh
set -euo pipefail

# Throwaway container; pacman's download sandbox also fails under emulation (Apple Silicon).
sed -i -e 's/^#\?DisableSandbox.*//' -e '/^\[options\]/a DisableSandboxFilesystem\nDisableSandboxSyscalls' /etc/pacman.conf
pacman -Syu --noconfirm --needed namcap > /dev/null
useradd -m builder 2> /dev/null || true
work=/home/builder/pkg
rm -rf "$work" && mkdir -p "$work"
cp /pkg/PKGBUILD "$work/"
chown -R builder "$work"
cd "$work"

as_builder() { su builder -c "$*"; }
as_builder makepkg --printsrcinfo > /pkg/.SRCINFO
as_builder makepkg --cleanbuild --noconfirm

echo "== better-kumo-bin installs and its programs load"
pacman -U --noconfirm better-kumo-bin-*.pkg.tar.zst > /dev/null
for exe in /usr/bin/better-kumo /usr/bin/kumo-mcp; do
  out="$(ldd -r "$exe" 2>&1)" || { echo "$out"; exit 1; }
  if grep -E 'not found|undefined symbol' <<< "$out"; then exit 1; fi
done

echo "== namcap"
# splitpkgmakedeps wants every package's depends as makedepends, which a -bin package does not build with.
namcap -e splitpkgmakedeps PKGBUILD
# After the install, so namcap sees which package each library comes from.
out="$(namcap ./*.pkg.tar.zst)"
echo "$out"
if grep -E ' E: ' <<< "$out"; then exit 1; fi
kumo-mcp --help > /dev/null

echo "== kumo-mcp-bin replaces it and runs alone"
pacman -Rns --noconfirm better-kumo-bin > /dev/null
pacman -U --noconfirm kumo-mcp-bin-*.pkg.tar.zst > /dev/null
kumo-mcp --help > /dev/null
echo "OK"
