# Work Log

Chronological record of completed work, key decisions, and upcoming tasks for `viadns`.

## Current Status

- **Active Phase:** Parts 1–4 complete — ready for final code walkthrough and daily testing
- **Toolchain:** Rust `1.100.1` (`stable-aarch64-apple-darwin`)

## Roadmap

- [x] **Part 1:** Encrypted DNS core (DoH pool, TTL cache, UDP/TCP server, CLI)
- [x] **Part 2:** Local DPI/SNI bypass proxy (TLS `ClientHello` fragmentation + selective domain routing)
- [x] **Part 3:** macOS integration (`networksetup` auto-configure/restore, `launchd` service)
- [x] **Part 4:** Diagnostics & tuning (`doctor`/`bench` commands, adaptive upstream health, Discord UDP/voice check)

## Log

### 2026-12-27 — Windows Update Confirmation

- `viadns-tray.exe` shows a native message box on its first launch after an update. It detects the updater's leftover `viadns-tray.exe.old`, so it also works when the previous version (v1.2.3) performs the relaunch.
- Next: release v1.2.4 and verify the v1.2.3 → v1.2.4 update on a real Windows machine.

### 2026-12-27 — Windows App Icon & Updater Relaunch Fix

- Windows executables shipped without any icon resource, so Explorer and the Desktop shortcut showed a generic icon. Added `assets/icon.ico` (16–256 px) and `tray/build.rs` (`winresource`) to embed it in `viadns-tray.exe`.
- `scripts/install.ps1` now also creates a Start Menu shortcut, so Windows Search lists ViaDNS with its icon, and refreshes the Explorer icon cache.
- `scripts/install.ps1` clears the system proxy after force-stopping ViaDNS, only when it still points at `127.0.0.1:8080`, so reinstalling while protected no longer breaks browsing.
- Fixed the post-update `Windows cannot find '\\'` dialog: `cmd /C start` misparsed Rust's escaped quotes. The tray now relaunches itself directly, resuming protection and the bypass mode if it was running.
- Windows binary replacement is staged with rollback, and `viadns.exe` is replaced last so a partial failure can be retried. A failed update restarts the daemon and keeps its error in the tray tooltip.
- v1.2.2 and earlier still run the old relaunch code when updating, so that one update shows the dialog once and ViaDNS must be reopened manually.
- Limited `viadns-tray.exe` to one instance per login session with a named mutex; a new instance waits up to 3 s so the post-update relaunch can take over from the exiting tray.
- Next: confirm the icon, an update, and the single-instance check on a real Windows machine after the next release.

### 2026-12-27 — Linux & Windows One-Line Installers

- Added `scripts/install-linux.sh` (installs `viadns` + `viadns-tray` to `~/.local/bin`, creates `.desktop` launcher, starts tray).
- Added `scripts/install.ps1` (installs to `%LOCALAPPDATA%\Programs\ViaDNS`, creates Desktop shortcut, starts `viadns-tray.exe`).
- Updated `README.md` with copy-paste 1-line install commands for macOS, Windows PowerShell, and Linux.

### 2026-12-26 — Root Release Helper Script

- Added `./release.sh` at repository root to bump versions across `Cargo.toml`, `tray/Cargo.toml`, and `macos-app/scripts/bundle.sh`, refresh lockfiles, run all Rust checks/tests, commit, tag `vX.Y.Z`, and push (supporting `DRY_RUN=1` and positional version/message args).

### 2026-12-26 — Shared Auto-Updater & New App Logo

- Updated `assets/icon.png` to the new dark obsidian violet folded-V logo and regenerated `assets/AppIcon.icns` centered on a 1024×1024 macOS canvas.
- Implemented `src/updater.rs` as the single shared update engine across CLI, `viadns-tray`, and `ViaDNS.app`:
  - Checks `https://api.github.com/repos/BatuhanKas/viadns/releases/latest` with semver comparison.
  - Downloads the matching OS release asset + `SHA256SUMS.txt` and enforces SHA-256 verification before installing.
  - Handles macOS `.app` bundle swap + quarantine cleanup, Linux atomic `rename`, and Windows `.old` rename + relaunch (`cleanup_old_binaries` removes leftovers on startup).
  - Unit tests for semver comparison, `SHA256SUMS.txt` parsing, SHA-256 hashing, `.app` bundle detection, and asset selection.
