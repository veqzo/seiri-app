import { join } from "node:path";

export function validateArgs(args) {
  if (args.length !== 2 || !["codex", "antigravity"].includes(args[0]) ||
      !["hand", "seiri", "all-on"].includes(args[1])) {
    throw new Error("Usage: npm run bench:token:owner -- <codex|antigravity> <hand|seiri|all-on>");
  }
  return { agent: args[0], variant: args[1] };
}

export function ownedPaths(agent) {
  if (agent === "codex") return [join(".codex", "AGENTS.md"), join(".agents", "skills")];
  if (agent === "antigravity") return [join(".gemini", "config", "AGENTS.md"), join(".gemini", "config", "skills")];
  throw new Error("Unknown agent");
}

export function placementMap(agent, variant, skills) {
  validateArgs([agent, variant]);
  const [instructions, skillsRoot] = ownedPaths(agent);
  return [
    { source: "CLAUDE.md", destination: instructions },
    ...skills.map((name) => ({ source: join("skills", name, "SKILL.md"), destination: join(skillsRoot, name, "SKILL.md") })),
  ];
}
