import { test, expect, type Page } from "@playwright/test";
import AxeBuilder from "@axe-core/playwright";

interface Options {
  root?: "present" | "missing" | "rejected";
  failDetect?: boolean;
  failMcpOnce?: boolean;
  loseSaveOnce?: boolean;
}

async function desktop(page: Page, options: Options = {}) {
  await page.addInitScript((options) => {
    const imported = [
      { kind: "instructions", name: "CLAUDE.md", bytes: 120 },
      { kind: "skill", name: "review", bytes: 300 },
      { kind: "agent", name: "planner", bytes: 200 },
      { kind: "command", name: "ship", bytes: 90 },
    ];
    const root = window as unknown as {
      isTauri: boolean;
      calls: { command: string; args: unknown }[];
      __TAURI_INTERNALS__: {
        invoke: (command: string, args: unknown) => Promise<unknown>;
      };
    };
    const state = {
      items: [] as { kind: string; name: string; bytes: number }[],
      profiles: [] as unknown[],
      failMcp: options.failMcpOnce ?? false,
      loseSave: options.loseSaveOnce ?? false,
      references: JSON.stringify({ targets: ["claude"], mcp: [], skills: [], agents: [], commands: [], instructions: null }),
    };
    const report = { imported: 0, conflicts: 0, rejected: 0, failed: 0, sourceMissing: false };
    root.isTauri = true;
    root.calls = [];
    root.__TAURI_INTERNALS__ = {
      invoke: async (command, args) => {
        root.calls.push({ command, args });
        if (command === "list_profiles") return { profiles: state.profiles, skipped: 0 };
        if (command === "list_library") return { items: state.items, rejected: 0 };
        if (command === "detect_setup") {
          if (options.failDetect) throw "Setup detection failed. Retry the operation.";
          const found = (options.root ?? "present") === "present";
          return {
            binary: false,
            root: options.root ?? "present",
            instructions: found ? 1 : 0,
            skills: found ? 1 : 0,
            agents: found ? 1 : 0,
            commands: found ? 1 : 0,
            issues: found ? 2 : 0,
          };
        }
        if (command === "import_claude_library") {
          state.items = [...state.items, ...imported];
          return { ...report, imported: 4 };
        }
        if (command === "import_claude_mcp") {
          if (state.failMcp) {
            state.failMcp = false;
            return { ...report, failed: 1, cleanupFailed: 0 };
          }
          state.items = [...state.items, { kind: "mcp", name: "github", bytes: 0 }];
          return { ...report, imported: 1, cleanupFailed: 0 };
        }
        if (command === "create_profile") {
          const { name } = args as { name: string };
          // Same rule as the Rust validator (profile_store::validate_name).
          if (!/^[a-z0-9][a-z0-9._-]{0,63}$/.test(name))
            throw "Use 1–64 lowercase letters, digits, dots, hyphens or underscores. Start with a letter or digit; avoid device names and trailing dots.";
          const profile = { name: "standard", scope: "global", targets: ["claude"], skills: 0, agents: 0, commands: 0, mcp: 0, instructions: 0 };
          state.profiles = [profile];
          return profile;
        }
        if (command === "load_profile_references") return JSON.parse(state.references);
        if (command === "save_profile_references") {
          const { expected, references } = args as { expected: unknown; references: unknown };
          if (JSON.stringify(expected) !== state.references)
            throw "The profile changed. Reload it and retry.";
          state.references = JSON.stringify(references);
          if (state.loseSave) {
            state.loseSave = false;
            throw "Profile storage is unavailable. Retry the operation.";
          }
          const profile = { name: "standard", scope: "global", targets: ["claude"], skills: 1, agents: 1, commands: 1, mcp: 1, instructions: 1 };
          state.profiles = [profile];
          return profile;
        }
        if (command === "estimate_profile_tokens")
          return { startup: 100, onCall: 200, mcpServers: 1, missing: 0 };
        throw `unexpected command ${command}`;
      },
    };
  }, options);
  await page.goto("/");
}

const calls = (page: Page) =>
  page.evaluate(() =>
    (window as unknown as { calls: { command: string; args: unknown }[] }).calls,
  );

