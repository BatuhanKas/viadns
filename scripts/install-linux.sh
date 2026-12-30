#!/usr/bin/env bash
set -euo pipefail

REPO="BatuhanKas/viadns"
ASSET="viadns-linux-x86_64.tar.gz"
INSTALL_DIR="${HOME}/.local/bin"
DATA_DIR="${XDG_DATA_HOME:-$HOME/.local/share}"
ICON_DIR="$DATA_DIR/icons/hicolor/scalable/apps"
LOG_FILE="${XDG_CACHE_HOME:-$HOME/.cache}/viadns-tray.log"
TMP_DIR="$(mktemp -d)"

cleanup() {
  rm -rf "$TMP_DIR"
}
trap cleanup EXIT

fail() {
  echo "Error: $1" >&2
  shift
  if (($#)); then printf '%s\n' "$@" >&2; fi
  exit 1
}

has_appindicator() {
  PATH="$PATH:/sbin:/usr/sbin" ldconfig -p 2>/dev/null |
    grep -E 'lib(ayatana-)?appindicator3\.so\.1' >/dev/null
}

appindicator_hint() {
  if command -v apt-get >/dev/null; then
    echo "sudo apt-get install libayatana-appindicator3-1"
  elif command -v dnf >/dev/null; then
    echo "sudo dnf install libayatana-appindicator-gtk3"
  elif command -v pacman >/dev/null; then
    echo "sudo pacman -S libayatana-appindicator"
  else
    echo "install libayatana-appindicator (GTK 3) with your package manager"
  fi
}

if [[ "$(uname -m)" != "x86_64" ]]; then
  fail "ViaDNS for Linux supports x86_64 only (this is $(uname -m))."
fi

echo "Downloading latest $ASSET from $REPO..."
curl -fL "https://github.com/$REPO/releases/latest/download/$ASSET" -o "$TMP_DIR/$ASSET"
curl -fsSL "https://raw.githubusercontent.com/$REPO/main/assets/icon.svg" -o "$TMP_DIR/viadns.svg"
tar -xzf "$TMP_DIR/$ASSET" -C "$TMP_DIR"
chmod +x "$TMP_DIR/viadns" "$TMP_DIR/viadns-tray"

LINKS="$(ldd "$TMP_DIR/viadns-tray" 2>&1 || true)"
if grep "GLIBC_.*not found" <<<"$LINKS" >/dev/null; then
  fail "this Linux version is too old for ViaDNS (glibc $(getconf GNU_LIBC_VERSION | cut -d' ' -f2))."
fi
if grep "not found" <<<"$LINKS" >/dev/null; then
  fail "required system libraries are missing:" "$(grep "not found" <<<"$LINKS")"
fi
if ! has_appindicator; then
  fail "the system tray library is missing. Run this, then install again:" "$(appindicator_hint)"
fi

echo "Stopping any running viadns processes..."
pkill -INT -x viadns 2>/dev/null || true
pkill -x viadns-tray 2>/dev/null || true
sleep 0.3

echo "Installing to $INSTALL_DIR..."
mkdir -p "$INSTALL_DIR" "$ICON_DIR" "$DATA_DIR/applications" "$(dirname "$LOG_FILE")"
for BIN in viadns viadns-tray; do
  # Rename over the old file: a binary that is still running cannot be written to.
  cp "$TMP_DIR/$BIN" "$INSTALL_DIR/$BIN.new"
  mv -f "$INSTALL_DIR/$BIN.new" "$INSTALL_DIR/$BIN"
done
cp "$TMP_DIR/viadns.svg" "$ICON_DIR/viadns.svg"

cat > "$DATA_DIR/applications/viadns.desktop" <<DESKTOP
[Desktop Entry]
Name=ViaDNS
Comment=Encrypted DNS and DPI bypass proxy
Exec="$INSTALL_DIR/viadns-tray"
Icon=$ICON_DIR/viadns.svg
Terminal=false
Type=Application
Categories=Network;Utility;
DESKTOP

echo "Launching viadns-tray..."
nohup "$INSTALL_DIR/viadns-tray" >"$LOG_FILE" 2>&1 &
TRAY_PID=$!
sleep 2
if ! kill -0 "$TRAY_PID" 2>/dev/null; then
  fail "viadns-tray could not start:" "$(cat "$LOG_FILE")"
fi

TRAY_HOST="$(gdbus call --session --dest org.freedesktop.DBus --object-path /org/freedesktop/DBus \
  --method org.freedesktop.DBus.NameHasOwner org.kde.StatusNotifierWatcher 2>/dev/null || true)"
if [[ "$TRAY_HOST" == "(false,)" ]]; then
  echo "ViaDNS is running, but your desktop does not show tray icons."
  echo "On GNOME, install and enable this extension, then log out and back in:"
  echo "  https://extensions.gnome.org/extension/615/appindicator-support/"
else
  echo "Done. Look for the ViaDNS icon in your top bar / system tray."
fi
if [[ ":$PATH:" != *":$INSTALL_DIR:"* ]]; then
  echo "Note: add $INSTALL_DIR to your PATH to run 'viadns' directly from any terminal."
fi
