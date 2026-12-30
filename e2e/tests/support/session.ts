import { expect, request, test, type APIRequestContext, type APIResponse, Page, Locator } from "@playwright/test";
import { ENGINEER_PIN, MEMBER_PIN } from "./pins";

/** The name of the login's cookie over plain HTTP (`iem_core::pass_key::COOKIE`). */
export const COOKIE = "iemmixer";

/** A login: the header `Cookie` that carries it, and whose it is. */
export type Auth = { cookie: string; member: string; engineer: boolean };

/** One try to log in on `who`'s tile, as the page does it. */
export function tryLogin(
  api: APIRequestContext,
  who: string,
  pin: string,
  headers: Record<string, string> = {},
): Promise<APIResponse> {
  return api.post("/api/login", { headers, data: { who, pin } });
}

/**
 * Logs in through the API (member PIN, or the engineer PIN when `engineer`)
 * as another browser does: whoever is in on a page stays in there.
 */
export async function login(member: string, engineer = false): Promise<Auth> {
  const api = await request.newContext({ baseURL: test.info().project.use.baseURL });
  try {
    const resp = await tryLogin(api, member, engineer ? ENGINEER_PIN : MEMBER_PIN);
    expect(resp.status(), `login ${member}`).toBe(200);
    const name = (await resp.json()) as string;
    const value = (await api.storageState()).cookies.find((c) => c.name === COOKIE)?.value;
    if (!value) throw new Error("the login set no cookie");
    return { cookie: `${COOKIE}=${value}`, member: name, engineer: name === "engineer" };
  } finally {
    await api.dispose();
  }
}

/** Puts the login into `page`'s browser, for `origin` (default: the run's base URL). */
export async function putIn(page: Page, auth: Auth, origin?: string): Promise<void> {
  const value = auth.cookie.slice(COOKIE.length + 1);
  const url = origin || test.info().project.use.baseURL;
  await page.context().addCookies([{ name: COOKIE, value, url, httpOnly: true, sameSite: "Strict" }]);
}

/** `login`, in `page`'s own browser: what the page asks for from now on it asks for as `member`. */
export async function signIn(page: Page, member: string, engineer = false): Promise<Auth> {
  const auth = await login(member, engineer);
  await putIn(page, auth);
  return auth;
}

/** Whether `page`'s browser holds a login. */
export async function isSignedIn(page: Page): Promise<boolean> {
  return (await page.context().cookies()).some((c) => c.name === COOKIE);
}

/**
 * Waits until the app runs. A page that is left while its code still comes
 * has the loader's "the page did not load" in the console (#201).
 */
export async function appRuns(page: Page): Promise<void> {
  await expect(page.locator("#loading")).toHaveCount(0, { timeout: 15_000 });
}

/**
 * Signs in as `member` and opens the page `path` (default: the member's own
 * page), whatever it then shows (a person who does not play in the band that
 * plays gets the notice, #58).
 */
export async function openPage(
  page: Page,
  member: string,
  opts: { engineer?: boolean; path?: string } = {},
): Promise<Auth> {
  await page.goto("/");
  await page.evaluate(() => sessionStorage.setItem("iem_redirected", "1"));
  const auth = await signIn(page, member, opts.engineer ?? false);
  await appRuns(page);
  await page.goto(`/${opts.path ?? member}`);
  return auth;
}

/**
 * Signs in as `member` and opens the mixer page `path` (default: the member's
 * own page); returns once the page's state has arrived (IEM VOL is shown).
 */
export async function openMixer(
  page: Page,
  member: string,
  opts: { engineer?: boolean; path?: string } = {},
): Promise<Auth> {
  const auth = await openPage(page, member, opts);
  await expect(page.getByTestId("global-volume-fader")).toBeVisible({ timeout: 15_000 });
  return auth;
}

/** The strip of channel `id` (an engine input or heard mix). */
export function strip(page: Page, id: string): Locator {
  return page.locator(`.channel[data-channel="${id}"]`);
}

/** Selects a category tab by its label. */
export async function tab(page: Page, label: "Main" | "Mics" | "Stems" | "Tech" | "Mixes"): Promise<void> {
  await page.locator(".category-tab", { hasText: label }).first().click();
}

/** The dB label of a strip ("-∞dB", "-6.0dB", "+0.0dB"). */
export async function dbText(s: Locator): Promise<string> {
  return (await s.locator(".db-display").first().textContent())?.trim() ?? "";
}

/**
 * Drags the fader of `s` by `fraction` of its width (relative movement after
 * the 150 ms activation hold, as a finger does).
 */
export async function dragFader(page: Page, s: Locator, fraction: number): Promise<void> {
  const track = s.locator(".fader-track").first();
  const box = await track.boundingBox();
  if (!box) throw new Error("fader track not laid out");
  const x = box.x + box.width / 2;
  const y = box.y + box.height / 2;
  await page.mouse.move(x, y);
  await page.mouse.down();
  await page.waitForTimeout(300);
  await page.mouse.move(x + box.width * fraction, y, { steps: 10 });
  await page.mouse.up();
}

/** Opens the kebab menu of a strip and clicks the item with `label`. */
export async function menu(s: Locator, label: string): Promise<void> {
  await s.locator(".ch-menu-btn").click();
  await s.locator(".ch-menu-item", { hasText: label }).click();
}
