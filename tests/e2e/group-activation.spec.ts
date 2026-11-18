import { test, expect, type Page } from "@playwright/test";

interface Scenario {
  targets: string[];
  status: { pending: boolean; undoable: boolean; released: boolean; releaseRequired: boolean };
  failUndo?: string;
  failRelease?: string;
  failRecover?: string;
  failApply?: string;
  project?: boolean;
}

const conflict = "The profile, library, active state or managed files changed. Refresh the preview before trying again.";

async function mock(page: Page, scenario: Scenario) {
  await page.addInitScript((scenario) => {
    const root = window as unknown as { isTauri: boolean; calls: { command: string; args: Record<string, unknown> }[]; __TAURI_INTERNALS__: { invoke: (command: string, args: Record<string, unknown>) => Promise<unknown> } };
    root.isTauri = true;
    root.calls = [];
    const status = { ...scenario.status };
    let plans = 0;
    const view = (token: string | null) => ({ token, activeProfile: null, undoTransaction: null, recoveryRequired: status.pending, mcpRelease: false, blockers: status.pending ? ["A pending activation needs recovery before another change can run."] : [], changes: [{ target: "CLAUDE.md", action: "create" }, { target: "AGENTS.md", action: "create" }], settings: [], mcp: [{ name: "docs", action: "add", changedOutside: false }], shadowing: [], managedFiles: 2, runningSessions: 0, sessionsUnverified: true });
    root.__TAURI_INTERNALS__ = { invoke: async (command, args) => {
      root.calls.push({ command, args });
      if (command === "list_profiles") return { profiles: [{ name: "pair", scope: args.project ? "project" : "global", targets: scenario.targets, commands: 0, skills: 1, agents: 0, mcp: 1, instructions: 1 }], skipped: 0 };
      if (command === "list_projects") return { projects: [{ id: "0123456789abcdef0123456789abcdef", name: "shop", path: "C:\\work\\shop", available: true, activeProfile: null, stateUnavailable: false, pending: false }], skipped: 0, globalProfile: null, globalPending: false };
      if (command === "list_library") return { items: [], rejected: 0 };
      if (command === "estimate_profile_tokens") return { startup: 0, onCall: 0, mcpServers: 0, missing: 0 };
      if (command === "preview_group_activation") return { profile: "pair", activation: view(status.pending ? null : `plan-${++plans}`) };
      if (command === "preview_profile_activation") return { profile: "pair", rows: [], toolRulesDeferred: false, activation: view("single") };
      if (command === "status_group_activation") return { ...status };
      if (command === "apply_group_activation" && typeof args.token === "string" && args.acknowledged === true) { if (scenario.failApply) throw scenario.failApply; status.undoable = true; return { backupId: "g1" }; }
      if (command === "undo_group_activation" && args.acknowledged === true) {
        if (scenario.failUndo) throw scenario.failUndo;
        status.undoable = false;
        return { backupId: "g2" };
      }
      if (command === "recover_group_activation" && args.acknowledged === true) { if (scenario.failRecover) throw scenario.failRecover; status.pending = false; return null; }
      if (command === "release_mcp_ownership" && args.acknowledged === true) {
        if (scenario.failRelease) throw scenario.failRelease;
        status.pending = false;
        status.releaseRequired = false;
        return null;
      }
      throw new Error(`Unexpected command ${command}`);
    } };
  }, scenario);
  await page.goto("/");
  if (scenario.project) {
    await page.getByRole("navigation", { name: "Main navigation" }).getByRole("button", { name: /Projects/ }).click();
  } else {
    await page.getByRole("button", { name: "Preview activation", exact: true }).click();
  }
}

const calls = (page: Page) => page.evaluate(() => (window as unknown as { calls: { command: string; args: Record<string, unknown> }[] }).calls);
const idle = { pending: false, undoable: false, released: false, releaseRequired: false };

test("a Claude and Codex profile lists both agents, activates and undoes as one group", async ({ page }) => {
  await mock(page, { targets: ["claude", "codex"], status: idle });
  await expect(page.getByRole("list", { name: "Participating agents" })).toContainText("Claude Code");
  await expect(page.getByRole("list", { name: "Participating agents" })).toContainText("Codex");
  await expect(page.getByRole("list", { name: "Planned MCP changes" })).toContainText("docs");
  await page.getByRole("button", { name: "Activate file profile", exact: true }).click();
  const dialog = page.getByRole("dialog");
  await expect(dialog.getByRole("button", { name: "Activate file profile" })).toBeDisabled();
  await dialog.getByRole("checkbox").check();
  await dialog.getByRole("button", { name: "Activate file profile" }).click();
  await expect(page.getByText("File profile activated for every selected agent.")).toBeVisible();
  await page.getByRole("button", { name: "Undo activation" }).click();
  await dialog.getByRole("checkbox").check();
  await dialog.getByRole("button", { name: "Undo activation" }).click();
  await expect(page.getByText("Group activation undone.")).toBeVisible();
  const names = (await calls(page)).map((call) => call.command);
  expect(names).toContain("preview_group_activation");
  expect(names).toContain("apply_group_activation");
  expect(names).toContain("undo_group_activation");
  expect(names).not.toContain("preview_profile_activation");
  expect(names).not.toContain("apply_profile_activation");
});

