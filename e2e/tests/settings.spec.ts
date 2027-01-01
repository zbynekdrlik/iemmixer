import { test, expect, Page } from "./support/fixtures";
import { MEMBER_PIN } from "./support/pins";
import { isLoginAnswer, isReady, pressPin } from "./support/pin-page";
import { askedInVain, deviceOf, devicesOfServer, phoneWithPush } from "./support/push-service";
import { isSignedIn, openMixer } from "./support/session";

// The settings modal: the fader preference (F23), the engineer's listen
// boost, console, backups and notifications, and logout, which turns these off
// (reaperiem#188). Preferences live in the browser (`iem_settings_<member>`
// in localStorage) and every test has a fresh context; member7's mix is not
// touched.

async function openSettings(page: Page) {
  await page.locator(".settings-btn").click();
  const modal = page.locator(".settings-modal");
  await expect(modal).toBeVisible();
  return modal;
}

/** The browser's stored preferences of `member`. */
async function storedSettings(page: Page, member: string): Promise<Record<string, unknown> | null> {
  return page.evaluate((m) => {
    const raw = localStorage.getItem(`iem_settings_${m}`);
    return raw ? (JSON.parse(raw) as Record<string, unknown>) : null;
  }, member);
}

test.describe("Settings of a band member", () => {
  test("the preferences hold the fader double-tap toggle only, and it persists (F23)", async ({ page }) => {
    await openMixer(page, "member7");
    let modal = await openSettings(page);
    await expect(modal.locator(".settings-name", { hasText: "Fader double-tap" })).toBeVisible();
    // Pan double-tap is always on: no toggle for it.
    await expect(modal.locator(".settings-name", { hasText: "Pan double-tap" })).toHaveCount(0);
    let prefs = modal.locator(".settings-section").filter({ hasText: "Preferences" });
    await expect(prefs.locator(".settings-row")).toHaveCount(1);

    const toggle = () => page.locator(".settings-modal .settings-row .toggle-switch");
    await expect(toggle()).toHaveClass(/\bon\b/);
    await prefs.locator(".settings-row").click();
    await expect(toggle()).not.toHaveClass(/\bon\b/);
    expect(await storedSettings(page, "member7")).toMatchObject({ double_tap_fader: false });

    await page.reload();
    await expect(page.getByTestId("global-volume-fader")).toBeVisible({ timeout: 15_000 });
    modal = await openSettings(page);
    await expect(toggle()).not.toHaveClass(/\bon\b/);
    prefs = modal.locator(".settings-section").filter({ hasText: "Preferences" });
    await prefs.locator(".settings-row").click();
    await expect(toggle()).toHaveClass(/\bon\b/);
    expect(await storedSettings(page, "member7")).toMatchObject({ double_tap_fader: true });
  });

  test("a member's settings have no listen boost", async ({ page }) => {
    await openMixer(page, "member7");
    const modal = await openSettings(page);
    await expect(modal.locator(".settings-section-title", { hasText: "Preferences" })).toBeVisible();
    await expect(page.getByTestId("listen-boost-section")).toHaveCount(0);
  });

  test("a member's settings have no backups and no console", async ({ page }) => {
    await openMixer(page, "member7");
    const modal = await openSettings(page);
    await expect(modal.locator(".settings-section-title", { hasText: "Session" })).toBeVisible();
    await expect(page.getByTestId("backup-section")).toHaveCount(0);
    await expect(page.getByTestId("console-section")).toHaveCount(0);
  });

  /** Signs in on the login page's keypad, as a band member does. */
  async function keypadLogin(page: Page, member: string): Promise<void> {
    await page.goto(`/login?member=${member}&next=/${member}`);
    await isReady(page);
    const answer = page.waitForResponse(isLoginAnswer);
    await pressPin(page, MEMBER_PIN);
    expect((await answer).status()).toBe(200);
    await page.waitForURL(`**/${member}`);
    await expect(page.getByTestId("global-volume-fader")).toBeVisible({ timeout: 15_000 });
  }

  test("the settings have a Logout button", async ({ page }) => {
    await keypadLogin(page, "member7");
    const modal = await openSettings(page);
    const logout = modal.locator(".logout-btn");
    await expect(logout).toBeVisible();
    await expect(logout).toHaveText("Logout");
  });

  test("Logout forgets the login and returns to the landing page", async ({ page }) => {
    await keypadLogin(page, "member7");
    expect(await isSignedIn(page)).toBe(true);
    const modal = await openSettings(page);
    await modal.locator(".logout-btn").click();
    await expect(page).toHaveURL(/\/$/);
    await expect(page.locator(".member-card").first()).toBeVisible();
    expect(await isSignedIn(page)).toBe(false);
  });
});

