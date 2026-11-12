import { test, expect, type Page } from "@playwright/test";
import AxeBuilder from "@axe-core/playwright";

type Mode = "findings" | "clean" | "error";

async function desktop(page: Page, mode: Mode) {
  await page.addInitScript((mode) => {
    const findings = [
      {
        severity: "error",
        rule: "broken-link",
        subject: "skills/gone",
        locations: ["skills/gone"],
      },
      {
        severity: "warning",
        rule: "duplicate-name",
        subject: '<img src=x onerror="window.doctorRan=true">',
        locations: ["skills/one/SKILL.md", "skills/review/SKILL.md"],
      },
      {
        severity: "warning",
        rule: "stale-reference",
        subject: "work",
        locations: ["profiles/work.toml", "skill:lost"],
      },
      {
        severity: "info",
        rule: "large-instructions",
        subject: "CLAUDE.md",
        locations: ["CLAUDE.md"],
      },
    ];
    const root = window as unknown as {
      isTauri: boolean;
      doctorRuns: number;
      __TAURI_INTERNALS__: {
        invoke: (command: string) => Promise<unknown>;
      };
    };
    root.isTauri = true;
    root.doctorRuns = 0;
    root.__TAURI_INTERNALS__ = {
      invoke: async (command) => {
        if (command === "list_profiles") return { profiles: [], skipped: 0 };
        if (command === "list_library") return { items: [], rejected: 0 };
        if (command === "run_doctor") {
          root.doctorRuns += 1;
          if (mode === "error")
            throw "The Seiri folder could not be read. Check permissions.";
          return {
            findings: mode === "clean" ? [] : findings,
            filesRead: 12,
            profilesChecked: 2,
          };
        }
        throw `unexpected command ${command}`;
      },
    };
  }, mode);
  await page.goto("/");
  await page
    .getByRole("navigation", { name: "Main navigation" })
    .getByRole("button", { name: "Doctor" })
    .click();
}

test("Doctor lists findings, filters by severity and shows inert details", async ({
  page,
}) => {
  await desktop(page, "findings");
  await expect(page.getByRole("status", { name: "Doctor status" })).toHaveText(
    /12 files read, 2 profiles/,
  );
  const tiles = page.getByRole("group", { name: "Filter by severity" });
  await expect(tiles.getByRole("button", { name: /1\s*Errors/ })).toBeVisible();
  await expect(
    tiles.getByRole("button", { name: /2\s*Warnings/ }),
  ).toBeVisible();
  await expect(tiles.getByRole("button", { name: /1\s*Hints/ })).toBeVisible();
  const list = page.getByRole("region", { name: "Finding list" });
  await expect(list.getByRole("button")).toHaveCount(4);
  const detail = page.getByRole("complementary", { name: "Finding detail" });
  await expect(detail).toContainText("Broken link");
  await expect(detail).toContainText("skills/gone");

  await list.getByRole("button", { name: /Duplicate name/ }).click();
  await expect(detail).toContainText("skills/review/SKILL.md");
  await expect(detail).toContainText(
    '<img src=x onerror="window.doctorRan=true">',
  );
  expect(await page.evaluate(() => "doctorRan" in window)).toBe(false);

  await tiles.getByRole("button", { name: /Warnings/ }).click();
  await expect(list.getByRole("button")).toHaveCount(2);
  await tiles.getByRole("button", { name: /Warnings/ }).click();
  await expect(list.getByRole("button")).toHaveCount(4);

  expect(
    (
      await new AxeBuilder({ page })
        .withTags(["wcag2a", "wcag2aa", "wcag21aa", "wcag22aa"])
        .analyze()
    ).violations,
  ).toEqual([]);
  await page.setViewportSize({ width: 390, height: 844 });
  expect(
    await page.evaluate(
      () => document.documentElement.scrollWidth <= innerWidth,
    ),
  ).toBe(true);
});

test("Doctor shows the empty state and runs again on request", async ({
  page,
}) => {
  await desktop(page, "clean");
  await expect(page.getByRole("heading", { name: "All good" })).toBeVisible();
  await page.getByRole("button", { name: "Check again" }).click();
  await expect(page.getByRole("heading", { name: "All good" })).toBeVisible();
  expect(
    await page.evaluate(
      () => (window as unknown as { doctorRuns: number }).doctorRuns,
    ),
  ).toBe(2);
});

test("Doctor shows a failed run with a retry", async ({ page }) => {
  await desktop(page, "error");
  await expect(page.getByRole("alert")).toContainText(
    "The Seiri folder could not be read",
  );
  await expect(
    page.getByRole("heading", { name: "Check failed" }),
  ).toBeVisible();
  await page.getByRole("button", { name: "Retry" }).click();
  await expect(page.getByRole("alert")).toBeVisible();
});
