import { test, expect } from "@playwright/test";

for (const blocked of [false, true]) {
  test(`Antigravity activation ${blocked ? "blocks skills" : "dispatches and acknowledges changes"}`, async ({ page }) => {
    await page.addInitScript((blocked) => {
      const root = window as unknown as { isTauri: boolean; calls: string[]; __TAURI_INTERNALS__: { invoke: (command: string, args: Record<string, unknown>) => Promise<unknown> } };
      root.isTauri = true;
      root.calls = [];
      let active = false;
      root.__TAURI_INTERNALS__ = { invoke: async (command, args) => {
        root.calls.push(command);
        if (command === "list_profiles") return { profiles: [{ name: "agy", scope: "global", targets: ["antigravity"], commands: 0, skills: blocked ? 1 : 0, agents: 0, mcp: 1, instructions: 1 }], skipped: 0 };
        if (command === "list_library") return { items: [], rejected: 0 };
        if (command === "estimate_profile_tokens") return { startup: 0, onCall: 0, mcpServers: 0, missing: 0 };
        if (command === "preview_antigravity_activation") return { profile: "agy", rows: [], toolRulesDeferred: false, activation: { token: blocked ? null : "plan", activeProfile: active ? "agy" : null, undoTransaction: active ? "tx" : null, recoveryRequired: false, mcpRelease: false, blockers: blocked ? ["Antigravity activation supports a global profile that targets only Antigravity, without skills, tool rules, settings, subagents or commands. Change the profile, then refresh the preview."] : [], changes: [{ target: "AGENTS.md", action: "create" }], settings: [], mcp: [{ name: "server", action: "add", changedOutside: false }], managedFiles: 1, runningSessions: 0, sessionsUnverified: true } };
        if (command === "status_antigravity_activation") return { undoTransaction: "tx", recoveryRequired: false, mcpRelease: false };
        if (command === "apply_antigravity_activation" && args.token === "plan" && args.acknowledged === true && !("path" in args)) { active = true; return {}; }
        if (command === "undo_antigravity_activation" && args.transactionId === "tx" && args.acknowledged === true) { active = false; return {}; }
        throw new Error(`Unexpected command ${command}`);
      } };
    }, blocked);
    await page.goto("/");
    await page.getByRole("button", { name: "Preview activation", exact: true }).click();
    await expect(page.getByRole("heading", { name: "Antigravity files" })).toBeVisible();
    await expect(page.getByText(/Antigravity activation is unavailable for profiles that contain skills/)).toBeVisible();
    await expect(page.getByText(/Antigravity config:/)).toContainText("~/.gemini/config");
    if (blocked) {
      await expect(page.getByText("Antigravity activation supports a global profile that targets only Antigravity, without skills, tool rules, settings, subagents or commands. Change the profile, then refresh the preview.")).toBeVisible();
      await expect(page.getByText(/Active file profile:/)).toHaveCount(0);
      await expect(page.getByRole("button", { name: "Undo activation" })).toHaveCount(0);
      await page.getByRole("button", { name: "Check recovery status" }).click();
      await page.getByRole("button", { name: "Undo activation" }).click();
      const dialog = page.getByRole("dialog");
      await expect(dialog.getByText(/Undo the last Antigravity activation for this setup/)).toBeVisible();
      await expect(dialog.getByRole("button", { name: "Undo activation" })).toBeDisabled();
      await dialog.getByRole("checkbox").check();
      await dialog.getByRole("button", { name: "Undo activation" }).click();
      await expect(page.getByText("Activation undone. Previous files and active profile restored.")).toBeVisible();
      await expect(page.getByRole("button", { name: "Activate file profile", exact: true })).toHaveCount(0);
    } else {
      await expect(page.getByText(/Antigravity mcp_config.json/)).toBeVisible();
      await page.getByRole("button", { name: "Activate file profile", exact: true }).click();
      const dialog = page.getByRole("dialog");
      await expect(dialog.getByRole("button", { name: "Activate file profile" })).toBeDisabled();
      await dialog.getByRole("checkbox").check();
      await dialog.getByRole("button", { name: "Activate file profile" }).click();
      await expect(page.getByRole("button", { name: "Undo activation" })).toBeVisible();
      await page.getByRole("button", { name: "Undo activation" }).click();
      await dialog.getByRole("checkbox").check();
      await dialog.getByRole("button", { name: "Undo activation" }).click();
      await expect(page.getByText("Activation undone. Previous files and active profile restored.")).toBeVisible();
    }
    const calls = await page.evaluate(() => (window as unknown as { calls: string[] }).calls);
    expect(calls).not.toContain("apply_profile_activation");
    expect(calls).not.toContain("apply_codex_activation");
    if (blocked) expect(calls).not.toContain("apply_antigravity_activation");
  });
}
