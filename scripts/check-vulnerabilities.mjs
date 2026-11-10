import { spawnSync } from "node:child_process";
import { readFile } from "node:fs/promises";
import { fileURLToPath } from "node:url";
import { checkReviewedWarnings } from "./dependency-policy.mjs";

const root = fileURLToPath(new URL("../", import.meta.url));
const tools = JSON.parse(
  await readFile(new URL("../security/tools.json", import.meta.url)),
);
function capture(command, args) {
  const result = spawnSync(command, args, {
    cwd: root,
    encoding: "utf8",
    windowsHide: true,
    maxBuffer: 16 * 1024 * 1024,
  });
  if (result.error) throw result.error;
  return result;
}
for (const [tool, version] of Object.entries(tools)) {
  const result = spawnSync("cargo", [tool.replace("cargo-", ""), "--version"], {
    cwd: root,
    encoding: "utf8",
    windowsHide: true,
  });
  if (result.status !== 0 || !result.stdout.trim().endsWith(` ${version}`))
    throw new Error(`Install ${tool} ${version} with cargo install --locked`);
}
const audited = capture("cargo", ["audit", "--file", "Cargo.lock", "--json"]);
const audit = JSON.parse(audited.stdout);
if (
  audited.status !== 0 ||
  !Array.isArray(audit.vulnerabilities?.list) ||
  audit.vulnerabilities.list.length
)
  throw new Error(
    `cargo-audit rejected the lockfile: ${audited.stderr}\n${JSON.stringify(audit.vulnerabilities)}`,
  );
const reviewed = JSON.parse(
  await readFile(
    new URL("../security/reviewed-rust-warnings.json", import.meta.url),
  ),
);
const warnings = audit.warnings || {};
const findings = checkReviewedWarnings(
  warnings,
  reviewed,
  new Date().toISOString().slice(0, 10),
);
for (const [kind, entries] of Object.entries(warnings))
  for (const entry of entries)
    console.log(
      `Rust informational ${kind}: ${entry.advisory.id} ${entry.package.name}@${entry.package.version}`,
    );
if (findings.length) throw new Error(findings.join("\n"));
console.log(
  "cargo-audit: 0 vulnerability-category hits; informational warnings require exact, unexpired reviews.",
);
const denied = capture("cargo", [
  "deny",
  "--locked",
  "--format",
  "json",
  "check",
]);
const diagnostics = (denied.stdout + "\n" + denied.stderr)
  .split("\n")
  .flatMap((line) => {
    try {
      return [JSON.parse(line)];
    } catch {
      return [];
    }
  });
const summary = diagnostics.find((item) => item.type === "summary");
if (
  denied.status !== 0 ||
  !summary ||
  Object.values(summary.fields).some((value) => value.errors)
) {
  const errors = diagnostics
    .filter((item) => item.fields?.severity === "error")
    .map((item) => item.fields.message);
  throw new Error(
    `cargo-deny failed: ${errors.join("; ") || denied.stderr.slice(-2000)}`,
  );
}
console.log(
  `cargo-deny passed: ${Object.entries(summary.fields)
    .map(([check, value]) => `${check} (${value.warnings} warnings)`)
    .join(", ")}.`,
);
// npm.cmd needs the command shell on Windows. Node invokes the installed npm CLI directly.
const npmCli = process.env.npm_execpath;
if (!npmCli)
  throw new Error("Run this script through npm run check:vulnerabilities");
const npmResult = capture(process.execPath, [
  npmCli,
  "audit",
  "--json",
  "--audit-level=moderate",
  "--include=dev",
  "--include=optional",
  "--include=peer",
]);
const npm = JSON.parse(npmResult.stdout);
const counts = npm.metadata?.vulnerabilities;
if (
  npmResult.status !== 0 ||
  npm.error ||
  !counts ||
  ["moderate", "high", "critical"].some((level) => counts[level] !== 0)
)
  throw new Error(
    `npm audit gate failed: ${npmResult.stderr}\n${JSON.stringify(npm)}`,
  );
console.log(
  `npm audit: 0 moderate/high/critical; ${counts.low} low package entries remain.`,
);
const low = new Set(
  Object.values(npm.vulnerabilities || {}).flatMap((pkg) =>
    pkg.via
      .filter((item) => typeof item === "object")
      .map((item) => `${item.url}: ${item.title}`),
  ),
);
for (const finding of low) console.log(`Tracked low npm finding: ${finding}`);
