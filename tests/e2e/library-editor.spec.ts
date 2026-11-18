import { test, expect, type Page } from "@playwright/test";
import AxeBuilder from "@axe-core/playwright";
import { readFileSync } from "node:fs";

const config = JSON.parse(
  readFileSync(
    new URL("../../apps/desktop/src-tauri/tauri.conf.json", import.meta.url),
    "utf8",
  ),
);
const payload =
  '<img src="https://example.invalid/pixel" onerror="window.previewRan = true">\n<script>window.previewRan = true</script>\n[link](javascript:alert(1))';

async function desktop(
  page: Page,
  options: {
    saveFailure?: boolean;
    missing?: boolean;
    importFailure?: boolean;
    mcpOutcome?: "failed" | "cleanup" | "missing";
  } = {},
) {
  await page.route("**/*", async (route) => {
    if (!route.request().isNavigationRequest()) return route.continue();
    const response = await route.fetch();
    await route.fulfill({
      response,
      headers: {
        ...response.headers(),
        "content-security-policy": config.app.security.csp,
      },
    });
  });
  await page.addInitScript(
    ({ options, payload }) => {
      type References = {
        targets: string[];
        mcp: string[];
        skills: string[];
        agents: string[];
        commands: string[];
        instructions: string | null;
      };
      const catalog = [
        { kind: "skill", name: "alpha", bytes: 128 },
        { kind: "skill", name: "beta", bytes: 64 },
        { kind: "agent", name: "reviewer", bytes: 32 },
        { kind: "command", name: "check", bytes: 16 },
        { kind: "instructions", name: "claude-global", bytes: 24 },
        { kind: "instructions", name: "concise", bytes: 24 },
      ];
      const mcpCatalog = [
        { kind: "mcp", name: "private-api", bytes: 320 },
        { kind: "mcp", name: "local-tools", bytes: 256 },
      ];
      const root = window as unknown as {
        isTauri: boolean;
        __TAURI_INTERNALS__: {
          invoke: (
            command: string,
            args: Record<string, unknown>,
          ) => Promise<unknown>;
        };
      };
      root.isTauri = true;
      const getReferences = (): References =>
        JSON.parse(
          sessionStorage.getItem("references") ??
            JSON.stringify({
              targets: ["claude"],
              mcp: [],
              skills: options.missing ? ["lost"] : [],
              agents: [],
              commands: [],
              instructions: null,
            }),
        );
      function summary() {
        const references = getReferences();
        return {
          name: "backend",
          scope: "global",
          targets: references.targets,
          skills: references.skills.length,
          agents: references.agents.length,
          commands: references.commands.length,
          instructions: references.instructions ? 1 : 0,
          mcp: references.mcp.length,
        };
      }
      root.__TAURI_INTERNALS__ = {
        invoke: async (command, args) => {
          if (command === "list_profiles")
            return { profiles: [summary()], skipped: 0 };
          if (command === "estimate_profile_tokens")
            return { startup: 1234, onCall: 5678, mcpServers: 1, missing: 0 };
          if (command === "list_library")
            return {
              items: [
                ...(sessionStorage.getItem("imported") ? catalog : []),
                ...(sessionStorage.getItem("mcp-imported") ? mcpCatalog : []),
              ],
              rejected: 0,
            };
          if (command === "import_claude_library") {
            if (options.importFailure)
              throw "The library is unavailable. Check folder permissions, then retry.";
            const existed = !!sessionStorage.getItem("imported");
            sessionStorage.setItem("imported", "true");
            return {
              imported: existed ? 0 : 6,
              conflicts: existed ? 6 : 0,
              rejected: 0,
              failed: 0,
              sourceMissing: false,
            };
          }
          if (command === "import_claude_mcp") {
            if (options.mcpOutcome)
              return {
                imported: 0,
                conflicts: 0,
                rejected: 0,
                failed: options.mcpOutcome === "missing" ? 0 : 1,
                cleanupFailed: options.mcpOutcome === "cleanup" ? 1 : 0,
                sourceMissing: options.mcpOutcome === "missing",
              };
            const existed = !!sessionStorage.getItem("mcp-imported");
            sessionStorage.setItem("mcp-imported", "true");
            return {
              imported: existed ? 0 : 2,
              conflicts: existed ? 2 : 0,
              rejected: 0,
              failed: 0,
              cleanupFailed: 0,
              sourceMissing: false,
            };
          }
          if (command === "preview_library_item" && args.kind === "mcp")
            return `MCP server: ${args.name}\nTransport: http\nConfiguration: protected references only\nPayload values are stored in the OS keyring.`;
          if (command === "preview_library_item")
            return args.name === "alpha"
              ? payload
              : `# ${args.name}\nfixture source`;
          if (command === "load_profile_references") return getReferences();
          if (command === "save_profile_references") {
            if (options.saveFailure)
              throw "The profile changed on disk. Cancel and reopen the editor before saving.";
            sessionStorage.setItem(
              "references",
              JSON.stringify(args.references),
            );
            return summary();
          }
          throw new Error(`Unexpected fixture command: ${command}`);
        },
      };
    },
    { options, payload },
  );
}

