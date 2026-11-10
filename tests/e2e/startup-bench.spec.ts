import { test, expect } from "@playwright/test";
import { readFileSync } from "node:fs";

const script = readFileSync(
  new URL("../../apps/desktop/src-tauri/src/startup_bench.js", import.meta.url),
  "utf8",
);

test("startup marker waits for visible enabled controls and render frames", async ({
  page,
}) => {
  let ready = false;
  await page.addInitScript(script);
  await page.route("http://tauri.localhost/**", async (route) => {
    if (new URL(route.request().url()).pathname === "/__seiri_startup_ready") {
      ready = true;
      await route.abort();
    } else
      await route.fulfill({
        contentType: "text/html",
        body: '<html><body><main><div role="group" aria-label="Appearance"></div></main></body></html>',
      });
  });
  await page.goto("http://tauri.localhost/");
  await page.evaluate(
    () =>
      new Promise((resolve) =>
        requestAnimationFrame(() => requestAnimationFrame(resolve)),
      ),
  );
  expect(ready).toBe(false);
  await page.evaluate(() => {
    document.querySelector('[aria-label="Appearance"]')!.innerHTML =
      "<button disabled>System</button><button>Light</button><button>Dark</button>";
  });
  await page.evaluate(
    () =>
      new Promise((resolve) =>
        requestAnimationFrame(() => requestAnimationFrame(resolve)),
      ),
  );
  expect(ready).toBe(false);
  await page.evaluate(() => {
    document.querySelector("main")!.style.visibility = "hidden";
    document.querySelector("button")!.disabled = false;
  });
  await page.evaluate(
    () =>
      new Promise((resolve) =>
        requestAnimationFrame(() => requestAnimationFrame(resolve)),
      ),
  );
  expect(ready).toBe(false);
  await page.evaluate(() => {
    document.querySelector("main")!.style.visibility = "visible";
    document.querySelector("main")!.style.opacity = "0";
  });
  await page.evaluate(
    () =>
      new Promise((resolve) =>
        requestAnimationFrame(() => requestAnimationFrame(resolve)),
      ),
  );
  expect(ready).toBe(false);
  await page.evaluate(() => {
    document.querySelector("main")!.style.opacity = "1";
  });
  await expect.poll(() => ready).toBe(true);
});

test("normal production page contains no startup instrumentation", async ({
  page,
}) => {
  let markerRequests = 0;
  page.on("request", (request) => {
    if (request.url().includes("__seiri_startup_ready")) markerRequests += 1;
  });
  await page.goto("/");
  await page.getByRole("button", { name: "Light", exact: true }).click();
  await expect(page.locator("html")).toHaveAttribute("data-theme", "light");
  expect(markerRequests).toBe(0);
});
