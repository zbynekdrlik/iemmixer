import { test, expect } from "./support/fixtures";
import { dragFader, openMixer, strip } from "./support/session";
import { asPerson, count, hide, rows } from "./support/usage";

// The usage log (#150). Counts are compared with a read before: the log is
// shared by the whole run.

test.describe("a person's browser", () => {
  test.beforeEach(({ page }) => asPerson(page));

  test("a click and a fader drag show up in the summary, without the person", async ({ page }) => {
    const before = await rows(page);
    await openMixer(page, "member3");
    await page.locator(".settings-btn").click();
    await page.locator(".settings-modal .modal-close").click();

    // A short press moves no fader and is no use; a drag there and back is two.
    const s = strip(page, "mic3");
    await s.locator(".fader-track").click();
    await page.waitForTimeout(600);
    await dragFader(page, s, 0.1);
    await page.waitForTimeout(600);
    await dragFader(page, s, -0.1);
    await hide(page);

    const after = await rows(page);
    const more = (control: string, kind: string) =>
      count(after, "/:member", control, kind) - count(before, "/:member", control, kind);
    expect(more("settings-open", "click")).toBe(1);
    expect(more("settings-close", "click")).toBe(1);
    expect(more("channel-level", "gesture")).toBe(2);
    expect(more("channel-level", "click")).toBe(0);
    const row = after.find((r) => r.control === "settings-open")!;
    expect(row.days).toBeGreaterThanOrEqual(1);
    expect(Math.abs(Date.now() - row.last_ms)).toBeLessThan(60_000);
    expect(JSON.stringify(after)).not.toContain("member3");
  });

  test("PIN digits are one control", async ({ page }) => {
    const before = await rows(page);
    await page.goto("/login?member=member3");
    for (const digit of ["1", "2", "3"]) {
      await page.locator(".numpad-btn", { hasText: new RegExp(`^${digit}$`) }).click();
    }
    await hide(page);
    const after = await rows(page);
    expect(count(after, "/login", "pin-digit", "click") - count(before, "/login", "pin-digit", "click")).toBe(3);
  });
});

test("an automated browser records nothing", async ({ page }) => {
  const posts: string[] = [];
  page.on("request", (r) => {
    if (r.url().endsWith("/api/ui-usage") && r.method() === "POST") posts.push(r.url());
  });
  await openMixer(page, "member3");
  await page.locator(".settings-btn").click();
  await expect(page.locator(".settings-modal")).toBeVisible();
  // Longer than the page's 10 s between two sends.
  await page.waitForTimeout(11_000);
  expect(posts).toEqual([]);
});
