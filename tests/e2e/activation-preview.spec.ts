import { test, expect, type Page } from "@playwright/test";
import AxeBuilder from "@axe-core/playwright";
import { readFileSync } from "node:fs";

const config = JSON.parse(readFileSync(new URL("../../apps/desktop/src-tauri/tauri.conf.json", import.meta.url), "utf8"));

async function desktop(page: Page, mode: "normal" | "retry" | "empty" | "slow" = "normal") {
  await page.route("**/*", async (route) => {
    if (!route.request().isNavigationRequest()) return route.continue();
    const response = await route.fetch();
    await route.fulfill({ response, headers: { ...response.headers(), "content-security-policy": config.app.security.csp } });
  });
  await page.addInitScript(({ mode }) => {
    const summary = { name: "backend", scope: "global", targets: ["claude"], skills: 1, agents: 1, commands: 1, instructions: 1, mcp: 1 };
    const root = window as unknown as { isTauri: boolean; previewCalls: number; __TAURI_INTERNALS__: { invoke: (command: string, args: Record<string, unknown>) => Promise<unknown> } };
    root.isTauri = true;
    root.previewCalls = 0;
    root.__TAURI_INTERNALS__ = { invoke: async (command, args) => {
      if (command === "list_profiles") return { profiles: [summary], skipped: 0 };
      if (command === "list_library") return { items: [], rejected: 0 };
      if (command === "estimate_profile_tokens") return { startup: 1234, onCall: 5678, mcpServers: 1, missing: 0 };
      if (command !== "preview_profile_activation") throw new Error(`Unexpected mutation or command: ${command}`);
      if (Object.keys(args).join() !== "name" || args.name !== "backend") throw new Error("Unexpected IPC arguments");
      root.previewCalls += 1;
      if (mode === "retry" && root.previewCalls === 1) throw "The saved profile is unavailable. Close the preview and reload profiles.";
      if (mode === "retry" && root.previewCalls === 3) throw "The preview exceeded its file, size or item limit. Reduce the profile contents and retry.";
      if (mode === "slow") await new Promise((resolve) => setTimeout(resolve, 600));
      return { profile: "backend", settingsDeferred: mode !== "empty", toolRulesDeferred: mode !== "empty", rows: mode === "empty" ? [] : [
        { kind: "skill", name: "new-skill", target: "~/.claude/skills/new-skill/", status: root.previewCalls > 1 ? "unchanged" : "create", reason: null },
        { kind: "command", name: "same-command", target: "~/.claude/commands/same-command.md", status: "unchanged", reason: null },
        { kind: "instructions", name: "concise", target: "~/.claude/CLAUDE.md", status: "replace", reason: null },
        { kind: "agent", name: '<img src="https://example.invalid/pixel" onerror="window.previewRan=true">', target: "~/.claude/agents/" + "long-name-".repeat(15) + ".md", status: "blocked", reason: "targetUnavailable" },
        { kind: "mcp", name: "protected-mcp", target: "~/.claude.json · mcpServers", status: "deferred", reason: "mcpWriterPending" },
      ] };
    } };
  }, { mode });
  await page.goto("/");
  await page.getByRole("button", { name: "Preview activation", exact: true }).click();
}

