import { expect, Page } from "@playwright/test";
import { login } from "./session";

/**
 * The page records nothing in an automated browser (#150): before it loads,
 * hide `navigator.webdriver`, as a person's browser has it.
 */
export async function asPerson(page: Page): Promise<void> {
  await page.addInitScript(() => {
    Object.defineProperty(Navigator.prototype, "webdriver", { configurable: true, get: () => false });
  });
}

/** One control's use in the server's summary. */
export type Row = { page: string; control: string; kind: string; count: number; days: number; last_ms: number };

/** The summary of today and yesterday, read as the engineer. */
export async function rows(page: Page): Promise<Row[]> {
  const { token } = await login(page, "engineer", true);
  const resp = await page.request.get("/api/ui-usage?days=2", {
    headers: { Authorization: `Bearer ${token}` },
  });
  expect(resp.status()).toBe(200);
  return resp.json();
}

export const count = (all: Row[], at: string, control: string, kind: string) =>
  all.find((r) => r.page === at && r.control === control && r.kind === kind)?.count ?? 0;

/** The page is hidden: it sends what it recorded. */
export async function hide(page: Page): Promise<void> {
  const sent = page.waitForResponse((r) => r.url().endsWith("/api/ui-usage") && r.request().method() === "POST");
  await page.evaluate(() => {
    Object.defineProperty(document, "hidden", { configurable: true, get: () => true });
    document.dispatchEvent(new Event("visibilitychange"));
  });
  expect((await sent).status()).toBe(204);
}
