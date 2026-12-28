import { test, expect } from "./support/fixtures";
import { dragFader, openMixer, strip } from "./support/session";
import { key, pressPin } from "./support/pin-page";
import { asPerson, count, hide, Row, rows } from "./support/usage";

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
    // A mouse moves the pan slider at once: that is its change.
    await s.locator(".pan-slider").click({ position: { x: 5, y: 5 } });
    await s.locator(".pan-slider").dblclick();
    await expect(s.locator(".pan-slider")).toHaveClass(/centered/);
    await page.locator(".settings-btn").click();
    await hide(page);

    const more = (all: Row[], control: string, kind: string) =>
      count(all, "/:member", control, kind) - count(before, "/:member", control, kind);
    // The last action's post is in: so are the earlier ones.
    await expect.poll(async () => more(await rows(page), "settings-open", "click")).toBe(2);
    const after = await rows(page);
    expect(more(after, "settings-close", "click")).toBe(1);
    expect(more(after, "channel-level", "gesture")).toBe(2);
    expect(more(after, "channel-level", "click")).toBe(0);
    expect(more(after, "pan", "change")).toBeGreaterThanOrEqual(1);
    const row = after.find((r) => r.control === "settings-open")!;
    expect(row.days).toBeGreaterThanOrEqual(1);
    expect(Math.abs(Date.now() - row.last_ms)).toBeLessThan(60_000);
    expect(JSON.stringify(after)).not.toContain("member3");
  });

  test("PIN digits are one control, and Back and Clear are one each", async ({ page }) => {
    const before = await rows(page);
    await page.goto("/login?member=member3");
    await pressPin(page, "123");
    await key(page, "Back").click();
    await key(page, "Clear").click();
    // Beside the keys: no use of a control.
    await page.mouse.click(5, 300);
    await hide(page);
    const uses = (all: Row[]) =>
      ["pin-digit", "pin-backspace", "pin-clear"].map((id) => count(all, "/login", id, "click"));
    const [digits, backs, clears] = uses(before);
    await expect.poll(async () => uses(await rows(page))).toEqual([digits + 3, backs + 1, clears + 1]);
  });

  test("a logout is recorded although it ends the login", async ({ page }) => {
    const logouts = async () => count(await rows(page), "/:member", "logout", "click");
    const before = await logouts();
    await openMixer(page, "member3");
    await page.locator(".settings-btn").click();
    await page.locator(".logout-btn").click();
    await expect(page.locator(".member-card").first()).toBeVisible();
    await expect.poll(async () => (await logouts()) - before).toBe(1);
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