async function importFiles(page: Page) {
  await page.getByRole("button", { name: /^Library(?:\s*\d+)?$/ }).click();
  await page
    .getByRole("button", { name: "Import from Claude Code", exact: true })
    .click();
  await expect(
    page.getByRole("status", { name: "Library status" }),
  ).toContainText("6 added");
}
async function edit(page: Page) {
  await page.getByRole("button", { name: /^Profiles(?:\s*\d+)?$/ }).click();
  await page
    .getByRole("button", { name: "Edit contents", exact: true })
    .click();
  await expect(
    page.getByRole("heading", { name: "Edit profile", exact: true }),
  ).toBeVisible();
  await expect(
    page.getByRole("status").filter({ hasText: "All changes saved" }),
  ).toBeVisible();
}

test("import/search/filter/source preview/reimport are non-destructive and HTML stays inert", async ({
  page,
}) => {
  const remote: string[] = [];
  page.on("request", (request) => {
    if (!request.url().startsWith("http://127.0.0.1:1421/"))
      remote.push(request.url());
  });
  await desktop(page);
  await page.goto("/");
  await importFiles(page);
  await expect(
    page
      .getByRole("region", { name: "Library items", exact: true })
      .getByRole("button"),
  ).toHaveCount(6);
  await expect(page.getByLabel("Source preview", { exact: true })).toHaveText(
    payload,
  );
  expect(await page.evaluate(() => "previewRan" in window)).toBe(false);
  await expect(page.locator("pre img, pre script, pre a")).toHaveCount(0);
  expect(remote).toEqual([]);
  await page
    .getByRole("group", { name: "Library type" })
    .getByRole("button", { name: "Commands", exact: true })
    .click();
  await page.getByLabel("Search library", { exact: true }).fill("check");
  await expect(
    page
      .getByRole("region", { name: "Library items", exact: true })
      .getByRole("button"),
  ).toHaveCount(1);
  await expect(
    page.getByLabel("Source preview", { exact: true }),
  ).toContainText("# check");
  await page.getByLabel("Search library", { exact: true }).fill("missing");
  await expect(
    page.getByRole("heading", { name: "No matching items" }),
  ).toBeVisible();
  await page
    .getByRole("button", { name: "Clear filters", exact: true })
    .click();
  await page
    .getByRole("button", { name: "Import from Claude Code", exact: true })
    .click();
  await expect(
    page.getByRole("status", { name: "Library status" }),
  ).toContainText("6 already present");
});

test("target edits persist and a mixed-target profile can be previewed", async ({ page }) => {
  await desktop(page);
  await page.goto("/");
  await edit(page);
  const claude = page.getByRole("checkbox", { name: "Claude Code" });
  await claude.click();
  await expect(claude).toBeChecked();
  await page.getByRole("checkbox", { name: "Codex" }).check();
  await page.getByRole("button", { name: "Save changes" }).click();
  await expect(page.getByText("Activation is unavailable for these target agents.")).toHaveCount(0);
  await expect(page.getByRole("button", { name: "Preview activation" })).toBeEnabled();
  await page.reload();
  await edit(page);
  await expect(page.getByRole("checkbox", { name: "Claude Code" })).toBeChecked();
  await expect(page.getByRole("checkbox", { name: "Codex" })).toBeChecked();
});

