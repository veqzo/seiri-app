import test from "node:test";
import assert from "node:assert/strict";
import {
  parseContextReport,
  profileTokens,
  seiriDelta,
  summarizeVariants,
  withinTolerance,
  memoryFileLeaks,
  parseProfileItems,
} from "./token-benchmark.mjs";

// Trimmed from `claude -p /context` (Claude Code 2.1.322, 2026-11-12).
const report = `## Context Usage

### Estimated usage by category

| Category | Tokens | Percentage |
|----------|--------|------------|
| System prompt | 2k | 1.0% |
| System tools | 9.5k | 4.8% |
| Custom agents | 257 | 0.1% |
| Memory files | 120 | 0.1% |
| Skills | 80 | 0.0% |
| Free space | 151.3k | 75.6% |
| Autocompact buffer | 33k | 16.5% |

### Memory Files

| Type | Path | Tokens |
|------|------|--------|
| User | C:\bench\config\CLAUDE.md | 16 |
| Project | C:\Users\me\.claude\CLAUDE.md | 729 |
`;

const table = (...rows) =>
  "### Estimated usage by category\n" +
  rows.map(([k, v]) => `| ${k} | ${v} | 0% |`).join("\n");

test("parses k suffixes and plain counts", () => {
  const { categories } = parseContextReport(report);
  assert.equal(categories["system prompt"], 2000);
  assert.equal(categories["system tools"], 9500);
  assert.equal(categories["memory files"], 120);
});

test("profile tokens exclude the fixed agent base", () => {
  assert.equal(profileTokens(parseContextReport(report)), 457);
});

test("unparseable or ambiguous reports fail closed", () => {
  assert.throws(() => parseContextReport("nothing here"));
  assert.throws(() => parseContextReport(table(["Skills", 1], ["Skills", 2])));
});

test("TB-2 delta is zero for equal profile categories", () => {
  const a = parseContextReport(report);
  const b = parseContextReport(report.replace("| 2k |", "| 3k |"));
  assert.equal(seiriDelta(a, b), 0);
  const c = parseContextReport(report.replace("| 80 |", "| 90 |"));
  assert.equal(seiriDelta(a, c), 10);
});

test("lean must stay below all-on", () => {
  const lean = parseContextReport(table(["Skills", 10]));
  const allOn = parseContextReport(table(["Skills", 30]));
  assert.equal(summarizeVariants({ lean, allOn }).leanBelowAllOn, true);
  assert.equal(summarizeVariants({ lean: allOn, allOn }).leanBelowAllOn, false);
});

test("P1-AC7 tolerance is +-10 percent", () => {
  assert.equal(withinTolerance(110, 100), true);
  assert.equal(withinTolerance(111, 100), false);
  assert.equal(withinTolerance(90, 100), true);
  assert.throws(() => withinTolerance(10, 0));
});

test("memory files outside the allowed roots are reported as leaks", () => {
  assert.deepEqual(memoryFileLeaks(report, ["C:\bench"]), [
    "C:\Users\me\.claude\CLAUDE.md",
  ]);
  assert.deepEqual(memoryFileLeaks(report, ["C:\bench", "C:\Users\me"]), []);
});

test("profile items count only user-sourced memory, skills and agents", () => {
  const text = [
    "### Custom Agents",
    "| Agent Type | Source | Tokens |",
    "|---|---|---|",
    "| a | User | 27 |",
    "| b | Project | 68 |",
    "### Memory Files",
    "| Type | Path | Tokens |",
    "|---|---|---|",
    "| User | C:/cfg/CLAUDE.md | 16 |",
    "| Project | C:/x/CLAUDE.md | 99 |",
    "### Skills",
    "| Skill | Source | Tokens |",
    "|---|---|---|",
    "| s | User | ~20 |",
    "| t | Built-in | ~480 |",
  ].join(String.fromCharCode(10));
  assert.deepEqual(parseProfileItems(text), {
    memory: 16,
    skills: 20,
    agents: 27,
    total: 63,
  });
});

test("exact item totals decide the Seiri delta when categories round equal", () => {
  const rounded = parseContextReport(table(["Skills", 2100]));
  const hand = { ...rounded, items: { total: 36 } };
  assert.equal(seiriDelta(hand, { ...rounded, items: { total: 36 } }), 0);
  assert.equal(seiriDelta(hand, { ...rounded, items: { total: 40 } }), 4);
});