test("compares without mutations, refreshes and restores keyboard focus", async ({ page }) => {
  await desktop(page);
  await expect(page.getByRole("heading", { name: "Activation preview" })).toBeVisible();
  await expect(page.getByText("Would create", { exact: true })).toBeVisible();
  await expect(page.getByText("Would replace", { exact: true })).toBeVisible();
  await expect(page.getByText("Blocked", { exact: true })).toBeVisible();
  await expect(page.getByText("Not supported yet", { exact: true })).toBeVisible();
  await expect(page.getByText(/Settings overlays and MCP tool rules/)).toBeVisible();
  await expect(page.getByRole("navigation", { name: "Main navigation" }).getByRole("button", { name: /^Library/ })).toBeDisabled();
  await expect(page.getByRole("button", { name: "New profile", exact: true })).toBeDisabled();
  await expect(page.locator(".activation-preview img, .activation-preview script")).toHaveCount(0);
  await expect(page.getByRole("button", { name: /^Apply/ })).toHaveCount(0);
  await page.getByRole("button", { name: "Refresh preview" }).click();
  await expect(page.getByText("Would create", { exact: true })).toHaveCount(0);
  await expect(page.getByText("Unchanged", { exact: true })).toHaveCount(2);
  await expect(page.getByRole("status").filter({ hasText: "Preview refreshed. Result updated." })).toBeVisible();
  await page.getByRole("button", { name: "Refresh preview", exact: true }).click();
  await expect(page.getByRole("button", { name: "Refreshing…", exact: true })).toBeDisabled();
  await expect(page.getByText("Unchanged", { exact: true })).toHaveCount(2);
  await expect(page.getByRole("status").filter({ hasText: "Preview refreshed. Result unchanged." })).toBeVisible();
  await expect(page.getByRole("button", { name: "Refresh preview", exact: true })).toBeEnabled();
  await page.screenshot({ path: "test-results/activation-refresh-feedback.png", fullPage: true });
  await page.getByRole("button", { name: "Close preview" }).press("Escape");
  await expect(page.getByRole("button", { name: "Preview activation", exact: true })).toBeFocused();
  await expect(page.getByRole("button", { name: "New profile", exact: true })).toBeEnabled();
});

test("recovers from preview failure with retry", async ({ page }) => {
  await desktop(page, "retry");
  await expect(page.getByRole("alert")).toContainText("The saved profile is unavailable");
  await page.getByRole("button", { name: "Retry preview" }).click();
  await expect(page.getByText("Would replace", { exact: true })).toBeVisible();
  await expect(page.getByRole("alert")).toHaveCount(0);
  await page.getByRole("button", { name: "Refresh preview", exact: true }).click();
  await expect(page.getByRole("alert")).toContainText("The preview exceeded");
  await expect(page.getByText("Would replace", { exact: true })).toBeVisible();
  await expect(page.getByText(/Refresh failed. Showing the previous result/)).toBeVisible();
  await page.getByRole("button", { name: "Retry preview" }).click();
  await expect(page.getByText("Preview refreshed. Result unchanged.", { exact: true })).toBeVisible();
  await expect(page.getByRole("alert")).toHaveCount(0);
});

test("explains empty selections", async ({ page }) => {
  await desktop(page, "empty");
  await expect(page.getByText(/No library items selected/)).toBeVisible();
  await expect(page.getByRole("list", { name: "Selected file comparisons" })).toHaveCount(0);
});

test("can close during loading and ignores the late response", async ({ page }) => {
  await desktop(page, "slow");
  await expect(page.getByText("Comparing selected files…")).toBeVisible();
  await page.getByRole("button", { name: "Close preview" }).click();
  await page.waitForTimeout(700);
  await expect(page.getByRole("heading", { name: "Activation preview" })).toHaveCount(0);
  await expect(page.getByRole("button", { name: "Preview activation", exact: true })).toBeFocused();
});

for (const theme of ["light", "dark"] as const) {
  for (const viewport of [{ width: 1280, height: 800 }, { width: 960, height: 600 }, { width: 480, height: 600 }]) {
    test(`preview accessibility and layout ${theme} ${viewport.width}`, async ({ page }) => {
      await page.setViewportSize(viewport);
      await page.addInitScript((theme) => localStorage.setItem("seiri.theme", theme), theme);
      await desktop(page);
      await expect(page.getByText("Would replace", { exact: true })).toBeVisible();
      expect((await new AxeBuilder({ page }).analyze()).violations).toEqual([]);
      expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true);
      await page.screenshot({ path: `test-results/activation-${theme}-${viewport.width}.png`, fullPage: true });
    });
  }
}
