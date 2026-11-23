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

Run in rounds inside one series. The base input count can drift between series (Codex 0.171.0 gave 16199, 16666 and 17185 for identical files), so compare variants only inside one series.

### One-time setup per agent

1. `cd app && npm install` (if needed), then `npm run bench:token:owner -- <agent> hand`. The helper prints the login command and the measure command.
2. Sign in once with the printed login command. Run it yourself in a terminal (in Claude Code: `! <command>`).
   - Codex: `HOME=<bench home> CODEX_HOME=<bench home>/.codex codex login`.
   - Antigravity: `HOME=<bench home> agy`, sign in, then exit.
   - macOS, Antigravity only: `agy` stores the login in the macOS keychain, and a changed `HOME` hides the default keychain ("no keychain found"). Link the keychain folder into the bench home, and remove the link after the run:
     `mkdir -p <bench home>/Library && ln -s ~/Library/Keychains <bench home>/Library/Keychains`
     The entry "antigravity" stays in your keychain. Delete it yourself afterwards.

### Measure

Do 3 rounds. In each round, for each variant in the order `hand`, `seiri`, `all-on`:

1. `npm run bench:token:owner -- <agent> <variant>`. This places the variant. It takes no model call.
2. Run one measurement in the project folder that the helper prints (a new session each time, prompt `Reply with the single word OK.`):
   - Codex: `codex exec --json --skip-git-repo-check "Reply with the single word OK."` with the printed `HOME` and `CODEX_HOME`. Read `usage.input_tokens` and `usage.cached_input_tokens` of the `turn.completed` line.
   - Antigravity: `agy -p "Reply with the single word OK." --output-format json` with the printed `HOME`. Read `usage.input_tokens` (and `usage.cache_read_tokens`) of the JSON. Interactive `agy` also works, but the print mode is what the recorded run used.
3. Note the CLI version (`codex --version`, `agy --version`) and the OS. Neither CLI prints the model in these outputs; note it by hand (`agy models` lists the models).

That gives 9 numbers per agent (3 variants × 3 rounds). Do not send usernames, hostnames, paths, the agent's answers or account data.

### Record and clean up

- The orchestrator writes `bench/results/token-<agent>-<date>.json` (see the [protocol](https://github.com/veqzo/seiri/blob/main/docs/p2-token-benchmark-protocol.md)). Reference run: `token-codex-2026-11-23.json`, `token-antigravity-2026-11-23.json`.
- Delete `.tools/token-owner/` yourself. On macOS also remove the keychain link and the "antigravity" keychain entry.

## Pass

- `seiri` − `hand` = 0 input tokens in every run, unless two `hand` runs differ by the same amount (agent noise; recorded as such).
- `seiri` < `all-on`.

## Open questions

- The usage fields per agent are verified: Codex `turn.completed` and `agy -p --output-format json` (see above). The model is not shown by either CLI.
- Whether a server-side prompt cache changes the input count between runs (protocol open question). Cause of the drift between series: unknown.
