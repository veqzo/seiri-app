import { test, expect } from "@playwright/test";

const unsupported = "Antigravity activation supports a global profile that targets only Antigravity, without tool rules, settings, subagents or commands. Change the profile, then refresh the preview.";

for (const blocked of [false, true]) {
  test(`Antigravity activation ${blocked ? "blocks an unsupported profile" : "activates skills"}`, async ({ page }) => {
    await page.addInitScript(({ blocked, unsupported }) => {
      const root = window as unknown as { isTauri: boolean; calls: string[]; __TAURI_INTERNALS__: { invoke: (command: string, args: Record<string, unknown>) => Promise<unknown> } };
      root.isTauri = true;
      root.calls = [];
      let active = false;
      const changes = blocked
        ? [{ target: "AGENTS.md", action: "create" }]
        : [{ target: "AGENTS.md", action: "create" }, { target: "skills/demo", action: "create" }];
      root.__TAURI_INTERNALS__ = { invoke: async (command, args) => {
        root.calls.push(command);
        if (command === "list_profiles") return { profiles: [{ name: "agy", scope: "global", targets: ["antigravity"], commands: 0, skills: blocked ? 0 : 1, agents: 0, mcp: 1, instructions: 1 }], skipped: 0 };
        if (command === "list_library") return { items: [], rejected: 0 };
        if (command === "estimate_profile_tokens") return { startup: 0, onCall: 0, mcpServers: 0, missing: 0 };
        if (command === "preview_antigravity_activation") return { profile: "agy", rows: [], toolRulesDeferred: false, activation: { token: blocked ? null : "plan", activeProfile: active ? "agy" : null, undoTransaction: active ? "tx" : null, recoveryRequired: false, mcpRelease: false, blockers: blocked ? [unsupported] : [], changes, settings: [], mcp: [{ name: "server", action: "add", changedOutside: false }], managedFiles: changes.length, runningSessions: 0, sessionsUnverified: true } };
        if (command === "status_antigravity_activation") return { undoTransaction: "tx", recoveryRequired: false, mcpRelease: false };
        if (command === "apply_antigravity_activation" && args.token === "plan" && args.acknowledged === true && !("path" in args)) { active = true; return {}; }
        if (command === "undo_antigravity_activation" && args.transactionId === "tx" && args.acknowledged === true) { active = false; return {}; }
        throw new Error(`Unexpected command ${command}`);
      } };
    }, { blocked, unsupported });
    await page.goto("/");
    await page.getByRole("button", { name: "Preview activation", exact: true }).click();
    await expect(page.getByRole("heading", { name: "Antigravity files" })).toBeVisible();
    await expect(page.getByText(/Antigravity config:/)).toContainText("~/.gemini/config");
    if (blocked) {
      await expect(page.getByText(unsupported)).toBeVisible();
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
      await expect(page.getByText("skills/demo")).toBeVisible();
      await expect(page.getByRole("button", { name: "Check recovery status" })).toHaveCount(0);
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
    else expect(calls).toContain("apply_antigravity_activation");
  });
}
