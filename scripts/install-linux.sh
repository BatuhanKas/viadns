#!/usr/bin/env bash
set -euo pipefail

REPO="BatuhanKas/viadns"
ASSET="viadns-linux-x86_64.tar.gz"
INSTALL_DIR="${HOME}/.local/bin"
DESKTOP_DIR="${HOME}/.local/share/applications"
TMP_DIR="$(mktemp -d)"

cleanup() {
  rm -rf "$TMP_DIR"
}
trap cleanup EXIT

echo "Downloading latest $ASSET from $REPO..."
curl -fL "https://github.com/$REPO/releases/latest/download/$ASSET" -o "$TMP_DIR/$ASSET"

mkdir -p "$INSTALL_DIR" "$DESKTOP_DIR"
tar -xzf "$TMP_DIR/$ASSET" -C "$TMP_DIR"

echo "Stopping any running viadns processes..."
pkill -INT viadns 2>/dev/null || true
pkill -f "viadns-tray" 2>/dev/null || true
sleep 0.3

echo "Installing to $INSTALL_DIR..."
cp "$TMP_DIR/viadns" "$INSTALL_DIR/viadns"
cp "$TMP_DIR/viadns-tray" "$INSTALL_DIR/viadns-tray"
chmod +x "$INSTALL_DIR/viadns" "$INSTALL_DIR/viadns-tray"

cat > "$DESKTOP_DIR/viadns.desktop" <<EOF
[Desktop Entry]
Name=ViaDNS
Comment=Encrypted DNS and DPI bypass proxy
Exec=$INSTALL_DIR/viadns-tray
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
