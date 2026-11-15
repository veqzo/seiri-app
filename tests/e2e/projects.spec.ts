import { test, expect, type Page } from "@playwright/test";
import AxeBuilder from "@axe-core/playwright";
import { readFileSync } from "node:fs";
const config = JSON.parse(readFileSync(new URL("../../apps/desktop/src-tauri/tauri.conf.json", import.meta.url), "utf8"));
const id = "0123456789abcdef0123456789abcdef";

async function desktop(page: Page, mode: "normal" | "pending" | "blocked" | "malformed" = "normal") {
  await page.route("**/*", async (route) => {
    if (!route.request().isNavigationRequest()) return route.continue();
    const response = await route.fetch();
    await route.fulfill({ response, headers: { ...response.headers(), "content-security-policy": config.app.security.csp } });
  });
  await page.addInitScript(({ mode, id }) => {
    const root = window as unknown as { isTauri: boolean; calls: { command: string; args: Record<string, unknown> }[]; __TAURI_INTERNALS__: { invoke: (command: string, args: Record<string, unknown>) => Promise<unknown> } };
    root.isTauri = true;
    root.calls = [];
    let registered = false, active = false, pending = mode === "pending", token: string | null = null, plans = 0;
    const project = () => ({ id, name: "shop", path: "C:\\work\\shop", available: true, activeProfile: active ? "backend" : null, stateUnavailable: false, pending });
    const profile = (scope: string) => ({ name: "backend", scope, targets: ["claude"], commands: 0, skills: 1, agents: 0, mcp: 0, instructions: 0 });
    root.__TAURI_INTERNALS__ = { invoke: async (command, args = {}) => {
      root.calls.push({ command, args });
      if ("path" in args || "folder" in args) throw new Error("The webview must never send a path");
      switch (command) {
        case "list_profiles": return { profiles: [profile(args.project ? "project" : "global")], skipped: 0 };
        case "list_library": return { items: [], rejected: 0 };
        case "load_profile_references": return { targets: ["claude"], skills: [], agents: [], commands: [], mcp: [], instructions: null };
        case "estimate_profile_tokens": return { startup: args.project ? 1000 : 234, onCall: 10, mcpServers: 0, missing: 0 };
        case "list_projects": return { projects: registered ? [project()] : [], skipped: 0, globalProfile: "base", globalPending: false };
        case "register_project": registered = true; return project();
        case "preview_project_activation": {
          if (args.project !== id) throw new Error("Wrong project");
          if (mode === "malformed") // A response the view cannot render: blockers is missing.
            return { profile: "backend", rows: [], toolRulesDeferred: false,
              activation: { token: null, activeProfile: null, undoTransaction: null, recoveryRequired: false, mcpRelease: false } };
          if (mode === "blocked") // Same shape as ProjectPreview in the Rust core: no comparison rows.
            return { profile: "backend", rows: [], toolRulesDeferred: false,
              activation: { token: null, activeProfile: null, undoTransaction: null, recoveryRequired: false, mcpRelease: false,
                blockers: ["Project MCP servers are supported on Windows only for now. Remove the MCP servers from the project profile before retrying."],
                changes: [], settings: [], mcp: [], shadowing: [], managedFiles: 0, runningSessions: 0, sessionsUnverified: false } };
          plans += 1;
          token = pending ? null : `plan-${plans}`;
          return { profile: "backend", toolRulesDeferred: false,
            rows: [{ kind: "skill", name: "review", target: "<project>/.claude/skills/review", status: active ? "unchanged" : "create", reason: null }],
            activation: { token, activeProfile: active ? "backend" : null, undoTransaction: active ? "111-222-333" : null, recoveryRequired: pending, mcpRelease: false,
              blockers: pending ? ["A pending activation needs recovery before another change can run."] : [],
              changes: active || pending ? [] : [{ target: "<project>/.claude/skills/review", action: "create" }], managedFiles: 1,
              settings: [], mcp: [], shadowing: ["The personal skill `review` wins over the project skill of the same name."],
              runningSessions: 0, sessionsUnverified: false } };
        }
      }
      if (!args.acknowledged || args.project !== id) throw new Error("Missing acknowledgement or project");
      if (command === "apply_project_activation") {
        if (!token || args.token !== token) throw new Error("Invalid token");
        token = null;
        active = true;
      } else if (command === "undo_project_activation") {
        if (args.transactionId !== "111-222-333") throw new Error("Wrong undo target");
        active = false;
      } else if (command === "release_project_activation") {
        active = false;
        pending = false;
        return null;
      } else throw new Error(`Unexpected command: ${command}`);
      return { backupId: "987-654-321" };
    } };
  }, { mode, id });
  await page.goto("/");
  await page.getByRole("navigation", { name: "Main navigation" }).getByRole("button", { name: /Projects/ }).click();
}

