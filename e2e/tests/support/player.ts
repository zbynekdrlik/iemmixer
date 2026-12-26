import { expect, type Page } from "@playwright/test";

// The player of the Listen button is wstack-listen's: two files that Trunk
// puts under /snippets/, at an address that is another one in each version.
// What it says of itself is read with `live/support/audio.ts`.

/** Where the server serves the player and its limiter. */
export type PlayerFiles = { player: string; limiter: string };

/**
 * Loads the app and finds the files it loaded. The page then goes to `blank`,
 * an address of the server without the app, where a test plays by itself.
 */
export async function playerFiles(page: Page, blank = "/api/version"): Promise<PlayerFiles> {
  await page.goto("/");
  const loaded = (file: string) =>
    page.evaluate((file) => {
      const paths = performance.getEntriesByType("resource").map((e) => new URL(e.name).pathname);
      return paths.find((p) => p.startsWith("/snippets/wstack-listen-") && p.endsWith(`/${file}`)) ?? null;
    }, file);
  await expect.poll(() => loaded("player.js")).not.toBeNull();
  await expect.poll(() => loaded("limiter.js")).not.toBeNull();
  const files = { player: (await loaded("player.js")) as string, limiter: (await loaded("limiter.js")) as string };
  await page.goto(blank);
  return files;
}

/** The module `player.js`, as a test uses it in the page. */
export type PlayerModule = {
  start: (limiter: string) => void;
  stop: () => void;
  feed: (packet: Uint8Array) => void;
  setGain: (gain: number) => void;
};
