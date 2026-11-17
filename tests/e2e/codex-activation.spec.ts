import { test, expect } from "@playwright/test";

test("Codex preview dispatches its own commands and requires acknowledgement", async ({ page }) => {
  await page.addInitScript(() => {
    const root = window as unknown as { isTauri: boolean; calls: string[]; __TAURI_INTERNALS__: { invoke: (command: string, args: Record<string, unknown>) => Promise<unknown> } };
    root.isTauri = true;
    root.calls = [];
    let active = false;
    root.__TAURI_INTERNALS__ = { invoke: async (command, args) => {
      root.calls.push(command);
      if (command === "list_profiles") return { profiles: [{ name: "codex", scope: "global", targets: ["codex"], commands: 0, skills: 1, agents: 0, mcp: 0, instructions: 0 }], skipped: 0 };
      if (command === "list_library") return { items: [], rejected: 0 };
      if (command === "estimate_profile_tokens") return { startup: 0, onCall: 0, mcpServers: 0, missing: 0 };
      if (command === "preview_codex_activation") return { profile: "codex", rows: [], toolRulesDeferred: false, codexHome: "/example/.codex", codexHomeSource: "default", activation: { token: "plan", activeProfile: active ? "codex" : null, undoTransaction: active ? "tx" : null, recoveryRequired: false, mcpRelease: true, blockers: [], changes: [{ target: "/example/.agents/skills/demo", action: "create" }], settings: [], mcp: [], managedFiles: 1, runningSessions: 0, sessionsUnverified: true } };
      if (command === "apply_codex_activation" && args.token === "plan" && args.acknowledged === true && !('path' in args)) { active = true; return {}; }
      if (command === "undo_codex_activation" && args.transactionId === "tx" && args.acknowledged === true) { active = false; return {}; }
      if (command === "release_mcp_ownership" && args.acknowledged === true) return {};
      throw new Error(`Unexpected command ${command}`);
    } };
  });
  await page.goto("/");
  await page.getByRole("button", { name: "Preview activation", exact: true }).click();
  await expect(page.getByRole("heading", { name: "Codex files" })).toBeVisible();
  await expect(page.getByText("Codex home:", { exact: false })).toContainText("/example/.codex (default location)");
  await expect(page.getByText(/No library items selected/)).toHaveCount(0);
  await page.getByRole("button", { name: "Activate file profile", exact: true }).click();
  const dialog = page.getByRole("dialog");
  await expect(dialog.getByText("I have closed Codex sessions and stopped external editing.")).toBeVisible();
  await expect(dialog.getByRole("button", { name: "Activate file profile" })).toBeDisabled();
  await dialog.getByRole("checkbox").check();
  await dialog.getByRole("button", { name: "Activate file profile" }).click();
  await expect(page.getByRole("button", { name: "Undo activation" })).toBeVisible();
  await page.getByRole("button", { name: "Undo activation" }).click();
  await dialog.getByRole("checkbox").check();
  await dialog.getByRole("button", { name: "Undo activation" }).click();
  await expect(page.getByText("Activation undone. Previous files and active profile restored.")).toBeVisible();
  await page.getByRole("button", { name: "Release MCP ownership" }).click();
  await expect(dialog.getByText(/Close all Claude Code, Codex and Antigravity sessions and stop external editing/)).toBeVisible();
  await expect(dialog.getByText("I have closed all Claude Code, Codex and Antigravity sessions and stopped external editing.")).toBeVisible();
  await expect(dialog.getByRole("button", { name: "Release MCP ownership" })).toBeDisabled();
  await dialog.getByRole("checkbox").check();
  await dialog.getByRole("button", { name: "Release MCP ownership" }).click();
  await expect(page.getByText("MCP ownership released. Pending file changes were recovered.")).toBeVisible();
  expect(await page.evaluate(() => (window as unknown as { calls: string[] }).calls)).not.toContain("apply_profile_activation");
});