async function addProject(page: Page) {
  await expect(page.getByRole("heading", { name: "No projects yet" })).toBeVisible();
  await page.getByRole("button", { name: "Add project", exact: true }).first().click();
  await expect(page.getByRole("region", { name: "Registered projects" })).toContainText("C:\\work\\shop");
}

async function confirm(page: Page, label: string) {
  await page.getByRole("button", { name: label, exact: true }).click();
  const dialog = page.getByRole("dialog");
  await expect(dialog.getByRole("button", { name: label, exact: true })).toBeDisabled();
  await dialog.getByRole("checkbox").check();
  await dialog.getByRole("button", { name: label, exact: true }).click();
}

test("registers a project, shows the token sum, warns about shadowing, activates and undoes", async ({ page }) => {
  await desktop(page);
  await addProject(page);
  await expect(page.getByText("Project profile · shop · Saved locally")).toBeVisible();
  await expect(page.getByText("Project ≈ 1,000 tokens · Global ≈ 234 tokens (base) · Total ≈ 1,234 tokens")).toBeVisible();
  await page.getByRole("button", { name: "Preview activation", exact: true }).click();
  await expect(page.getByRole("list", { name: "Shadowing warnings" })).toContainText("The personal skill `review` wins");
  const plan = await new AxeBuilder({ page }).include(".activation-plan").analyze();
  expect(plan.violations).toEqual([]);
  await confirm(page, "Activate file profile");
  await expect(page.getByText("File profile activated. A local backup was saved.", { exact: true })).toBeVisible();
  await confirm(page, "Undo activation");
  await expect(page.getByText("Activation undone. Previous files and active profile restored.", { exact: true })).toBeVisible();
  const calls = await page.evaluate(() => (window as unknown as { calls: { command: string; args: Record<string, unknown> }[] }).calls);
  expect(calls.filter((call) => call.command === "list_profiles" && call.args.project === id).length).toBeGreaterThan(0);
  expect(calls.some((call) => call.command === "apply_profile_activation")).toBe(false);
});

test("project editor keeps target agents fixed to Claude Code", async ({ page }) => {
  await desktop(page);
  await addProject(page);
  await page.getByRole("button", { name: "Edit contents" }).click();
  await expect(page.getByRole("checkbox", { name: "Claude Code" })).toBeChecked();
  for (const name of ["Claude Code", "Codex", "Antigravity"]) {
    await expect(page.getByRole("checkbox", { name })).toBeDisabled();
  }
  await expect(page.getByText("Project profiles target Claude Code.")).toBeVisible();
});

test("a blocked project plan shows the blockers and no activate button", async ({ page }) => {
  await desktop(page, "blocked");
  await addProject(page);
  await page.getByRole("button", { name: "Preview activation", exact: true }).click();
  await expect(page.getByRole("heading", { name: "Activation preview" })).toBeVisible();
  await expect(page.locator(".activation-blockers")).toContainText("Project MCP servers are supported on Windows only for now.");
  await expect(page.getByRole("button", { name: "Activate file profile", exact: true })).toHaveCount(0);
  await expect(page.getByRole("button", { name: "Close preview" })).toBeEnabled();
});

test("a render error shows Reload view instead of a black window", async ({ page }) => {
  await desktop(page, "malformed");
  await addProject(page);
  await page.getByRole("button", { name: "Preview activation", exact: true }).click();
  const alert = page.getByRole("alert");
  await expect(alert).toContainText("Something went wrong in this view");
  const axe = await new AxeBuilder({ page }).include(".error-boundary").analyze();
  expect(axe.violations).toEqual([]);
  await alert.getByRole("button", { name: "Reload view" }).click();
  await expect(page.getByRole("heading", { name: "Profiles", level: 1 })).toBeVisible();
  await expect(page.getByRole("alert")).toHaveCount(0);
});

test("release dialog names the tmp files and needs the acknowledgement", async ({ page }) => {
  await desktop(page, "pending");
  await addProject(page);
  await expect(page.getByRole("button", { name: "Relink", exact: true })).toBeDisabled();
  await expect(page.getByText("A pending activation of this project needs recovery first. Use the activation preview to recover it.")).toBeVisible();
  await page.getByRole("button", { name: "Release project", exact: true }).click();
  const dialog = page.getByRole("dialog");
  await expect(dialog).toContainText(".seiri-*.tmp");
  await expect(dialog).toContainText("Release cannot be undone");
  await expect(dialog).toContainText("C:\\work\\shop");
  await expect(dialog.getByRole("button", { name: "Release", exact: true })).toBeDisabled();
  const results = await new AxeBuilder({ page }).include(".activation-dialog").analyze();
  expect(results.violations).toEqual([]);
  await dialog.getByRole("checkbox").check();
  await dialog.getByRole("button", { name: "Release", exact: true }).click();
  await expect(page.getByText('Project "shop" released. Seiri no longer manages its files.')).toBeVisible();
  await expect(page.getByRole("button", { name: "Relink", exact: true })).toBeEnabled();
});
