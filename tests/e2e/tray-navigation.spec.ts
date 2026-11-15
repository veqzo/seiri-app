import { test, expect, type Page } from "@playwright/test";

type Target = { kind: "profile"; name: string } | { kind: "doctor" };

async function desktop(page: Page, first: Target | null) {
  await page.addInitScript((first) => {
    const summaries = ["backend", "docs", "codex"].map((name) => ({ name, scope: "global", targets: [name === "codex" ? "codex" : "claude"], skills: 1, agents: 0, commands: 0, instructions: 0, mcp: 0 }));
    const root = window as unknown as { isTauri: boolean; pending: unknown; takes: number; previews: string[]; codexPreviews: string[]; __TAURI_INTERNALS__: { invoke: (command: string, args: Record<string, unknown>) => Promise<unknown> } };
    root.isTauri = true;
    root.pending = first;
    root.takes = 0;
    root.previews = [];
    root.codexPreviews = [];
    root.__TAURI_INTERNALS__ = { invoke: async (command, args) => {
      if (command === "take_tray_navigation") {
        root.takes += 1;
        const target = root.pending;
        root.pending = null;
        return target;
      }
      if (command === "list_profiles") return { profiles: summaries, skipped: 0 };
      if (command === "list_library") return { items: [], rejected: 0 };
      if (command === "estimate_profile_tokens") return { startup: 1, onCall: 1, mcpServers: 0, missing: 0 };
      if (command === "run_doctor") return { findings: [], filesRead: 1, profilesChecked: 1 };
      if (command === "preview_profile_activation") {
        root.previews.push(String(args.name));
        return { profile: args.name, toolRulesDeferred: false, rows: [] };
      }
      if (command === "preview_codex_activation") {
        root.codexPreviews.push(String(args.name));
        return { profile: args.name, rows: [], toolRulesDeferred: false, codexHome: "/example/.codex", codexHomeSource: "default", activation: { token: null, activeProfile: null, undoTransaction: null, recoveryRequired: false, mcpRelease: false, blockers: [], changes: [], settings: [], mcp: [], managedFiles: 0, runningSessions: 0, sessionsUnverified: false } };
      }
      throw new Error(`Unexpected command: ${command}`);
    } };
  }, first);
  await page.goto("/");
}

test("a tray profile request opens that profile's activation preview", async ({ page }) => {
  await desktop(page, { kind: "profile", name: "docs" });
  await expect(page.getByRole("heading", { name: "Activation preview" })).toBeVisible();
  await expect(page.locator(".activation-preview .activation-profile").first()).toHaveText(/^docs/);
  expect(await page.evaluate(() => (window as unknown as { previews: string[] }).previews)).toEqual(["docs"]);
  await expect(page.getByRole("button", { name: /^Activate|^Apply/ })).toHaveCount(0);
});

test("a Codex-only tray request uses the Codex preview", async ({ page }) => {
  await desktop(page, { kind: "profile", name: "codex" });
  await expect(page.getByRole("heading", { name: "Activation preview" })).toBeVisible();
  await expect(page.getByText("Codex home:", { exact: false })).toContainText("/example/.codex");
  const calls = await page.evaluate(() => {
    const root = window as unknown as { previews: string[]; codexPreviews: string[] };
    return { claude: root.previews, codex: root.codexPreviews };
  });
  expect(calls).toEqual({ claude: [], codex: ["codex"] });
});

test("a tray Doctor request opens the Doctor view", async ({ page }) => {
  await desktop(page, { kind: "doctor" });
  await expect(page.getByRole("button", { name: /^Doctor/ }).first()).toHaveAttribute("aria-current", "page");
});

test("focus asks again, once per target, and an open preview is not interrupted", async ({ page }) => {
  await desktop(page, null);
  await expect(page.getByRole("heading", { name: "backend" })).toBeVisible();
  await page.evaluate(() => {
    const root = window as unknown as { pending: unknown };
    root.pending = { kind: "profile", name: "docs" };
    window.dispatchEvent(new Event("focus"));
  });
  await expect(page.getByRole("heading", { name: "Activation preview" })).toBeVisible();
  await page.evaluate(() => {
    const root = window as unknown as { pending: unknown };
    root.pending = { kind: "doctor" };
    window.dispatchEvent(new Event("focus"));
  });
  await expect.poll(() => page.evaluate(() => (window as unknown as { pending: unknown }).pending)).toBeNull();
  await expect(page.getByRole("heading", { name: "Activation preview" })).toBeVisible();
});
