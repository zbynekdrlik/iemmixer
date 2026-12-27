import type { Page, Route } from "@playwright/test";
import { test, expect } from "./support/fixtures";
import { MEMBER_PIN, wrongPin } from "./support/pins";
import { back, isLoginAnswer, isReady, isRefused, isTyped, key, pressPin, said, wait } from "./support/pin-page";

// The login page itself (#189): its keys while a PIN is tried and while one
// has to wait, the ways off it, and that its look stays its own. Who is in
// afterwards is login.spec.ts's.

const MEMBER = "member6";

async function open(page: Page, path = `/login?member=${MEMBER}&next=/${MEMBER}`): Promise<void> {
  await page.goto(path);
  await isReady(page);
}

const isIn = async (page: Page): Promise<void> => {
  await expect(page).toHaveURL(new RegExp(`/${MEMBER}$`));
  await expect(page.getByTestId("global-volume-fader")).toBeVisible({ timeout: 15_000 });
};

/** The page's tries to log in from now on, answered by `answer`. */
async function tries(page: Page, answer: (route: Route, nth: number) => Promise<void>): Promise<string[]> {
  const pins: string[] = [];
  await page.route("**/api/login", async (route) => {
    const { who, pin } = route.request().postDataJSON() as { who: string; pin: string };
    expect(who).toBe(MEMBER);
    pins.push(pin);
    await answer(route, pins.length);
  });
  return pins;
}

test("whose PIN it is, and the version, stand on the page", async ({ page }) => {
  await open(page);
  await expect(page.getByRole("heading")).toHaveText("IEM Mixer");
  await expect(page.getByText(`PIN for ${MEMBER}`, { exact: true })).toBeVisible();
  const { version } = await (await page.request.get("/api/version")).json();
  await expect(page.getByText(`v${version}`, { exact: true })).toBeVisible();
});

test("another member's address on the open page asks for that member's PIN, with keys the usage log knows", async ({ page }) => {
  await open(page);
  await pressPin(page, "12");
  await page.evaluate(() => {
    history.pushState(null, "", "/login?member=member2&next=/member2");
    dispatchEvent(new PopStateEvent("popstate"));
  });
  await expect(page.getByText("PIN for member2", { exact: true })).toBeVisible();
  await isTyped(page, 0);
  await expect(key(page, "1")).toHaveAttribute("data-control", "pin-digit");
  await expect(key(page, "Clear")).toHaveAttribute("data-control", "pin-clear");
});

test("a key during a try does nothing", async ({ page }) => {
  let go = () => {};
  const held = new Promise<void>((resolve) => (go = resolve));
  await open(page);
  const pins = await tries(page, async (route) => {
    await held;
    await route.continue();
  });
  await pressPin(page, MEMBER_PIN);
  await isTyped(page, 4);
  await expect(key(page, "5")).toBeDisabled();
  await page.keyboard.type("5");
  await page.keyboard.press("Backspace");
  await key(page, "7").click({ force: true });
  await isTyped(page, 4);
  go();
  await isIn(page);
  expect(pins).toEqual([MEMBER_PIN]);
});

