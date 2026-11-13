import test from "node:test";
import assert from "node:assert/strict";
import {
  buildEntries,
  filterGroups,
  splitMatch,
} from "../apps/desktop/src/lib/command-palette.ts";

const source = {
  actions: ["doctor", "new-profile", "rescan-library"],
  profiles: ["backend", "docs", "ops", "web", "ktor-api"].map((name) => ({
    name,
    skills: 1,
    agents: 0,
    mcp: 2,
  })),
  library: [
    ...["a", "b", "c", "d", "e"].map((name) => ({ kind: "skill", name: `skill-${name}`, bytes: 1200 })),
    { kind: "agent", name: "reviewer", bytes: 10 },
    { kind: "mcp", name: "github", bytes: 5 },
    { kind: "command", name: "deploy", bytes: 5 },
    { kind: "instructions", name: "CLAUDE", bytes: 5 },
  ],
};

test("groups follow the fixed order and cap at four without a query", () => {
  const groups = filterGroups(buildEntries(source), "");
  assert.deepEqual(groups.map((group) => group.id), ["actions", "profiles", "skills", "agents", "mcp"]);
  assert.equal(groups[1].entries.length, 4);
  assert.equal(groups[2].entries.length, 4);
});

test("a query shows every match, ignores case and drops empty groups", () => {
  const groups = filterGroups(buildEntries(source), "SKILL-");
  assert.deepEqual(groups.map((group) => group.id), ["skills"]);
  assert.equal(groups[0].entries.length, 5);
  assert.deepEqual(filterGroups(buildEntries(source), "zzz"), []);
});

test("commands and instructions are not palette entries, MCP rows have no hint", () => {
  const entries = buildEntries(source);
  assert.equal(entries.some((entry) => entry.label === "deploy" || entry.label === "CLAUDE"), false);
  assert.equal(entries.find((entry) => entry.label === "github").hint, undefined);
});

test("splitMatch marks the first occurrence and keeps markup as text", () => {
  assert.deepEqual(splitMatch("ktor-api", "TOR"), [
    { text: "k", match: false },
    { text: "tor", match: true },
    { text: "-api", match: false },
  ]);
  assert.deepEqual(splitMatch("<b>x</b>", "<b>"), [
    { text: "<b>", match: true },
    { text: "x</b>", match: false },
  ]);
  assert.deepEqual(splitMatch("docs", ""), [{ text: "docs", match: false }]);
});
