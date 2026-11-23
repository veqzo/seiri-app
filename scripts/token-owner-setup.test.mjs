import test from "node:test";
import assert from "node:assert/strict";
import { join } from "node:path";
import { ownedPaths, placementMap, validateArgs } from "./token-owner-setup-lib.mjs";

test("validates agent and variant", () => {
  assert.deepEqual(validateArgs(["codex", "hand"]), { agent: "codex", variant: "hand" });
  for (const args of [[], ["other", "hand"], ["codex", "lean"], ["codex", "hand", "extra"]]) assert.throws(() => validateArgs(args));
});
test("maps owned paths and fixture files for both agents and all variants", () => {
  for (const [agent, config, skills] of [["codex", ".codex", join(".agents", "skills")], ["antigravity", join(".gemini", "config"), join(".gemini", "config", "skills")]]) {
    assert.deepEqual(ownedPaths(agent), [join(config, "AGENTS.md"), skills]);
    for (const variant of ["hand", "seiri", "all-on"]) assert.deepEqual(placementMap(agent, variant, ["one"]), [
      { source: "CLAUDE.md", destination: join(config, "AGENTS.md") },
      { source: join("skills", "one", "SKILL.md"), destination: join(skills, "one", "SKILL.md") },
    ]);
  }
  assert.throws(() => ownedPaths("other"));
});