test.describe("Settings of the engineer", () => {
  async function openBoost(page: Page) {
    await openMixer(page, "engineer", { engineer: true });
    await openSettings(page);
    await expect(page.getByTestId("listen-boost-section")).toBeVisible();
    return {
      value: page.getByTestId("boost-value"),
      plus: page.getByTestId("boost-plus"),
      minus: page.getByTestId("boost-minus"),
    };
  }

  test("the engineer's settings have the listen boost, the console and backups", async ({ page }) => {
    const boost = await openBoost(page);
    await expect(boost.minus).toBeVisible();
    await expect(boost.plus).toBeVisible();
    await expect(boost.value).toHaveText("0 dB");
    await expect(page.getByTestId("console-section")).toBeVisible();
    await expect(page.getByTestId("backup-section")).toBeVisible();
  });

  test("the listen boost steps by 3 dB and stops at 0 dB", async ({ page }) => {
    const boost = await openBoost(page);
    await expect(boost.value).toHaveText("0 dB");
    await boost.plus.click();
    await expect(boost.value).toHaveText("+3 dB");
    await boost.plus.click();
    await expect(boost.value).toHaveText("+6 dB");
    await boost.minus.click();
    await expect(boost.value).toHaveText("+3 dB");
    await boost.minus.click();
    await expect(boost.value).toHaveText("0 dB");
    await boost.minus.click();
    await expect(boost.value).toHaveText("0 dB");
    expect(await storedSettings(page, "engineer")).toMatchObject({ listen_boost_db: 0 });
  });

  test("the listen boost is kept in localStorage and survives a reload", async ({ page }) => {
    const boost = await openBoost(page);
    for (let i = 0; i < 4; i++) await boost.plus.click();
    await expect(boost.value).toHaveText("+12 dB");
    expect(await storedSettings(page, "engineer")).toMatchObject({ listen_boost_db: 12 });

    await page.reload();
    await expect(page.getByTestId("global-volume-fader")).toBeVisible({ timeout: 15_000 });
    await openSettings(page);
    await expect(page.getByTestId("boost-value")).toHaveText("+12 dB");
  });

  test("the listen boost stops at +24 dB", async ({ page }) => {
    const boost = await openBoost(page);
    for (let i = 0; i < 8; i++) await boost.plus.click();
    await expect(boost.value).toHaveText("+24 dB");
    await boost.plus.click();
    await expect(boost.value).toHaveText("+24 dB");
    expect(await storedSettings(page, "engineer")).toMatchObject({ listen_boost_db: 24 });
  });

  // Playwright's browser refuses notifications: the engineer reads that no
  // SOS comes to this device, there is nothing to revoke, and logout still
  // completes.
  test("a device without notifications says so, and logout revokes nothing (reaperiem#188)", async ({ page }) => {
    const unsubscribes: string[] = [];
    page.on("request", (r) => {
      if (r.method() === "POST" && r.url().endsWith("/api/push/unsubscribe")) unsubscribes.push(r.url());
    });
    await openMixer(page, "engineer", { engineer: true });
    const modal = await openSettings(page);
    await expect(modal.getByTestId("notices-state")).toHaveText("Blocked in the browser's settings for this page");
    await expect(modal.getByRole("button", { name: "Turn on" })).toHaveCount(0);
    await modal.locator(".logout-btn").click();
    await expect(page).toHaveURL(/\/$/);
    await expect(page.locator(".member-card").first()).toBeVisible();
    expect(await isSignedIn(page)).toBe(false);
    expect(unsubscribes).toEqual([]);
  });
});

