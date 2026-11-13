import { test, expect, type Page } from "@playwright/test";
import AxeBuilder from "@axe-core/playwright";
import { readFileSync } from "node:fs";
const config = JSON.parse(readFileSync(new URL("../../apps/desktop/src-tauri/tauri.conf.json", import.meta.url), "utf8"));

async function desktop(page: Page, mode: "normal" | "blocked" | "pending" | "failure" | "refresh-failure" | "slow" | "sessions" | "settings" | "mcp" | "keyring" = "normal") {
  await page.route("**/*", async (route) => {
    if (!route.request().isNavigationRequest()) return route.continue();
    const response = await route.fetch();
    await route.fulfill({ response, headers: { ...response.headers(), "content-security-policy": config.app.security.csp } });
  });
  await page.addInitScript(({ mode }) => {
    const root = window as unknown as { isTauri: boolean; mutations: number; __TAURI_INTERNALS__: { invoke: (command: string, args: Record<string, unknown>) => Promise<unknown> } };
    root.isTauri = true;
    root.mutations = 0;
    let active = false, pending = mode === "pending", keyLost = mode === "keyring", calls = 0, token: string | null = null;
    root.__TAURI_INTERNALS__ = { invoke: async (command, args) => {
      if (command === "list_profiles") return { profiles: [{ name: "backend", scope: "global", targets: ["claude"], commands: 1, skills: 0, agents: 0, mcp: 0, instructions: 0 }], skipped: 0 };
      if (command === "list_library") return { items: [], rejected: 0 };
      if (command === "estimate_profile_tokens") return { startup: 1234, onCall: 5678, mcpServers: 1, missing: 0 };
      if (command === "preview_profile_activation") {
        calls += 1;
        if (mode === "refresh-failure" && active) throw "The saved profile is unavailable. Close the preview and reload profiles.";
        token = mode === "blocked" || pending || keyLost ? null : `plan-${calls}`;
        return { profile: "backend", toolRulesDeferred: false,
          rows: [{ kind: "command", name: "check", target: "~/.claude/commands/check.md", status: active ? "unchanged" : "create", reason: null }],
          activation: { token, activeProfile: active ? "backend" : null, undoTransaction: active ? "123-456-789" : null, recoveryRequired: pending, mcpRelease: keyLost,
            blockers: mode === "blocked" ? ["Activation supports global Claude file profiles only. Remove tool rules before retrying."] : pending ? ["A pending activation needs recovery before another change can run."] : keyLost ? ["The OS keyring is locked or unavailable, or the backup key is missing. Unlock the keyring and try again. If the backup key is lost, release MCP ownership."] : [],
            changes: active || pending || keyLost || mode === "blocked" ? [] : [{ target: "~/.claude/commands/check.md", action: "create" }], managedFiles: 1,
            settings: mode === "settings" && !active ? [
              { key: "model", current: "\"opus\"", next: "\"sonnet\"", action: "set", changedOutside: false },
              { key: "language", current: "\"English\"", next: null, action: "released", changedOutside: true },
            ] : [],
            mcp: mode === "mcp" && !active ? [
              { name: "github", action: "add", changedOutside: false },
              { name: "docs", action: "released", changedOutside: true },
            ] : [],
            runningSessions: mode === "sessions" ? 2 : 0, sessionsUnverified: false } };
      }
      if (!args.acknowledged) throw new Error("Missing native acknowledgement");
      if (mode === "slow") await new Promise((resolve) => setTimeout(resolve, 500));
      if (command === "apply_profile_activation") {
        if (args.token !== token || !token) throw new Error("Invalid or reused token");
        token = null;
        if (mode === "failure") throw "The profile, library, active state or managed files changed. Refresh the preview before trying again.";
        active = true;
      } else if (command === "undo_profile_activation") {
        if (args.transactionId !== "123-456-789") throw new Error("Wrong undo target");
        active = false;
      } else if (command === "recover_profile_activation") pending = false;
      else if (command === "release_mcp_ownership") keyLost = false;
      else throw new Error(`Unexpected command: ${command}`);
      root.mutations += 1;
      return { backupId: "987-654-321" };
    } };
  }, { mode });
  await page.goto("/");
  await page.getByRole("button", { name: "Preview activation", exact: true }).click();
  await expect(page.getByRole("heading", { name: "Claude Code files" })).toBeVisible();
}
async function confirm(page: Page, label: string) {
  await page.getByRole("button", { name: label, exact: true }).click();
  const dialog = page.getByRole("dialog");
  await expect(dialog.getByRole("button", { name: label, exact: true })).toBeDisabled();
  await dialog.getByRole("checkbox").check();
  await dialog.getByRole("button", { name: label, exact: true }).click();
}

