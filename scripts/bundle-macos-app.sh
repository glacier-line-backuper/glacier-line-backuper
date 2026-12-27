#!/usr/bin/env bash
set -euo pipefail

# Package Glacier Line Backuper into a standard macOS .app bundle (`Glacier Line Backuper.app`)
# with Info.plist (`app.glacier.linebackuper`), .icns icon, and ad-hoc code signature.

# Usage: ./scripts/bundle-macos-app.sh [debug|release] [--install]
PROFILE="${1:-debug}"
INSTALL_FLAG="${2:-}"
ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

(cd web && npm run build)

if [[ "$PROFILE" == "release" ]]; then
  cargo build --release -p glb-desktop -p glb-line-reader
  BIN_PATH="$ROOT_DIR/target/release/glb-desktop"
  OUT_DIR="$ROOT_DIR/target/release/bundle/macos"
else
  cargo build -p glb-desktop -p glb-line-reader
  BIN_PATH="$ROOT_DIR/target/debug/bundle/macos"
  OUT_DIR="$BIN_PATH"
  BIN_PATH="$ROOT_DIR/target/debug/glb-desktop"
fi

APP_NAME="Glacier Line Backuper"
APP_DIR="$OUT_DIR/$APP_NAME.app"
rm -rf "$APP_DIR"
mkdir -p "$APP_DIR/Contents/MacOS" "$APP_DIR/Contents/Resources"

cp "$BIN_PATH" "$APP_DIR/Contents/MacOS/glb-desktop"
chmod +x "$APP_DIR/Contents/MacOS/glb-desktop"
# The program that reads the LINE app, next to the app itself.
cp "$(dirname "$BIN_PATH")/glb-line-reader" "$APP_DIR/Contents/MacOS/glb-line-reader"
chmod +x "$APP_DIR/Contents/MacOS/glb-line-reader"

# Build AppIcon.icns from apps/desktop/icons/icon.png using macOS sips + iconutil:
ICON_SRC="$ROOT_DIR/apps/desktop/icons/icon.png"
if [[ -f "$ICON_SRC" ]] && command -v sips >/dev/null && command -v iconutil >/dev/null; then
  TMP_ICONSET="$(mktemp -d /tmp/glb_icon.XXXXXX)/AppIcon.iconset"
  mkdir -p "$TMP_ICONSET"
  for sz in 16 32 128 256 512; do
    sips -z "$sz" "$sz" "$ICON_SRC" --out "$TMP_ICONSET/icon_${sz}x${sz}.png" >/dev/null 2>&1
    sz2=$((sz * 2))
    sips -z "$sz2" "$sz2" "$ICON_SRC" --out "$TMP_ICONSET/icon_${sz}x${sz}@2x.png" >/dev/null 2>&1
  done
  iconutil -c icns "$TMP_ICONSET" -o "$APP_DIR/Contents/Resources/AppIcon.icns" >/dev/null 2>&1 || true
  rm -rf "$(dirname "$TMP_ICONSET")"
fi

# The workspace version in Cargo.toml is the single source of the app version.
APP_VERSION="$(sed -n '/^\[workspace\.package\]/,/^\[/s/^version *= *"\([^"]*\)".*/\1/p' "$ROOT_DIR/Cargo.toml")"

cat > "$APP_DIR/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key>
  <string>Glacier Line Backuper</string>
  <key>CFBundleDisplayName</key>
  <string>Glacier Line Backuper</string>
  <key>CFBundleIdentifier</key>
  <string>app.glacier.linebackuper</string>
  <key>CFBundleVersion</key>
  <string>${APP_VERSION}</string>
  <key>CFBundleShortVersionString</key>
  <string>${APP_VERSION}</string>
  <key>CFBundlePackageType</key>
  <string>APPL</string>
  <key>CFBundleExecutable</key>
  <string>glb-desktop</string>
  <key>CFBundleIconFile</key>
  <string>AppIcon</string>
  <key>LSMinimumSystemVersion</key>
  <string>12.0</string>
  <key>NSHighResolutionCapable</key>
  <true/>
</dict>
</plist>
PLIST

codesign --force --deep --sign - "$APP_DIR" >/dev/null 2>&1 || true
echo "Packaged macOS app bundle: $APP_DIR"

if [[ "$INSTALL_FLAG" == "--install" ]]; then
  DEST="/Applications/$APP_NAME.app"
  rm -rf "$DEST"
  cp -R "$APP_DIR" "$DEST"
  codesign --force --deep --sign - "$DEST" >/dev/null 2>&1 || true
  echo "Installed to macOS Applications: $DEST"
fi
