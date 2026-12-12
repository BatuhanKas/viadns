#!/usr/bin/env bash
set -euo pipefail

REPO="BatuhanKas/viadns"
ASSET="ViaDNS-macos-arm64.zip"
APP_DEST="/Applications/ViaDNS.app"
TMP_DIR="$(mktemp -d)"

cleanup() {
  rm -rf "$TMP_DIR"
}
trap cleanup EXIT

echo "Downloading latest $ASSET from $REPO..."
curl -fL "https://github.com/$REPO/releases/latest/download/$ASSET" -o "$TMP_DIR/$ASSET"

echo "Installing to $APP_DEST..."
pkill -f "ViaDNS.app/Contents/MacOS/ViaDNS" 2>/dev/null || true
pkill -INT viadns 2>/dev/null || true
rm -rf "$APP_DEST"
ditto -x -k "$TMP_DIR/$ASSET" /Applications

echo "Clearing macOS quarantine flag..."
xattr -dr com.apple.quarantine "$APP_DEST" 2>/dev/null || true

echo "Launching ViaDNS..."
open "$APP_DEST"
echo "Done. Look for the shield icon in your top menu bar."
