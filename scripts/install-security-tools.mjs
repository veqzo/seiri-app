import { readFile } from "node:fs/promises";
import { spawnSync } from "node:child_process";

const tools = JSON.parse(
  await readFile(new URL("../security/tools.json", import.meta.url)),
);
for (const [tool, version] of Object.entries(tools)) {
  if (
    !["cargo-audit", "cargo-deny"].includes(tool) ||
    !/^\d+\.\d+\.\d+$/.test(version)
  )
    throw new Error("Unexpected security tool pin");
  const installed = spawnSync("cargo", [tool.slice(6), "--version"], {
    encoding: "utf8",
    windowsHide: true,
  });
  if (installed.status === 0 && installed.stdout.trim().endsWith(` ${version}`))
    continue;
  const result = spawnSync(
    "cargo",
    ["install", tool, "--version", version, "--locked"],
    { stdio: "inherit", windowsHide: true },
  );
  if (result.error || result.status !== 0)
    throw new Error(`Failed to install ${tool} ${version}`);
}
console.log("Pinned Rust security tools are installed.");
