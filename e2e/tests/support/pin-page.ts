import { expect, type Locator, type Page, type Response } from "@playwright/test";

// The login page is wstack's `PinPage` (#189): its parts by what a reader
// calls them, not by its classes, which are wstack's to change.

/** A key of the keypad: a digit, "Clear" or "Back". */
export const key = (page: Page, name: string): Locator => page.getByRole("button", { name, exact: true });

/** What the page says of a try; empty while it says nothing. */
export const said = (page: Page): Locator => page.getByRole("status");

/** The seconds that are left to wait. */
export const wait = (page: Page): Locator => page.getByRole("timer");

/** All that the page says from now on: a wait of one second is soon gone. */
export async function listenTo(page: Page): Promise<() => Promise<string>> {
  const words = await page.evaluateHandle(() => {
    const words: (string | null)[] = [];
    const main = document.querySelector("main") as HTMLElement;
    new MutationObserver(() => words.push(main.textContent)).observe(main, {
      subtree: true,
      childList: true,
      characterData: true,
    });
    return words;
  });
  return () => words.evaluate((all) => all.join("\n"));
}

/** The way back to the tiles. */
export const back = (page: Page): Locator => key(page, "To the members");

/** The login page is there and takes keys. */
export async function isReady(page: Page): Promise<void> {
  await expect(page.getByRole("group", { name: "Keypad" })).toBeVisible({ timeout: 10_000 });
  await expect(key(page, "0")).toBeEnabled();
}

/** So many digits are typed. */
export const isTyped = (page: Page, digits: number): Promise<void> =>
  expect(page.getByRole("img", { name: `${digits} typed`, exact: true })).toBeVisible();

/** Presses `pin` on the keypad. */
export async function pressPin(page: Page, pin: string): Promise<void> {
  for (const digit of pin) await key(page, digit).click();
}

/** The page said that the PIN is wrong, and takes the next one. */
export async function isRefused(page: Page): Promise<void> {
  await expect(said(page)).toHaveText("That is not the PIN.");
  await isTyped(page, 0);
  await expect(key(page, "0")).toBeEnabled();
}

/** The answer to a try to log in: wait for it from before the last digit. */
export const isLoginAnswer = (r: Response): boolean =>
  r.url().endsWith("/api/login") && r.request().method() === "POST";
