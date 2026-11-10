# seiri-app

Desktop app of Seiri: Tauri 2, Rust core, React + TypeScript, Tailwind, shadcn/ui, xterm.js, CodeMirror 6, SQLite/FTS5. Status: pre-alpha, no code yet.

## Specs

Specs live in the meta repo one folder up (`../`). Read only what the task needs:

| Task | Read |
|---|---|
| Phase work | ../ROADMAP.md (that phase) |
| Adapters, profiles, library | ../AGENT_ADAPTERS.md, ../docs/adapters/<agent>.md, ../DATA_MODEL.md |
| Token meter, benchmark | ../TOKEN_BUDGET.md |
| Sync client, crypto | ../CRYPTO.md, ../API.md, ../spec/openapi.yaml |
| UI | ../DESIGN.md (binding), ../design/design-tokens.json |
| Tests, performance | ../TESTING.md, ../PERFORMANCE.md |

## Layout

- `apps/desktop/`: Tauri shell and React UI.
- `crates/core/`: adapters, library, profiles, Doctor, PTY, SQLite index, sync client.
- `crates/brain-mcp/`: optional Brain-MCP server (P9).
- `bench/`: token and performance benchmarks.

## Rules

- No model calls. Inject nothing into agent context.
- Start agents only as official CLIs in a PTY. Never read or change agent logins, tokens or credential files.
- Adapters keep unknown fields and write atomically after a backup.
- Crypto only with the crates named in ../CRYPTO.md. No own crypto.
- Change the spec in the meta repo before or with the code.
- Checks: `cargo test`, `cargo clippy -- -D warnings`, `cargo deny check`, `pnpm lint`, `pnpm test`.
- Agents: `seiri-explorer`, `seiri-test-runner`, `seiri-implementer`, `seiri-reviewer`. Claude Code reads them from `.claude/agents/` (source of truth), Codex from `.codex/agents/` (generated with `python ../scripts/sync_agents_to_codex.py .`). Crypto, auth and adapter writes stay in the main session.