test("requires review and acknowledgement, activates and undoes", async ({ page }) => {
  const errors: string[] = [];
  page.on("console", (message) => { if (/Content Security Policy|Refused to/.test(message.text())) errors.push(message.text()); });
  await desktop(page);
  await expect(page.getByRole("list", { name: "Planned file changes" })).toContainText("~/.claude/commands/check.md");
  await page.getByRole("button", { name: "Refresh preview", exact: true }).click();
  await expect(page.getByText("Preview refreshed. Result unchanged.", { exact: true })).toBeVisible();
  await confirm(page, "Activate file profile");
  await expect(page.getByText("File profile activated. A local backup was saved.", { exact: true })).toBeVisible();
  await expect(page.getByText(/Active file profile: backend/)).toBeVisible();
  await confirm(page, "Undo activation");
  await expect(page.getByText("Activation undone. Previous files and active profile restored.", { exact: true })).toBeVisible();
  await expect(page.getByText(/Active file profile: None/)).toBeVisible();
  expect(await page.evaluate(() => (window as unknown as { mutations: number }).mutations)).toBe(2);
  expect(errors).toEqual([]);
});

test("warns while Claude Code sessions run", async ({ page }) => {
  await desktop(page, "sessions");
  await expect(page.getByRole("alert").filter({ hasText: "2 Claude Code sessions are running" })).toBeVisible();
});

test("shows no session warning when none run", async ({ page }) => {
  await desktop(page);
  await expect(page.getByText("No running Claude Code session found.", { exact: false })).toBeVisible();
});

test("shows only overlay settings keys with their change", async ({ page }) => {
  await desktop(page, "settings");
  const list = page.getByRole("list", { name: "Planned settings changes" });
  await expect(list.getByRole("listitem")).toHaveCount(2);
  await expect(list).toContainText("\"opus\" → \"sonnet\"");
  await expect(list).toContainText("Keep current value: \"English\"");
  await expect(list).toContainText("Changed outside Seiri");
  for (const theme of ["light", "dark"] as const) {
    await page.emulateMedia({ colorScheme: theme });
    const results = await new AxeBuilder({ page }).include(".activation-plan").analyze();
    expect(results.violations).toEqual([]);
  }
});

test("shows MCP servers with their change and no values", async ({ page }) => {
  await desktop(page, "mcp");
  const list = page.getByRole("list", { name: "Planned MCP changes" });
  await expect(list.getByRole("listitem")).toHaveCount(2);
  await expect(list).toContainText("github");
  await expect(list).toContainText("Add");
  await expect(list).toContainText("Keep current entry");
  await expect(list).toContainText("Changed outside Seiri");
  await expect(page.getByText(/Values are not shown/)).toBeVisible();
  for (const theme of ["light", "dark"] as const) {
    await page.emulateMedia({ colorScheme: theme });
    const results = await new AxeBuilder({ page }).include(".activation-plan").analyze();
    expect(results.violations).toEqual([]);
  }
});

test("blocked profiles offer no partial apply", async ({ page }) => {
  await desktop(page, "blocked");
  await expect(page.getByText(/Remove tool rules/)).toBeVisible();
  await expect(page.getByRole("button", { name: "Activate file profile", exact: true })).toHaveCount(0);
});

test("pending activation offers explicit recovery", async ({ page }) => {
  await desktop(page, "pending");
  await confirm(page, "Recover activation");
  await expect(page.getByText("Activation recovery completed. Review the refreshed state.", { exact: true })).toBeVisible();
  await expect(page.getByRole("button", { name: "Recover activation", exact: true })).toHaveCount(0);
  await expect(page.getByRole("button", { name: "Activate file profile", exact: true })).toBeEnabled();
});

