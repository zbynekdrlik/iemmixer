import { test, expect, Page } from "./support/fixtures";
import { openMixer, tab } from "./support/session";

// The look of our applications (#199): the turquoise and the letters of
// wstack-look on every page, not only on the one that asks for a PIN.
// member3's page, read-only.

const ACCENT = "rgb(75, 207, 196)";
/** One preset, as `GET /api/presets/{member}` tells of it. */
const PRESETS = [{ name: "Sunday morning", channel_count: 24, created_at: 1_798_000_000, updated_at: 1_798_000_000 }];
const GROUND = "rgb(9, 9, 19)";

async function expectLook(page: Page): Promise<void> {
  const body = page.locator("body");
  await expect(body).toHaveCSS("background-color", GROUND);
  await expect(body).toHaveCSS("font-family", /^Inter/);
  // The letters themselves have come, not only their name.
  const loaded = () =>
    page.evaluate(() => [...document.fonts].filter((f) => f.status === "loaded").map((f) => f.family.replace(/"/g, "")));
  await expect.poll(loaded).toContain("Inter");
}

test("the tiles and the mixer wear the look, their keys too", async ({ page }) => {
  await page.goto("/");
  await expect(page.locator(".member-card").first()).toBeVisible();
  await expectLook(page);
  await expect(page.locator("header.header h1")).toHaveCSS("color", ACCENT);

  await openMixer(page, "member3");
  await expectLook(page);
  await expect(page.locator(".mixer-header h1")).toHaveCSS("color", ACCENT);
  await expect(page.locator(".toolbar-btn").first()).toHaveCSS("font-family", /^Inter/);
  await expect(page.locator(".db-display").first()).toHaveCSS("font-family", /JetBrains Mono/);
});

test("no rule of ours asks for a colour that nobody gives", async ({ page }) => {
  // A name that is in no palette makes the colour fall away without a word.
  await page.goto("/");
  await expect(page.locator(".member-card").first()).toBeVisible();
  const missing = await page.evaluate(() => {
    const css = Array.from(document.styleSheets).flatMap((s) => Array.from(s.cssRules, (r) => r.cssText)).join("\n");
    const root = getComputedStyle(document.documentElement);
    const names = new Set(Array.from(css.matchAll(/var\((--[\w-]+)\)/g), (m) => m[1]));
    return { asked: names.size, missing: [...names].filter((n) => !root.getPropertyValue(n).trim()) };
  });
  expect(missing.asked).toBeGreaterThan(15);
  expect(missing.missing).toEqual([]);
});

test("a preset's name has the row to itself, its keys stand under it", async ({ page }) => {
  await page.setViewportSize({ width: 375, height: 667 });
  // Only what the page shows: the server's list is not touched.
  await page.route("**/api/presets/member3", (route) =>
    route.request().method() === "GET" ? route.fulfill({ json: PRESETS }) : route.abort(),
  );
  await openMixer(page, "member3");
  await page.locator(".toolbar-btn", { hasText: "Presets" }).click();
  const row = page.locator(".preset-item").first();
  const name = row.locator(".name");
  await expect(name).toBeVisible();
  expect(await name.evaluate((e) => e.scrollWidth <= e.clientWidth), "the name is not cut").toBe(true);
  const [info, keys] = [await row.locator(".preset-info").boundingBox(), await row.locator(".preset-actions").boundingBox()];
  expect(keys!.y).toBeGreaterThanOrEqual(info!.y + info!.height);
});

test("a channel's name is seen on every width, a phone on its side too", async ({ page }) => {
  await openMixer(page, "member3");
  await tab(page, "Mics");
  const names = page.locator(".channel .ch-name");
  await expect(names).not.toHaveCount(0);
  for (const width of [375, 667, 740, 900, 1024, 1100, 1200, 1366]) {
    await page.setViewportSize({ width, height: 700 });
    const room = await names.evaluateAll((all) => Math.min(...all.map((e) => e.clientWidth)));
    expect(room, `room for a name at ${width} px`).toBeGreaterThanOrEqual(44);
  }
});
