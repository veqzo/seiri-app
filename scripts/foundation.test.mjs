import test from "node:test";
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { generateCss } from "./build-tokens.mjs";

const root = new URL("../", import.meta.url);
const json = async (path) =>
  JSON.parse(await readFile(new URL(path, root), "utf8"));

test("both themes use the approved token values and generated CSS is current", async () => {
  const tokens = await json("design/design-tokens.json");
  const css = generateCss();
  assert.equal(
    await readFile(new URL("apps/desktop/src/tokens.css", root), "utf8"),
    css,
  );
  for (const theme of ["light", "dark"]) {
    const block = css.split(`:root[data-theme="${theme}"] {`)[1].split("}")[0];
    assert.ok(
      block.includes(`--primary: ${tokens.color[theme].accent.$value};`),
    );
    assert.ok(
      block.includes(`--background: ${tokens.color[theme].bg.$value};`),
    );
    assert.ok(
      block.includes(`--secondary: ${tokens.color[theme].panel2.$value};`),
    );
  }
});

test("production shell permits only local IPC and scoped profile commands", async () => {
  const config = await json("apps/desktop/src-tauri/tauri.conf.json");
  const directives = Object.fromEntries(
    config.app.security.csp.split(";").map((part) => {
      const [name, ...values] = part.trim().split(/\s+/);
      return [name, values];
    }),
  );
  assert.deepEqual(directives["default-src"], ["'none'"]);
  assert.deepEqual(directives["script-src"], ["'self'"]);
  assert.deepEqual(directives["style-src"], ["'self'"]);
  assert.deepEqual(directives["font-src"], ["'self'"]);
  assert.deepEqual(directives["connect-src"], ["ipc:", "http://ipc.localhost"]);
  assert.deepEqual(config.app.security.capabilities, ["profiles"]);
  const capability = await json(
    "apps/desktop/src-tauri/capabilities/profiles.json",
  );
  assert.deepEqual(capability.windows, ["main"]);
  assert.equal(capability.remote, undefined);
  assert.deepEqual(capability.permissions, [
    "allow-list-profiles",
    "allow-create-profile",
    "allow-rename-profile",
    "allow-duplicate-profile",
    "allow-load-profile-references",
    "allow-save-profile-references",
    "allow-estimate-profile-tokens",
    "allow-list-library",
    "allow-preview-library-item",
    "allow-import-claude-library",
    "allow-import-claude-mcp",
    "allow-preview-profile-activation",
    "allow-apply-profile-activation",
    "allow-undo-profile-activation",
    "allow-recover-profile-activation",
    "allow-release-mcp-ownership",
    "allow-preview-codex-activation",
    "allow-apply-codex-activation",
    "allow-undo-codex-activation",
    "allow-recover-codex-activation",
    "allow-release-codex-mcp-ownership",
    "allow-preview-antigravity-activation",
    "allow-preview-group-activation",
    "allow-status-antigravity-activation",
    "allow-status-group-activation",
    "allow-apply-antigravity-activation",
    "allow-apply-group-activation",
    "allow-undo-antigravity-activation",
    "allow-undo-group-activation",
    "allow-recover-antigravity-activation",
    "allow-recover-group-activation",
    "allow-run-doctor",
    "allow-detect-setup",
    "allow-list-projects",
    "allow-register-project",
    "allow-relink-project",
    "allow-unregister-project",
    "allow-preview-project-activation",
    "allow-apply-project-activation",
    "allow-undo-project-activation",
    "allow-release-project-activation",
    "allow-take-tray-navigation",
  ]);
  // The tray is native: the webview gets no tray, menu, window, event or shell permission.
  assert.ok(
    capability.permissions.every((permission) =>
      /^allow-[a-z-]+$/.test(permission) &&
      !/tray-icon|menu|window|event|shell|opener|process/.test(permission.replace("take-tray-navigation", "")),
    ),
  );
  assert.equal(config.app.withGlobalTauri, false);
  assert.equal(config.app.windows[0].decorations, true);
  assert.equal(config.plugins, undefined);
});