test("a pending group offers recovery and no activation", async ({ page }) => {
  await mock(page, { targets: ["claude", "codex", "antigravity"], status: { ...idle, pending: true } });
  await expect(page.getByText(/mixed-target activation is pending and needs recovery/)).toBeVisible();
  await expect(page.getByRole("button", { name: "Activate file profile", exact: true })).toHaveCount(0);
  await page.getByRole("button", { name: "Recover activation" }).click();
  const dialog = page.getByRole("dialog");
  await dialog.getByRole("checkbox").check();
  await dialog.getByRole("button", { name: "Recover activation" }).click();
  await expect(page.getByText("Group recovery completed.")).toBeVisible();
  expect((await calls(page)).map((call) => call.command)).toContain("recover_group_activation");
});

test("a blocked undo explains the byte-strict drift check", async ({ page }) => {
  await mock(page, { targets: ["claude", "antigravity"], status: { ...idle, undoable: true }, failUndo: conflict });
  await page.getByRole("button", { name: "Undo activation" }).click();
  const dialog = page.getByRole("dialog");
  await dialog.getByRole("checkbox").check();
  await dialog.getByRole("button", { name: "Undo activation" }).click();
  const alert = page.getByRole("alert").filter({ hasText: conflict });
  await expect(alert).toContainText("~/.claude.json");
  await expect(alert).toContainText("Undo stops before any change");
});

test("a released group is not undoable and points to a new activation", async ({ page }) => {
  await mock(page, { targets: ["claude", "codex"], status: { ...idle, released: true } });
  await expect(page.getByText(/released after a lost backup key/)).toContainText("Activate the profile again");
  await expect(page.getByRole("button", { name: "Undo activation" })).toHaveCount(0);
});

test("a blocked lost-key release says what to check", async ({ page }) => {
  await mock(page, { targets: ["claude", "codex"], status: { ...idle, pending: true, releaseRequired: true }, failRelease: conflict });
  await page.getByRole("button", { name: "Release MCP ownership" }).click();
  const dialog = page.getByRole("dialog");
  await dialog.getByRole("checkbox").check();
  await dialog.getByRole("button", { name: "Release MCP ownership" }).click();
  await expect(page.getByRole("alert").filter({ hasText: "The release was blocked." })).toContainText("OS keyring");
});

test("a single-target profile keeps its own command", async ({ page }) => {
  await mock(page, { targets: ["claude"], status: idle });
  await expect(page.getByRole("heading", { name: "Claude Code files" })).toBeVisible();
  const names = (await calls(page)).map((call) => call.command);
  expect(names).toContain("preview_profile_activation");
  expect(names).not.toContain("preview_group_activation");
  expect(names).not.toContain("status_group_activation");
});

test("a mixed-target project profile cannot preview activation", async ({ page }) => {
  await mock(page, { targets: ["claude", "codex"], status: idle, project: true });
  await expect(page.getByText("Activation is unavailable for these target agents.")).toBeVisible();
  await expect(page.getByRole("button", { name: "Preview activation", exact: true })).toBeDisabled();
});

test("a failed recovery shows the recovery hint", async ({ page }) => {
  await mock(page, { targets: ["claude", "codex"], status: { ...idle, pending: true }, failRecover: conflict });
  await page.getByRole("button", { name: "Recover activation" }).click();
  const dialog = page.getByRole("dialog");
  await dialog.getByRole("checkbox").check();
  await dialog.getByRole("button", { name: "Recover activation" }).click();
  await expect(page.getByRole("alert").filter({ hasText: conflict })).toContainText("Recovery was blocked. A file changed after the activation");
});

test("a failed apply consumes the token until refresh", async ({ page }) => {
  await mock(page, { targets: ["claude", "codex"], status: idle, failApply: conflict });
  await page.getByRole("button", { name: "Activate file profile", exact: true }).click();
  const dialog = page.getByRole("dialog");
  await dialog.getByRole("checkbox").check();
  await dialog.getByRole("button", { name: "Activate file profile" }).click();
  await expect(page.getByRole("alert").filter({ hasText: conflict })).toBeVisible();
  await expect(page.getByRole("button", { name: "Activate file profile", exact: true })).toHaveCount(0);
  await page.getByRole("button", { name: "Refresh to retry" }).click();
  await expect(page.getByRole("button", { name: "Activate file profile", exact: true })).toBeVisible();
  expect((await calls(page)).filter((call) => call.command === "preview_group_activation")).toHaveLength(2);
});
