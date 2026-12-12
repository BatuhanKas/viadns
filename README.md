# viadns

**Bypass ISP blocks (Discord, Roblox, etc.) on macOS. No VPN. Fast.**

Encrypted DNS + TLS SNI fragmentation in one tiny Rust binary, with an optional macOS menu bar app.

---

## Why?

- **No VPN slowdown** — traffic goes straight to the site.
- **Tiny & fast** — ~4.7 MB Rust binary, microsecond DNS cache.
- **Auto-cleanup** — turns macOS proxy ON when running, OFF when you quit.

---

## Quick Start (3 steps)

```bash
# 1. Build
cargo build --release

# 2. Run (auto-configures macOS Wi-Fi proxy)
./target/release/viadns --system-proxy

# 3. Done. Press Ctrl+C to stop & restore Wi-Fi.
```

> Uses **DoH** (`1.1.1.1`, `1.0.0.1`, `9.9.9.9`, `8.8.8.8`) + **TLS record-layer splitting** for all HTTPS sites by default.

---

## Menu Bar App (optional)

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

# Emergency reset if macOS proxy ever stays stuck ON
./target/release/viadns proxy-off

# Auto-start at login (pick this OR the menu bar Play button, not both)
./target/release/viadns service install -- --system-proxy
./target/release/viadns service uninstall
```

---

## Limits (honest)

- Beats **DNS poisoning** and **SNI/DPI blocks**.
- Does **not** bypass hard **IP-level blocks** (you need a VPN/tunnel for those).
- Works with apps that follow macOS system proxy settings (Safari, Chrome, Discord, etc.).

---

## Dev Checks

```bash
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```
