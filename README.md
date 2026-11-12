# seiri-app

**TL;DR**
- Pre-alpha: the P0 desktop shell has an empty profile screen and an appearance control.
- Build the app from this repository alone. The documentation repository is not a build dependency.
- The core has an explicit, metadata-only Claude Code inventory. Profiles show an uncalibrated token estimate. Sync is not implemented yet.

## Run the foundation

Use Node.js 22.12+ (24 LTS recommended) and npm. This repository uses npm workspaces and `package-lock.json`.

```sh
npm ci
npm run dev:web
```

The browser preview opens at `http://127.0.0.1:1420`. For the native app, install the [Tauri prerequisites](https://v2.tauri.app/start/prerequisites/), including Rust and the platform build tools, then run:

```sh
npm run dev
```

The native window uses OS decorations. The frontend defaults to system appearance and remembers a light/dark override locally. No agent files are accessed. The normal application exposes no Tauri commands or plugins.

## Verify

```sh
npm run tokens:check
npm run lint
npm test
npm run build
npm exec playwright -- install chromium
npm run test:e2e
```

With the native prerequisites installed:

```sh
cargo fmt --all -- --check
cargo test --workspace --locked
cargo clippy --workspace --all-targets --locked -- -D warnings
npm run build:desktop
```

The CI workflow declares native build jobs for Windows, macOS and Linux. Native builds use the checked-in `Cargo.lock` without changing dependency resolution. Browser tests apply the production CSP to the built frontend; they do not replace native runtime tests. P0 remains open until all its acceptance checks have recorded results.

## Dependency checks

Install the pinned Rust audit tools, then run the policy, vulnerability and real negative-fixture checks:

```sh
node scripts/install-security-tools.mjs
npm run check:dependencies
npm run check:vulnerabilities
npm run test:gates
```

Use `npm ci` first. Cargo must be available on the process path. The checks include development dependencies and run before builds in CI. Review records and low findings remain visible in the output. The [dependency-gate policy and current results](https://github.com/veqzo/seiri/blob/main/docs/p0-dependency-gates.md) describe their limits; this documentation is not a build dependency.

## Startup measurement

On Windows, with the native build prerequisites installed:

```sh
npm run bench:startup:build
npm run bench:startup
```

This uses a separate measurement artifact and opens ten new app processes with fresh WebView2 profiles. The normal release artifact remains separate. Protocol, output and measurement limits are in [bench/README.md](bench/README.md#startup-measurement).

The local Windows measurement passed. The [full recorded result](bench/results/startup-windows.json) preserves all samples and artifact hashes; it does not establish macOS/Linux results or a remote CI result.

## Claude Code inventory (P1, core only)

`seiri_core::adapters::claude_code::ClaudeCodeInventory` accepts an explicit trusted absolute configuration root. `scan()` returns candidate kinds, relative paths and typed diagnostics. It checks only global `CLAUDE.md`, `skills/<name>/SKILL.md`, `agents/*.md` and `commands/*.md`. It reads directory names and filesystem metadata; it does not open file contents. Detected symlinks and Windows reparse points are reported and skipped. A collection above 2,048 entries is omitted with a diagnostic.

`seiri_core::adapters::Adapter` is the adapter contract. `ClaudeCodeAdapter` implements `detect`, `read`, `plan`, `apply` (with backup), `revert` and `recover` on top of the inventory and file activation. `detect` looks for the binary in a supplied search path and never runs it. The Tauri activation commands call the adapter.

The inventory does not look up a home directory or launch Claude Code. It is not connected to the desktop UI. These path-based checks provide a metadata snapshot; they are not a race-safe policy for future file reads or writes. YAML parsing, import, MCP, keyring access and activation remain unimplemented.

Run the synthetic fixture tests without an installed agent:

```sh
cargo test -p seiri-core --locked
```

Tests model the documented Claude Code 2.1.322 layout. They never use the real agent home. Windows tests create disposable junctions with PowerShell; Unix tests use disposable symlinks.

## Profile documents (P1, core only)

`seiri_core::profiles::ProfileDocument` creates and parses profile TOML in memory. It validates names, scope, targets, references, settings shapes and experimental tool lists. It supports renaming and independent duplication, while retaining comments and arbitrary agent settings. Unchanged documents retain their exact source bytes. Inputs and edited output are limited to 256 KiB; errors do not quote input values. Run `cargo test -p seiri-core --locked` for the profile and inventory tests.

This module does not access files, import library items or activate profiles. Name availability, persistence and the desktop UI remain separate work.

## Product

Desktop app of [Seiri](https://github.com/veqzo/seiri). It manages the skills, MCP servers and instruction files of Claude Code, Codex and Antigravity as profiles. It shows the token cost of each profile, runs Doctor and syncs with end-to-end encryption.

Stack: Tauri 2, Rust, React + TypeScript, Tailwind, shadcn/ui, xterm.js, CodeMirror 6, SQLite/FTS5.

| Folder | Content |
|---|---|
| [apps/desktop](apps/desktop/) | Tauri shell and React UI |
| [crates/core](crates/core/) | Rust core: adapters, library, profiles, Doctor, PTY, index, sync client |
| [crates/brain-mcp](crates/brain-mcp/) | Optional Brain-MCP server |
| [bench](bench/) | Token and performance benchmarks |

Specs, roadmap and decisions: [veqzo/seiri](https://github.com/veqzo/seiri). Security: [SECURITY.md](SECURITY.md). License: [AGPL-3.0](LICENSE).

## Open questions

- Startup timing and native runtime verification on macOS and Linux remain P0 work.
