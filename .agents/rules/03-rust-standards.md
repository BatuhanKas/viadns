---
description: Idiomatic Rust coding standards and ecosystem conventions
---

# Rust Standards

- Follow idiomatic Rust and ecosystem conventions across the entire codebase (`rustfmt`, `clippy`).
- Run `cargo fmt --check` and `cargo clippy --all-targets` when changing Rust code, and keep warnings resolved.
- Handle errors explicitly with `Result` and `anyhow`/typed errors rather than scattering `unwrap()`/`expect()` in runtime paths.
- Keep ownership, borrowing, and async boundaries clean; avoid unnecessary cloning and blocking calls inside Tokio async tasks.
- Use well-maintained Rust crates aligned with the project goals (`tokio`, `reqwest` with `rustls`, `hickory-proto`, `clap`, `tracing`).
