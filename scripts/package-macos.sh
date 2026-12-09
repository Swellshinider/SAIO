#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
VERSION="${1:-$(sed -nE 's/^version = "([^"]+)"/\1/p' "$ROOT/Cargo.toml" | head -n1)}"
BIN="${2:-$ROOT/target/release/saio}"
OUT_DIR="${3:-$ROOT/dist}"
ARCH="${4:-aarch64}"

if [[ -z "$VERSION" ]]; then
  echo "Could not determine version from Cargo.toml" >&2
  exit 1
fi
if [[ ! -x "$BIN" ]]; then
  echo "Release binary not found or not executable: $BIN" >&2
  exit 1
fi

mkdir -p "$OUT_DIR"

echo "Verified binary: $("$BIN" --version)"

# 1. Portable CLI tarball
STAGE_CLI="$OUT_DIR/saio-$VERSION-$ARCH-apple-darwin"
rm -rf "$STAGE_CLI"
mkdir -p "$STAGE_CLI"
cp "$BIN" "$STAGE_CLI/saio"
chmod 0755 "$STAGE_CLI/saio"
cp "$ROOT/LICENSE" "$STAGE_CLI/LICENSE"
cp "$ROOT/README.md" "$STAGE_CLI/README.md"
TAR_PATH="$OUT_DIR/saio-$VERSION-$ARCH-apple-darwin.tar.gz"
tar -C "$OUT_DIR" -czf "$TAR_PATH" "$(basename "$STAGE_CLI")"
rm -rf "$STAGE_CLI"
echo "Created portable archive: $TAR_PATH"

# 2. SAIO.app bundle + DMG
DMG_STAGE="$OUT_DIR/dmg-stage"
rm -rf "$DMG_STAGE"
APP_DIR="$DMG_STAGE/SAIO.app"
mkdir -p "$APP_DIR/Contents/MacOS" "$APP_DIR/Contents/Resources"
cp "$BIN" "$APP_DIR/Contents/MacOS/saio"
chmod 0755 "$APP_DIR/Contents/MacOS/saio"
cp "$ROOT/assets/icons/saio.icns" "$APP_DIR/Contents/Resources/saio.icns"
sed "s/@VERSION@/${VERSION%%-*}/g" "$ROOT/packaging/macos/Info.plist.in" > "$APP_DIR/Contents/Info.plist"
ln -s /Applications "$DMG_STAGE/Applications"

DMG_PATH="$OUT_DIR/SAIO-$VERSION-$ARCH.dmg"
rm -f "$DMG_PATH"
hdiutil create \
  -volname "SAIO $VERSION" \
  -srcfolder "$DMG_STAGE" \
  -ov \
  -format UDZO \
  "$DMG_PATH"
rm -rf "$DMG_STAGE"
echo "Created macOS disk image: $DMG_PATH"
