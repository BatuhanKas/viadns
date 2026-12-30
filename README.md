<img src="assets/icon.svg" alt="ViaDNS logo" width="112">

# viadns

**Bypass ISP blocks (Discord, Roblox, etc.) on macOS, Windows, and Linux. Written in Rust.**

Encrypted DNS + TLS SNI fragmentation in one tiny Rust binary, with a native menu bar app on macOS and a lightweight (~1.9 MB) system tray app on Windows & Linux.

---

## Why?

- **No VPN slowdown** — traffic goes straight to the site.
- **Tiny & fast** — ~4.7 MB Rust binary, microsecond DNS cache.
- **Auto-cleanup** — turns system HTTPS proxy ON when running, OFF when you quit.

---

## Install (1 Command)

### macOS (Apple Silicon)

```bash
curl -fsSL https://raw.githubusercontent.com/BatuhanKas/viadns/main/scripts/install.sh | bash
```

Installs `ViaDNS.app` to `/Applications`, clears Gatekeeper quarantine, and opens it in your **top menu bar**.

### Windows (PowerShell)

```powershell
irm https://raw.githubusercontent.com/BatuhanKas/viadns/main/scripts/install.ps1 | iex
```

Installs `viadns-tray.exe` + `viadns.exe` (no admin required), creates Desktop and Start Menu shortcuts, and launches the **bottom-right system tray** icon.

### Linux (x86_64)

```bash
curl -fsSL https://raw.githubusercontent.com/BatuhanKas/viadns/main/scripts/install-linux.sh | bash
```

Installs `viadns` + `viadns-tray` to `~/.local/bin`, adds a launcher entry, and starts the **top bar tray** icon. Needs Ubuntu 20.04, Debian 11, or newer and `libayatana-appindicator3`; GNOME outside Ubuntu also needs the [AppIndicator extension](https://extensions.gnome.org/extension/615/appindicator-support/).

### Manual Download (GitHub Releases)

Grab the archive for your OS from [Releases](https://github.com/BatuhanKas/viadns/releases/latest):

- **macOS (Apple Silicon):** `ViaDNS-macos-arm64.zip` → move `ViaDNS.app` to `/Applications`, then run once if macOS warns:
  ```bash
  xattr -dr com.apple.quarantine /Applications/ViaDNS.app
  open /Applications/ViaDNS.app
  ```
- **Windows (x86_64):** `viadns-windows-x86_64.zip` → unzip both files into a folder and double-click `viadns-tray.exe` (icon appears in the bottom-right system tray, no console window).
- **Linux (x86_64):** `viadns-linux-x86_64.tar.gz` → extract and run `./viadns-tray` (top bar tray icon on GNOME/KDE) or `./viadns --system-proxy`.

---

## Build from Source (optional)

```bash
# 1. Build
cargo build --release

# 2. Run (auto-configures macOS Wi-Fi proxy)
./target/release/viadns --system-proxy

# 3. Done. Press Ctrl+C to stop & restore Wi-Fi.
```

> Uses **DoH** (`1.1.1.1`, `1.0.0.1`, `9.9.9.9`, `8.8.8.8`) + **TLS record-layer splitting** for all HTTPS sites by default.

### Build Menu Bar App from Source

Don't want a terminal window? Build the SwiftUI app:

```bash
cargo build --release
./macos-app/scripts/bundle.sh
open macos-app/dist/ViaDNS.app
```

Click the **shield icon** in the top menu bar → hit **Play**.

---

## Useful Commands

```bash
# Test DNS + DPI bypass + UDP (Discord voice) health
./target/release/viadns doctor

# Find your fastest DoH server
./target/release/viadns bench

# Only bypass specific domains instead of all sites
./target/release/viadns --system-proxy --selective --bypass-domain roblox.com

# Emergency reset if system proxy ever stays stuck ON
./target/release/viadns proxy-off

# Check for or install the latest release update
./target/release/viadns update --check
./target/release/viadns update

# Auto-start at login (pick this OR the menu bar Play button, not both)
./target/release/viadns service install -- --system-proxy
./target/release/viadns service uninstall
```

---

## Limits

- Beats **DNS poisoning** and **SNI/DPI blocks**.
- Does **not** bypass hard **IP-level blocks** (you need a VPN/tunnel for those).
- Works with apps that follow macOS system proxy settings (Safari, Chrome, Discord, etc.).