test.describe("refused", () => {
  test.use({ allowedConsole: [[/status of 401/, /status of 429/], { scope: "test" }] });

  test("a keyboard goes on after a wrong PIN, also when a key had the focus", async ({ page }) => {
    await page.setExtraHTTPHeaders({ "CF-Connecting-IP": "203.0.113.32" });
    await open(page);
    // A key rests during the try, and the browser takes the focus from it.
    await key(page, "3").focus();
    await page.keyboard.type(wrongPin());
    await isRefused(page);
    await page.keyboard.type(MEMBER_PIN.slice(0, 2));
    await isTyped(page, 2);
    await expect(said(page)).toBeEmpty();
    await page.keyboard.type(MEMBER_PIN.slice(2));
    await isIn(page);
  });

  test("a wait counts down, no key counts until it is over, and then the PIN lets in", async ({ page }) => {
    await open(page);
    const pins = await tries(page, (route, nth) =>
      nth === 1 ? route.fulfill({ status: 429, headers: { "retry-after": "6" } }) : route.continue(),
    );
    await pressPin(page, MEMBER_PIN);
    await expect(said(page)).toHaveText("Too many tries.");
    await expect(wait(page)).toHaveText(/^ ?Wait [3-6] s\.$/);
    await expect(key(page, "1")).toBeDisabled();
    await page.keyboard.type(MEMBER_PIN);
    await isTyped(page, 0);
    await expect(wait(page)).toHaveText(/^ ?Wait [12] s\.$/, { timeout: 8_000 });
    await expect(key(page, "1")).toBeEnabled();
    await expect(said(page)).toBeEmpty();
    expect(pins).toHaveLength(1);
    await pressPin(page, MEMBER_PIN);
    await isIn(page);
  });

  test("the way back is open during a wait, and nothing of it is left on the next login page", async ({ page }) => {
    await open(page);
    await tries(page, (route) => route.fulfill({ status: 429, headers: { "retry-after": "5" } }));
    await pressPin(page, MEMBER_PIN);
    await expect(wait(page)).toHaveText(/^ ?Wait \d s\.$/);
    await back(page).click();
    await expect(page.locator(".member-card").first()).toBeVisible();
    await page.keyboard.type("12");
    // The seconds of the page that is gone run out meanwhile.
    await page.waitForTimeout(5_500);
    await page.locator('a.member-card[href="/member2"]').click();
    await isReady(page);
    await expect(page.getByText("PIN for member2", { exact: true })).toBeVisible();
    await isTyped(page, 0);
    await expect(said(page)).toBeEmpty();
  });
});

test.describe("without the server", () => {
  test.use({ allowedConsole: [[/status of 502/, /^protocol handshake: /], { scope: "test" }] });

  test("a server that does not answer is told, and the next try counts", async ({ page }) => {
    await open(page);
    await tries(page, (route, nth) => (nth === 1 ? route.fulfill({ status: 502 }) : route.continue()));
    await pressPin(page, MEMBER_PIN);
    await expect(said(page)).toHaveText("The server does not answer.");
    await isTyped(page, 0);
    await pressPin(page, MEMBER_PIN);
    await isIn(page);
  });

  test("a try on a server of before #189 loads the page anew, once", async ({ page }) => {
    await open(page);
    let loads = 0;
    page.on("load", () => (loads += 1));
    // Such a server answers the question who is in with the page. This one
    // asks twice, who and whether that was the page, and then loads.
    let asked = 0;
    await page.route(/\/api\/session$/, (route) => {
      asked += 1;
      return asked <= 2
        ? route.fulfill({ status: 200, contentType: "text/html", body: "<html></html>" })
        : route.continue();
    });
    await tries(page, (route) => route.fulfill({ status: 502 }));
    await pressPin(page, MEMBER_PIN);
    await expect.poll(() => loads, { timeout: 10_000 }).toBe(1);
    await isReady(page);
    expect(asked).toBeGreaterThan(2);
    expect(page.url()).toContain(`/login?member=${MEMBER}&next=/${MEMBER}`);
  });

  test("whoever leaves during a try stays on the tiles when it fails", async ({ page }) => {
    let go = () => {};
    const held = new Promise<void>((resolve) => (go = resolve));
    await open(page);
    await tries(page, async (route) => {
      await held;
      await route.fulfill({ status: 502 }).catch(() => {});
    });
    const answered = page.waitForResponse(isLoginAnswer);
    await pressPin(page, MEMBER_PIN);
    await back(page).click();
    await expect(page.locator(".member-card").first()).toBeVisible();
    go();
    await answered;
    await page.waitForTimeout(500);
    await expect(page).toHaveURL(/\/$/);
    await expect(page.locator(".member-card").first()).toBeVisible();
  });
});

