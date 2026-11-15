# Codex offline prompt equivalence

**TL;DR**
- `python3 scripts/codex-prompt-equivalence.py` compares the official Codex CLI's offline rendered prompt for synthetic hand-placed and Seiri-placed fixtures.
- It uses a fresh temporary home and project, a PTY, and an in-memory fixture vault; no login or model call is needed.
- This checks prompt equality for one instruction and one skill. It does not measure tokens or satisfy P2-AC3.

The probe needs `codex`, Cargo, and Python 3 on a Unix host. It applies the profile through the real Codex activation path, using the same paths for both variants. The comparison excludes only per-run top-level item IDs and metadata creation timestamps, which change even between identical runs. It verifies that both synthetic markers occur in the rendered prompt and never prints prompt contents. A changed CLI output format or any other difference fails the check.

Run the comparison tests with `python3 scripts/codex-prompt-equivalence-test.py`. A passing offline probe does not establish lean-versus-all-on token counts, MCP schema costs, or Antigravity behavior; the numeric agent benchmark remains required by [TOKEN_BUDGET.md](../../TOKEN_BUDGET.md#benchmark-design).

## Open questions

- Does Codex offer a stable, offline numeric context report suitable for the required benchmark?
