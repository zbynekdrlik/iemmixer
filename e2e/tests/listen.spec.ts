import NodeWebSocket from "ws";
import type { Locator, WebSocketRoute } from "@playwright/test";
import { ANALYSER_INIT, audioError, audioLevel, player } from "./live/support/audio";
import { test, expect, Page } from "./support/fixtures";
import { playerFiles, type PlayerModule } from "./support/player";
import { login, openMixer, signIn } from "./support/session";
import { soundInput, wsBase } from "./support/wire";

// The engineer's Listen button (F15, F17): the toolbar button opens
// /ws/audio, the page decodes the Opus frames with WebCodecs and plays them
// (wstack-listen's player; its own tests are in wstack). The engine's taps carry its −20 dBFS test sine only
// where a level lets it through, so the tests that need a signal raise hand2
// in the engineer's mix for their duration (`soundInput`). A member's mix is
// heard on member8's page (no other spec's mix).

function listenButton(page: Page) {
  return page.locator(".toolbar-btn-listen");
}

/** Stops listening from the toolbar and waits for the idle button. */
async function stopListening(page: Page): Promise<void> {
  const listen = listenButton(page);
  await listen.click();
  await expect(listen).not.toHaveClass(/listening/);
  await expect(listen).toHaveText("🔊 Listen");
}

/** What the server answers a `ListenStart` for `member` on `ws` (a runner's socket). */
function listenTo(ws: NodeWebSocket, member: string): Promise<string> {
  return new Promise((resolve, reject) => {
    const timer = setTimeout(() => reject(new Error("no answer to ListenStart")), 5_000);
    ws.on("message", (data, isBinary) => {
      const text = isBinary ? "" : data.toString();
      if (text === "") return;
      clearTimeout(timer);
      resolve(JSON.parse(text).data.status);
    });
    ws.on("error", reject);
    const start = () => ws.send(JSON.stringify({ cmd: "ListenStart", member_id: member }));
    if (ws.readyState === ws.OPEN) start();
    else ws.once("open", start);
  });
}

test.describe("Listen button (F17)", () => {
  // The engineer page subscribes to Web Push; Playwright's browser contexts
  // are incognito, where Chrome has no Push API: its error and the page's
  // `[push] …` warnings are expected here.
  test.use({
    allowedConsole: [[/^\[push\] /, /does not support the Push API in incognito mode/], { scope: "test" }],
  });

  test("on a member's page Listen sends ListenStart with that member's id", async ({ page }) => {
    const sent: string[] = [];
    const received: string[] = [];
    page.on("websocket", (ws) => {
      if (!ws.url().includes("/ws/audio")) return;
      ws.on("framesent", (f) => {
        if (typeof f.payload === "string") sent.push(f.payload);
      });
      ws.on("framereceived", (f) => {
        if (typeof f.payload === "string") received.push(f.payload);
      });
    });
    await openMixer(page, "engineer", { engineer: true, path: "member8" });
    const listen = listenButton(page);
    await expect(listen).toHaveText("🔊 Listen");
    await listen.click();
    await expect(listen).toHaveClass(/listening/, { timeout: 8_000 });

    const commands = () => sent.map((p) => JSON.parse(p));
    await expect
      .poll(() => commands().filter((m) => m.cmd === "ListenStart"))
      .toEqual([{ cmd: "ListenStart", member_id: "member8" }]);
    await expect
      .poll(() => received.filter((p) => p !== "").map((p) => JSON.parse(p)))
      .toContainEqual({ event: "AudioStatus", data: { status: "listening", target: "member8" } });
    // The listening button names whose mix it is (then its stream stats).
    await expect(listen).toContainText("🔊 Member8");

    await stopListening(page);
    await expect.poll(commands).toContainEqual({ cmd: "ListenStop" });
  });

  test("Listen reaches the listening state with a clean console", async ({ page }) => {
    await openMixer(page, "engineer", { engineer: true });
    const listen = listenButton(page);
    await listen.click();
    await expect(listen).toHaveClass(/listening/, { timeout: 8_000 });
    await expect(listen).not.toHaveClass(/no-source/);
    await stopListening(page);
  });

  test("Listen on the engineer's page plays the mix within 3 s", async ({ page, baseURL }) => {
    const auth = await openMixer(page, "engineer", { engineer: true });
    const restore = await soundInput(baseURL, auth.cookie, "engineer", "hand2");
    try {
      await listenButton(page).click();
      // The level of the decoded audio the page plays (−150 dB: silence).
      await expect
        .poll(() => audioLevel(page), { timeout: 3_000, intervals: [200] })
        .toBeGreaterThan(-100);
      await stopListening(page);
    } finally {
      await restore();
    }
  });

  test("a stopped Listen stays stopped: no reconnect", async ({ page }) => {
    let audioSockets = 0;
    page.on("websocket", (ws) => {
      if (ws.url().includes("/ws/audio")) audioSockets += 1;
    });
    await openMixer(page, "engineer", { engineer: true, path: "member8" });
    const listen = listenButton(page);
    await listen.click();
    await expect(listen).toHaveClass(/listening/, { timeout: 8_000 });
    await stopListening(page);
    const opened = audioSockets;
    expect(opened).toBe(1);

    await page.waitForTimeout(5_000);
    await expect(listen).toHaveText("🔊 Listen");
    await expect(listen).not.toHaveClass(/listening|reconnecting/);
    expect(audioSockets, "no new audio socket after the stop").toBe(opened);
  });

  test("Listen goes from idle to listening and back with no decoder error", async ({ page }) => {
    await openMixer(page, "engineer", { engineer: true });
    const listen = listenButton(page);
    await expect(listen).toBeVisible();
    // WebCodecs is there: the button is not the Unsupported one.
    await expect(listen).toHaveText("🔊 Listen");
    await expect(listen).toBeEnabled();

    await listen.click();
    await expect(listen).toHaveClass(/listening|no-source/, { timeout: 10_000 });
    await expect(listen).not.toContainText("No Source");
    await expect(listen).toHaveClass(/listening/);
    // Frames keep coming and decoding.
    await page.waitForTimeout(2_000);
    expect(await audioError(page)).toBeNull();
    await stopListening(page);
  });
});

