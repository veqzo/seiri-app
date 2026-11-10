import { spawn } from "node:child_process";
import { createHash } from "node:crypto";
import {
  mkdir,
  mkdtemp,
  readFile,
  readdir,
  realpath,
  rm,
  writeFile,
} from "node:fs/promises";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { release } from "node:os";
import {
  markerPrefix,
  parseReadyMarker,
  summarizeStartup,
  assertOwnedProfile,
  assertProfileRoot,
} from "./startup-benchmark.mjs";

if (process.platform !== "win32")
  throw new Error(
    "Fresh-profile startup measurement is currently verified on Windows only",
  );
const root = fileURLToPath(new URL("../", import.meta.url));
const artifact = "target/startup-bench/release/seiri-desktop.exe";
const binary = join(root, artifact);
const profileRoot = join(root, ".tools", "startup-profiles");
await mkdir(profileRoot, { recursive: true });
const ownedRoot = await realpath(profileRoot);
assertProfileRoot(await realpath(root), ownedRoot);

async function sample(profile) {
  return new Promise((resolve, reject) => {
    const start = performance.now();
    const child = spawn(binary, [], {
      cwd: root,
      windowsHide: true,
      env: { ...process.env, WEBVIEW2_USER_DATA_FOLDER: profile },
      stdio: ["ignore", "pipe", "pipe"],
    });
    let output = "";
    let errors = "";
    let readyMs;
    let timedOut = false;
    const timer = setTimeout(() => {
      timedOut = true;
      child.kill();
    }, 15_000);
    child.stdout.on("data", (data) => {
      output += data.toString("utf8");
      if (
        readyMs === undefined &&
        output
          .slice(0, output.lastIndexOf("\n") + 1)
          .split(/\r?\n/)
          .some((line) => line.startsWith(markerPrefix))
      )
        readyMs = performance.now() - start;
      if (output.length > 1024 * 1024) {
        timedOut = true;
        child.kill();
      }
    });
    child.stderr.on("data", (data) => {
      errors = (errors + data.toString("utf8")).slice(-4000);
    });
    child.on("error", (error) => {
      clearTimeout(timer);
      reject(error);
    });
    child.on("close", (code, signal) => {
      clearTimeout(timer);
      try {
        if (timedOut || code !== 0 || signal || readyMs === undefined)
          throw new Error(
            `Startup measurement failed (exit ${code}, timeout ${timedOut}): ${errors}`,
          );
        const marker = parseReadyMarker(output);
        resolve({
          launch_to_ready_ms: readyMs,
          main_to_ready_ms: marker.main_to_ready_ms,
        });
      } catch (error) {
        reject(error);
      }
    });
  });
}

const samples = [];
for (let index = 0; index < 10; index += 1) {
  const profile = await mkdtemp(join(ownedRoot, "run-"));
  assertOwnedProfile(ownedRoot, profile);
  try {
    const result = await sample(profile);
    if ((await readdir(profile)).length === 0)
      throw new Error("The fresh WebView2 profile was not used");
    samples.push(result);
    console.log(
      `Launch ${index + 1}/10: ${result.launch_to_ready_ms.toFixed(1)} ms (Rust main ${result.main_to_ready_ms.toFixed(1)} ms)`,
    );
  } finally {
    assertOwnedProfile(ownedRoot, await realpath(profile));
    await rm(profile, { recursive: true, maxRetries: 10, retryDelay: 100 });
  }
}

const summary = summarizeStartup(samples);
const hash = async (path) =>
  createHash("sha256")
    .update(await readFile(join(root, path)))
    .digest("hex");
const report = {
  protocol: "seiri-startup-v1",
  measured_at: new Date().toISOString(),
  platform: process.platform,
  arch: process.arch,
  os_release: release(),
  app_version: JSON.parse(
    await readFile(join(root, "apps/desktop/package.json"), "utf8"),
  ).version,
  artifact,
  artifact_sha256: await hash(artifact),
  cargo_lock_sha256: await hash("Cargo.lock"),
  npm_lock_sha256: await hash("package-lock.json"),
  method:
    "Parent launch request to received readiness marker; conservative process-start upper bound including WebView2 initialization, local fonts and two render frames.",
  profile: "Fresh WebView2 profile per process. OS file cache not purged.",
  samples,
  summary,
};
const directory = join(root, "bench", "results");
await mkdir(directory, { recursive: true });
await writeFile(
  join(directory, "startup-windows.json"),
  JSON.stringify(report, null, 2) + "\n",
);
console.log(
  `PC-1 Windows median: ${summary.median_ms.toFixed(1)} ms — ${summary.passed ? "PASS" : "FAIL"} (< 1000 ms).`,
);
if (!summary.passed) process.exitCode = 1;
