import type { Page } from "@playwright/test";

import { test, expect } from "./support/fixtures";

// The app's own download can fail: the WiFi drops while a phone loads the
// page, or the page is left before the WASM module arrived (tunnel.spec.ts
// navigated on after 14 ms and got "[pageerror] Failed to fetch", run
// 36349014194). The loading shell then says so and offers a reload; the
// console gets no uncaught error.

/** The WASM module Trunk emits (`iem-ui-<hash>_bg.wasm`, sw.js `HASH_RE`). */
const APP_WASM = /\/iem-ui-[0-9a-f]{1,16}_bg\.wasm$/;
/** The loader, which the server gives (wstack-page). */
const LOADER = /\/wstack-load\.js$/;
/** A module that compiles and has nothing in it. */
const EMPTY_WASM = Buffer.from("0061736d01000000", "hex");

/** The shell says that the app is not there, and its key loads it. */
async function saysItAndLoadsAgain(page: Page, mend: () => void): Promise<void> {
  const failed = page.getByTestId("load-error");
  await expect(failed).toBeVisible({ timeout: 10_000 });
  await expect(failed).toContainText("band WiFi network");
  await expect(page.locator(".shell-spinner")).toBeHidden();

  mend();
  await failed.getByRole("button", { name: "Try Again" }).click();
  await expect(page.locator(".member-card").first()).toBeVisible({ timeout: 15_000 });
  await expect(page.locator(".shell")).toHaveCount(0);
}

// The service worker is kept out so the route sees the page's own request,
// never one the worker makes; Playwright warns that it blocked the
// registration.
const NO_WORKER = /^Service Worker registration blocked by Playwright$/;
const FAILED_REQUEST = /^Failed to load resource: net::ERR_CONNECTION_FAILED$/;
/** The loader's own line, one that the page caught. */
const SAID = /^the page did not load:/;

test.describe("The app's code does not come", () => {
  test.use({ serviceWorkers: "block", allowedConsole: [[FAILED_REQUEST, SAID, NO_WORKER], { scope: "test" }] });

  test("the shell shows the WiFi hint and a retry that loads the app, with no uncaught error", async ({ page }) => {
    let blocked = true;
    await page.route(APP_WASM, (route) => (blocked ? route.abort("connectionfailed") : route.continue()));
    await page.goto("/");
    await saysItAndLoadsAgain(page, () => (blocked = false));
  });
});

test.describe("The app's code cannot start", () => {
  test.use({ serviceWorkers: "block", allowedConsole: [[SAID, NO_WORKER], { scope: "test" }] });

  test("the shell says so instead of spinning for ever", async ({ page }) => {
    let broken = true;
    await page.route(APP_WASM, (route) =>
      broken ? route.fulfill({ contentType: "application/wasm", body: EMPTY_WASM }) : route.continue(),
    );
    await page.goto("/");
    await saysItAndLoadsAgain(page, () => (broken = false));
  });
});

test.describe("The loader itself does not come", () => {
  test.use({ serviceWorkers: "block", allowedConsole: [[FAILED_REQUEST, NO_WORKER], { scope: "test" }] });

  test("the shell says so", async ({ page }) => {
    let blocked = true;
    await page.route(LOADER, (route) => (blocked ? route.abort("connectionfailed") : route.continue()));
    await page.goto("/");
    await saysItAndLoadsAgain(page, () => (blocked = false));
  });
});

test("a file without a sum in its name comes again only when it changed", async ({ request }) => {
  for (const path of ["/", "/sw.js", "/wstack-push.js", "/manifest.json", "/wstack-load.js"]) {
    const first = await request.get(path);
    expect(first.headers()["cache-control"], path).toBe("no-cache");
    const again = await request.get(path, { headers: { "if-none-match": first.headers()["etag"] } });
    expect(again.status(), path).toBe(304);
  }
  for (const worker of ["/sw.js", "/wstack-push.js"]) {
    expect((await request.get(worker)).headers()["cdn-cache-control"]).toBe("no-store");
  }
  expect((await request.get("/alert.mp3")).headers()["content-type"]).toBe("audio/mpeg");
});
