#!/bin/bash
# Imports the release's code signing identity into a keychain of its own and writes its name to
# $GITHUB_ENV as KUMO_CODESIGN_IDENTITY, which the macOS build scripts sign with.
#
# Signed ad hoc, every build is a different program to macOS: it asks for the microphone and camera
# again after each update. Signed with one certificate, the designated requirement names the
# certificate (Apple Development: its subject, which a renewed certificate keeps), so the permissions
# carry over from one release to the next.
#
# MACOS_SIGNING_P12: the identity (certificate and private key) as a base64 .p12;
# MACOS_SIGNING_PASSWORD: its password. Without them a tag fails; any other run signs ad hoc.
# `scripts/import-macos-signing-identity.sh --remove` deletes the keychain again.
set -euo pipefail

KEYCHAIN="$RUNNER_TEMP/release-signing.keychain-db"

if [ "${1:-}" = --remove ]; then
  [ -e "$KEYCHAIN" ] && security delete-keychain "$KEYCHAIN"
  exit 0
fi

if [ -z "${MACOS_SIGNING_P12:-}" ]; then
  msg="MACOS_SIGNING_P12 is not set: macOS would ask for the microphone and camera again after this update"
  case "${GITHUB_REF:-}" in refs/tags/v*) echo "::error::$msg"; exit 1 ;; esac
  echo "::warning::$msg (signing ad hoc)"
  exit 0
fi

p12="$RUNNER_TEMP/release-signing.p12"
trap 'rm -f "$p12"' EXIT
printf '%s' "$MACOS_SIGNING_P12" | base64 --decode > "$p12"
pass="$(openssl rand -hex 24)"
security create-keychain -p "$pass" "$KEYCHAIN"
security set-keychain-settings -lut 21600 "$KEYCHAIN"
security unlock-keychain -p "$pass" "$KEYCHAIN"
security import "$p12" -k "$KEYCHAIN" -P "${MACOS_SIGNING_PASSWORD:-}" -T /usr/bin/codesign
# codesign builds the chain to Apple's root; the runner may not carry the intermediate.
wwdr="$RUNNER_TEMP/AppleWWDRCAG3.cer"
curl -fsSL -o "$wwdr" https://www.apple.com/certificateauthority/AppleWWDRCAG3.cer
security import "$wwdr" -k "$KEYCHAIN" || true
security set-key-partition-list -S apple-tool:,apple: -s -k "$pass" "$KEYCHAIN" > /dev/null
# Searched along with the login keychain, so codesign finds the identity by name.
security list-keychains -d user -s "$KEYCHAIN" $(security list-keychains -d user | tr -d '"')

identity="$(security find-identity -v -p codesigning "$KEYCHAIN" | sed -n 's/^ *1) [0-9A-F]\{40\} "\(.*\)"$/\1/p')"
[ -n "$identity" ] || { echo "::error::No valid code signing identity in MACOS_SIGNING_P12"; security find-identity -p codesigning "$KEYCHAIN"; exit 1; }
end="$(security find-certificate -c "$identity" -p "$KEYCHAIN" | openssl x509 -noout -enddate | cut -d= -f2)"
echo "Signing with \"$identity\" (valid until $end)"
if ! security find-certificate -c "$identity" -p "$KEYCHAIN" | openssl x509 -noout -checkend $((60 * 86400)) > /dev/null; then
  echo "::warning::The signing certificate expires $end: renew it in Xcode and update MACOS_SIGNING_P12"
fi
echo "KUMO_CODESIGN_IDENTITY=$identity" >> "$GITHUB_ENV"
