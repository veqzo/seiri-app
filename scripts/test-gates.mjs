import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import { checkActions } from "./dependency-policy.mjs";

const root = fileURLToPath(new URL("../", import.meta.url));
const fixture = (relative) =>
  fileURLToPath(new URL(`../security/fixtures/${relative}`, import.meta.url));
function rejected(command, args, cwd = root, expectedStatus = 1) {
  const result = spawnSync(command, args, {
    cwd,
    encoding: "utf8",
    windowsHide: true,
    maxBuffer: 8 * 1024 * 1024,
  });
  if (result.error) throw result.error;
  assert.equal(
    result.status,
    expectedStatus,
    `${command} must reject the fixture with its findings exit code; ${result.stderr}`,
  );
  return result;
}
const audit = JSON.parse(
  rejected("cargo", [
    "audit",
    "--no-fetch",
    "--file",
    fixture("rust-vulnerable/Cargo.lock"),
    "--json",
  ]).stdout,
);
assert.ok(
  audit.vulnerabilities.list.some(
    (item) =>
      item.advisory.id === "RUSTSEC-2020-0071" && item.package.name === "time",
  ),
);
const deny = rejected(
  "cargo",
  [
    "deny",
    "--format",
    "json",
    "--manifest-path",
    fixture("rust-model-sdk/Cargo.toml"),
    "--locked",
    "--config",
    `${root}/deny.toml`,
    "check",
    "bans",
  ],
  root,
  2,
);
const diagnostics = (deny.stdout + "\n" + deny.stderr)
  .split("\n")
  .filter((line) => line.trim())
  .map((line) => JSON.parse(line));
assert.ok(
  diagnostics.some(
    (item) =>
      item.type === "diagnostic" &&
      item.fields.code === "banned" &&
      item.fields.graphs?.some((graph) => graph.Krate?.name === "async-openai"),
  ),
);
if (!process.env.npm_execpath)
  throw new Error("Run through npm run test:gates");
const npm = JSON.parse(
  rejected(
    process.execPath,
    [process.env.npm_execpath, "audit", "--json", "--audit-level=moderate"],
    fixture("npm-vulnerable"),
  ).stdout,
);
assert.ok(
  npm.vulnerabilities.lodash &&
    ["moderate", "high", "critical"].includes(
      npm.vulnerabilities.lodash.severity,
    ),
);
assert.match(
  checkActions(await readFile(fixture("unpinned-action.yml"), "utf8"))[0],
  /Unpinned action/,
);
console.log(
  "Real scanners reject the vulnerable Rust/npm lockfiles and model SDK fixture; mutable actions are rejected.",
);