- Added `viadns update [--check] [--relaunch]` subcommand in `src/main.rs` and added `serde`, `serde_json`, `sha2` to `Cargo.toml`.
- Integrated non-blocking update check and one-click update into `tray/` (`Check for Updates` / `Update Available (vX.Y.Z)` menu item) and `macos-app/` (indigo update banner + `Check Updates` button in Settings).
- Verified `cargo fmt`, `cargo clippy --all-targets -- -D warnings`, `cargo test` (22/22 passed), `viadns-tray` clippy + release build, `ViaDNS.app` bundle, and live `viadns update --check` (`update_available=false current=1.1.0 latest=1.1.0`).

### 2026-12-26 — Release v1.1.0

- Fixed Windows clippy failure in `tray/src/daemon.rs` by gating `Duration` and `Instant` imports to `#[cfg(unix)]`.
- Bumped version to `1.1.0` across `Cargo.toml`, `tray/Cargo.toml`, and `macos-app/scripts/bundle.sh` for the first multi-platform release (macOS + Windows + Linux).

### 2026-12-26 — Lightweight Rust System Tray (`tray/`)

- Added standalone `tray/` crate (`viadns-tray`, ~1.9 MB stripped release) using `tray-icon 0.29`, `tao 0.38`, and `image 0.25` (PNG only):
  - `tray/src/icon.rs` — embeds `assets/icon.png` resized to 32×32 RGBA with an emerald active icon and muted grayscale inactive icon.
  - `tray/src/daemon.rs` — manages sibling/PATH `viadns` lifecycle with `CREATE_NO_WINDOW` on Windows, `SIGINT` graceful stop on Unix, explicit `proxy-off` cleanup on Windows/fallback, auto-start toggle (`service install/uninstall`), and `Run Doctor` report viewer.
  - `tray/src/main.rs` — `windows_subsystem = "windows"` (no console flash), native tray menu (`Status`, `Start/Stop`, `Global DPI Bypass`, `Auto-start at Login`, `Run Doctor`, `Restore System Proxy`, `Quit`), GTK event pumping on Linux, and periodic liveness polling.
- Updated `.gitignore` to exclude `/tray/target/`.
- Updated `.github/workflows/release.yml` so Linux and Windows releases bundle both `viadns` and `viadns-tray` (plus standalone CLI archives).
- Updated `README.md` with Windows and Linux download/usage steps.
- Verified `cargo fmt`, `cargo clippy --all-targets -- -D warnings`, and release build (`1.9 MB`).

### 2026-12-26 — Cross-Platform Foundation (macOS / Linux / Windows)

- Refactored `src/macos.rs` into `src/platform/{mod,macos,linux,windows}.rs`:
  - Shared `ProxyState`, `ProxyGuard`, and `should_disable_on_restore` in `src/platform/mod.rs`.
  - macOS: preserved `networksetup` backend and tests.
  - Linux: added GNOME (`gsettings`) and KDE (`kwriteconfig6`/`kwriteconfig5`) HTTPS proxy backends with pure parser unit tests.
  - Windows: added WinINet `HKCU` registry backend (`https=` only so plain HTTP bypasses our `CONNECT`-only proxy) with `InternetSetOptionW` live refresh and pure parser/mutator unit tests.
- Refactored `src/launchd.rs` into `src/service/{mod,macos,linux,windows}.rs`:
  - macOS: preserved `launchd` agent backend and tests.
  - Linux: added `systemd --user` unit generator/installer with unit test.
  - Windows: added `HKCU\...\Run` auto-start entry (no admin required) with unit test.
- Added cross-platform graceful shutdown (`wait_for_shutdown` handling `Ctrl+C`, Unix `SIGTERM`, and Windows console break/close/shutdown events).
- Added Windows-only dependencies (`windows-sys`, `winreg`) under `[target.'cfg(windows)'.dependencies]`.
- Updated `.github/workflows/release.yml` to build, check, test, and package `macos-latest`, `ubuntu-latest`, and `windows-latest` into one GitHub Release with combined `SHA256SUMS.txt`.
- Verified `cargo fmt`, `cargo clippy --all-targets -- -D warnings`, `cargo test` (17/17 passed), and release build.

### 2026-12-13 — Release v1.0.1

- Bumped version to `1.0.1` to publish the release bundle with the custom `AppIcon.icns`, cleaned `README.md`, and removed `packaging/homebrew/`.

### 2026-12-13 — App Icon & Cleanup

