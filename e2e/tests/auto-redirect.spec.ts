import { test, expect, Page } from "./support/fixtures";
import { appRuns, signIn } from "./support/session";

async function firstMember(page: Page): Promise<string> {
  const members = (await (await page.request.get("/api/members")).json()) as Array<{ id: string }>;
  expect(members.length).toBeGreaterThanOrEqual(1);
  return members[0].id;
}

/** A token as a page before #189 kept it in this browser. */
async function keepOldToken(page: Page, member: string): Promise<void> {
  await page.evaluate((member) => {
    const token = ["old", "stand", "in"].join(".");
    localStorage.setItem("iem_token", JSON.stringify({ token, member, engineer: member === "engineer" }));
  }, member);
}

const oldToken = (page: Page) => page.evaluate(() => localStorage.getItem("iem_token"));

/** The landing grid shows, and stays. */
async function staysOnTheGrid(page: Page): Promise<void> {
  await expect(page.locator(".member-grid")).toBeVisible({ timeout: 10_000 });
  await page.waitForTimeout(2_000);
  expect(new URL(page.url()).pathname).toBe("/");
}

test.describe("Auto-redirect of whoever is in (#84)", () => {
  test("a member in + fresh session → their mixer; back at / → the grid, no second redirect", async ({ page }) => {
    const member = await firstMember(page);
    await signIn(page, member);
    await page.goto("/");
    await page.waitForURL(`**/${member}`, { timeout: 10_000 });
    await page.goto("/");
    await staysOnTheGrid(page);
  });

  test("the engineer in + fresh session → the engineer's mixer", async ({ page }) => {
    await signIn(page, "engineer", true);
    await page.goto("/");
    await page.waitForURL("**/engineer", { timeout: 10_000 });
  });

  test("nobody in → the grid", async ({ page }) => {
    await page.goto("/");
    await staysOnTheGrid(page);
  });

  // #138: a remembered login that ended never jumps to a PIN page. A phone on
  // which someone once logged in as the engineer opened on the engineer's PIN
  // page every time, and musicians typed their PIN there. A token of a page
  // before #189 is such a login: it opens nothing, and it is removed.
  for (const remembered of ["member", "engineer"] as const) {
    test(`an old token of ${remembered} + fresh session → the profile grid, no PIN page (#138, #189)`, async ({
      page,
    }) => {
      const first = await firstMember(page);
      await page.goto("/");
      await appRuns(page);
      await keepOldToken(page, remembered === "engineer" ? "engineer" : first);
      await page.goto("/");
      await staysOnTheGrid(page);
      expect(await oldToken(page), "the old token is removed").toBeNull();

      // Choosing a profile there leads to that profile's own PIN page.
      await page.locator(`a.member-card[href="/${first}"]`).click();
      await page.waitForURL(/\/login/, { timeout: 10_000 });
      expect(page.url()).toContain(`member=${first}`);
    });
  }

  test("an old token opened directly on a mixer → login for that member, no socket", async ({ page }) => {
    await page.goto("/");
    await appRuns(page);
    await keepOldToken(page, "member1");
    const sockets: string[] = [];
    page.on("websocket", (ws) => sockets.push(ws.url()));

    await page.goto("/member1");
    await expect(page).toHaveURL(/\/login\?member=member1&next=\/member1$/, { timeout: 5_000 });
    // The mixer did not try its socket, and the old token is gone.
    expect(sockets.filter((u) => u.includes("/ws/"))).toEqual([]);
    expect(await oldToken(page)).toBeNull();
  });
});