test("first run imports the setup into one standard profile", async ({ page }) => {
  await desktop(page);
  await expect(
    page.getByRole("heading", { name: "Welcome. We found your setup." }),
  ).toBeVisible();
  const list = page.getByRole("list", { name: "Found setups" });
  await expect(list).toContainText("CLAUDE.md · 1 skill · 1 subagent · 1 command");
  await expect(list).toContainText("found");
  await expect(list).toContainText("The claude binary is not in PATH.");
  await expect(list).toContainText("2 entries skipped");
  await expect(page.getByText("1 of 1 found setups selected")).toBeVisible();
  const axe = await new AxeBuilder({ page })
    .withTags(["wcag2a", "wcag2aa", "wcag21a", "wcag21aa", "wcag22aa"])
    .analyze();
  expect(axe.violations).toEqual([]);

  await page.getByRole("button", { name: "Import and continue" }).click();
  await expect(page.getByRole("heading", { name: "Profiles", level: 1 })).toBeVisible();
  await expect(
    page.getByRole("button", { name: "standard", pressed: true }),
  ).toBeVisible();
  const log = await calls(page);
  const writes = log
    .map((call) => call.command)
    .filter((command) => !["list_profiles", "list_library", "list_projects", "detect_setup", "estimate_profile_tokens", "load_profile_references", "take_tray_navigation"].includes(command));
  expect(writes).toEqual([
    "import_claude_library",
    "import_claude_mcp",
    "create_profile",
    "save_profile_references",
  ]);
  expect(log.find((call) => call.command === "save_profile_references")?.args).toEqual({
    name: "standard",
    expected: { targets: ["claude"], mcp: [], skills: [], agents: [], commands: [], instructions: null },
    references: {
      targets: ["claude"],
      mcp: ["github"],
      skills: ["review"],
      agents: ["planner"],
      commands: ["ship"],
      instructions: "CLAUDE.md",
    },
  });
});

test("a failed step shows an alert and Retry resumes at that step", async ({ page }) => {
  await desktop(page, { failMcpOnce: true });
  await page.getByRole("button", { name: "Import and continue" }).click();
  await expect(page.getByRole("alert")).toContainText("Importing MCP servers failed.");
  await expect(page.getByRole("alert")).toContainText("Some items could not be imported");
  await page.getByRole("button", { name: "Retry" }).click();
  await expect(page.getByRole("heading", { name: "Profiles", level: 1 })).toBeVisible();
  const commands = (await calls(page)).map((call) => call.command);
  expect(commands.filter((command) => command === "import_claude_library")).toHaveLength(1);
  expect(commands.filter((command) => command === "import_claude_mcp")).toHaveLength(2);
});

test("Retry after a lost save response succeeds", async ({ page }) => {
  await desktop(page, { loseSaveOnce: true });
  await page.getByRole("button", { name: "Import and continue" }).click();
  await expect(page.getByRole("alert")).toContainText("Profile storage is unavailable");
  await page.getByRole("button", { name: "Retry" }).click();
  await expect(page.getByRole("heading", { name: "Profiles", level: 1 })).toBeVisible();
  const commands = (await calls(page)).map((call) => call.command);
  expect(commands.filter((command) => command === "create_profile")).toHaveLength(1);
  expect(commands.filter((command) => command === "save_profile_references")).toHaveLength(2);
});

test("files only skips the MCP import", async ({ page }) => {
  await desktop(page);
  await page.getByLabel("MCP servers from ~/.claude.json").uncheck();
  await page.getByRole("button", { name: "Import and continue" }).click();
  await expect(page.getByRole("heading", { name: "Profiles", level: 1 })).toBeVisible();
  const commands = (await calls(page)).map((call) => call.command);
  expect(commands).not.toContain("import_claude_mcp");
});

test("a missing setup disables the import and Start without import opens the hub", async ({ page }) => {
  await desktop(page, { root: "missing" });
  await expect(page.getByRole("heading", { name: "Welcome to Seiri." })).toBeVisible();
  await expect(page.getByLabel("Claude Code")).toBeDisabled();
  await expect(page.getByRole("button", { name: "Import and continue" })).toBeDisabled();
  await expect(page.getByText("0 of 1 found setups selected")).toBeVisible();
  await page.getByRole("button", { name: "Start without import" }).click();
  await expect(page.getByRole("heading", { name: "No profiles yet" })).toBeVisible();
  const commands = (await calls(page)).map((call) => call.command);
  expect(commands).not.toContain("create_profile");
});

test("a detection error opens the hub instead of the first-run screen", async ({ page }) => {
  await desktop(page, { failDetect: true });
  await expect(page.getByRole("heading", { name: "No profiles yet" })).toBeVisible();
  await expect(page.getByRole("complementary", { name: "Welcome" })).toHaveCount(0);
});

test("the first-run screen fits 390 px without horizontal overflow", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await desktop(page);
  await expect(page.getByRole("button", { name: "Import and continue" })).toBeVisible();
  const overflow = await page.evaluate(
    () => document.documentElement.scrollWidth - document.documentElement.clientWidth,
  );
  expect(overflow).toBeLessThanOrEqual(0);
});