for (const [name, next] of [
  ["another site", "https://example.org/"],
  ["another site without its protocol", "//example.org/"],
  ["another site after a tab, which a browser leaves out", "/\t/example.org/"],
  ["a script", "javascript://%0Adocument.title='taken'"],
]) {
  test(`a login never leads to ${name}`, async ({ page }) => {
    const left: string[] = [];
    await page.route(/^https?:\/\/example\.org/, (route) => {
      left.push(route.request().url());
      return route.abort();
    });
    // The tiles stay, and lead nobody on to their mixer.
    await page.addInitScript(() => sessionStorage.setItem("iem_redirected", "1"));
    await open(page, `/login?member=${MEMBER}&next=${encodeURIComponent(next)}`);
    await pressPin(page, MEMBER_PIN);
    await expect(page.locator(".member-card").first()).toBeVisible();
    expect(new URL(page.url()).pathname).toBe("/");
    await expect(page).toHaveTitle("IEM Mixer");
    expect(left).toEqual([]);
  });
}

for (const [name, width, height] of [
  ["a PC", 1280, 720],
  ["a phone", 375, 667],
  ["a phone on its side", 667, 375],
  ["a small phone on its side", 568, 320],
] as const) {
  test(`all keys are seen at once on ${name}, and the way back lies over none`, async ({ page }) => {
    await page.setViewportSize({ width, height });
    await open(page);
    const keys = page.getByRole("group", { name: "Keypad" }).getByRole("button");
    await expect(keys).toHaveCount(12);
    const all = [...(await keys.all()), back(page), page.getByText(`PIN for ${MEMBER}`), page.getByText(/^v\d/)];
    for (const one of all) {
      await expect(one).toBeInViewport({ ratio: 1 });
      // Nothing lies over its middle.
      await one.click({ trial: true });
    }
  });
}

test("the look of the login page is its own: the tiles look as if it was never there", async ({ page }) => {
  /** What the page looks like, where a sheet for a whole page would show. */
  const look = () =>
    page.evaluate(() => {
      const props = ["color", "font", "background-color", "color-scheme", "letter-spacing", "outline", "opacity", "cursor"];
      const field = document.body.appendChild(document.createElement("input"));
      const button = document.body.appendChild(document.createElement("button"));
      button.disabled = true;
      const all = [document.documentElement, ...document.querySelectorAll("body, .app *")];
      const seen = [...all, field, button].map((e) => {
        const style = getComputedStyle(e);
        return `${e.tagName}.${e.className}: ${props.map((p) => style.getPropertyValue(p)).join("; ")}`;
      });
      field.remove();
      button.remove();
      return seen;
    });
  await page.goto("/");
  await expect(page.locator(".member-card").first()).toBeVisible();
  const before = await look();
  await page.locator(`a.member-card[href="/${MEMBER}"]`).click();
  await isReady(page);
  await expect(key(page, "1")).toHaveCSS("font-family", /Barlow Condensed/);
  await expect(page.getByText(`PIN for ${MEMBER}`)).toHaveCSS("font-family", /^Barlow/);
  await back(page).click();
  await expect(page.locator(".member-card").first()).toBeVisible();
  expect(await look()).toEqual(before);
  // And it is there again.
  await page.locator(`a.member-card[href="/${MEMBER}"]`).click();
  await isReady(page);
  await expect(key(page, "1")).toHaveCSS("font-family", /Barlow Condensed/);
});

test("a login that leads to another member's mixer asks for that PIN, on a page with the same look", async ({ page }) => {
  await open(page, `/login?member=${MEMBER}&next=/member2`);
  await pressPin(page, MEMBER_PIN);
  // The mixer sends on at once: one login page goes, the next one comes.
  await expect(page.getByText("PIN for member2", { exact: true })).toBeVisible();
  await isReady(page);
  await expect(key(page, "1")).toHaveCSS("font-family", /Barlow Condensed/);
  await expect(key(page, "1")).toHaveAttribute("data-control", "pin-digit");
});
