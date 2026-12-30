/**
 * PWA Service Worker Tests — verify SW registers and caches hashed assets.
 *
 * The service worker caches content-hashed WASM/JS files (cache-first strategy)
 * for instant repeat loads. Only Trunk's hashed loader and module
 * (`iem-ui-<hash>.js`, `iem-ui-<hash>_bg.wasm`) are cached. index.html and
 * unhashed files are NEVER cached in SW.
 *
 * Trunk writes the hash as an unpadded hex u64, so it has 16 digits or fewer
 * (15 in about one build of 16), and the module ends in `_bg.wasm`.
 *
 * Previous cache-ALL strategy caused blank pages after every deploy because
 * old WASM/JS assets were served from SW cache but didn't match new HTML references.
 * Current approach only caches immutable hashed files — safe across deploys.
 */

import { test, expect, type Page } from "./support/fixtures";

const BASE_URL = process.env.E2E_BASE_URL || "http://localhost:8080";

// Trunk's hashed assets (see above); the worker must cache exactly these.
const TRUNK_ASSET = /\/iem-ui-[0-9a-f]{1,16}(_bg)?\.(js|wasm)$/;

test.describe("Service Worker — PWA with hashed asset caching", () => {
  test("service worker registers and activates", async ({ page }) => {
    // Navigate to the app to trigger SW registration
    await page.goto(BASE_URL, { waitUntil: "networkidle" });

    // Wait for SW to register and activate
    const swRegistered = await page.evaluate(async () => {
      if (!("serviceWorker" in navigator)) return "unsupported";

      try {
        const reg = await navigator.serviceWorker.getRegistration();
        if (!reg) return "not-registered";

        // Wait for the SW to become active
        const sw = reg.active || reg.waiting || reg.installing;
        if (!sw) return "no-worker";

        if (sw.state !== "activated") {
          await new Promise<void>((resolve) => {
            sw.addEventListener("statechange", () => {
              if (sw.state === "activated") resolve();
            });
            // Resolve immediately if already activated
            if (sw.state === "activated") resolve();
          });
        }

        return "active";
      } catch (e) {
        return `error: ${e}`;
      }
    });

    // Service Workers MUST be supported in the target browser (Chromium).
    // No silent skip — if the browser somehow lacks SW support, fail loudly.
    expect(swRegistered).not.toBe("unsupported");
    expect(swRegistered).toBe("active");
  });

  // A browser asks /favicon.ico for any page without its own icon link (the live
  // specs store the login from /api/version, a JSON page): a 404 there is a console
  // error on the real PC (#10, the second live run). The server answers with the app icon.
  test("the server answers /favicon.ico with the app icon", async ({ request }) => {
    const fav = await request.get(`${BASE_URL}/favicon.ico`);
    expect(fav.status()).toBe(200);
    expect(fav.headers()["content-type"]).toBe("image/png");
    const icon = await request.get(`${BASE_URL}/icon-192.png`);
    expect(Buffer.compare(await fav.body(), await icon.body())).toBe(0);
  });

  test("the worker's asset pattern matches every Trunk hash length", async ({
    request,
  }) => {
    const sw = await (await request.get(`${BASE_URL}/sw.js`)).text();
    const literal = /const HASH_RE = \/(.+)\/;/.exec(sw);
    expect(literal, "sw.js declares HASH_RE").not.toBeNull();
    const pattern = new RegExp(literal![1]);
    // Names of real builds: a 16-digit hash and a 15-digit one (the build
    // whose module and loader were never cached).
    for (const hash of ["ae0d19a3a9310e9f", "fc2ce22442e2055", "7"]) {
      for (const name of [`/iem-ui-${hash}.js`, `/iem-ui-${hash}_bg.wasm`]) {
        expect(pattern.test(name), name).toBe(true);
      }
    }
    for (const name of [
      "/",
      "/index.html",
      "/sw.js",
      "/snippets/wstack-listen-ae0d19a3a9310e9f/player.js",
      "/talkback.js",
      "/talkback-worklet.js",
      "/manifest.json",
      "/style-ae0d19a3a9310e9f.css",
    ]) {
      expect(pattern.test(name), name).toBe(false);
    }
  });

  test("hashed WASM/JS assets are cached after navigation", async ({
    page,
  }) => {
    // Loop budget below is 40s (40 × 1s) to tolerate GitHub Actions queue
    // variance (see commit 28c0b42). Default test timeout is 30s, which
    // cuts the loop off mid-poll and produces flakes when SW cache takes
    // 25-40s to populate. Extend the test timeout to cover the loop plus
    // navigation + SW activation buffer.
    test.setTimeout(60_000);

    // Navigate to app — this triggers SW registration
    await page.goto(BASE_URL, { waitUntil: "networkidle" });

    // Wait for SW to reach `activated` state BEFORE reloading. Without
    // this, the reload can race ahead of SW activation on slow runners
    // and fetches bypass the SW entirely, leaving the cache unpopulated.
    // Uses the same pattern as the "service worker registers and activates"
    // test above.
    const swActivated = await page.evaluate(async () => {
      if (!("serviceWorker" in navigator)) return "unsupported";
      const reg = await navigator.serviceWorker.getRegistration();
      if (!reg) return "not-registered";
      const sw = reg.active || reg.waiting || reg.installing;
      if (!sw) return "no-worker";
      if (sw.state !== "activated") {
        await new Promise<void>((resolve) => {
          sw.addEventListener("statechange", () => {
            if (sw.state === "activated") resolve();
          });
          if (sw.state === "activated") resolve();
        });
      }
      return "active";
    });
    // Service Workers MUST be supported in the target browser (Chromium).
    expect(swActivated).not.toBe("unsupported");
    expect(swActivated).toBe("active");

    // Reload with the SW guaranteed to be active — it will now intercept
    // fetches for hashed assets and populate the cache.
    await page.reload({ waitUntil: "networkidle" });

    // After reload, page.reload may serve hashed assets from HTTP cache
    // (Cache-Control: immutable) WITHOUT triggering the SW fetch handler
    // — observed empirically as a recurring flake on ubuntu-latest. Force
    // SW interception by refetching the hashed assets explicitly with
    // `cache: "no-store"`, which bypasses HTTP cache and routes through
    // the SW fetch handler.
    await page.evaluate(async (asset: string) => {
      const trunkAsset = new RegExp(asset);
      // Wait until the SW is actually controlling this page (clients.claim
      // racing with the navigation can leave us briefly uncontrolled).
      if (!navigator.serviceWorker.controller) {
        await new Promise<void>((resolve) => {
          navigator.serviceWorker.addEventListener(
            "controllerchange",
            () => resolve(),
            { once: true },
          );
          if (navigator.serviceWorker.controller) resolve();
        });
      }
      // Find hashed asset URLs from the document and refetch with a
      // no-store hint. The SW fetch handler matches on URL pathname and
      // populates `iem-assets-v1`.
      const urls = new Set<string>();
      document.querySelectorAll("script[src]").forEach((el) => {
        const src = (el as HTMLScriptElement).src;
        if (trunkAsset.test(new URL(src).pathname)) urls.add(src);
      });
      document.querySelectorAll("link[href]").forEach((el) => {
        const href = (el as HTMLLinkElement).href;
        if (trunkAsset.test(new URL(href).pathname)) urls.add(href);
      });
      // The module's address is told to the loader (wstack-page, #201).
      document.querySelectorAll<HTMLScriptElement>("script[data-wasm]").forEach((el) => {
        const url = new URL(el.dataset.wasm!, location.href);
        if (trunkAsset.test(url.pathname)) urls.add(url.href);
      });
      // Best-effort refetch — failures don't stop the test (the SW
      // intercept itself is what matters; cache.put inside the SW does
      // the work).
      await Promise.all(
        [...urls].map((url) =>
          fetch(url, { cache: "no-store" }).catch(() => {}),
        ),
      );
    }, TRUNK_ASSET.source);

    // Poll for SW cache to be populated. After the explicit refetch above
    // the SW should have written entries on the same tick; the loop is
    // belt-and-suspenders for slow runners.
    let cacheInfo = { exists: false, keys: [] as string[] };
    for (let attempt = 0; attempt < 40; attempt++) {
      await page.waitForTimeout(1000);
      cacheInfo = await page.evaluate(async () => {
        const names = await caches.keys();
        if (!names.includes("iem-assets-v1"))
          return { exists: false, keys: [] as string[] };
        const cache = await caches.open("iem-assets-v1");
        const requests = await cache.keys();
        return {
          exists: true,
          keys: requests.map((r) => new URL(r.url).pathname),
        };
      });
      // The loader and the module.
      if (cacheInfo.exists && cacheInfo.keys.length >= 2) break;
    }

    expect(cacheInfo.exists).toBe(true);
    // Both the JS loader and the WASM module are cached ...
    expect(cacheInfo.keys.some((k) => /\/iem-ui-[0-9a-f]+\.js$/.test(k))).toBe(true);
    expect(cacheInfo.keys.some((k) => /_bg\.wasm$/.test(k))).toBe(true);
    // ... and nothing else (unhashed files are never cached).
    expect(cacheInfo.keys.filter((k) => !TRUNK_ASSET.test(k))).toEqual([]);
  });

  // The alarm unit's and the server's alarms reach the same engineer devices (#9
  // 2026-09-28): the served worker shows each different notice on its own
  // (the payload's tag), and a payload without one keeps the old tag. An
  // alarm stays until it is tapped.
  test("push: each alarm keeps its own notification by its tag", async ({
    page,
    request,
  }) => {
    const source = await (await request.get(`${BASE_URL}/sw.js`)).text();
    const shown = await servedNotices(page, source, [
      { type: "ALARM", title: "Guard", body: "one", tag: "iem-alarm-0000000000000001" },
      { type: "ALARM", title: "Guard", body: "two", tag: "iem-alarm-0000000000000002" },
      { type: "ALARM", title: "Old server", body: "no tag" },
    ]);
    expect(shown).toEqual([
      { title: "Guard", body: "one", tag: "iem-alarm-0000000000000001", requireInteraction: true },
      { title: "Guard", body: "two", tag: "iem-alarm-0000000000000002", requireInteraction: true },
      { title: "Old server", body: "no tag", tag: "iem-alarm", requireInteraction: true },
    ]);
  });

  // A band switch (#58): the server pushes {"type":"LINEUP","name":…} to the
  // engineer's devices. The worker names the band that plays now, in Slovak,
  // instead of the generic "New alert"; it asks for nothing, so it does not
  // wait for a tap, and the next switch replaces it (one tag).
  test("push: a band switch names the band that plays now", async ({ page, request }) => {
    const source = await (await request.get(`${BASE_URL}/sw.js`)).text();
    const shown = await servedNotices(page, source, [
      { type: "LINEUP", name: "Youth band" },
      { type: "LINEUP", name: "Main band" },
      { type: "LINEUP" },
    ]);
    expect(shown).toEqual([
      { title: "Zmena kapely", body: "Teraz hrá Youth band.", tag: "iem-lineup", requireInteraction: false },
      { title: "Zmena kapely", body: "Teraz hrá Main band.", tag: "iem-lineup", requireInteraction: false },
      { title: "Zmena kapely", body: "Teraz hrá iná kapela.", tag: "iem-lineup", requireInteraction: false },
    ]);
  });
});

