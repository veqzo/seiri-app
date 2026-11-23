# Token benchmark: owner run for Codex and Antigravity

**TL;DR**
- Step 2 of the [P2 token benchmark protocol](https://github.com/veqzo/seiri/blob/main/docs/p2-token-benchmark-protocol.md): a signed-in, fixed-prompt measurement that only the owner runs.
- `npm run bench:token:owner -- <agent> <variant>` prepares an isolated bench home and an empty project folder. It never starts an agent and never calls a model.
- Run on macOS or Linux: `HOME` moves the config home of both CLIs. The helper refuses Windows, because `agy` has no home override there.
- Send the numbers to the orchestrator, which writes `bench/results/token-<agent>-<date>.json`.

## Variants

| Protocol variant | Helper variant | Content |
|---|---|---|
| (a) hand | `hand` | `lean` fixture, copied by plain file copy |
| (b) seiri, (c) lean | `seiri` | `lean` fixture, activated through Seiri's activation code |
| (d) all-on | `all-on` | `all-on` fixture without `agents/`, activated through Seiri |

Codex and Antigravity profiles cannot contain subagents yet ([ADR 0031](https://github.com/veqzo/seiri/blob/main/docs/adr/0031-codex-adapter-contract.md), ADR 0036), so `all-on` leaves out `agents/`. The `seiri` placement serves as (b) and (c), so one run covers both.

## What the helper writes

- Bench home: `.tools/token-owner/<agent>/home` (git-ignored). It is used again for every variant, so you sign in only once.
- Before each placement it removes only the fixture paths it owns: Codex `.codex/AGENTS.md` and `.agents/skills/`; Antigravity `.gemini/config/AGENTS.md` and `.gemini/config/skills/`. It never reads, copies or removes any other file in the bench home, so a login there stays.
- A Seiri placement uses a new temporary Seiri root and removes it afterwards. It uses an in-memory backup key, so nothing goes to the OS keychain.
- Project folder: an empty folder in the system temp folder, outside the home folder and outside any git repo, so no other `AGENTS.md` is loaded.
- The helper prints the exact command for the next step.

## Run

Once per agent, sign in inside the bench home. Use the command that the helper prints (`HOME=<bench home> CODEX_HOME=<bench home>/.codex codex login`, or `HOME=<bench home> agy`). Your real `~/.codex` and `~/.gemini` stay untouched. Delete `.tools/token-owner/` yourself after the run.

For each helper variant (`hand`, `seiri`, `all-on`) and each agent:

1. `npm run bench:token:owner -- codex hand` (or `antigravity`, and the other variants).
2. Run the printed command 3 times. Each run is a new session with the prompt `Reply with the single word OK.`
   - Codex: `codex exec --json --skip-git-repo-check "Reply with the single word OK."` in the project folder. Read `usage.input_tokens` (and `cached_input_tokens`) from the `turn.completed` line. `TO VERIFY`: the event name and the fields in the installed version.
   - Antigravity: start `agy` in the project folder, send the prompt, and read the input tokens of the first turn. `TO VERIFY`: the usage view of the installed version (`agy --help` can show a non-interactive mode with usage output).
3. Note the CLI version (`codex --version`, `agy --version`), the model and the OS.

Send: agent, version, model, OS, and the 9 numbers per agent (3 variants × 3 runs). Do not send usernames, hostnames, paths, the agent's answers or account data.

## Pass

- `seiri` − `hand` = 0 input tokens in every run, unless two `hand` runs differ by the same amount (agent noise; recorded as such).
- `seiri` < `all-on`.

## Open questions

- The usage fields per agent (`TO VERIFY` above).
- Whether a server-side prompt cache changes the input count between runs (protocol open question).
