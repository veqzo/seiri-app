import { relative, isAbsolute, join } from "node:path";

export const markerPrefix = "SEIRI_STARTUP_BENCH ";

export function assertProfileRoot(workspace, root) {
  if (relative(workspace, root) !== join(".tools", "startup-profiles")) {
    throw new Error(
      "Refusing a benchmark profile root outside the intended workspace path",
    );
  }
}

export function parseReadyMarker(output) {
  const markers = output
    .split(/\r?\n/)
    .filter((line) => line.startsWith(markerPrefix));
  if (markers.length !== 1)
    throw new Error("Expected exactly one native readiness marker");
  const marker = JSON.parse(markers[0].slice(markerPrefix.length));
  if (
    marker.event !== "ready" ||
    !Number.isFinite(marker.main_to_ready_ms) ||
    marker.main_to_ready_ms <= 0
  )
    throw new Error("Invalid native readiness marker");
  return marker;
}

export function summarizeStartup(samples) {
  if (samples.length !== 10)
    throw new Error("PC-1 requires exactly ten successful launches");
  for (const sample of samples) {
    if (
      !Number.isFinite(sample.launch_to_ready_ms) ||
      sample.launch_to_ready_ms <= 0 ||
      !Number.isFinite(sample.main_to_ready_ms) ||
      sample.main_to_ready_ms <= 0 ||
      sample.main_to_ready_ms > sample.launch_to_ready_ms
    )
      throw new Error("Invalid startup sample");
  }
  const ordered = samples
    .map((sample) => sample.launch_to_ready_ms)
    .sort((a, b) => a - b);
  const medianMs = (ordered[4] + ordered[5]) / 2;
  return {
    samples: 10,
    median_ms: medianMs,
    target_ms: 1000,
    passed: medianMs < 1000,
  };
}

export function assertOwnedProfile(root, target) {
  const path = relative(root, target);
  if (
    !path ||
    path.startsWith("..") ||
    isAbsolute(path) ||
    path.includes("/") ||
    path.includes("\\")
  )
    throw new Error(
      "Refusing to clean a profile outside the benchmark directory",
    );
}