test.describe("Listen stream quality (F17)", () => {
  // The engineer page subscribes to Web Push; Playwright's browser contexts
  // are incognito, where Chrome has no Push API: its error and the page's
  // `[push] …` warnings are expected here.
  test.use({
    allowedConsole: [[/^\[push\] /, /does not support the Push API in incognito mode/], { scope: "test" }],
  });

  test("there is no player while idle", async ({ page }) => {
    await openMixer(page, "engineer", { engineer: true });
    expect(await player(page)).toBeNull();
  });

  test("the stream stats show only while listening", async ({ page }) => {
    await openMixer(page, "engineer", { engineer: true });
    const shown = page.getByTestId("stream-stats");
    await expect(shown).toHaveCount(0);

    await listenButton(page).click();
    await expect(listenButton(page)).toHaveClass(/listening/, { timeout: 8_000 });
    await expect(shown).toBeVisible();
    await expect(shown).toHaveText(/^\d+ drops \| buf \d+ms$/);
    // The player's own numbers: its store is 80 to 500 ms.
    await expect(shown).toHaveText(/ buf (8\d|9\d|[1-4]\d\d|500)ms$/);
    await expect(shown).toHaveClass(/good|degraded|poor/);

    await stopListening(page);
    await expect(shown).toHaveCount(0);
  });

  test("the store of the sound is at least 80 ms while listening, and gone after", async ({ page }) => {
    await openMixer(page, "engineer", { engineer: true });

    await listenButton(page).click();
    await expect(listenButton(page)).toHaveClass(/listening/, { timeout: 8_000 });
    await expect.poll(async () => (await player(page))?.played).toBeGreaterThan(0);
    expect((await player(page))?.store).toBeGreaterThanOrEqual(80);

    await stopListening(page);
    expect(await player(page)).toBeNull();
  });

  test("a gap in the frames counts a dropout and grows the buffer", async ({ page, baseURL }) => {
    const files = await playerFiles(page);
    const auth = await signIn(page, "engineer", true);
    const restore = await soundInput(baseURL, auth.cookie, "engineer", "hand2");
    try {
      // A key press first (a user gesture that navigates nowhere): the
      // player's AudioContext starts with a user gesture.
      await page.keyboard.press("a");
      const result = await page.evaluate(async (files) => {
        const player = (await import(files.player)) as PlayerModule;
        const listen = (window as unknown as { __listen: () => { packets: number; dropouts: number; store: number; level: number } }).__listen;
        player.start(files.limiter);
        const scheme = location.protocol === "https:" ? "wss:" : "ws:";
        const ws = new WebSocket(`${scheme}//${location.host}/ws/audio`);
        ws.binaryType = "arraybuffer";
        let feeding = true;
        ws.onmessage = (e) => {
          if (feeding && e.data instanceof ArrayBuffer) player.feed(new Uint8Array(e.data));
        };
        await new Promise<void>((resolve, reject) => {
          ws.onopen = () => resolve();
          ws.onerror = () => reject(new Error("the audio socket did not open"));
        });
        ws.send(JSON.stringify({ cmd: "ListenStart", member_id: "engineer" }));
        const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));
        // Two seconds of frames as they come, then 400 ms of none (a network
        // gap: the 80 ms buffer runs dry), then frames again.
        await sleep(2_000);
        const before = listen();
        feeding = false;
        await sleep(400);
        feeding = true;
        await sleep(1_000);
        const after = listen();
        ws.send(JSON.stringify({ cmd: "ListenStop" }));
        ws.close();
        player.stop();
        return { before, after };
      }, files);
      // The frames were decoded and played before the gap.
      expect(result.before.level).toBeGreaterThan(-80);
      expect(result.before.packets).toBeGreaterThan(50);
      expect(result.after.packets).toBeGreaterThan(result.before.packets);
      expect(result.after.dropouts).toBeGreaterThan(result.before.dropouts);
      expect(result.after.store).toBeGreaterThanOrEqual(Math.min(result.before.store + 40, 500));
    } finally {
      await restore();
    }
  });
});

