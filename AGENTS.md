# viadns

## Project Overview

`viadns` is a lightweight, ultra-low-latency local encrypted DNS resolver (and planned DPI/SNI bypass proxy) built in Rust for macOS. It is designed to bypass ISP-level DNS poisoning and censorship reliably with minimal memory, CPU, and packet-loss overhead.

## Scope & Responsibilities

- Provide a fast local UDP/TCP DNS listener on macOS (`127.0.0.1:1053` by default).
- Resolve queries over encrypted upstreams (DoH over HTTP/2 using direct IP endpoints to avoid DNS bootstrap poisoning) with EWMA latency tracking and automatic failover.
- Serve repeat queries from an in-memory TTL-aware cache in microseconds.
- Progress incrementally in clear, testable parts:
  1. **Part 1 (Done):** Encrypted DNS core (`DoH` pool, TTL cache, UDP/TCP server, CLI).
  2. **Part 2 (Next):** Local DPI/SNI bypass proxy (TLS `ClientHello` fragmentation + selective domain routing).
  3. **Part 3:** macOS integration (`networksetup` auto-configure & graceful restore, `launchd` service).
  4. **Part 4:** Diagnostics & tuning (`doctor`/`bench` commands, adaptive upstream health checks, Discord voice/UDP verification).

## Language Policy

Everything in this repository **must be written in English**: source code, identifiers, comments, documentation, `works.md`, rules, and commit messages.

## Repository Rules

Detailed engineering rules live under `.agents/rules/`:

- `.agents/rules/01-code-quality.md` — No AI slop or spaghetti code; minimal, high-value comments only.
- `.agents/rules/02-work-tracking.md` — Keep `works.md` updated for every task and milestone.
- `.agents/rules/03-rust-standards.md` — Follow idiomatic Rust standards and ecosystem conventions.
- `.agents/rules/04-git-commits.md` — Prefer small, frequent, atomic commits.

## Key Commands

```bash
# Build release binary
cargo build --release

# Run locally (default: 127.0.0.1:1053)
./target/release/viadns

# Run with debug logs
RUST_LOG=debug ./target/release/viadns

# Quality checks
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test

# Quick live DNS check
dig @127.0.0.1 -p 1053 discord.com
```
