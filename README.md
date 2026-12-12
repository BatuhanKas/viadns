# viadns

Lightweight, low-latency local encrypted DNS resolver and DPI/SNI bypass proxy built in Rust for macOS.

## Features

- **Encrypted DNS (DoH over HTTP/2):** Connects directly to IP-based upstreams (`1.1.1.1`, `1.0.0.1`, `9.9.9.9`, `8.8.8.8`) to avoid ISP DNS bootstrap poisoning, with EWMA latency tracking and automatic failover.
- **TTL-Aware In-Memory Cache:** Serves repeat DNS queries in microseconds with accurate TTL decrements.
- **DPI / SNI Bypass Proxy:** Local HTTP `CONNECT` proxy that resolves hosts through the built-in DoH pool and applies TLS record-layer `ClientHello` fragmentation inside the SNI field.
- **macOS Integration:** Automatic `networksetup` HTTPS proxy configuration with RAII restore on exit, plus `launchd` background service management.
- **Diagnostics:** Built-in `doctor` (DoH, plain vs. split TLS DPI probe, STUN UDP check, system status) and `bench` commands.

## Build & Run

```bash
# Build optimized release binary
cargo build --release

# Run DNS (127.0.0.1:1053) + DPI proxy (127.0.0.1:8080)
./target/release/viadns

# Run and automatically configure/restore macOS system HTTPS proxy
./target/release/viadns --system-proxy

# Equivalent via cargo (pass viadns flags after --)
cargo run --release -- --system-proxy
```

## Diagnostics & Service Management

```bash
# Check DoH upstreams, Discord DPI bypass, STUN UDP, and macOS status
./target/release/viadns doctor

# Benchmark DoH upstreams (steady-state RTT)
./target/release/viadns bench --rounds 5

# Manual system proxy toggle
./target/release/viadns proxy-on
./target/release/viadns proxy-off

# Background launchd service
./target/release/viadns service install -- --system-proxy
./target/release/viadns service status
./target/release/viadns service uninstall
```

## Common Flags

- `--listen <addr>` — Local DNS UDP/TCP address (default: `127.0.0.1:1053`)
- `--proxy-listen <addr>` — Local DPI proxy address (default: `127.0.0.1:8080`)
- `--no-proxy` — Run DNS resolver only
- `--selective` — Restrict TLS fragmentation to the built-in/custom bypass domain list instead of all domains
- `--bypass-domain <domain>` — Add an extra domain suffix when `--selective` is enabled (repeatable)
- `--upstream <url>` — Override default DoH upstream URLs (repeatable)
- `--system-proxy` — Auto-enable macOS HTTPS proxy and restore it on exit
- `--service <name>` — Explicit macOS network service name (e.g. `Wi-Fi`)

## macOS Menu Bar App (SwiftUI)

Build and launch the self-contained menu bar app (`ViaDNS.app` embeds the release `viadns` binary):

```bash
cargo build --release
./macos-app/scripts/bundle.sh
open macos-app/dist/ViaDNS.app
```

## Development Checks

```bash
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```
