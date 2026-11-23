import { spawn } from "node:child_process";
import { copyFile, mkdir, mkdtemp, readdir, rm } from "node:fs/promises";
import { homedir, tmpdir } from "node:os";
import { dirname, join, parse } from "node:path";
import { fileURLToPath } from "node:url";
import { ownedPaths, placementMap, validateArgs } from "./token-owner-setup-lib.mjs";

if (process.platform === "win32") {
  throw new Error("Windows is not supported. See bench/token-owner-run.md and run on macOS or Linux.");
}
const { agent, variant } = validateArgs(process.argv.slice(2));
const root = fileURLToPath(new URL("../", import.meta.url));
const home = join(root, ".tools", "token-owner", agent, "home");
const fixture = join(root, "bench", "fixtures", "token", variant === "all-on" ? "all-on" : "lean");
const names = (await readdir(join(fixture, "skills"), { withFileTypes: true }))
  .filter((entry) => entry.isDirectory()).map((entry) => entry.name).sort();
const placements = placementMap(agent, variant, names);
await mkdir(home, { recursive: true });
for (const path of ownedPaths(agent)) await rm(join(home, path), { recursive: true, force: true });
if (variant === "hand") {
  for (const { source, destination } of placements) {
    const target = join(home, destination);
    await mkdir(dirname(target), { recursive: true });
    await copyFile(join(fixture, source), target);
  }
} else {
  const seiri = await mkdtemp(join(tmpdir(), "seiri-token-owner-root-"));
  try {
    await new Promise((resolve, reject) => {
      const child = spawn("cargo", ["run", "--quiet", "--locked", "-p", "seiri-core", "--example", "place_agent_fixture", "--", agent, fixture, seiri, home], { cwd: root, stdio: "inherit" });
      child.on("error", reject);
      child.on("close", (code) => code === 0 ? resolve() : reject(new Error(`place_agent_fixture exited ${code}`)));
    });
  } finally {
    await rm(seiri, { recursive: true, force: true });
  }
}
const projectBase = tmpdir().toLowerCase().startsWith(homedir().toLowerCase()) ? parse(tmpdir()).root : tmpdir();
const project = join(projectBase, "seiri-token-owner-project");
await mkdir(project, { recursive: true });
const quote = (value) => `'${value.replaceAll("'", "'\\''")}'`;
const env = `HOME=${quote(home)}${agent === "codex" ? ` CODEX_HOME=${quote(join(home, ".codex"))}` : ""}`;
console.log(`Agent: ${agent}\nVariant: ${variant}\nFiles placed:`);
for (const { destination } of placements) console.log(`  ${destination}`);
console.log(`One-time login: ${env} ${agent === "codex" ? "codex login" : "agy"}`);
console.log(`Measure: cd ${quote(project)} && ${env} ${agent === "codex" ? 'codex exec --json --skip-git-repo-check "Reply with the single word OK."' : "agy"}`);
