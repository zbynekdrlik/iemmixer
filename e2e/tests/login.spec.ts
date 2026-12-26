import { readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import type { Page } from "@playwright/test";
import { collectConsole, expect, test } from "./support/fixtures";
import { ENGINEER_PIN, MEMBER_PIN, wrongPin } from "./support/pins";
import { back, isRefused, pressPin } from "./support/pin-page";
import { COOKIE, isSignedIn, login, openMixer, tryLogin } from "./support/session";

// The login as a person meets it (#189): the PIN on a phone, who is in on it
// afterwards, and every way in which that ends. The waits after wrong PINs
// are login-protection.spec.ts's, the PIN dialog is pin-change.spec.ts's.

/** From the tiles: `member`'s tile, their login page, `pin` on the keypad. */
async function enterFromTile(page: Page, member: string, pin: string): Promise<void> {
  await page.locator(`a.member-card[href="/${member}"]`).click();
  await isOnLogin(page, member);
  await pressPin(page, pin);
}

/** The mixer of `member` is open and connected. */
async function isOn(page: Page, member: string): Promise<void> {
  await expect.poll(() => new URL(page.url()).pathname, { timeout: 10_000 }).toBe(`/${member}`);
  await expect(page.locator(".mixer-header .status-dot")).toHaveClass(/\bconnected\b/, { timeout: 15_000 });
}

/** The page is `member`'s login, which leads back to their mixer. */
const isOnLogin = (page: Page, member: string, timeout = 5_000) =>
  expect(page).toHaveURL(new RegExp(`/login\\?member=${member}&next=/${member}$`), { timeout });

/** Whom the server says is in, asked by the page itself. */
const whoIsIn = (page: Page) => page.evaluate(async () => (await fetch("/api/session")).json());

test.describe("Logging in", () => {
  test("no script and no URL holds the login, and it stays after a reload", async ({ page }) => {
    const urls: string[] = [];
    page.on("websocket", (ws) => urls.push(ws.url()));
    page.on("request", (r) => urls.push(r.url()));
    await page.goto("/");
    await enterFromTile(page, "member2", MEMBER_PIN);
    await isOn(page, "member2");
    await page.reload();
    await isOn(page, "member2");

    const cookie = (await page.context().cookies()).find((c) => c.name === COOKIE)!;
    expect([cookie.httpOnly, cookie.sameSite]).toEqual([true, "Strict"]);
    const seen = await page.evaluate(() =>
      [document.cookie, JSON.stringify(localStorage), JSON.stringify(sessionStorage)].join(" "),
    );
    expect(seen).not.toContain(cookie.value);
    expect(seen).not.toContain("iem_token");
    expect(urls.some((u) => u.endsWith("/ws/member2?proto=3")), "the mixer socket").toBe(true);
    expect(urls.filter((u) => u.includes(cookie.value) || u.includes("token="))).toEqual([]);
  });

  test("two people share a phone: whoever logs in last is in, and the other's page asks for their PIN", async ({
    page,
  }) => {
    await page.goto("/");
    await enterFromTile(page, "member2", MEMBER_PIN);
    await isOn(page, "member2");
    // The tiles, a second time: the first visit of a session leads whoever
    // is in to their mixer (auto-redirect.spec.ts).
    await page.goto("/");
    await isOn(page, "member2");
    await page.locator(".app.mixer .back-btn").click();
    // member6 looks at the phone: member2 stays in until member6 logs in.
    await page.locator('a.member-card[href="/member6"]').click();
    await isOnLogin(page, "member6");
    expect(await whoIsIn(page)).toBe("member2");
    await back(page).click();
    await enterFromTile(page, "member6", MEMBER_PIN);
    await isOn(page, "member6");
    expect(await whoIsIn(page)).toBe("member6");
    await page.goto("/member2");
    await isOnLogin(page, "member2");
  });

  test("another person logs in in a second tab: the first tab asks for its PIN after a reload", async ({
    page,
    context,
  }) => {
    await openMixer(page, "member2");
    const second = await context.newPage();
    const problems = collectConsole(second, []);
    await openMixer(second, "member6");
    await page.reload();
    await isOnLogin(page, "member2");
    await isOn(second, "member6");
    expect(problems, "the second tab's console").toEqual([]);
  });
});

test.describe("The engineer", () => {
  // The engineer's page subscribes to Web Push; Playwright's contexts are
  // incognito, where Chrome has no Push API.
  test.use({
    allowedConsole: [[/^\[push\] /, /does not support the Push API in incognito mode/], { scope: "test" }],
  });

  test("the engineer's PIN on a member's tile opens that page, and every other one without a PIN", async ({ page }) => {
    await page.goto("/");
    await enterFromTile(page, "member2", ENGINEER_PIN);
    await isOn(page, "member2");
    expect(await whoIsIn(page)).toBe("engineer");
    await page.goto("/member6");
    await isOn(page, "member6");
  });
});

test.describe("A login that ends", () => {
  // The page may ask as nobody before it learned that its login ended.
  test.use({ allowedConsole: [/status of 401/] });

  test("a logout closes the person's other open tab, and the login is worth nothing any more", async ({
    page,
    context,
    request,
  }) => {
    const { cookie } = await openMixer(page, "member2");
    const other = await context.newPage();
    const problems = collectConsole(other, [/status of 401/]);
    await other.goto("/member2");
    await isOn(other, "member2");

    await page.locator(".settings-btn").click();
    await page.locator(".settings-modal .logout-btn").click();
    await expect(page.locator(".member-card").first()).toBeVisible();
    expect(new URL(page.url()).pathname).toBe("/");
    expect(await isSignedIn(page)).toBe(false);
    await isOnLogin(other, "member2", 10_000);
    const replayed = await request.get("/api/mixer/member2", { headers: { Cookie: cookie } });
    expect(replayed.status(), "the cookie, kept by somebody").toBe(401);
    expect(problems, "the other tab's console").toEqual([]);
  });

  test("a logout leads to the tiles, also when the server's answer comes after the socket closed", async ({ page }) => {
    await openMixer(page, "member2");
    await page.route(/\/api\/logout$/, async (route) => {
      const response = await route.fetch();
      // The server closes the socket within a second of the logout.
      await new Promise((done) => setTimeout(done, 3_000));
      await route.fulfill({ response });
    });
    const been: string[] = [];
    page.on("framenavigated", (frame) => been.push(new URL(frame.url()).pathname));
    await page.locator(".settings-btn").click();
    await page.locator(".settings-modal .logout-btn").click();
    await expect.poll(() => been.length, { timeout: 10_000 }).toBeGreaterThan(0);
    await expect(page.locator(".member-card").first()).toBeVisible();
    // Whoever would still send the page to the login has had the time.
    await page.waitForTimeout(1_000);
    expect(been).toEqual(["/"]);
    expect(await isSignedIn(page)).toBe(false);
  });

  test("a person taken off the roster is out at once, on the page that is open", async ({ page, request }) => {
    test.setTimeout(90_000);
    const guest = "guest1";
    const file = join(dirname(requiredEnv("IEMMIXER_CONFIG")), "roster.toml");
    const before = readFileSync(file, "utf8");
    const isListed = async () => {
      const members = (await (await request.get("/api/members")).json()) as Array<{ id: string }>;
      return members.some((m) => m.id === guest);
    };
    const engineer = await login("engineer", true);
    try {
      writeFileSync(file, before.replace("[[people]]", `[[people]]\nid = "${guest}"\nname = "Guest 1"\n\n[[people]]`));
      await expect.poll(isListed, { timeout: 20_000 }).toBe(true);
      const set = await request.post("/api/auth/change-pin", {
        headers: { Cookie: engineer.cookie },
        data: { member: guest, new_pin: MEMBER_PIN },
      });
      expect(set.status()).toBe(200);
      await page.goto("/");
      await enterFromTile(page, guest, MEMBER_PIN);
      // They play in no band now, so their page shows that.
      await expect(page.getByTestId("lineup-notice")).toBeVisible();
      expect(await whoIsIn(page)).toBe(guest);

      writeFileSync(file, before);
      await isOnLogin(page, guest, 20_000);
      expect((await tryLogin(request, guest, MEMBER_PIN)).status(), "a login of nobody").toBe(404);
    } finally {
      writeFileSync(file, before);
      await expect.poll(isListed, { timeout: 20_000 }).toBe(false);
    }
  });
});

test("a page that is open stays as it is (no second mount)", async ({ page }) => {
  await openMixer(page, "member2");
  await page.locator(".app.mixer").evaluate((el) => el.setAttribute("data-first", ""));
  // Longer than the wait for the answer who is in (5 s).
  await page.waitForTimeout(6_000);
  await expect(page.locator(".app.mixer[data-first]")).toBeVisible();
});

test.describe("Without the server", () => {
  test.use({ allowedConsole: [[/status of 502/, /net::ERR_FAILED/, /status of 401/, /^protocol handshake: /], { scope: "test" }] });

  test("a page that cannot learn who is in says so, and goes on when it can", async ({ page }) => {
    let isGone = true;
    await page.route(/\/api\/session$/, (route) =>
      isGone ? route.fulfill({ status: 502, contentType: "text/html", body: "<html>" }) : route.continue(),
    );
    await page.goto("/");
    await expect(page.locator(".network-error h2")).toHaveText("Connection Failed");
    isGone = false;
    await page.locator(".network-error .retry-btn").click();
    await expect(page.locator(".member-card").first()).toBeVisible();
  });

  test("back on a server of before #189 an open page loads anew, once", async ({ page }) => {
    await openMixer(page, "member2");
    let loads = 0;
    page.on("load", () => (loads += 1));
    // Such a server refuses the read of the band and answers the question
    // who is in with the page.
    const html = { status: 200, contentType: "text/html", body: "<html></html>" };
    await page.route(/\/api\/session$/, (route) => route.fulfill(html));
    await page.route(/\/api\/lineup\?/, (route) => route.fulfill({ status: 401, json: {} }));
    await page.evaluate(() => fetch("/api/logout", { method: "POST" }));
    await expect.poll(() => loads, { timeout: 15_000 }).toBe(1);
    await expect(page.locator(".network-error h2")).toHaveText("Connection Failed");
    await page.waitForTimeout(3_000);
    expect(loads, "no loop").toBe(1);
  });

  test("a logout the server did not hear of is none, and the page says so", async ({ page }) => {
    await openMixer(page, "member2");
    let isGone = true;
    await page.route(/\/api\/logout$/, (route) => (isGone ? route.abort() : route.continue()));
    await page.locator(".settings-btn").click();
    const modal = page.locator(".settings-modal");
    await modal.locator(".logout-btn").click();
    await expect(modal).toContainText("did not confirm the logout");
    expect(await isSignedIn(page)).toBe(true);
    isGone = false;
    await modal.locator(".logout-btn").click();
    await expect(page.locator(".member-card").first()).toBeVisible();
    expect(await isSignedIn(page)).toBe(false);
  });
});

test.describe("A wrong PIN", () => {
  test.use({ allowedConsole: [/status of 401/] });

  test("says so, and the right one lets in after it", async ({ page }) => {
    await page.setExtraHTTPHeaders({ "CF-Connecting-IP": "203.0.113.31" });
    await page.goto("/");
    await enterFromTile(page, "member6", wrongPin());
    await isRefused(page);
    expect(await isSignedIn(page)).toBe(false);
    await pressPin(page, MEMBER_PIN);
    await isOn(page, "member6");
  });
});

function requiredEnv(name: string): string {
  const value = process.env[name];
  if (!value) throw new Error(`${name} must be set (by the e2e job in .github/workflows/ci.yml)`);
  return value;
}