test("editor keeps filtered selections, enforces one instructions variant and persists after reload", async ({
  page,
}) => {
  await desktop(page);
  await page.goto("/");
  await importFiles(page);
  await edit(page);
  await page.getByRole("checkbox", { name: "alpha", exact: true }).check();
  await page.getByLabel("Search profile items", { exact: true }).fill("review");
  await page.getByRole("checkbox", { name: "reviewer", exact: true }).check();
  await page.getByLabel("Search profile items", { exact: true }).fill("");
  await expect(
    page.getByRole("checkbox", { name: "alpha", exact: true }),
  ).toBeChecked();
  await page
    .getByRole("checkbox", { name: "claude-global", exact: true })
    .check();
  await page.getByRole("checkbox", { name: "concise", exact: true }).check();
  await expect(
    page.getByRole("checkbox", { name: "claude-global", exact: true }),
  ).not.toBeChecked();
  await expect(
    page.getByRole("button", { name: /^Library(?:\s*\d+)?$/ }),
  ).toBeDisabled();
  await page.getByLabel("Search profile items", { exact: true }).focus();
  await page.keyboard.press("Control+s");
  await expect(page.getByRole("status")).toContainText(
    'Profile "backend" saved locally.',
  );
  await page.reload();
  await edit(page);
  await expect(
    page.getByRole("checkbox", { name: "alpha", exact: true }),
  ).toBeChecked();
  await expect(
    page.getByRole("checkbox", { name: "reviewer", exact: true }),
  ).toBeChecked();
  await expect(
    page.getByRole("checkbox", { name: "concise", exact: true }),
  ).toBeChecked();
});

test("reset/cancel do not write and missing references can be retained or removed", async ({
  page,
}) => {
  await desktop(page, { missing: true });
  await page.goto("/");
  await importFiles(page);
  await edit(page);
  const missing = page.getByRole("checkbox", {
    name: "lost Missing from library",
    exact: true,
  });
  await expect(missing).toBeChecked();
  await missing.uncheck();
  await page
    .getByRole("button", { name: "Reset changes", exact: true })
    .click();
  await expect(missing).toBeChecked();
  await expect(
    page.getByRole("button", { name: "Save changes", exact: true }),
  ).toBeDisabled();
  await missing.uncheck();
  await page.getByRole("button", { name: "Cancel", exact: true }).click();
  await page
    .getByRole("button", { name: "Edit contents", exact: true })
    .click();
  await expect(missing).toBeChecked();
  await missing.uncheck();
  await page.getByRole("button", { name: "Save changes", exact: true }).click();
  await page
    .getByRole("button", { name: "Edit contents", exact: true })
    .click();
  await expect(page.getByRole("checkbox", { name: /lost/ })).toHaveCount(0);
});

test("stale save keeps the draft and import failures expose recovery", async ({
  page,
}) => {
  await desktop(page, { saveFailure: true });
  await page.goto("/");
  await importFiles(page);
  await edit(page);
  await page.getByRole("checkbox", { name: "alpha", exact: true }).check();
  await page.getByRole("button", { name: "Save changes", exact: true }).click();
  await expect(page.getByRole("alert")).toContainText("changed on disk");
  await expect(
    page.getByRole("checkbox", { name: "alpha", exact: true }),
  ).toBeChecked();
  await page.getByRole("button", { name: "Cancel", exact: true }).click();
  await expect(
    page.getByRole("button", { name: /^Library(?:\s*\d+)?$/ }),
  ).toBeEnabled();
});

test("import failure keeps a visible retry action", async ({ page }) => {
  await desktop(page, { importFailure: true });
  await page.goto("/");
  await page.getByRole("button", { name: /^Library(?:\s*\d+)?$/ }).click();
  await page
    .getByRole("button", { name: "Import from Claude Code", exact: true })
    .click();
  await expect(page.getByRole("alert")).toContainText("library is unavailable");
  await page.getByRole("button", { name: "Retry", exact: true }).click();
  await expect(
    page.getByRole("heading", { name: "Your library is empty" }),
  ).toBeVisible();
});

