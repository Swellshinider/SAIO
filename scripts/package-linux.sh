#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
VERSION="${1:-$(sed -nE 's/^version = "([^"]+)"/\1/p' "$ROOT/Cargo.toml" | head -n1)}"
BIN="${2:-$ROOT/target/release/saio}"
OUT_DIR="${3:-$ROOT/dist}"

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

# 1. Portable tar.gz archive
STAGE_TAR="$OUT_DIR/saio-$VERSION-x86_64-unknown-linux-gnu"
rm -rf "$STAGE_TAR"
mkdir -p "$STAGE_TAR/icons"
cp "$BIN" "$STAGE_TAR/saio"
chmod 0755 "$STAGE_TAR/saio"
cp "$ROOT/packaging/linux/saio.desktop" "$STAGE_TAR/saio.desktop"
cp "$ROOT/assets/icons/saio.svg" "$STAGE_TAR/icons/saio.svg"
cp "$ROOT/assets/icons/saio-256.png" "$STAGE_TAR/icons/saio-256.png"
cp "$ROOT/LICENSE" "$STAGE_TAR/LICENSE"
cp "$ROOT/README.md" "$STAGE_TAR/README.md"

TAR_PATH="$OUT_DIR/saio-$VERSION-x86_64-unknown-linux-gnu.tar.gz"
tar -C "$OUT_DIR" -czf "$TAR_PATH" "$(basename "$STAGE_TAR")"
rm -rf "$STAGE_TAR"
echo "Created portable archive: $TAR_PATH"

# 2. Debian (.deb) package built deterministically with dpkg-deb
DEB_ROOT="$OUT_DIR/deb-root"
rm -rf "$DEB_ROOT"
mkdir -p \
  "$DEB_ROOT/DEBIAN" \
  "$DEB_ROOT/usr/bin" \
  "$DEB_ROOT/usr/share/applications" \
  "$DEB_ROOT/usr/share/metainfo" \
  "$DEB_ROOT/usr/share/doc/saio" \
  "$DEB_ROOT/usr/share/icons/hicolor/scalable/apps" \
  "$DEB_ROOT/usr/share/icons/hicolor/128x128/apps" \
  "$DEB_ROOT/usr/share/icons/hicolor/256x256/apps" \
  "$DEB_ROOT/usr/share/icons/hicolor/512x512/apps"

install -m 0755 "$BIN" "$DEB_ROOT/usr/bin/saio"
install -m 0644 "$ROOT/packaging/linux/saio.desktop" "$DEB_ROOT/usr/share/applications/saio.desktop"
install -m 0644 "$ROOT/packaging/linux/io.github.swellshinider.saio.metainfo.xml" \
  "$DEB_ROOT/usr/share/metainfo/io.github.swellshinider.saio.metainfo.xml"
install -m 0644 "$ROOT/assets/icons/saio.svg" \
  "$DEB_ROOT/usr/share/icons/hicolor/scalable/apps/saio.svg"
install -m 0644 "$ROOT/assets/icons/saio-128.png" \
  "$DEB_ROOT/usr/share/icons/hicolor/128x128/apps/saio.png"
install -m 0644 "$ROOT/assets/icons/saio-256.png" \
  "$DEB_ROOT/usr/share/icons/hicolor/256x256/apps/saio.png"
install -m 0644 "$ROOT/assets/icons/saio-512.png" \
  "$DEB_ROOT/usr/share/icons/hicolor/512x512/apps/saio.png"
install -m 0644 "$ROOT/LICENSE" "$DEB_ROOT/usr/share/doc/saio/copyright"

# Debian sorts "~" before release, so 0.1.0~alpha.1 < 0.1.0.
DEB_VERSION="$(printf %s "$VERSION" | tr - "~")"
INSTALLED_KB="$(du -sk "$DEB_ROOT/usr" | awk '{print $1}')"
cat > "$DEB_ROOT/DEBIAN/control" <<EOF
Package: saio
Version: $DEB_VERSION
Section: devel
Priority: optional
Architecture: amd64
Installed-Size: $INSTALLED_KB
Maintainer: SAIO Contributors <https://github.com/Swellshinider/SAIO>
Homepage: https://github.com/Swellshinider/SAIO
Depends: libc6, libvulkan1, libfontconfig1, libfreetype6, libxcb1, libxkbcommon0, libxkbcommon-x11-0, libwayland-client0
Description: Super AI Orchestrator - local AI workflows for solo developers
 SAIO (Super AI Orchestrator) is a native local AI workflow desktop app
 for solo developers.
 Open project folders, chat with native Claude Code or Codex agents in
 isolated Git worktrees, follow guided workflows, and run multi-agent
 workflows locally.
EOF

DEB_PATH="$OUT_DIR/saio_${VERSION}_amd64.deb"
rm -f "$DEB_PATH"
dpkg-deb --root-owner-group --build "$DEB_ROOT" "$DEB_PATH"
dpkg-deb --contents "$DEB_PATH"
rm -rf "$DEB_ROOT"
echo "Created Debian package: $DEB_PATH"
