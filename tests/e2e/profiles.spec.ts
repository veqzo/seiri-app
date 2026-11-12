import { test, expect, type Page } from "@playwright/test";
import AxeBuilder from "@axe-core/playwright";
import { readFileSync } from "node:fs";

const config = JSON.parse(
  readFileSync(
    new URL("../../apps/desktop/src-tauri/tauri.conf.json", import.meta.url),
    "utf8",
  ),
);

// Browser fixtures exercise the real Tauri JS bridge; Rust filesystem tests cover storage.
async function desktop(
  page: Page,
  options: {
    failLoad?: boolean;
    failSave?: boolean;
    delay?: number;
    skipped?: number;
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
  await page.addInitScript((options) => {
    type Summary = {
      name: string;
      scope: string;
      targets: string[];
      skills: number;
      agents: number;
      commands: number;
      mcp: number;
      instructions: number;
    };
    const target = window as unknown as {
      isTauri: boolean;
      __TAURI_INTERNALS__: {
        invoke: (
          command: string,
          args: { name: string; newName: string },
        ) => Promise<unknown>;
      };
    };
    target.isTauri = true;
    let failLoad = options.failLoad;
    target.__TAURI_INTERNALS__ = {
      invoke: async (command, args) => {
        const profiles: Summary[] = JSON.parse(
          sessionStorage.getItem("fixture-profiles") ?? "[]",
        );
        if (command === "list_profiles") {
          if (options.delay)
            await new Promise((resolve) => setTimeout(resolve, options.delay));
          if (failLoad) {
            failLoad = false;
            throw "Profile storage is unavailable. Check folder permissions and free disk space, then retry.";
          }
          return { profiles, skipped: options.skipped ?? 0 };
        }
        if (command === "estimate_profile_tokens")
          return { startup: 1234, onCall: 5678, mcpServers: 1, missing: 0 };
        if (options.failSave)
          throw "Profile storage is unavailable. Check folder permissions and free disk space, then retry.";
        const name = command === "create_profile" ? args.name : args.newName;
        if (profiles.some((profile) => profile.name === name))
          throw "A profile with this name already exists. Choose another name.";
        if (
          command !== "create_profile" &&
          !profiles.some((profile) => profile.name === args.name)
        )
          throw "The profile no longer exists. Reload the profiles.";
        const saved =
          command === "create_profile"
            ? {
                name,
                scope: "global",
                targets: ["claude"],
                skills: 0,
                agents: 0,
                commands: 0,
                mcp: 0,
                instructions: 0,
              }
            : {
                ...profiles.find((profile) => profile.name === args.name)!,
                name,
              };
        sessionStorage.setItem(
          "fixture-profiles",
          JSON.stringify([
            ...profiles.filter(
              (profile) =>
                command !== "rename_profile" || profile.name !== args.name,
            ),
            saved,
          ]),
        );
        return saved;
      },
    };
  }, options);
}

async function saveName(page: Page, name: string) {
  await expect(page.getByLabel("Name", { exact: true })).toBeFocused();
  await page.getByLabel("Name", { exact: true }).fill(name);
  await page.getByRole("button", { name: "Save profile", exact: true }).click();
  await expect(page.getByRole("heading", { name, exact: true })).toBeVisible();
}

test("create, duplicate and rename update sidebar and survive UI reload", async ({
  page,
}) => {
  await desktop(page);
  await page.goto("/");
  await page
    .getByRole("button", { name: "Create profile", exact: true })
    .click();
  await saveName(page, "backend");
  await expect(page.getByRole("status")).toContainText(
    'Profile "backend" saved locally.',
  );
  await expect(
    page.getByRole("button", { name: "New profile", exact: true }),
  ).toBeFocused();
  await page.getByRole("button", { name: "Duplicate", exact: true }).click();
  await saveName(page, "frontend");
  await page.getByRole("button", { name: "Rename", exact: true }).click();
  await saveName(page, "web");
  await expect(
    page.getByRole("button", { name: "frontend", exact: true }),
  ).toHaveCount(0);
  await page.reload();
  await expect(
    page.getByRole("button", { name: "web", exact: true }),
  ).toBeVisible();
  await page.getByRole("button", { name: "web", exact: true }).click();
  await expect(
    page.getByRole("heading", { name: "web", exact: true }),
  ).toBeVisible();
  await expect(page.getByText("Token estimate", { exact: true })).toBeVisible();
  await expect(page.getByText("≈ 1,234 tokens at session start")).toBeVisible();
  await expect(page.getByText("≈ 5,678 tokens when skills are called")).toBeVisible();
});

test("collision keeps the form and original selection; Escape restores focus", async ({
  page,
}) => {
  await desktop(page);
  await page.goto("/");
  await page
    .getByRole("button", { name: "Create profile", exact: true })
    .click();
  await saveName(page, "backend");
  await page.getByRole("button", { name: "Duplicate", exact: true }).click();
  await page.getByLabel("Name", { exact: true }).fill("backend");
  await page.keyboard.press("Control+s");
  await expect(page.getByRole("alert")).toContainText("already exists");
  await expect(page.getByLabel("Name", { exact: true })).toHaveValue("backend");
  await page.keyboard.press("Escape");
  await expect(
    page.getByRole("button", { name: "New profile", exact: true }),
  ).toBeFocused();
  await expect(
    page.getByRole("heading", { name: "backend", exact: true }),
  ).toBeVisible();
});

test("load failure offers retry and never claims empty storage", async ({
  page,
}) => {
  await desktop(page, { failLoad: true });
  await page.goto("/");
  await expect(page.getByRole("alert")).toContainText("could not be loaded");
  await expect(
    page.getByRole("heading", { name: "No profiles yet" }),
  ).toHaveCount(0);
  await expect(
    page.getByRole("button", { name: "New profile", exact: true }),
  ).toBeDisabled();
  await page.getByRole("button", { name: "Retry", exact: true }).click();
  await expect(
    page.getByRole("heading", { name: "No profiles yet" }),
  ).toBeVisible();
});

test("loading disables writes and invalid files are visible", async ({
  page,
}) => {
  await desktop(page, { delay: 700, skipped: 2 });
  await page.goto("/");
  await expect(
    page.getByRole("button", { name: "New profile", exact: true }),
  ).toBeDisabled();
  await expect(
    page.getByText("2 profile files were skipped.", { exact: false }),
  ).toBeVisible();
  await expect(
    page.getByRole("button", { name: "New profile", exact: true }),
  ).toBeEnabled();
});

test("save failure keeps input, reports no success and permits retry", async ({
  page,
}) => {
  await desktop(page, { failSave: true });
  await page.goto("/");
  await page
    .getByRole("button", { name: "Create profile", exact: true })
    .click();
  await page.getByLabel("Name", { exact: true }).fill("backend");
  await page.getByRole("button", { name: "Save profile", exact: true }).click();
  await expect(page.getByRole("alert")).toContainText("storage is unavailable");
  await expect(page.getByLabel("Name", { exact: true })).toHaveValue("backend");
  await expect(page.getByRole("status")).not.toContainText("saved locally");
  await expect(
    page.getByRole("button", { name: "Save profile", exact: true }),
  ).toBeEnabled();
});

for (const theme of ["light", "dark"] as const) {
  for (const width of [1280, 960, 480]) {
    test(`profile form and saved view are accessible: ${theme} ${width}`, async ({
      page,
    }) => {
      await desktop(page);
      await page.setViewportSize({ width, height: 600 });
      await page.emulateMedia({ colorScheme: theme });
      await page.goto("/");
      await page
        .getByRole("button", { name: "Create profile", exact: true })
        .click();
      for (const state of ["form", "saved"]) {
        if (state === "saved") await saveName(page, "a".repeat(64));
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
            path: `test-results/profile-${theme}-${state}.png`,
          });
      }
    });
  }
}
