# apps/desktop

Tauri 2 shell and React + TypeScript UI (Tailwind, shadcn/ui, xterm.js, CodeMirror 6). Created in P0 ([ROADMAP.md](https://github.com/veqzo/seiri/blob/main/ROADMAP.md)).

- The UI follows [DESIGN.md](https://github.com/veqzo/seiri/blob/main/DESIGN.md) and the design tokens in the meta repo.
- Strict CSP and minimal Tauri permissions from day one.
- The UI calls the Rust core only through typed Tauri commands.