/** A notification as the served worker shows it. */
type Notice = { title: string; body: string; tag: string; requireInteraction: boolean };

/**
 * Runs the served worker's push handler for each payload in turn (on a
 * blank page, with a stand-in for its registration) and returns what it
 * shows.
 */
async function servedNotices(page: Page, source: string, payloads: unknown[]): Promise<Notice[]> {
  await page.goto("about:blank");
  return page.evaluate(
    async ({ src, pushes }) => {
      type PushEvent = {
        data: { json: () => unknown };
        waitUntil: (p: Promise<unknown>) => void;
      };
      const handlers: Record<string, (e: PushEvent) => void> = {};
      const out: { title: string; body: string; tag: string; requireInteraction: boolean }[] = [];
      const worker = {
        addEventListener: (type: string, fn: (e: PushEvent) => void) => {
          handlers[type] = fn;
        },
        registration: {
          showNotification: async (
            title: string,
            opts: { body: string; tag: string; requireInteraction?: boolean },
          ) => {
            out.push({ title, body: opts.body, tag: opts.tag, requireInteraction: opts.requireInteraction === true });
          },
        },
      };
      new Function("self", src)(worker);
      for (const payload of pushes) {
        const waits: Promise<unknown>[] = [];
        handlers["push"]({
          data: { json: () => payload },
          waitUntil: (p) => waits.push(p),
        });
        await Promise.all(waits);
      }
      return out;
    },
    { src: source, pushes: payloads },
  );
}
