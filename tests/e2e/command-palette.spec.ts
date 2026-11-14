import { test, expect, type Page } from "@playwright/test";
import AxeBuilder from "@axe-core/playwright";

async function desktop(page: Page, tray: { kind: string; name?: string } | null = null) {
  await page.addInitScript((tray) => {
    const profiles = ["backend", "docs", "ops", "web", "ktor-api", "zeta"].map((name) => ({
      name, scope: "global", targets: ["claude"], skills: 2, agents: 0, commands: 0, instructions: 0, mcp: 1,
    }));
    const items = [
      ...["alpha", "beta", "gamma", "delta", "ktor-skill"].map((name) => ({ kind: "skill", name, bytes: 1200 })),
      { kind: "agent", name: "reviewer", bytes: 80 },
      { kind: "mcp", name: "github", bytes: 5 },
      { kind: "command", name: "deploy", bytes: 5 },
    ];
    const root = window as unknown as {
      isTauri: boolean;
      calls: string[];
      pending: unknown;
      __TAURI_INTERNALS__: { invoke: (command: string, args: Record<string, unknown>) => Promise<unknown> };
    };
    root.isTauri = true;
    root.calls = [];
    root.pending = tray;
    root.__TAURI_INTERNALS__ = { invoke: async (command, args) => {
      root.calls.push(command);
      if (command === "take_tray_navigation") {
        const target = root.pending;
        root.pending = null;
        return target;
      }
      if (command === "list_profiles") return { profiles, skipped: 0 };
      if (command === "list_library") return { items, rejected: 0 };
      if (command === "estimate_profile_tokens") return { startup: 1, onCall: 1, mcpServers: 0, missing: 0 };
      if (command === "run_doctor") return { findings: [], filesRead: 1, profilesChecked: 1 };
      if (command === "preview_library_item") return `preview of ${String(args.name)}`;
      if (command === "preview_profile_activation") return { profile: args.name, toolRulesDeferred: false, rows: [] };
      throw new Error(`Unexpected command: ${command}`);
    } };
  }, tray);
  await page.goto("/");
  if (!tray) await expect(page.getByRole("heading", { name: "backend" })).toBeVisible();
}

const calls = (page: Page) => page.evaluate(() => (window as unknown as { calls: string[] }).calls.length);
const palette = (page: Page) => page.getByRole("dialog", { name: "Command palette" });
const input = (page: Page) => palette(page).getByRole("combobox");

test("Ctrl+K opens the palette with groups in order and four entries per group", async ({ page }) => {
  await desktop(page);
  await page.keyboard.press("ControlOrMeta+k");
  await expect(palette(page)).toBeVisible();
  await expect(input(page)).toBeFocused();
  await expect(palette(page).getByRole("group")).toHaveCount(5);
  await expect(palette(page).locator(".palette-group")).toHaveText(["Actions", "Profiles", "Skills", "Agents", "MCP servers"]);
  await expect(palette(page).getByRole("group", { name: "Actions" }).getByRole("option")).toHaveCount(3);
  await expect(palette(page).getByRole("group", { name: "Profiles" }).getByRole("option")).toHaveCount(4);
  await expect(palette(page).getByRole("group", { name: "Skills" }).getByRole("option")).toHaveCount(4);
  await expect(palette(page).getByRole("option").first()).toHaveAttribute("aria-selected", "true");
  await expect(palette(page)).not.toContainText("deploy");
  await expect(palette(page).getByText("Workspace terminal")).toHaveCount(0);
  await expect(palette(page).locator(".palette-footer")).toContainText("Esc close");
});

test("a query shows every match and highlights the matching part", async ({ page }) => {
  await desktop(page);
  await page.keyboard.press("ControlOrMeta+k");
  await input(page).fill("KTOR");
  await expect(palette(page).getByRole("option")).toHaveCount(2);
  const marks = palette(page).locator("mark");
  await expect(marks).toHaveText(["ktor", "ktor"]);
  await expect(marks.first()).toHaveCSS("text-decoration-line", "underline");
  await expect(marks.first()).toHaveCSS("font-weight", "700");
  await input(page).fill("sk");
  await expect(palette(page).getByRole("group", { name: "Skills" }).getByRole("option")).toHaveCount(1);
});

test("arrow keys and Enter open a profile and a library item", async ({ page }) => {
  await desktop(page);
  await page.keyboard.press("ControlOrMeta+k");
  await input(page).fill("zeta");
  await page.keyboard.press("Enter");
  await expect(palette(page)).toBeHidden();
  await expect(page.getByRole("heading", { name: "zeta" })).toBeVisible();

  await page.keyboard.press("ControlOrMeta+k");
  await input(page).fill("a");
  const active = await input(page).getAttribute("aria-activedescendant");
  await page.keyboard.press("ArrowDown");
  expect(await input(page).getAttribute("aria-activedescendant")).not.toBe(active);
  await page.keyboard.press("ArrowUp");
  expect(await input(page).getAttribute("aria-activedescendant")).toBe(active);
  await input(page).fill("gamma");
  await page.keyboard.press("Enter");
  await expect(page.getByRole("button", { name: /^Library/ }).first()).toHaveAttribute("aria-current", "page");
  await expect(page.getByRole("heading", { name: "gamma" })).toBeVisible();
  await expect(page.getByLabel("Source preview")).toHaveText("preview of gamma");
});