test.describe("Notifications on the engineer's device (#207)", () => {
  const ON = "On: SOS, alarms and band switches";

  test("are on once the page opened, and logout revokes them (reaperiem#188)", async ({ page }) => {
    await phoneWithPush(page);
    await openMixer(page, "engineer", { engineer: true });
    const modal = await openSettings(page);
    await expect(modal.getByTestId("notices-state")).toHaveText(ON);
    const device = (await deviceOf(page))!;
    expect(devicesOfServer()).toContain(device);

    const unsubscribed = page.waitForResponse(
      (r) => r.url().endsWith("/api/push/unsubscribe") && r.request().method() === "POST",
    );
    await modal.locator(".logout-btn").click();
    const unsubscribe = await unsubscribed;
    expect(unsubscribe.status()).toBe(200);
    expect(unsubscribe.request().postDataJSON()).toEqual({ endpoint: device });
    await expect(page).toHaveURL(/\/$/);
    expect(await isSignedIn(page)).toBe(false);
    expect(await deviceOf(page)).toBeNull();
    expect(devicesOfServer()).not.toContain(device);

    // Whoever logs in again gets the SOS again, without a word about it.
    await openMixer(page, "engineer", { engineer: true });
    await openSettings(page);
    await expect(page.getByTestId("notices-state")).toHaveText(ON);
    expect(devicesOfServer()).toContain(await deviceOf(page));
  });

  // Each opening used to make a new device, and the server's list grew.
  test("keep the device at the next opening", async ({ page }) => {
    await phoneWithPush(page);
    await openMixer(page, "engineer", { engineer: true });
    await openSettings(page);
    await expect(page.getByTestId("notices-state")).toHaveText(ON);
    const device = await deviceOf(page);
    const before = devicesOfServer();
    const told = page.waitForResponse((r) => r.url().endsWith("/api/push/subscribe"));
    await page.reload();
    expect((await told).status()).toBe(200);
    await openSettings(page);
    await expect(page.getByTestId("notices-state")).toHaveText(ON);
    expect(await deviceOf(page)).toBe(device);
    expect(devicesOfServer()).toEqual(before);
  });

  // An iPhone asks for the permission only inside a press.
  test("can be turned on by a press where the browser wants one", async ({ page }) => {
    await openMixer(page, "engineer", { engineer: true });
    await phoneWithPush(page, "only after a press");
    await page.reload(); // the press that logged in counts no more
    await askedInVain(page);
    const modal = await openSettings(page);
    await expect(modal.getByTestId("notices-state")).toHaveText(/^Off/);
    await modal.getByRole("button", { name: "Turn on" }).click();
    await expect(modal.getByTestId("notices-state")).toHaveText(ON);
    await expect(modal.getByRole("button", { name: "Turn on" })).toHaveCount(0);
    expect(devicesOfServer()).toContain(await deviceOf(page));
  });

  test.describe("and the logout fails", () => {
    // The answer that this test gives.
    test.use({ allowedConsole: [/^Failed to load resource: .* 503/] });

    // The engineer stays in, and an SOS still has to come.
    test("are on again when the mixer did not confirm the logout", async ({ page }) => {
      await phoneWithPush(page);
      await openMixer(page, "engineer", { engineer: true });
      const modal = await openSettings(page);
      await expect(modal.getByTestId("notices-state")).toHaveText(ON);
      const revoked = page.waitForResponse((r) => r.url().endsWith("/api/push/unsubscribe"));
      await page.route("**/api/logout", (route) => route.fulfill({ status: 503 }));
      await modal.locator(".logout-btn").click();
      await revoked;
      await expect(modal.locator(".pin-error")).toBeVisible();
      await expect(modal.getByTestId("notices-state")).toHaveText(ON);
      expect(devicesOfServer()).toContain(await deviceOf(page));
    });
  });

  test.describe("and the engineer's login is over", () => {
    // A member may not tell the server; the browser's service tells it that
    // the device is gone.
    test.use({ allowedConsole: [/^Failed to load resource: .* 403/] });

    // The engineer's login ended without a logout, and a member took the phone.
    test("go with the logout of whoever comes after", async ({ page }) => {
      await phoneWithPush(page);
      await openMixer(page, "engineer", { engineer: true });
      await openSettings(page);
      await expect(page.getByTestId("notices-state")).toHaveText(ON);
      await page.context().clearCookies();
      await openMixer(page, "member7");
      const modal = await openSettings(page);
      await modal.locator(".logout-btn").click();
      await expect(page).toHaveURL(/\/$/);
      await expect.poll(() => deviceOf(page)).toBeNull();
    });
  });
});
