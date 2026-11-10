@AGENTS.md

## Claude Code only

- Agent models: `seiri-explorer` and `seiri-test-runner` run on Haiku; `seiri-implementer` and `seiri-reviewer` on Sonnet (../docs/adr/0009-model-routing-subagents.md).
- In this repo use the `seiri-` agents instead of the built-in `Explore`, `tdd-guide` and `code-reviewer`.
- After a change in `.claude/agents/`, run `python ../scripts/sync_agents_to_codex.py .`.
