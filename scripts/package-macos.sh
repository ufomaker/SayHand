#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

PROFILE="release"
CARGO_FLAGS="--release"
INSTALL=0
for arg in "$@"; do
  case "$arg" in
    --debug)
      PROFILE="debug"
      CARGO_FLAGS=""
      ;;
    --install)
      INSTALL=1
      ;;
    *)
      echo "Unknown option: $arg" >&2
      exit 2
      ;;
  esac
done

VERSION="$(awk -F'"' '/^version = / { print $2; exit }' Cargo.toml)"
ARCH="$(uname -m)"
DIST_DIR="$ROOT/dist"
ICONSET="$(mktemp -d "${TMPDIR:-/tmp}/sayhand-iconset.XXXXXX")/AppIcon.iconset"
DMG_STAGE="$(mktemp -d "${TMPDIR:-/tmp}/sayhand-dmg.XXXXXX")"
APP_DIR="$DMG_STAGE/SayHand.app"
CONTENTS="$APP_DIR/Contents"
MACOS_DIR="$CONTENTS/MacOS"
RESOURCES="$CONTENTS/Resources"
ZIP_PATH="$DIST_DIR/SayHand-${VERSION}-macos-${ARCH}.zip"
DMG_PATH="$DIST_DIR/SayHand-${VERSION}-macos-${ARCH}.dmg"

cleanup() {
  rm -rf "$(dirname "$ICONSET")" "$DMG_STAGE"
}
trap cleanup EXIT

echo "[1/6] Building sayhand ($PROFILE)..."
cargo build $CARGO_FLAGS --bin sayhand

echo "[2/6] Generating AppIcon.icns from assets/ball.png..."
mkdir -p "$ICONSET"
for spec in \
  "16 icon_16x16.png" \
  "32 icon_16x16@2x.png" \
  "32 icon_32x32.png" \
  "64 icon_32x32@2x.png" \
  "128 icon_128x128.png" \
  "256 icon_128x128@2x.png" \
  "256 icon_256x256.png" \
  "512 icon_256x256@2x.png" \
  "512 icon_512x512.png" \
  "1024 icon_512x512@2x.png"
do
  read -r size name <<< "$spec"
  sips -z "$size" "$size" "$ROOT/assets/ball.png" --out "$ICONSET/$name" >/dev/null
done

echo "[3/6] Assembling $APP_DIR..."
mkdir -p "$DIST_DIR" "$MACOS_DIR" "$RESOURCES"
rm -rf "$DIST_DIR/SayHand.app" "$ZIP_PATH" "$DMG_PATH"
cp "$ROOT/target/$PROFILE/sayhand" "$MACOS_DIR/sayhand"
chmod 755 "$MACOS_DIR/sayhand"
cp "$ROOT/macos/Info.plist" "$CONTENTS/Info.plist"
/usr/libexec/PlistBuddy -c "Set :CFBundleShortVersionString $VERSION" "$CONTENTS/Info.plist"
/usr/libexec/PlistBuddy -c "Set :CFBundleVersion $VERSION" "$CONTENTS/Info.plist"
iconutil -c icns "$ICONSET" -o "$RESOURCES/AppIcon.icns"

echo "[4/6] Signing SayHand.app (identity: ${SIGN_IDENTITY:--})..."
codesign --force --deep --entitlements "$ROOT/macos/entitlements.plist" --sign "${SIGN_IDENTITY:--}" "$APP_DIR"
codesign --verify --deep --strict --verbose=2 "$APP_DIR"

echo "[5/6] Creating and verifying ZIP package..."
ditto -c -k --sequesterRsrc --keepParent "$APP_DIR" "$ZIP_PATH"
unzip -t "$ZIP_PATH" >/dev/null

echo "[6/6] Creating and verifying DMG package..."
ln -s /Applications "$DMG_STAGE/Applications"
hdiutil create -volname "SayHand" -srcfolder "$DMG_STAGE" -ov -format UDZO "$DMG_PATH" >/dev/null
hdiutil verify "$DMG_PATH" >/dev/null

if [[ "$INSTALL" -eq 1 ]]; then
  echo "[Install] Installing to /Applications/SayHand.app..."
  rm -rf /Applications/SayHand.app
  ditto "$APP_DIR" /Applications/SayHand.app
  codesign --verify --deep --strict /Applications/SayHand.app
fi

echo ""
echo "=== macOS Artifacts Ready ==="
if [[ "$INSTALL" -eq 1 ]]; then
  ls -lh /Applications/SayHand.app "$ZIP_PATH" "$DMG_PATH"
else
  ls -lh "$ZIP_PATH" "$DMG_PATH"
fi
shasum -a 256 "$ZIP_PATH" "$DMG_PATH"
