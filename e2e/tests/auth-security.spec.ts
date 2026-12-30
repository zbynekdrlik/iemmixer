import { ENGINEER_PIN, MEMBER_PIN } from "./support/pins";
import { test, expect } from "./support/fixtures";
import { appRuns, isSignedIn, login, openPage, tryLogin } from "./support/session";
import { upgradeStatus, wsBase } from "./support/wire";

test.describe("Cross-member access prevention (#77)", () => {
  test("member cannot access another member's mixer API", async ({ page }) => {
    await page.goto("/");

    // Login as first available member
    const membersResp = await page.request.get("/api/members");
    const members = await membersResp.json();
    expect(members.length).toBeGreaterThanOrEqual(2);

    const memberA = members[0].id;
    const memberB = members[1].id;

    // Log in as member A
    const authA = await login(memberA);

    // Try to access member B's mixer with member A's login → 403
    const resp = await page.request.get(`/api/mixer/${memberB}`, {
      headers: { Cookie: authA.cookie },
    });
    expect(resp.status()).toBe(403);
  });

  test("member can access own mixer API", async ({ page }) => {
    await page.goto("/");

    const membersResp = await page.request.get("/api/members");
    const members = await membersResp.json();
    expect(members.length).toBeGreaterThanOrEqual(1);

    const member = members[0].id;
    const auth = await login(member);

    // Access own mixer → 200 with the page's channels (the engine runs)
    const resp = await page.request.get(`/api/mixer/${member}`, {
      headers: { Cookie: auth.cookie },
    });
    expect(resp.status()).toBe(200);
    const body = await resp.json();
    expect(body.member_id).toBe(member);
    expect(body.channels.length).toBeGreaterThan(0);
  });

  test("no login returns 401 on protected endpoint", async ({ page }) => {
    await page.goto("/");

    const membersResp = await page.request.get("/api/members");
    const members = await membersResp.json();
    expect(members.length).toBeGreaterThanOrEqual(1);

    const member = members[0].id;

    // No cookie → 401
    const resp = await page.request.get(`/api/mixer/${member}`);
    expect(resp.status()).toBe(401);
  });

  test("member cannot access another member's presets", async ({ page }) => {
    await page.goto("/");

    const membersResp = await page.request.get("/api/members");
    const members = await membersResp.json();
    expect(members.length).toBeGreaterThanOrEqual(2);

    const memberA = members[0].id;
    const memberB = members[1].id;

    const authA = await login(memberA);

    // Try to access member B's presets → 403
    const resp = await page.request.get(`/api/presets/${memberB}`, {
      headers: { Cookie: authA.cookie },
    });
    expect(resp.status()).toBe(403);
  });

  test("member cannot access another member's customization", async ({
    page,
  }) => {
    await page.goto("/");

    const membersResp = await page.request.get("/api/members");
    const members = await membersResp.json();
    expect(members.length).toBeGreaterThanOrEqual(2);

    const memberA = members[0].id;
    const memberB = members[1].id;

    const authA = await login(memberA);

    // Try to access member B's customization → 403
    const resp = await page.request.get(`/api/mixer/${memberB}/customization`, {
      headers: { Cookie: authA.cookie },
    });
    expect(resp.status()).toBe(403);
  });

  test("the engineer can access any member's mixer", async ({ page }) => {
    await page.goto("/");

    const membersResp = await page.request.get("/api/members");
    const members = await membersResp.json();
    expect(members.length).toBeGreaterThanOrEqual(1);

    const member = members[0].id;

    // Login with engineer PIN (<PIN>)
    const authEng = await login(member, true);
    expect(authEng.engineer).toBe(true);

    // Engineer can access any member → NOT 401/403
    const resp = await page.request.get(`/api/mixer/${member}`, {
      headers: { Cookie: authEng.cookie },
    });
    expect(resp.status()).not.toBe(401);
    expect(resp.status()).not.toBe(403);
  });

  test("engineer member rejects a member PIN", async ({ page }) => {
    await page.goto("/");

    // Try to login as "engineer" with a member PIN — must be rejected
    const resp = await tryLogin(page.request, "engineer", MEMBER_PIN);

    // Must be rejected — engineer requires engineer PIN (<PIN>)
    expect(resp.status()).toBe(401);
  });

  test("engineer member accepts engineer PIN", async ({ page }) => {
    await page.goto("/");

    // Login as "engineer" with engineer PIN (<PIN>)
    const resp = await tryLogin(page.request, "engineer", ENGINEER_PIN);

    // Must succeed as the engineer
    expect(resp.status()).toBe(200);
    expect(await resp.json()).toBe("engineer");
  });

  test("cross-member access blocked on control endpoints", async ({ page }) => {
    await page.goto("/");

    const membersResp = await page.request.get("/api/members");
    const members = await membersResp.json();
    expect(members.length).toBeGreaterThanOrEqual(2);

    const memberA = members[0].id;
    const memberB = members[1].id;

    const authA = await login(memberA);

    // Mute All on member B's mixer → 403 (the per-track REST controls are
    // gone; every mix change goes through the mixer socket or a batch)
    const batchResp = await page.request.post(`/api/mixer/${memberB}/batch`, {
      headers: { Cookie: authA.cookie },
      data: { operation: "mute_all" },
    });
    expect(batchResp.status()).toBe(403);

    // Pins and hides of member B → 403
    const custResp = await page.request.put(`/api/mixer/${memberB}/customization`, {
      headers: { Cookie: authA.cookie },
      data: { pinned: ["mic1"], hidden: [] },
    });
    expect(custResp.status()).toBe(403);

    // The REAPER-era per-track routes no longer exist (no raw control path)
    const levelResp = await page.request.post(`/api/mixer/${memberB}/track/1/level`, {
      headers: { Cookie: authA.cookie },
      data: { level_db: -10 },
    });
    expect([403, 404, 405]).toContain(levelResp.status());
  });

  test("a member cannot open another member's mixer socket (W6)", async ({ page, baseURL }) => {
    await page.goto("/");
    const member2 = await login("member2");
    const engineer = await login("engineer", true);
    // Opened from the test runner: it sees the upgrade's status, a page only "failed".
    const upgrade = (mixerPage: string, cookie: string) =>
      upgradeStatus(`${wsBase(baseURL)}/ws/${mixerPage}?proto=3`, cookie);

    expect(await upgrade("member3", member2.cookie)).toBe(403);
    // The same login opens its own page, and the engineer's opens member3's:
    // the refusal is the page's owner, not the login or the route.
    expect(await upgrade("member2", member2.cookie)).toBe(101);
    expect(await upgrade("member3", engineer.cookie)).toBe(101);
  });

  test("frontend redirects to login page on cross-member access", async ({
    page,
  }) => {
    await page.goto("/");
    await appRuns(page);

    const membersResp = await page.request.get("/api/members");
    const members = await membersResp.json();
    expect(members.length).toBeGreaterThanOrEqual(2);

    const memberA = members[0].id;
    const memberB = members[1].id;

    // Login as member A
    await openPage(page, memberA);
    await appRuns(page);

    // Try to navigate to member B's mixer page
    await page.goto(`/${memberB}`);

    // Should be redirected to login page with member param
    await page.waitForURL(/\/login/, { timeout: 5000 });

    // Verify we're on the login page with correct member param
    const url = page.url();
    expect(url).toContain("/login");
    expect(url).toContain(`member=${memberB}`);

    // Member A stays in: only a login as B would change that.
    expect(await isSignedIn(page)).toBe(true);
    await page.goto(`/${memberA}`);
    await expect(page.getByTestId("global-volume-fader")).toBeVisible({ timeout: 15_000 });
  });
});
