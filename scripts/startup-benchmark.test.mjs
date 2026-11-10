import test from "node:test";
import assert from "node:assert/strict";
import { resolve, join } from "node:path";
import {
  parseReadyMarker,
  summarizeStartup,
  assertOwnedProfile,
  assertProfileRoot,
} from "./startup-benchmark.mjs";

test("missing, duplicate and malformed native markers cannot produce a sample", () => {
  assert.throws(() => parseReadyMarker("other output\n"));
  const marker =
    'SEIRI_STARTUP_BENCH {"event":"ready","main_to_ready_ms":200}\n';
  assert.equal(parseReadyMarker(marker).main_to_ready_ms, 200);
  assert.throws(() => parseReadyMarker(marker + marker));
  assert.throws(() =>
    parseReadyMarker(
      'SEIRI_STARTUP_BENCH {"event":"ready","main_to_ready_ms":-1}\n',
    ),
  );
});

test("PC-1 needs ten valid measurements and the median must be strictly below the limit", () => {
  const samples = Array.from({ length: 10 }, () => ({
    launch_to_ready_ms: 999,
    main_to_ready_ms: 900,
  }));
  assert.equal(summarizeStartup(samples).passed, true);
  assert.throws(() => summarizeStartup(samples.slice(1)));
  samples.forEach((sample) => {
    sample.launch_to_ready_ms = 1000;
  });
  assert.equal(summarizeStartup(samples).passed, false);
  samples[0].main_to_ready_ms = 1001;
  assert.throws(() => summarizeStartup(samples));
});

test("benchmark cleanup cannot target its root or an external directory", () => {
  const root = resolve(".tools/startup-profiles");
  assert.doesNotThrow(() => assertOwnedProfile(root, join(root, "run-test")));
  assert.throws(() => assertOwnedProfile(root, root));
  assert.throws(() => assertOwnedProfile(root, resolve(root, "../outside")));
  assert.doesNotThrow(() => assertProfileRoot(resolve("."), root));
  assert.throws(() => assertProfileRoot(resolve("."), resolve("../external")));
});
