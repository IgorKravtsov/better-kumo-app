#!/bin/bash
# Builds Kumo.app (the native Kumospace client) and zips it: dist/Better-Kumo-Desktop-macOS-<arch>-<version>-<build>.zip.
# The bundle id is also in packaging/homebrew/better-kumo-desktop.rb.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
DIST="$ROOT/dist"
APP="$DIST/Kumo.app"
VERSION="${KUMO_VERSION:-$(sed -n 's/^version = "\(.*\)"/\1/p' "$ROOT/core/Cargo.toml" | head -1)}"
BUILD="$(git -C "$ROOT" rev-list --count HEAD)"

# KUMO_ARCH: arm64 or x64 (a release has one of each), or unset for this Mac's own build.
ARCH="${KUMO_ARCH:-}"
case "$ARCH" in
  arm64) TARGET=aarch64-apple-darwin ;;
  x64) TARGET=x86_64-apple-darwin ;;
  "") TARGET="" ;;
  *) echo "KUMO_ARCH must be arm64 or x64" >&2; exit 2 ;;
esac
# KUMO_URL_SCHEME=0 leaves kumospace:// links to the official app: for a Mac that runs both
# while trying Kumo out (sign in with email and password, or paste the link).
URL_TYPES=""
if [ "${KUMO_URL_SCHEME:-1}" != 0 ]; then
URL_TYPES="$(cat <<'TYPES'
    <!-- kumospace:// links (the browser sign-in hand-off): Kumo receives them as Apple Events (macos.rs). -->
    <key>CFBundleURLTypes</key>
    <array>
        <dict>
            <key>CFBundleURLName</key><string>com.igorkravtsov.kumo.kumospace</string>
            <key>CFBundleURLSchemes</key><array><string>kumospace</string></array>
            <key>CFBundleTypeRole</key><string>Viewer</string>
        </dict>
    </array>
TYPES
)"
fi
rm -rf "$APP" && mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cargo build --manifest-path "$ROOT/core/Cargo.toml" -p kumo-app -p kumo-mcp --release ${TARGET:+--target "$TARGET"}
# kumo-mcp sits next to kumo: the built-in Relay sets AI agents up with the one beside it.
for bin in kumo kumo-mcp; do install -m 755 "$ROOT/core/target/${TARGET:+$TARGET/}release/$bin" "$APP/Contents/MacOS/$bin"; done
cp "$ROOT/packaging/kumo/Kumo.icns" "$APP/Contents/Resources/AppIcon.icns"
# The name people see; kumo-app's APP_NAME (core/crates/kumo-app/src/main.rs) is the same.
NAME="Better Kumo Desktop"
mkdir -p "$APP/Contents/Resources/en.lproj"
printf '"CFBundleName" = "%s";\n"CFBundleDisplayName" = "%s";\n' "$NAME" "$NAME" > "$APP/Contents/Resources/en.lproj/InfoPlist.strings"

cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key><string>$NAME</string>
    <key>CFBundleDisplayName</key><string>$NAME</string>
    <!-- The zip carries Kumo.app (Kumos up to 0.3.6 update by that name); on its first start it renames
         itself to $NAME.app (kumo-app's updater::rename_bundle): Finder and Launchpad show the file's
         name whenever it differs from CFBundleDisplayName. -->
    <key>LSHasLocalizedDisplayName</key><true/>
    <key>CFBundleIdentifier</key><string>com.igorkravtsov.kumo</string>
    <key>CFBundleExecutable</key><string>kumo</string>
    <key>CFBundleIconFile</key><string>AppIcon</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleShortVersionString</key><string>$VERSION</string>
    <key>CFBundleVersion</key><string>$BUILD</string>
    <key>LSApplicationCategoryType</key><string>public.app-category.business</string>
    <key>LSMinimumSystemVersion</key><string>13.0</string>
    <key>NSHighResolutionCapable</key><true/>
    <key>NSMicrophoneUsageDescription</key><string>Talk with people in your Kumospace office.</string>
    <key>NSCameraUsageDescription</key><string>Show your video to people in your Kumospace office.</string>
    <key>NSSupportsAutomaticGraphicsSwitching</key><true/>
$URL_TYPES</dict>
</plist>
PLIST

# Ad hoc by default. KUMO_CODESIGN_IDENTITY (e.g. an "Apple Development" identity; the release sets it,
# scripts/import-macos-signing-identity.sh) keeps one
# signature across builds, so macOS remembers the microphone and camera permissions.
codesign --force --deep --sign "${KUMO_CODESIGN_IDENTITY:--}" "$APP"
ZIP="$DIST/Better-Kumo-Desktop-macOS-${ARCH:-$(uname -m | sed 's/x86_64/x64/')}-$VERSION-$BUILD.zip"
rm -f "$ZIP"
ditto -c -k --keepParent "$APP" "$ZIP"
echo "App: $APP"
echo "Zip: $ZIP"
