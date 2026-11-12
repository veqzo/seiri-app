---
paths:
  - "**/*.rs"
---

# Rust

- No `unwrap()` or `expect()` outside tests. Return a `Result` and add context to the error.
- Never block in async code. Move blocking work to `spawn_blocking`.
- Tauri commands return `Result<T, E>` with a serializable error type.
- No `unsafe` without a `// SAFETY:` comment that states the invariant.
- Do not call `clone()` only to satisfy the borrow checker. Borrow or restructure first.
- After a change, run `cargo clippy -- -D warnings` and `cargo test` for the affected crate.