test.describe("Listen's limiter (X11)", () => {
  test.use({
    allowedConsole: [[/^\[push\] /, /does not support the Push API in incognito mode/], { scope: "test" }],
  });

  /** The loudest sample that leaves the player within a second. */
  const loudest = (page: Page) =>
    page.evaluate(async () => {
      const analyser = (window as unknown as { __live_analyser: AnalyserNode }).__live_analyser;
      let most = 0;
      for (let k = 0; k < 4; k++) {
        await new Promise((r) => setTimeout(r, 300));
        const sound = new Float32Array(analyser.fftSize);
        analyser.getFloatTimeDomainData(sound);
        most = sound.reduce((m, x) => Math.max(m, Math.abs(x)), most);
      }
      return most;
    });

  test("the boost of the settings makes it louder, and never louder than -1 dBFS", async ({ page, baseURL }) => {
    await page.addInitScript(ANALYSER_INIT);
    const auth = await openMixer(page, "engineer", { engineer: true });
    const restore = await soundInput(baseURL, auth.cookie, "engineer", "hand2");
    try {
      await listenButton(page).click();
      await expect.poll(() => audioLevel(page)).toBeGreaterThan(-100);
      const plain = await loudest(page);
      // The sine of -20 dBFS as it comes; the mix may hold others beside it.
      expect(plain).toBeGreaterThan(0.05);
      expect(plain).toBeLessThan(10 ** (-1 / 20));
      // While it plays, up to +24 dB in steps of 3 dB.
      await page.locator('[data-control="settings-open"]').click();
      const louder = page.getByTestId("boost-plus");
      for (let k = 0; k < 8; k++) await louder.click();
      await expect(page.getByTestId("boost-value")).toContainText("24");
      expect((await player(page))?.gain).toBeCloseTo(10 ** (24 / 20), 2);
      await page.waitForTimeout(1_000);
      const boosted = await loudest(page);
      expect(boosted, "at the ceiling").toBeGreaterThan(0.85);
      expect(boosted, "and not above it").toBeLessThanOrEqual(10 ** (-1 / 20) + 1e-4);
    } finally {
      await restore();
    }
  });
});

