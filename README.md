# seiri-app

**Status: pre-alpha, planning.** There is no code yet.

Desktop app of [Seiri](https://github.com/veqzo/seiri). It manages the skills, MCP servers and instruction files of Claude Code, Codex and Antigravity as profiles. It shows the token cost of each profile, runs Doctor and syncs with end-to-end encryption.

Stack: Tauri 2, Rust, React + TypeScript, Tailwind, shadcn/ui, xterm.js, CodeMirror 6, SQLite/FTS5.

| Folder | Content |
|---|---|
| [apps/desktop](apps/desktop/) | Tauri shell and React UI |
| [crates/core](crates/core/) | Rust core: adapters, library, profiles, Doctor, PTY, index, sync client |
| [crates/brain-mcp](crates/brain-mcp/) | Optional Brain-MCP server |
| [bench](bench/) | Token and performance benchmarks |

Specs, roadmap and decisions: [veqzo/seiri](https://github.com/veqzo/seiri). Security: [SECURITY.md](SECURITY.md). License: [AGPL-3.0](LICENSE).
