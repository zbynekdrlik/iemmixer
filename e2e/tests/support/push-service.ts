import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";

import { expect, type Page } from "@playwright/test";

// A phone that gets notifications. Playwright's browser has no service of
// its maker behind it and refuses every notification, so the page gets a
// stand-in for both; the page, its worker, the requests and the server's
// list of devices are the real ones.

/** Kept over a new opening of the page, as a browser keeps it. */
const KEPT = "e2e-push-service";

/** How the browser answers when it is asked for the permission. */
export type Asked = "granted" | "only after a press";

export async function phoneWithPush(page: Page, asked: Asked = "granted"): Promise<void> {
  await page.addInitScript(
    ({ kept, asked }) => {
      let permission: NotificationPermission = asked === "granted" ? "granted" : "default";
      Object.defineProperty(Notification, "permission", { get: () => permission });
      // Not `navigator.userActivation`: Playwright's own evaluate counts as a press there.
      let pressed = false;
      addEventListener(
        "click",
        () => {
          pressed = true;
          setTimeout(() => (pressed = false));
        },
        true,
      );
      Notification.requestPermission = async () => {
        if (!pressed && permission === "default") {
          document.documentElement.dataset.askedInVain = "yes";
          throw new DOMException("only after a press", "NotAllowedError");
        }
        permission = "granted";
        return permission;
      };
      type Kept = { endpoint: string; key: number[]; keys: { p256dh: string; auth: string } };
      const made = ({ endpoint, key, keys }: Kept) =>
        ({
          endpoint,
          options: { applicationServerKey: new Uint8Array(key).buffer },
          toJSON: () => ({ endpoint, expirationTime: null, keys }),
          unsubscribe: async () => {
            localStorage.removeItem(kept);
            return true;
          },
        }) as unknown as PushSubscription;
      const text = (bytes: Uint8Array) =>
        btoa(String.fromCharCode(...bytes)).replaceAll("+", "-").replaceAll("/", "_").replaceAll("=", "");
      PushManager.prototype.getSubscription = async () => {
        const there = localStorage.getItem(kept);
        return there === null ? null : made(JSON.parse(there) as Kept);
      };
      // The server checks that the keys are a phone's, so they are real ones.
      PushManager.prototype.subscribe = async (options) => {
        const pair = await crypto.subtle.generateKey({ name: "ECDH", namedCurve: "P-256" }, true, ["deriveBits"]);
        const point = new Uint8Array(await crypto.subtle.exportKey("raw", pair.publicKey));
        const device: Kept = {
          endpoint: `https://fcm.googleapis.com/fcm/send/e2e-${Math.random().toString(36).slice(2)}`,
          key: [...new Uint8Array(options!.applicationServerKey as ArrayBuffer)],
          keys: { p256dh: text(point), auth: text(crypto.getRandomValues(new Uint8Array(16))) },
        };
        localStorage.setItem(kept, JSON.stringify(device));
        return made(device);
      };
    },
    { kept: KEPT, asked },
  );
}

/** The page asked by itself, and the browser wants a press. */
export async function askedInVain(page: Page): Promise<void> {
  await expect(page.locator("html")).toHaveAttribute("data-asked-in-vain", "yes", { timeout: 15_000 });
}

/** The address of the page's device, or null when it is off. */
export function deviceOf(page: Page): Promise<string | null> {
  return page.evaluate((kept) => {
    const there = localStorage.getItem(kept);
    return there === null ? null : (JSON.parse(there) as { endpoint: string }).endpoint;
  }, KEPT);
}

/** The addresses in the server's list of devices. */
export function devicesOfServer(): string[] {
  const config = process.env.IEMMIXER_CONFIG;
  if (!config) throw new Error("IEMMIXER_CONFIG must be set (by the e2e job in .github/workflows/ci.yml)");
  const file = join(dirname(config), "push_subscriptions.json");
  return (JSON.parse(readFileSync(file, "utf8")) as Array<{ endpoint: string }>).map((s) => s.endpoint);
}
