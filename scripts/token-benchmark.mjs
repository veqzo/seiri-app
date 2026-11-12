// Pure helpers of the startup-context token benchmark (TOKEN_BUDGET.md, TB-2).
// The report format of the agent's /context command is TO VERIFY per agent
// version; the parser reads the "Estimated usage by category" table and fails closed.

export const tolerance = 0.1;

export function parseContextReport(text) {
  const lines = text.split(/\r?\n/);
  const start = lines.findIndex((l) =>
    /^#+\s*Estimated usage by category/i.test(l),
  );
  if (start < 0) throw new Error("No category table found in context report");
  const categories = {};
  for (const line of lines.slice(start + 1)) {
    if (/^#/.test(line)) break;
    const match = line.match(
      /^\|\s*([A-Za-z][^|]*?)\s*\|\s*~?([\d.]+)\s*(k?)\s*\|/i,
    );
    if (!match) continue;
    const label = match[1].toLowerCase();
    const value = Math.round(Number(match[2]) * (match[3] ? 1000 : 1));
    if (!Number.isFinite(value) || value < 0)
      throw new Error(`Invalid token count for "${label}"`);
    if (label in categories)
      throw new Error(`Duplicate category "${label}" in context report`);
    categories[label] = value;
  }
  if (Object.keys(categories).length === 0)
    throw new Error("No token categories found in context report");
  return { categories };
}

// Memory files the agent loaded from outside the allowed roots mean the
// isolation failed (for example the maintainer's own ~/.claude rules).
export function memoryFileLeaks(text, allowedRoots) {
  const lines = text.split(/\r?\n/);
  const start = lines.findIndex((l) => /^#+\s*Memory Files/i.test(l));
  if (start < 0) return [];
  const norm = (p) => p.replaceAll("\\", "/").toLowerCase();
  const roots = allowedRoots.map(norm);
  const leaks = [];
  for (const line of lines.slice(start + 1)) {
    if (/^#/.test(line)) break;
    const match = line.match(
      /^\|\s*(?:User|Project|Local|Managed)\s*\|\s*([^|]+?)\s*\|/i,
    );
    if (match && !roots.some((r) => norm(match[1]).startsWith(r)))
      leaks.push(match[1]);
  }
  return leaks;
}

// Categories that the agent loads regardless of Seiri (TOKEN_BUDGET.md):
// the fixed base is reported but never part of the profile estimate.
const fixedBase = new Set([
  "system prompt",
  "system tools",
  "messages",
  "free space",
  "autocompact buffer",
]);

export function profileTokens(report) {
  // Exact per-item totals win over the rounded category table when present.
  if (report.items) return report.items.total;
  return Object.entries(report.categories)
    .filter(([label]) => !fixedBase.has(label))
    .reduce((sum, [, value]) => sum + value, 0);
}

export function withinTolerance(estimate, measured, limit = tolerance) {
  if (!Number.isFinite(estimate) || !Number.isFinite(measured) || measured <= 0)
    throw new Error("Estimate and a positive measurement are required");
  return Math.abs(estimate - measured) / measured <= limit;
}

// TB-2 / P1-AC8: delta between a Seiri-placed and a hand-placed profile.
export function seiriDelta(handPlaced, seiriPlaced) {
  return profileTokens(seiriPlaced) - profileTokens(handPlaced);
}

export function summarizeVariants({ lean, allOn }) {
  const leanTokens = profileTokens(lean);
  const allOnTokens = profileTokens(allOn);
  return { leanTokens, allOnTokens, leanBelowAllOn: leanTokens < allOnTokens };
}

// Exact per-item tokens of the profile-owned files: user-level memory files,
// user skills and custom agents. Built-in skills and project files are excluded.
export function parseProfileItems(text) {
  const lines = text.split(/\r?\n/);
  const sums = { memory: 0, skills: 0, agents: 0 };
  let section;
  for (const line of lines) {
    const heading = line.match(/^#+\s*(Memory Files|Skills|Custom Agents)/i);
    if (heading) {
      section = {
        "memory files": "memory",
        skills: "skills",
        "custom agents": "agents",
      }[heading[1].toLowerCase()];
      continue;
    }
    if (/^#/.test(line)) section = undefined;
    if (!section) continue;
    const cells = line
      .split("|")
      .slice(1, -1)
      .map((c) => c.trim());
    if (cells.length < 3) continue;
    const owned =
      section === "agents"
        ? cells[1] === "User"
        : cells[section === "memory" ? 0 : 1] === "User";
    const tokens = Number(cells[2].replace(/^~/, ""));
    if (owned && Number.isFinite(tokens)) sums[section] += tokens;
  }
  return { ...sums, total: sums.memory + sums.skills + sums.agents };
}
