#!/usr/bin/env bash
set -euo pipefail

REPO="BatuhanKas/viadns"
ASSET="viadns-linux-x86_64.tar.gz"
INSTALL_DIR="${HOME}/.local/bin"
DESKTOP_DIR="${HOME}/.local/share/applications"
ICON_DIR="${HOME}/.local/share/icons/hicolor/scalable/apps"
TMP_DIR="$(mktemp -d)"

cleanup() {
  rm -rf "$TMP_DIR"
}
trap cleanup EXIT

echo "Downloading latest $ASSET from $REPO..."
curl -fL "https://github.com/$REPO/releases/latest/download/$ASSET" -o "$TMP_DIR/$ASSET"
curl -fsSL "https://raw.githubusercontent.com/$REPO/main/assets/icon.svg" -o "$TMP_DIR/viadns.svg"

mkdir -p "$INSTALL_DIR" "$DESKTOP_DIR" "$ICON_DIR"
tar -xzf "$TMP_DIR/$ASSET" -C "$TMP_DIR"

echo "Stopping any running viadns processes..."
pkill -INT viadns 2>/dev/null || true
pkill -f "viadns-tray" 2>/dev/null || true
sleep 0.3

echo "Installing to $INSTALL_DIR..."
cp "$TMP_DIR/viadns" "$INSTALL_DIR/viadns"
cp "$TMP_DIR/viadns-tray" "$INSTALL_DIR/viadns-tray"
chmod +x "$INSTALL_DIR/viadns" "$INSTALL_DIR/viadns-tray"
cp "$TMP_DIR/viadns.svg" "$ICON_DIR/viadns.svg"

cat > "$DESKTOP_DIR/viadns.desktop" <<EOF
[Desktop Entry]
Name=ViaDNS
Comment=Encrypted DNS and DPI bypass proxy
Exec=$INSTALL_DIR/viadns-tray
Icon=$ICON_DIR/viadns.svg
Terminal=false
Type=Application
Categories=Network;Utility;
EOF

echo "Launching viadns-tray..."
nohup "$INSTALL_DIR/viadns-tray" >/dev/null 2>&1 &
echo "Done. Look for the ViaDNS icon in your top bar / system tray."
if [[ ":$PATH:" != *":$INSTALL_DIR:"* ]]; then
  echo "Note: add $INSTALL_DIR to your PATH to run 'viadns' directly from any terminal."
fi