- Added custom macOS app icon (`assets/icon.png` + `assets/AppIcon.icns`) — dark squircle with emerald-to-cyan split V-shield and passing signal line.
- Embedded `AppIcon.icns` into `macos-app/scripts/bundle.sh` (`CFBundleIconFile`).
- Featured icon at the top of `README.md`.
- Removed unused `packaging/homebrew/` directory.

### 2026-12-13 — Release v1.0.0 Packaging

- Bumped version to `1.0.0` in `Cargo.toml` and `macos-app/scripts/bundle.sh`.
- Added `.github/workflows/release.yml` to build, test, bundle `ViaDNS.app`, and publish `ViaDNS-macos-arm64.zip`, `viadns-cli-macos-arm64.tar.gz`, and `SHA256SUMS.txt` on `v*` tags.
- Added `scripts/install.sh` one-line macOS installer (downloads latest release, installs to `/Applications`, clears quarantine, launches menu bar app).
- Added `packaging/homebrew/Casks/viadns.rb` Homebrew Cask definition ready for a tap repository.
- Updated `README.md` with one-line install, manual download, and Homebrew instructions.

### 2026-12-13 — SwiftUI Menu Bar App

- Added native macOS SwiftUI Menu Bar app under `macos-app/` using SwiftPM (`.macOS(.v14)`):
  - `Package.swift` and `Sources/ViaDNSApp/ViaDNSApp.swift` (`MenuBarExtra` `.window` style, accessory activation policy).
  - `Sources/ViaDNSApp/ViaDNSViewModel.swift` (Swift 6 strict-concurrency compliant controller managing `viadns` lifecycle with `SIGINT` graceful stop, `UserDefaults` persistence, `doctor`/`bench`, `launchd` install/uninstall, manual `proxy-off`, and live rolling logs).
  - `Sources/ViaDNSApp/ContentView.swift` (status hero card, segmented tabs: `Control`, `Settings`, `Diagnostics`, `Logs`).
  - `scripts/bundle.sh` (packages release `ViaDNSApp` + embedded `viadns` binary into `macos-app/dist/ViaDNS.app`).
- Verified release build in `2.07s` (`ViaDNS` 585 KB + embedded `viadns` 4.7 MB).

### 2026-12-13 — Enable Global DPI Bypass by Default

- Changed DPI bypass default from selective domain list (`discord.com` only) to global (`bypass_all = true`) so all DNS/SNI-blocked sites (e.g., Roblox, Discord, etc.) work out of the box.
- Replaced `--bypass-all` flag with `--selective` for users who want domain-list-only mode.
- Verified live across blocked and normal sites (`discord.com` 200 in 0.169s, `www.roblox.com` 200, `github.com` 200, `google.com` 301, `youtube.com` 301, `example.com` 200).

### 2026-12-13 — Part 4: Diagnostics & Tuning

- Implemented `src/diagnostics.rs`:
  - `run_bench`: warm-up + steady-state RTT benchmark (`min`/`avg`/`max`, `OK/ERR`) sorted fastest-first across all configured DoH upstreams.
  - `run_doctor`: checks all DoH upstreams, compares plain vs TLS record-layer split `ClientHello` against `discord.com:443`, probes outbound UDP via RFC 5389 STUN Binding Request (`stun.l.google.com:19302`), and reports macOS network service / proxy / `launchd` status.
  - Unit tests for latency summarization and DNS query wire encoding.
- Wired `viadns doctor` and `viadns bench [--domain] [--rounds]` subcommands in `src/main.rs`.
- Live verification on Turkey ISP:
  - `doctor`: all 4 DoH upstreams `[OK]`; plain TLS to `discord.com:443` reset (`os error 54`); split TLS bypassed DPI (`31.6 ms`); STUN UDP `[OK]` (`63.1 ms`).
  - `bench` (`discord.com`, 5 warm rounds): `1.0.0.1` fastest (`min 9.5 ms`, `avg 13.9 ms`, `5/0`).
- Passed `cargo fmt`, `cargo clippy --all-targets -- -D warnings`, and `cargo test` (12/12 passed).

### 2026-12-13 — Part 3: macOS Integration

- Implemented `src/macos.rs`:
  - Active network service auto-detection (`resolve_service_name`).
  - RAII `ProxyGuard` that snapshots the previous HTTPS proxy state via `networksetup`, enables `viadns`, and restores the exact prior state on graceful shutdown or drop.
  - Pure parsers for `networksetup -listallnetworkservices` and `-getsecurewebproxy` with unit tests.
