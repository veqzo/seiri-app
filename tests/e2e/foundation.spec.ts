import { test, expect } from "@playwright/test";
import AxeBuilder from "@axe-core/playwright";
import { readFileSync } from "node:fs";

const {
  app: {
    security: { csp },
  },
} = JSON.parse(
  readFileSync(
    new URL("../../apps/desktop/src-tauri/tauri.conf.json", import.meta.url),
    "utf8",
  ),
);

test.beforeEach(async ({ page }) => {
  // Browser preview gets the same policy as the production webview.
  await page.route("**/*", async (route) => {
    if (route.request().isNavigationRequest()) {
      const response = await route.fetch();
      await route.fulfill({
        response,
        headers: { ...response.headers(), "content-security-policy": csp },
      });
    } else await route.continue();
  });
  await page.addInitScript(() => {
    (window as unknown as { cspErrors: string[] }).cspErrors = [];
    document.addEventListener("securitypolicyviolation", (event) =>
      (window as unknown as { cspErrors: string[] }).cspErrors.push(
        event.violatedDirective,
      ),
    );
  });
});

test("theme follows OS, persists overrides and returns to system mode", async ({
  page,
}) => {
  await page.emulateMedia({ colorScheme: "dark" });
  await page.goto("/");
  await expect(page.locator("html")).toHaveAttribute("data-theme", "dark");
  await page.getByRole("button", { name: "Light", exact: true }).click();
  await expect(page.locator("html")).toHaveAttribute("data-theme", "light");
  await page.reload();
  await expect(
    page.getByRole("button", { name: "Light", exact: true }),
  ).toHaveAttribute("aria-pressed", "true");
  await page.getByRole("button", { name: "System", exact: true }).click();
  await expect(page.locator("html")).toHaveAttribute("data-theme", "dark");
  await page.emulateMedia({ colorScheme: "light" });
  await expect(page.locator("html")).toHaveAttribute("data-theme", "light");
  expect(
    await page.evaluate(
      () => (window as unknown as { cspErrors: string[] }).cspErrors,
    ),
  ).toEqual([]);
});

test("theme works with unavailable storage", async ({ page }) => {
  await page.addInitScript(() => {
    Object.defineProperty(window, "localStorage", {
      get() {
        throw new Error("Storage unavailable");
      },
    });
  });
  await page.goto("/");
  await page.getByRole("button", { name: "Dark", exact: true }).click();
  await expect(page.locator("html")).toHaveAttribute("data-theme", "dark");
});

for (const theme of ["light", "dark"] as const) {
  for (const size of [
    { width: 1280, height: 800 },
    { width: 960, height: 600 },
    { width: 480, height: 600 },
  ]) {
    test(`${theme} at ${size.width}: accessible, local fonts, no overflow or CSP errors`, async ({
      page,
    }) => {
      const external: string[] = [];
      page.on("request", (request) => {
        if (!request.url().startsWith("http://127.0.0.1:1421/"))
          external.push(request.url());
      });
      await page.setViewportSize(size);
      await page.emulateMedia({ colorScheme: theme });
      await page.goto("/");
      await expect(
        page.getByRole("heading", { name: "No profiles yet" }),
      ).toBeVisible();
      await page.evaluate(() => document.fonts.ready);
      expect(
        await page.evaluate(() => document.fonts.check('13px "Inter"')),
      ).toBe(true);
      expect(
        await page.evaluate(
          () => document.documentElement.scrollWidth <= innerWidth,
        ),
      ).toBe(true);
      expect(
        (
          await new AxeBuilder({ page })
            .withTags(["wcag2a", "wcag2aa", "wcag21aa", "wcag22aa"])
            .analyze()
        ).violations,
      ).toEqual([]);
      expect(external).toEqual([]);
      expect(
        await page.evaluate(
          () => (window as unknown as { cspErrors: string[] }).cspErrors,
        ),
      ).toEqual([]);
    });
  }
}

test("keyboard exposes skip link and can change theme", async ({ page }) => {
  await page.goto("/");
  await page.keyboard.press("Tab");
  await expect(
    page.getByRole("link", { name: "Skip to content" }),
  ).toBeFocused();
  await page.keyboard.press("Enter");
  await expect(page.getByRole("main")).toBeFocused();
  await page.getByRole("button", { name: "Dark", exact: true }).focus();
  await page.keyboard.press("Enter");
  await expect(page.locator("html")).toHaveAttribute("data-theme", "dark");
});
