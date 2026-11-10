# apps/desktop

**TL;DR**
- Desktop entry point: frontend in `src/`, native shell in `src-tauri/`.
- shadcn component aliases are configured in `components.json`.
- Status, run commands and prerequisites are in the [app README](../../README.md).

- The UI follows [DESIGN.md](https://github.com/veqzo/seiri/blob/main/DESIGN.md). The build uses the local token snapshot in `design/design-tokens.json` at the app root.
- Strict CSP and minimal Tauri permissions from day one.
- The foundation exposes no Tauri commands. Later core access must use typed commands with explicit permissions.

## Open questions

- Custom title bar controls remain outside the first foundation slice.