test("MCP import shows protected summaries and repeated import keeps existing entries", async ({
  page,
}) => {
  await desktop(page);
  await page.goto("/");
  await page.getByRole("button", { name: /^Library(?:\s*\d+)?$/ }).click();
  await page
    .getByRole("button", { name: "Import MCP servers", exact: true })
    .click();
  await expect(
    page.getByRole("status", { name: "Library status" }),
  ).toContainText("2 added");
  await page
    .getByRole("group", { name: "Library type" })
    .getByRole("button", { name: "MCP servers", exact: true })
    .click();
  await expect(
    page
      .getByRole("region", { name: "Library items", exact: true })
      .getByRole("button"),
  ).toHaveCount(2);
  await expect(
    page.getByLabel("Source preview", { exact: true }),
  ).toContainText("Configuration: protected references only");
  await expect(
    page.getByLabel("Source preview", { exact: true }),
  ).not.toContainText("$secret");
  await page
    .getByRole("button", { name: "Import MCP servers", exact: true })
    .click();
  await expect(
    page.getByRole("status", { name: "Library status" }),
  ).toContainText("2 already present");
});

test("MCP profile selection survives save and reload", async ({ page }) => {
  await desktop(page);
  await page.goto("/");
  await page.getByRole("button", { name: /^Library(?:\s*\d+)?$/ }).click();
  await page
    .getByRole("button", { name: "Import MCP servers", exact: true })
    .click();
  await expect(
    page.getByRole("status", { name: "Library status" }),
  ).toContainText("2 added");
  await edit(page);
  await page
    .getByRole("checkbox", { name: "private-api", exact: true })
    .check();
  await page.getByRole("button", { name: "Save changes", exact: true }).click();
  await expect(page.getByRole("status")).toContainText(
    'Profile "backend" saved locally.',
  );
  await page.reload();
  await edit(page);
  await expect(
    page.getByRole("checkbox", { name: "private-api", exact: true }),
  ).toBeChecked();
  await expect(
    page.getByRole("checkbox", { name: "local-tools", exact: true }),
  ).not.toBeChecked();
});

for (const outcome of ["failed", "cleanup", "missing"] as const) {
  test(`MCP import reports ${outcome} without claiming a successful import`, async ({
    page,
  }) => {
    await desktop(page, { mcpOutcome: outcome });
    await page.goto("/");
    await page.getByRole("button", { name: /^Library(?:\s*\d+)?$/ }).click();
    await page
      .getByRole("button", { name: "Import MCP servers", exact: true })
      .click();
    if (outcome === "missing")
      await expect(
        page.getByRole("status", { name: "Library status" }),
      ).toContainText("No Claude Code MCP configuration");
    else {
      await expect(
        page.getByRole("status", { name: "Library status" }),
      ).toContainText("1 failed");
      await expect(page.getByRole("alert")).toContainText(
        "Check the OS keyring",
      );
      if (outcome === "cleanup")
        await expect(page.getByRole("alert")).toContainText(
          "unused Seiri keyring entries",
        );
    }
    await expect(
      page.getByRole("button", { name: "Import MCP servers", exact: true }),
    ).toBeEnabled();
  });
}

for (const theme of ["light", "dark"] as const) {
  for (const width of [1280, 960, 480]) {
    test(`library and editor are accessible: ${theme} ${width}`, async ({
      page,
    }) => {
      await desktop(page);
      await page.setViewportSize({ width, height: width === 1280 ? 800 : 600 });
      await page.emulateMedia({ colorScheme: theme });
      await page.goto("/");
      await importFiles(page);
      await page
        .getByRole("button", { name: "Import MCP servers", exact: true })
        .click();
      await expect(
        page.getByRole("status", { name: "Library status" }),
      ).toContainText("2 added");
      for (const surface of ["library", "editor"]) {
        if (surface === "editor") await edit(page);
        expect(
          (
            await new AxeBuilder({ page })
              .withTags(["wcag2a", "wcag2aa", "wcag21aa", "wcag22aa"])
              .analyze()
          ).violations,
        ).toEqual([]);
        expect(
          await page.evaluate(
            () => document.documentElement.scrollWidth <= innerWidth,
          ),
        ).toBe(true);
        if (width === 960)
          await page.screenshot({
            path: `test-results/${surface}-${theme}.png`,
          });
      }
    });
  }
}
