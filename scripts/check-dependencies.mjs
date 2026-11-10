import { readFile, readdir } from "node:fs/promises";
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import {
  checkActions,
  checkPackageNames,
  npmPackageNames,
} from "./dependency-policy.mjs";

const root = fileURLToPath(new URL("../", import.meta.url));
const json = async (path) =>
  JSON.parse(
    await readFile(new URL(path, new URL("../", import.meta.url)), "utf8"),
  );
const cargo = spawnSync(
  "cargo",
  ["metadata", "--locked", "--all-features", "--format-version", "1"],
  {
    cwd: root,
    encoding: "utf8",
    windowsHide: true,
    maxBuffer: 16 * 1024 * 1024,
  },
);
if (cargo.error || cargo.status !== 0)
  throw new Error(cargo.error?.message || cargo.stderr);
const packages = [
  ...npmPackageNames(await json("package-lock.json")),
  ...JSON.parse(cargo.stdout).packages.map((pkg) => ({
    ecosystem: "cargo",
    name: pkg.name,
  })),
];
const findings = checkPackageNames(
  packages,
  await json("security/approved-package-names.json"),
  await json("security/model-sdk-policy.json"),
);
for (const file of await readdir(
  new URL("../.github/workflows/", import.meta.url),
)) {
  if (/\.ya?ml$/.test(file))
    findings.push(
      ...checkActions(
        await readFile(
          new URL(`../.github/workflows/${file}`, import.meta.url),
          "utf8",
        ),
      ).map((message) => `${file}: ${message}`),
    );
}
if (findings.length) throw new Error(findings.join("\n"));
console.log(
  `Dependency policy passed (${packages.length} resolved package records); actions use immutable refs.`,
);