test.describe("Listen goes on (F17)", () => {
  test.use({
    allowedConsole: [
      [
        /^\[push\] /,
        /does not support the Push API in incognito mode/,
        // A server that is away, as these tests make it.
        /WebSocket connection to .*\/ws\/audio' failed/,
        /^\[listen\] Error: gone/,
      ],
      { scope: "test" },
    ],
  });

  /** Every text the button had, newest last. */
  async function texts(page: Page): Promise<() => Promise<string[]>> {
    await listenButton(page).evaluate((button) => {
      const all: string[] = [];
      Object.assign(window, { __texts: all });
      const look = () => all.push((button.textContent ?? "").replace(/\d+ drops.*/, "").trim());
      new MutationObserver(look).observe(button, { subtree: true, childList: true, characterData: true });
    });
    return () => page.evaluate(() => (window as unknown as { __texts: string[] }).__texts);
  }

  /** `/ws/audio` through the test: `handle` gets each connection of the page, the first is 0. */
  async function through(page: Page, handle: (ws: WebSocketRoute, nth: number) => void): Promise<() => number> {
    let count = 0;
    await page.routeWebSocket(/\/ws\/audio$/, (ws) => handle(ws, count++));
    return () => count;
  }

  test("a connection that breaks is made again, and a short loss is not told", async ({ page }) => {
    let first: WebSocketRoute | null = null;
    const opened = await through(page, (ws, nth) => {
      if (nth === 0) first = ws;
      ws.connectToServer();
    });
    await openMixer(page, "engineer", { engineer: true });
    await listenButton(page).click();
    await expect(listenButton(page)).toHaveClass(/listening/);
    const seen = await texts(page);
    await (first as WebSocketRoute | null)!.close({ code: 1001 });
    await expect.poll(opened).toBe(2);
    const before = (await player(page))!.played;
    await expect.poll(async () => (await player(page))!.played).toBeGreaterThan(before + 50);
    await expect(listenButton(page)).toHaveClass(/listening/);
    expect((await seen()).filter((t) => /Connecting|Reconnecting|^🔊 Listen$/.test(t))).toEqual([]);
  });

  test("a connection that died without a word is made again", async ({ page }) => {
    let deaf = false;
    const opened = await through(page, (ws, nth) => {
      const server = ws.connectToServer();
      server.onMessage((message) => {
        if (nth > 0 || !deaf) ws.send(message);
      });
    });
    await openMixer(page, "engineer", { engineer: true });
    await listenButton(page).click();
    await expect(listenButton(page)).toHaveClass(/listening/);
    const seen = await texts(page);
    deaf = true;
    await expect.poll(opened, { timeout: 8_000 }).toBe(2);
    await expect(listenButton(page)).toHaveClass(/listening/, { timeout: 8_000 });
    expect(await seen(), "a loss of more than 3 s is told").toContain("🔊 Reconnecting...");
  });

  test("a server that is there and sends no sound keeps its connection", async ({ page }) => {
    // As while the way to the page is full: only the empty text of every second comes.
    let held = false;
    let empty = 0;
    const opened = await through(page, (ws) => {
      ws.connectToServer().onMessage((message) => {
        if (message === "") empty += 1;
        if (!held || typeof message === "string") ws.send(message);
      });
    });
    await openMixer(page, "engineer", { engineer: true });
    const listen = listenButton(page);
    await listen.click();
    await expect(listen).toHaveClass(/listening/);
    held = true;
    empty = 0;
    await expect(listen).toHaveText("🔊 Reconnecting...");
    await expect.poll(() => empty, { timeout: 10_000 }).toBeGreaterThanOrEqual(6);
    held = false;
    await expect(listen).toHaveClass(/listening/);
    expect(opened()).toBe(1);
    await stopListening(page);
  });

  test("a server that is not there is waited for, also before the first sound", async ({ page }) => {
    // The page's sockets fail until `there`: a real refusal, no route.
    await page.addInitScript(() => {
      const Real = window.WebSocket;
      const w = window as unknown as { __there: boolean; __tries: number };
      w.__there = false;
      w.__tries = 0;
      window.WebSocket = class extends Real {
        constructor(url: string | URL, protocols?: string | string[]) {
          const away = String(url).endsWith("/ws/audio") && !w.__there;
          if (away) w.__tries += 1;
          super(away ? "ws://127.0.0.1:9/ws/audio" : url, protocols);
        }
      };
    });
    await openMixer(page, "engineer", { engineer: true });
    const listen = listenButton(page);
    await listen.click();
    await expect(listen).toHaveText("🔊 Connecting...");
    await expect(listen).toHaveText("🔊 Reconnecting...");
    const tries = () => page.evaluate(() => (window as unknown as { __tries: number }).__tries);
    await expect.poll(tries, { timeout: 10_000 }).toBeGreaterThanOrEqual(5);
    await page.evaluate(() => Object.assign(window, { __there: true }));
    await expect(listen).toHaveClass(/listening/);
    await stopListening(page);
  });

  test("a press ends the waiting for a server", async ({ page }) => {
    const opened = await through(page, (ws) => {
      setTimeout(() => void ws.close({ code: 1011 }), 100);
    });
    await openMixer(page, "engineer", { engineer: true });
    const listen = listenButton(page);
    await listen.click();
    await expect.poll(opened).toBeGreaterThanOrEqual(2);
    await listen.click();
    await expect(listen).toHaveText("🔊 Listen");
    const before = opened();
    await page.waitForTimeout(2_500);
    expect(opened(), "no new connection").toBe(before);
    expect(await player(page)).toBeNull();
  });

  test("a login that is over ends it for good", async ({ page }) => {
    let socket: WebSocketRoute | null = null;
    const opened = await through(page, (ws) => {
      socket = ws;
      ws.connectToServer();
    });
    await openMixer(page, "engineer", { engineer: true });
    await listenButton(page).click();
    await expect(listenButton(page)).toHaveClass(/listening/);
    await (socket as WebSocketRoute | null)!.close({ code: 4004, reason: "signed out" });
    await expect(listenButton(page)).toHaveText("🔊 Listen");
    await page.waitForTimeout(2_500);
    expect(opened()).toBe(1);
  });

  test("while somebody hears another member's mix there is no source, and a press asks again", async ({
    page,
    baseURL,
  }) => {
    const other = await login("engineer", true);
    const ws = new NodeWebSocket(`${wsBase(baseURL)}/ws/audio`, { headers: { Cookie: other.cookie } });
    try {
      expect(await listenTo(ws, "member9")).toBe("listening");
      await openMixer(page, "engineer", { engineer: true, path: "member8" });
      const listen = listenButton(page);
      await listen.click();
      await expect(listen).toHaveText("🔊 No Source");
      await expect(listen).toHaveClass(/no-source/);
      // The word of every second does not change it.
      await page.waitForTimeout(2_500);
      await expect(listen).toHaveText("🔊 No Source");
      // The place is free as soon as the other one is gone.
      ws.close();
      await expect(async () => {
        await listen.click();
        await expect(listen).toHaveClass(/listening/, { timeout: 1_500 });
      }).toPass({ timeout: 8_000 });
      await stopListening(page);
    } finally {
      ws.close();
    }
  });

  /** Listens, and then the browser stops the sound, as with a call on an iPhone: only a touch of the button may let it go on. */
  async function stopped(page: Page): Promise<Locator> {
    await page.addInitScript(ANALYSER_INIT);
    await page.addInitScript(() => {
      const resume = AudioContext.prototype.resume;
      AudioContext.prototype.resume = function (this: AudioContext) {
        const refused = (window as unknown as { __refused?: boolean }).__refused;
        return refused ? Promise.reject(new Error("not allowed")) : resume.call(this);
      };
    });
    await openMixer(page, "engineer", { engineer: true });
    const listen = listenButton(page);
    await listen.click();
    await expect(listen).toHaveClass(/listening/);
    await listen.evaluate((button) => {
      const w = window as unknown as { __refused: boolean; __live_analyser: AnalyserNode };
      w.__refused = true;
      button.addEventListener("pointerdown", () => (w.__refused = false), { capture: true });
      return (w.__live_analyser.context as AudioContext).suspend();
    });
    await expect(listen).toHaveText("🔇 Tap to Hear");
    return listen;
  }

  test("a sound that the browser stopped is told, and a press brings it back", async ({ page }) => {
    const listen = await stopped(page);
    // The player tries every second by itself, and may not.
    await page.waitForTimeout(2_500);
    await expect(listen).toHaveText("🔇 Tap to Hear");
    // The press alone, without a finger that comes down and goes up: it begins anew.
    const before = (await player(page))!.packets;
    await listen.evaluate((button: HTMLElement) => {
      Object.assign(window, { __refused: false });
      button.click();
    });
    await expect(listen).toHaveClass(/listening/);
    const now = (await player(page))!;
    expect(now.running).toBe(true);
    expect(now.packets, "a new player").toBeLessThan(before);
    await stopListening(page);
  });

  test("a touch that brings the sound back before its click does not end it", async ({ page }) => {
    const listen = await stopped(page);
    await listen.hover();
    await page.mouse.down();
    await expect(listen).toHaveClass(/listening/);
    await page.mouse.up();
    await page.waitForTimeout(1_000);
    await expect(listen).toHaveClass(/listening/);
    expect((await player(page))?.running).toBe(true);
    await stopListening(page);
  });

  test("two presses at once end it, and leave no connection", async ({ page }) => {
    const open = new Set<string>();
    let connections = 0;
    page.on("websocket", (ws) => {
      if (!ws.url().includes("/ws/audio")) return;
      const name = `${(connections += 1)}`;
      open.add(name);
      ws.on("close", () => open.delete(name));
    });
    await openMixer(page, "engineer", { engineer: true });
    const listen = listenButton(page);
    await listen.evaluate((button: HTMLElement) => (button.click(), button.click()));
    await page.waitForTimeout(1_500);
    await expect(listen).toHaveText("🔊 Listen");
    expect(await player(page)).toBeNull();
    expect([...open]).toEqual([]);
    // Three begin it again, with one connection.
    await listen.evaluate((button: HTMLElement) => (button.click(), button.click(), button.click()));
    await expect(listen).toHaveClass(/listening/);
    await expect.poll(() => open.size).toBe(1);
    await stopListening(page);
    await expect.poll(() => open.size).toBe(0);
  });

  test("leaving the page ends it", async ({ page }) => {
    const sent: string[] = [];
    const opened = await through(page, (ws) => {
      const server = ws.connectToServer();
      ws.onMessage((message) => {
        sent.push(String(message));
        server.send(message);
      });
    });
    await openMixer(page, "engineer", { engineer: true });
    await listenButton(page).click();
    await expect(listenButton(page)).toHaveClass(/listening/);
    // Within the app: the page itself stays, and with it the player.
    await page.evaluate(() => Object.assign(window, { __stays: true }));
    await page.locator(".app.mixer .back-btn").click();
    await expect(listenButton(page)).toHaveCount(0);
    await expect.poll(() => player(page)).toBeNull();
    await expect.poll(() => sent.map((text) => JSON.parse(text).cmd)).toEqual(["ListenStart", "ListenStop"]);
    await page.waitForTimeout(1_500);
    expect(opened(), "not made again").toBe(1);
    // The next page begins its own.
    await page.locator('a.member-card[href="/member8"]').click();
    await expect(listenButton(page)).toHaveText("🔊 Listen");
    expect(await page.evaluate(() => "__stays" in window)).toBe(true);
    await listenButton(page).click();
    await expect(listenButton(page)).toContainText("🔊 Member8");
    await expect(listenButton(page)).toHaveClass(/listening/);
    await stopListening(page);
  });

  test("a page that was open during an update is loaded anew by a press", async ({ page }) => {
    // The limiter has another address in each version.
    await page.addInitScript(() => {
      AudioWorklet.prototype.addModule = () => Promise.reject(new Error("gone"));
    });
    await openMixer(page, "engineer", { engineer: true });
    const listen = listenButton(page);
    await listen.click();
    await expect(listen).toHaveText("🔇 Reload Page");
    await page.evaluate(() => Object.assign(window, { __old: true }));
    await listen.click();
    await expect.poll(() => page.evaluate(() => "__old" in window).catch(() => true)).toBe(false);
    await expect(listen).toHaveText("🔊 Listen");
  });
});
