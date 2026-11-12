// Runs `claude -p /context` against fixture profiles in an isolated config dir.
// One-time login: CLAUDE_CONFIG_DIR=.tools/token-bench/config claude  (then /login).
// This script never reads, copies or deletes credential files.
import { spawn } from "node:child_process";
import { cp, mkdir, mkdtemp, rm, writeFile } from "node:fs/promises";
import { homedir, tmpdir } from "node:os";
import { join, parse, relative } from "node:path";
import { fileURLToPath } from "node:url";
import {
  memoryFileLeaks,
  parseContextReport,
  parseProfileItems,
  seiriDelta,
} from "./token-benchmark.mjs";

const root = fileURLToPath(new URL("../", import.meta.url));
const benchRoot = join(root, ".tools", "token-bench");
const configDir = join(benchRoot, "config");
const owned = ["CLAUDE.md", "skills", "agents"];
const variants = ["lean", "all-on"];

function run(args, cwd) {
  return new Promise((resolve, reject) => {
    const child = spawn("claude", args, {
      cwd,
      env: { ...process.env, CLAUDE_CONFIG_DIR: configDir },
      stdio: ["ignore", "pipe", "pipe"],
    });
    let out = "";
    const timer = setTimeout(() => child.kill(), 120_000);
    child.stdout.on("data", (d) => (out += d));
    child.stderr.on("data", (d) => (out += d));
    child.on("error", reject);
    child.on("close", (code) => {
      clearTimeout(timer);
      code === 0 ? resolve(out) : reject(new Error(`claude exited ${code}`));
    });
  });
}

function cargoPlace(fixture, seiriRoot) {
  return new Promise((resolve, reject) => {
    const child = spawn(
      "cargo",
      [
        "run",
        "--quiet",
        "--locked",
        "-p",
        "seiri-core",
        "--example",
        "place_fixture",
        "--",
        fixture,
        seiriRoot,
        configDir,
      ],
      { cwd: root, stdio: ["ignore", "inherit", "inherit"] },
    );
    child.on("error", reject);
    child.on("close", (code) =>
      code === 0
        ? resolve()
        : reject(new Error(`place_fixture exited ${code}`)),
    );
  });
}

async function clearOwned() {
  for (const name of owned)
    await rm(join(configDir, name), { recursive: true, force: true });
}

// The same files, activated through Seiri's own activation path (P1-AC8).
async function placeBySeiri(variant) {
  await clearOwned();
  const seiriRoot = await mkdtemp(join(tmpdir(), "seiri-token-bench-root-"));
  try {
    await cargoPlace(
      join(root, "bench", "fixtures", "token", variant),
      seiriRoot,
    );
  } finally {
    await rm(seiriRoot, { recursive: true, force: true });
  }
}

async function place(variant) {
  await clearOwned();
  await cp(join(root, "bench", "fixtures", "token", variant), configDir, {
    recursive: true,
  });
}

await mkdir(configDir, { recursive: true });
// Claude loads CLAUDE.md and .claude/ rules of every ancestor directory, so the
// project must not live under the home directory (Windows temp does).
const projectBase = tmpdir().toLowerCase().startsWith(homedir().toLowerCase())
  ? parse(tmpdir()).root
  : tmpdir();
const project = await mkdtemp(join(projectBase, "seiri-token-bench-"));
const results = {};
try {
  const version = (await run(["--version"], project)).trim();
  const placements = [
    ...variants.map((v) => [v, () => place(v)]),
    ...variants.map((v) => [`${v}-seiri`, () => placeBySeiri(v)]),
  ];
  for (const [variant, placeVariant] of placements) {
    await placeVariant();
    const text = await run(["-p", "/context"], project);
    if (/not logged in|\/login/i.test(text))
      throw new Error(
        "Not logged in. Log in once with CLAUDE_CONFIG_DIR=" +
          relative(root, configDir) +
          " (not your real config).",
      );
    let report;
    try {
      report = parseContextReport(text);
    } catch (error) {
      throw new Error(
        `${error.message}. First line: ${text.split("\n")[0].slice(0, 120)}`,
      );
    }
    const leaks = memoryFileLeaks(text, [configDir, project]);
    if (leaks.length > 0)
      throw new Error(
        `Isolation failed: ${leaks.length} memory file(s) outside the bench roots`,
      );
    results[variant] = {
      ...report,
      items: parseProfileItems(text),
      profile_tokens: parseProfileItems(text).total,
    };
  }
  const date = new Date().toISOString();
  const out = join(root, "bench", "results", `token-${date.slice(0, 10)}.json`);
  await writeFile(
    out,
    JSON.stringify(
      {
        protocol: "seiri-token-v1",
        measured_at: date,
        agent: "claude-code",
        agent_version: version,
        variants: results,
        seiri_delta: Object.fromEntries(
          variants.map((v) => [
            v,
            seiriDelta(results[v], results[`${v}-seiri`]),
          ]),
        ),
        categories_equal: Object.fromEntries(
          variants.map((v) => [
            v,
            JSON.stringify(results[v].categories) ===
              JSON.stringify(results[`${v}-seiri`].categories),
          ]),
        ),
        lean_below_all_on:
          results.lean.profile_tokens < results["all-on"].profile_tokens,
      },
      null,
      2,
    ) + "\n",
  );
  console.log(`Wrote ${relative(root, out)}`);
} finally {
  await rm(project, { recursive: true, force: true });
}