test("the Doctor action opens Doctor and clicking an MCP row opens the library item", async ({ page }) => {
  await desktop(page);
  await page.keyboard.press("ControlOrMeta+k");
  await input(page).fill("doctor");
  await page.keyboard.press("Enter");
  await expect(page.getByRole("button", { name: /^Doctor/ }).first()).toHaveAttribute("aria-current", "page");
  await page.keyboard.press("ControlOrMeta+k");
  await palette(page).getByRole("option", { name: /github/ }).click();
  await expect(page.getByRole("heading", { name: "github" })).toBeVisible();
});

test("Esc closes the palette and returns focus", async ({ page }) => {
  await desktop(page);
  const opener = page.getByRole("button", { name: /^Library/ }).first();
  await opener.focus();
  await page.keyboard.press("ControlOrMeta+k");
  await expect(palette(page)).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(palette(page)).toBeHidden();
  await expect(opener).toBeFocused();
});

test("no match shows the query as text and an empty state", async ({ page }) => {
  await desktop(page);
  await page.keyboard.press("ControlOrMeta+k");
  await input(page).fill("<img src=x onerror=window.xss=1>");
  await expect(palette(page).getByRole("status")).toContainText("No matches for “<img src=x onerror=window.xss=1>”");
  await expect(palette(page).getByRole("option")).toHaveCount(0);
  await expect(input(page)).toHaveAttribute("aria-expanded", "false");
  expect(await page.evaluate(() => (window as unknown as { xss?: number }).xss)).toBeUndefined();
});

test("opening and typing make no IPC call", async ({ page }) => {
  await desktop(page);
  await expect.poll(() => calls(page)).toBeGreaterThan(0);
  const before = await calls(page);
  await page.keyboard.press("ControlOrMeta+k");
  await input(page).pressSequentially("ktor");
  await page.keyboard.press("Escape");
  expect(await calls(page)).toBe(before);
});

test("the palette does not open during an activation preview or a profile form", async ({ page }) => {
  await desktop(page);
  await page.getByRole("button", { name: "Preview activation" }).click();
  await expect(page.getByRole("heading", { name: "Activation preview" })).toBeVisible();
  await page.keyboard.press("ControlOrMeta+k");
  await expect(palette(page)).toBeHidden();
  await expect(page.getByRole("heading", { name: "Activation preview" })).toBeVisible();
  await page.getByRole("button", { name: /^Close|^Back|^Cancel/ }).first().click();
  await expect(page.getByRole("heading", { name: "Activation preview" })).toHaveCount(0);

  await page.getByRole("button", { name: "New profile" }).click();
  await page.getByLabel("Name").fill("draft");
  await page.keyboard.press("ControlOrMeta+k");
  await expect(palette(page)).toBeHidden();
  await expect(page.getByLabel("Name")).toHaveValue("draft");
});

test("the new-profile action opens the form", async ({ page }) => {
  await desktop(page);
  await page.keyboard.press("ControlOrMeta+k");
  await input(page).fill("create");
  await page.keyboard.press("Enter");
  await expect(page.getByRole("heading", { name: "New profile", level: 2 })).toBeVisible();
});

test("the palette has no accessibility violations", async ({ page }) => {
  await desktop(page);
  await page.keyboard.press("ControlOrMeta+k");
  await expect(palette(page)).toBeVisible();
  const result = await new AxeBuilder({ page }).analyze();
  expect(result.violations).toEqual([]);
  await input(page).fill("nomatch");
  const empty = await new AxeBuilder({ page }).analyze();
  expect(empty.violations).toEqual([]);
});

const nav = (page: Page, name: RegExp) => page.getByRole("button", { name }).first().click();

test("the new-profile request is one-shot and the palette stays closed while its form is open", async ({ page }) => {
  await desktop(page);
  await page.keyboard.press("ControlOrMeta+k");
  await input(page).fill("create");
  await page.keyboard.press("Enter");
  const form = page.getByRole("heading", { name: "New profile", level: 2 });
  await expect(form).toBeVisible();
  await page.keyboard.press("ControlOrMeta+k");
  await expect(palette(page)).toBeHidden();
  await page.getByRole("button", { name: "Cancel" }).click();
  await nav(page, /^Doctor/);
  await nav(page, /^Profiles/);
  await expect(page.getByRole("heading", { name: "backend" })).toBeVisible();
  await expect(form).toHaveCount(0);
});

test("a tray preview request is one-shot", async ({ page }) => {
  await desktop(page, { kind: "profile", name: "docs" });
  await expect(page.getByRole("heading", { name: "Activation preview" })).toBeVisible();
  await page.keyboard.press("ControlOrMeta+k");
  await expect(palette(page)).toBeHidden();
  await page.getByRole("button", { name: "Close preview" }).click();
  await nav(page, /^Doctor/);
  await nav(page, /^Profiles/);
  await expect(page.getByRole("heading", { name: "Activation preview" })).toHaveCount(0);
});

test("a palette library selection is one-shot", async ({ page }) => {
  await desktop(page);
  await page.keyboard.press("ControlOrMeta+k");
  await input(page).fill("gamma");
  await page.keyboard.press("Enter");
  await expect(page.getByRole("heading", { name: "gamma" })).toBeVisible();
  await nav(page, /^Doctor/);
  await nav(page, /^Library/);
  await expect(page.getByRole("heading", { name: "alpha" })).toBeVisible();
  await expect(page.getByRole("heading", { name: "gamma" })).toHaveCount(0);
});
