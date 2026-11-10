# crates/core

Rust core of the app. Planned modules (see [ARCHITECTURE.md](https://github.com/veqzo/seiri/blob/main/ARCHITECTURE.md)):

| Module | Purpose | Phase |
|---|---|---|
| adapters | Read and write agent config files under the adapter contract | P1, P2 |
| library, profiles | Neutral item store and profile activation | P1 |
| backup | Backup before every write, undo | P1 |
| tokens | Token estimate per profile | P1 |
| doctor | Checks and findings | P1 |
| index | SQLite/FTS5 index of files | P1, P8 |
| pty | Official CLIs in a PTY | P5 |
| sync, crypto | Sync client and E2E crypto | P4 |
