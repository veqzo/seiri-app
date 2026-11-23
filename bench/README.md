# Benchmarks

**TL;DR**
- The Windows startup runner measures ten new processes with fresh WebView2 profiles.
- Measurement instrumentation is enabled only in a separate release artifact.
- The JSON report records the first sample, all other samples, median and artifact hashes.
- `npm run bench:token` measures the startup-context tokens of fixture profiles (Claude Code only). For Codex and Antigravity the owner runs [token-owner-run.md](token-owner-run.md).
- Other client benchmarks remain governed by their specifications.

## Startup measurement

Install the native prerequisites in the [app README](../README.md#run-the-foundation). Cargo must be on the process path. Run these commands from the app repository root in a graphical Windows session:

```sh
npm run bench:startup:build
npm run bench:startup
```

The build command first builds the production frontend, then compiles the Cargo `startup-bench` feature into `target/startup-bench/release`. It does not replace the normal release executable.

Only the measurement feature installs the native initialization script and readiness plugin. It uses the normal native configuration, bundled fonts and frontend. The initialization script runs through Tauri's native initialization mechanism; it does not require a weaker CSP or additional IPC capabilities. The Windows measurement executable provides console output for the runner and exits after reporting readiness. Do not distribute it as the application.

The runner measures a conservative duration from immediately before process spawn until the readiness marker arrives. Readiness requires the visible, enabled Appearance controls, loaded local fonts and two rendering frames. A separate Rust-main duration is diagnostic only.

Each sample uses a generated profile under `.tools/startup-profiles`. The runner verifies that this new WebView2 profile was used. It validates the real cleanup path before removing that sample's profile. It never reuses or deletes an existing user profile.

The operating system's file cache is not purged. This is a process-cold, fresh-profile measurement. It includes WebView2 initialization, but it does not represent a power-on start or first installation.

## Startup output

The runner writes `bench/results/startup-windows.json`. The report contains every sample, the first sample as part of that array, median, app version, operating system, architecture, measurement protocol and SHA-256 hashes of the measured binary and dependency lockfiles. It excludes usernames, hostnames and absolute local paths.

A run needs exactly ten valid samples and a median below the PC-1 limit. A missing or duplicate marker, timeout, invalid result or failed process invalidates the run. A value equal to the limit fails. Keep the full JSON when recording results; do not report the median without its sample and protocol context.

The [startup protocol and recorded progress](https://github.com/veqzo/seiri/blob/main/docs/p0-startup-benchmark.md) define the gate. That document is guidance, not a build dependency. Windows evidence cannot complete the cross-platform P0 requirement.

The corrected Windows run on 2026-11-10 passed the local gate with ten valid fresh-profile samples. Its [full JSON report](results/startup-windows.json) records the exact first sample, median, individual values and binary/lockfile hashes. OS caches were not purged. The report is Windows evidence only.

## Startup-context token benchmark

```sh
npm run bench:token
```

The runner places the synthetic fixtures in `bench/fixtures/token/` (`lean`, `all-on`) into an isolated config folder (`.tools/token-bench/config`, set as `CLAUDE_CONFIG_DIR`) and runs `claude -p /context` in an empty project folder. It sums the profile-owned items (user memory files, user skills, custom agents) from the per-item tables and writes `bench/results/token-<date>.json`. The fixed agent base and built-in skills are reported but not counted.

- `/context` runs locally in the isolated folder and needed no login on 2026-11-12. The runner never reads or copies credential files.
- The project folder must not sit under the home directory: Claude loads the `CLAUDE.md` and `.claude/` rules of every parent folder. The runner uses the drive root when the temp folder is under home, and fails the run when any memory file comes from outside the bench folders.
- The `/context` layout is verified for Claude Code 2.1.322 only. The parser fails closed on other layouts.

For every fixture the runner also measures a **Seiri-placed** variant (`lean-seiri`, `all-on-seiri`): `cargo run -p seiri-core --example place_fixture` activates the same files through the normal activation path into the isolated config folder. The report records `seiri_delta` (profile tokens, Seiri-placed minus hand-placed) and `categories_equal`. The core test `startup_equivalence` additionally requires a byte-identical file tree for both fixtures.

Not covered: a session started inside the app terminal (P5-AC2 and the terminal variant of TB-2) and settings or MCP activation, which are not implemented yet. The comparison with the in-app estimate is in the core unit tests.

## Other benchmarks

The [token benchmark design](https://github.com/veqzo/seiri/blob/main/TOKEN_BUDGET.md#benchmark-design) uses isolated agent configuration and never the user's own agent configuration. The remaining client targets are in [PERFORMANCE.md](https://github.com/veqzo/seiri/blob/main/PERFORMANCE.md).

## Open questions

- Verify equivalent profile isolation and startup measurements on macOS and Linux.
- Remote CI results remain separate from the recorded local Windows measurement.
