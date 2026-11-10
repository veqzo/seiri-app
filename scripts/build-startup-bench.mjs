import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("../", import.meta.url));
if (!process.env.npm_execpath)
  throw new Error("Run npm run bench:startup:build");
for (const [command, args] of [
  [process.execPath, [process.env.npm_execpath, "run", "build"]],
  [
    "cargo",
    [
      "build",
      "--release",
      "--locked",
      "--package",
      "seiri-desktop",
      "--features",
      "custom-protocol,startup-bench",
      "--target-dir",
      "target/startup-bench",
    ],
  ],
]) {
  const result = spawnSync(command, args, {
    cwd: root,
    stdio: "inherit",
    windowsHide: true,
  });
  if (result.error || result.status !== 0)
    throw new Error(
      result.error?.message || `Benchmark build failed (${result.status})`,
    );
}