test("a lost backup key offers an explicit MCP release", async ({ page }) => {
  await desktop(page, "keyring");
  await expect(page.getByText(/release MCP ownership/)).toBeVisible();
  await expect(page.getByRole("button", { name: "Activate file profile", exact: true })).toHaveCount(0);
  await page.getByRole("button", { name: "Release MCP ownership", exact: true }).click();
  await expect(page.getByRole("dialog")).toContainText("~/.claude.json stays as it is");
  for (const theme of ["light", "dark"] as const) {
    await page.emulateMedia({ colorScheme: theme });
    const results = await new AxeBuilder({ page }).include(".activation-dialog").analyze();
    expect(results.violations).toEqual([]);
  }
  const dialog = page.getByRole("dialog");
  await dialog.getByRole("checkbox").check();
  await dialog.getByRole("button", { name: "Release MCP ownership", exact: true }).click();
  await expect(page.getByText("MCP ownership released. ~/.claude.json was not changed.", { exact: true })).toBeVisible();
  await expect(page.getByRole("button", { name: "Release MCP ownership", exact: true })).toHaveCount(0);
  await expect(page.getByRole("button", { name: "Activate file profile", exact: true })).toBeEnabled();
  expect(await page.evaluate(() => (window as unknown as { mutations: number }).mutations)).toBe(1);
});

test("failed apply consumes the plan and offers refresh", async ({ page }) => {
  await desktop(page, "failure");
  await confirm(page, "Activate file profile");
  await expect(page.getByRole("alert")).toContainText("managed files changed");
  await expect(page.getByRole("button", { name: "Activate file profile", exact: true })).toHaveCount(0);
  await page.getByRole("button", { name: "Refresh to retry" }).click();
  await expect(page.getByRole("button", { name: "Activate file profile", exact: true })).toBeEnabled();
  await expect(page.getByText("File profile activated. A local backup was saved.", { exact: true })).toHaveCount(0);
});

test("committed apply remains successful if its new preview fails", async ({ page }) => {
  await desktop(page, "refresh-failure");
  await confirm(page, "Activate file profile");
  await expect(page.getByText("File profile activated. A local backup was saved.", { exact: true })).toBeVisible();
  await expect(page.getByRole("alert")).toContainText("saved profile is unavailable");
  expect(await page.evaluate(() => (window as unknown as { mutations: number }).mutations)).toBe(1);
});

test("cancel and Escape restore focus without closing preview or writing", async ({ page }) => {
  await desktop(page);
  const button = page.getByRole("button", { name: "Activate file profile", exact: true });
  await button.click();
  await page.getByRole("dialog").getByRole("button", { name: "Cancel" }).press("Escape");
  await expect(page.getByRole("dialog")).toHaveCount(0);
  await expect(page.getByRole("heading", { name: "Activation preview" })).toBeVisible();
  await expect(button).toBeFocused();
  expect(await page.evaluate(() => (window as unknown as { mutations: number }).mutations)).toBe(0);
});

test("write in progress prevents dismissal and duplicate writes", async ({ page }) => {
  await desktop(page, "slow");
  await confirm(page, "Activate file profile");
  await expect(page.getByRole("dialog").getByRole("button", { name: "Cancel" })).toBeDisabled();
  await page.keyboard.press("Escape");
  await expect(page.getByRole("dialog")).toBeVisible();
  await expect(page.getByText("File profile activated. A local backup was saved.", { exact: true })).toBeVisible();
});

for (const theme of ["light", "dark"] as const) {
  for (const width of [1280, 960, 480]) {
    test(`file confirmation accessibility ${theme} ${width}`, async ({ page }) => {
      await page.setViewportSize({ width, height: width === 1280 ? 800 : 600 });
      await page.addInitScript((theme) => localStorage.setItem("seiri.theme", theme), theme);
      await desktop(page);
      expect((await new AxeBuilder({ page }).analyze()).violations).toEqual([]);
      await page.getByRole("button", { name: "Activate file profile", exact: true }).click();
      expect((await new AxeBuilder({ page }).analyze()).violations).toEqual([]);
      expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true);
      await page.screenshot({ path: `test-results/activation-confirm-${theme}-${width}.png`, fullPage: true });
    });
  }
}
