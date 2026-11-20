import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import test from "node:test";

const base = new URL("../apps/desktop/src-tauri/", import.meta.url);
test("every invoke handler has manifest and capability permissions", async () => {
  const [main, build, capabilityText] = await Promise.all(
    ["src/main.rs", "build.rs", "capabilities/profiles.json"].map((path) =>
      readFile(new URL(path, base), "utf8"),
    ),
  );
  const handler = main.match(/generate_handler!\s*\[([\s\S]*?)\]/);
  assert.ok(handler, "generate_handler! list is missing");
  const code = handler[1].replace(/\/\/.*$/gm, "");
  const commands = [...code.matchAll(/\b\w+::(\w+)\s*(?=,|$)/g)].map((match) => match[1]);
  assert.ok(commands.length, "no handler commands found");
  const manifest = build.match(/\.commands\s*\(\s*&\[([\s\S]*?)\]\s*\)/);
  assert.ok(manifest, "AppManifest commands list is missing");
  const declared = new Set([...manifest[1].matchAll(/"([a-z0-9_]+)"/g)].map((match) => match[1]));
  const permissions = new Set(JSON.parse(capabilityText).permissions);
  const missing = commands.flatMap((command) => [
    ...(!declared.has(command) ? [`manifest: ${command}`] : []),
    ...(!permissions.has(`allow-${command.replaceAll("_", "-")}`) ? [`capability: ${command}`] : []),
  ]);
  assert.deepEqual(missing, []);
  const known = new Set(commands);
  const stale = [
    ...[...declared].filter((name) => !known.has(name)).map((name) => `manifest: ${name}`),
    ...[...permissions]
      .filter((name) => /^allow-/.test(name))
      .filter((name) => ![...known].some((command) => `allow-${command.replaceAll("_", "-")}` === name))
      .map((name) => `capability: ${name}`),
  ];
  assert.deepEqual(stale, []);
});