- Implemented `src/launchd.rs`:
  - Generates, installs, unloads, removes, and inspects `~/Library/LaunchAgents/com.viadns.agent.plist` via `launchctl bootstrap` / `bootout` / `print`.
  - Unit test verifying XML plist generation and arguments.
- Updated `src/main.rs`:
  - Added `--system-proxy` and `--service` flags for automatic proxy enable/restore during runtime.
  - Added CLI subcommands: `proxy-on`, `proxy-off`, `service install`, `service uninstall`, `service status`.
- Verified `cargo fmt`, `cargo clippy --all-targets -- -D warnings`, `cargo test` (9/9 passed), release build, and `viadns service status`.

### 2026-12-13 — Part 2: Local DPI/SNI Bypass Proxy

- Implemented `src/dpi.rs`:
  - Exact TLS `ClientHello` SNI hostname range parser (`find_client_hello_sni`).
  - TLS record-layer fragmentation (`split_tls_record`) splitting the `ClientHello` into two valid TLS records inside the SNI field, with TCP-level chunk fallback.
  - Selective suffix-based `DomainMatcher` (`--bypass-domain` + `--bypass-all`).
  - Unit tests covering SNI parsing, malformed/truncated input, TCP fragmentation, TLS record splitting, and domain matching.
- Implemented `src/proxy.rs`:
  - Lightweight HTTP `CONNECT` proxy resolving hostnames exclusively through the shared `DohPool` + `DnsCache`.
  - Applies DPI bypass selectively before handing off to `tokio::io::copy_bidirectional` with `TCP_NODELAY`.
- Updated `src/config.rs` and `src/main.rs`:
  - Added `ProxyConfig` and default Discord domain bypass list.
  - Added CLI flags: `--proxy-listen` (default `127.0.0.1:8080`), `--no-proxy`, `--dpi-chunk-size`, `--bypass-all`, `--bypass-domain`.
- Live verification on Turkey ISP:
  - Plain TCP chunking alone was reset on `discord.com` (`SSL_ERROR_SYSCALL`).
  - After switching to TLS record-layer fragmentation, `discord.com` returned **`HTTP 200`** in **`0.314s`** (`tls=0.182s`) and `example.com` returned **`HTTP 200`** in **`0.303s`**.
- Passed `cargo fmt`, `cargo clippy --all-targets -- -D warnings`, and `cargo test` (6/6 passed).

### 2026-12-12 — Project Rules & Repository Hygiene

- Added `AGENTS.md` with project overview, scope, language policy (English-only), and key commands.
- Added AGY rules under `.agents/rules/`:
  - `01-code-quality.md` (no AI slop/spaghetti, minimal high-value comments)
  - `02-work-tracking.md` (`works.md` maintenance)
  - `03-rust-standards.md` (idiomatic Rust, `rustfmt`, `clippy`)
  - `04-git-commits.md` (small, frequent, atomic commits)
- Added `.gitignore` tailored for Rust binary crates and macOS.
- Created this `works.md` tracker.

### 2026-12-12 — Part 1: Encrypted DNS Core

- Installed Rust toolchain (`1.100.1`) via `rustup`.
- Scaffolded `viadns` crate with `tokio`, `reqwest` (`rustls` + HTTP/2), `hickory-proto`, `clap`, `tracing`, and `anyhow`.
- Implemented modules:
  - `src/config.rs` — default IP-based DoH upstreams (`1.1.1.1`, `1.0.0.1`, `9.9.9.9`, `8.8.8.8`) to avoid bootstrap poisoning.
  - `src/upstream.rs` — HTTP/2 pooled DoH client with EWMA latency tracking and automatic failover.
  - `src/cache.rs` — in-memory TTL-aware cache that rewrites query IDs and decrements record TTLs on hit.
  - `src/server.rs` — concurrent UDP and TCP local DNS server with graceful `Ctrl+C` shutdown.
  - `src/main.rs` — CLI configuration (`--listen`, `--upstream`, `--timeout-ms`, `--cache-size`).
- Changed default listen address from `127.0.0.1:5353` to `127.0.0.1:1053` because port `5353` is occupied by macOS mDNSResponder/Bonjour.
- Verified with release build (`target/release/viadns`, 4.5 MB stripped) and live `dig` checks:
  - `example.com` cold DoH miss (`1.1.1.1`): `115 ms`; warm cache hit: `30 µs` (`0 msec`).
  - `discord.com` UDP miss (`1.0.0.1`): resolved 5 valid IPs; TCP cache hit: `33 µs` (`0 msec`).
