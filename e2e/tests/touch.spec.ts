import type { CDPSession, Locator } from "@playwright/test";
import { test, expect, Page } from "./support/fixtures";
import { MixerSocket } from "./support/mixer-socket";
import { menu, openMixer, strip, tab } from "./support/session";

// What a finger does to a fader, a pan and a slider, and what it must not do
// (#190). Runs in the `phone` project (playwright.config.ts), on member3's
// page: every test starts from the values below and puts back what it found.

const LEVEL = { mic2: -30, mic3: -20 };
/** Longer than the 150 ms after which a control takes a finger. */
const HELD_MS = 300;

type Point = { x: number; y: number };

/** The fingers on the glass, by number. */
class Fingers {
  private readonly down = new Map<number, Point>();

  private constructor(private readonly cdp: CDPSession) {}

  static async on(page: Page): Promise<Fingers> {
    return new Fingers(await page.context().newCDPSession(page));
  }

  /** Finger `id` goes down at `p`, or moves there. */
  async to(id: number, p: Point): Promise<void> {
    const type = this.down.has(id) ? "touchMove" : "touchStart";
    this.down.set(id, p);
    await this.send(type);
  }

  async up(id: number): Promise<void> {
    this.down.delete(id);
    // Chrome lifts the finger that is missing from the list.
    await this.send(this.down.size > 0 ? "touchMove" : "touchEnd");
  }

  /** The browser takes all fingers for a gesture of its own. */
  async taken(): Promise<void> {
    this.down.clear();
    await this.send("touchCancel");
  }

  private async send(type: "touchStart" | "touchMove" | "touchEnd" | "touchCancel"): Promise<void> {
    const touchPoints = Array.from(this.down, ([id, { x, y }]) => ({ id, x, y }));
    await this.cdp.send("Input.dispatchTouchEvent", { type, touchPoints });
  }
}

const fader = (page: Page, id: string) => strip(page, id).locator(".fader-track");

async function centre(at: Locator): Promise<Point & { width: number }> {
  const box = await at.boundingBox();
  if (!box) throw new Error("the control is not laid out");
  return { x: box.x + box.width / 2, y: box.y + box.height / 2, width: box.width };
}

const right = <P extends Point>(p: P, dx: number): P => ({ ...p, x: p.x + dx });

/** The level a strip shows (dB). */
async function level(page: Page, id: string): Promise<number> {
  return parseFloat((await strip(page, id).locator(".db-display").textContent()) ?? "");
}

/** How far (dB) a finger's way of `dx` px takes a fader `width` px long. */
const way = (dx: number, width: number) => (dx / width) * 72;

/** The fader `id` went `db` from where the test put it, within a dB: it stops at whole ones. */
async function wentBy(page: Page, id: keyof typeof LEVEL, db: number): Promise<void> {
  await expect.poll(async () => Math.abs((await level(page, id)) - LEVEL[id] - db)).toBeLessThanOrEqual(1);
}

test.describe("Fingers (#190)", () => {
  let desk: MixerSocket;
  let found: { id: string; level_db: number; pan: number }[];

  test.beforeEach(async ({ page, baseURL }) => {
    const auth = await openMixer(page, "member3");
    desk = await MixerSocket.open(baseURL, "member3", auth.cookie);
    found = (await desk.channels()).filter((c) => c.id in LEVEL);
    for (const [id, level_db] of Object.entries(LEVEL)) {
      desk.send({ cmd: "SetLevel", id, level_db });
      desk.send({ cmd: "SetPan", id, pan: 0.5 });
    }
    await desk.applied();
    await tab(page, "Mics");
    for (const [id, db] of Object.entries(LEVEL)) await expect.poll(() => level(page, id)).toBe(db);
  });

  test.afterEach(async () => {
    for (const { id, level_db, pan } of found) {
      desk.send({ cmd: "SetLevel", id, level_db });
      desk.send({ cmd: "SetPan", id, pan });
    }
    await desk.applied();
    await desk.close();
  });

  test("two fingers move two faders, each its own, also after one is lifted", async ({ page }) => {
    const fingers = await Fingers.on(page);
    const [a, b] = [await centre(fader(page, "mic2")), right(await centre(fader(page, "mic3")), 60)];
    await fingers.to(1, a);
    await fingers.to(2, b);
    await page.waitForTimeout(HELD_MS);
    for (let dx = 5; dx <= 30; dx += 5) await fingers.to(2, right(b, dx));
    await wentBy(page, "mic3", way(30, b.width));
    expect(await level(page, "mic2")).toBe(LEVEL.mic2);

    const before = await level(page, "mic3");
    await fingers.up(1);
    await fingers.to(2, right(b, 32));
    await page.waitForTimeout(100);
    expect(Math.abs((await level(page, "mic3")) - before), "no jump by the way between the fingers").toBeLessThan(2);
    await expect(fader(page, "mic3")).toHaveClass(/\bactive\b/);
    await fingers.up(2);
    await expect(fader(page, "mic3")).not.toHaveClass(/\bactive\b/);
    expect(await level(page, "mic2")).toBe(LEVEL.mic2);
  });

  /**
   * How far two fingers that go apart enlarge the page, `held` ms after they
   * came down; the first one is already on its way by `first` when the second comes.
   */
  async function pinched(page: Page, a: Point, b: Point, held = 0, first: Point = { x: 0, y: 0 }): Promise<number> {
    const fingers = await Fingers.on(page);
    await fingers.to(1, a);
    for (let i = 1; i <= 5 && (first.x || first.y); i++) {
      await fingers.to(1, { x: a.x + (first.x * i) / 5, y: a.y + (first.y * i) / 5 });
      await page.waitForTimeout(16);
    }
    if (first.y) {
      const scrolled = () => page.locator(".channels-scroll").evaluate((el) => el.scrollTop);
      await expect.poll(scrolled, "the first finger scrolls").toBeGreaterThan(0);
    }
    a = { x: a.x + first.x, y: a.y + first.y };
    await fingers.to(2, b);
    await page.waitForTimeout(held);
    for (let d = 6; d <= 60; d += 6) {
      await fingers.to(1, { x: a.x - d, y: a.y - d });
      await fingers.to(2, { x: b.x + d, y: b.y + d });
      await page.waitForTimeout(16);
    }
    await fingers.up(1);
    await fingers.up(2);
    await page.waitForTimeout(200);
    return page.evaluate(() => {
      const { scale } = window.visualViewport!;
      return Math.round(scale * 100) / 100;
    });
  }

  // A phone may overrule the page's `user-scalable=no` (iOS always, Android
  // with "force enable zoom"), and then its `touch-action` too.
  for (const [name, style] of [
    ["the page's own style", ""],
    ["a style the browser overrules", "* { touch-action: auto !important }"],
  ] as const) {
    test(`two fingers do not zoom the page: ${name}`, async ({ page }) => {
      await page.evaluate(() =>
        document
          .querySelector('meta[name="viewport"]')!
          .setAttribute("content", "width=device-width, initial-scale=1, maximum-scale=5, user-scalable=yes"),
      );
      if (style) await page.addStyleTag({ content: style });
      const [a, b] = [await centre(fader(page, "mic2")), await centre(fader(page, "mic3"))];
      const beside = (await fader(page, "mic3").evaluate((el) => {
        const strip = el.closest(".channel")!.getBoundingClientRect();
        return { x: strip.x + 30, y: strip.y + 12 };
      })) as Point;
      expect.soft(await pinched(page, a, b), "on two faders, at once").toBe(1);
      expect.soft(await pinched(page, a, b, HELD_MS), "on two held faders").toBe(1);
      expect.soft(await pinched(page, a, beside), "on a fader and beside one").toBe(1);
      expect.soft(await pinched(page, a, b, 0, { x: -40, y: 0 }), "the first one moves its fader already").toBe(1);
      expect.soft(await pinched(page, a, b, 0, { x: 0, y: -40 }), "the first one scrolls already").toBe(1);
    });
  }

  test("a second finger on the same fader does nothing", async ({ page }) => {
    const fingers = await Fingers.on(page);
    const at = await centre(fader(page, "mic3"));
    await fingers.to(1, at);
    await page.waitForTimeout(HELD_MS);
    await fingers.to(2, right(at, 40));
    await page.waitForTimeout(HELD_MS);
    expect(await level(page, "mic3"), "no way home to 0 dB").toBe(LEVEL.mic3);
    // It may go again: the first one still holds the fader.
    await fingers.up(2);
    await fingers.to(1, right(at, 20));
    await wentBy(page, "mic3", way(20, at.width));
    await fingers.up(1);
  });

  test("two swipes over a fader are no double tap", async ({ page }) => {
    const fingers = await Fingers.on(page);
    const at = await centre(fader(page, "mic3"));
    // Down the page, which stands at its top already: the fader stays under the finger. All in
    // one go, so that the second swipe starts within the 500 ms of a double tap.
    const swipe = () => [
      fingers.to(1, at),
      ...[20, 40, 60].map((dy) => fingers.to(1, { x: at.x, y: at.y + dy })),
      fingers.up(1),
    ];
    await page.evaluate(() => {
      const w = window as unknown as { __starts: number[] };
      w.__starts = [];
      document.addEventListener("touchstart", (e) => w.__starts.push(e.timeStamp), true);
    });
    await Promise.all([...swipe(), ...swipe()]);
    const [first, second] = await page.evaluate(() => (window as unknown as { __starts: number[] }).__starts);
    expect(second - first, "soon enough for a double tap").toBeLessThan(500);
    await page.waitForTimeout(HELD_MS);
    expect(await level(page, "mic3")).toBe(LEVEL.mic3);
  });

  test("a double tap takes the fader to 0 dB, a tap and a hold take it nowhere", async ({ page }) => {
    const fingers = await Fingers.on(page);
    const at = await centre(fader(page, "mic3"));
    await fingers.to(1, right(at, -80));
    await page.waitForTimeout(HELD_MS);
    await fingers.up(1);
    await page.waitForTimeout(600);
    expect(await level(page, "mic3")).toBe(LEVEL.mic3);
    for (let tap = 0; tap < 2; tap++) {
      await fingers.to(1, at);
      await fingers.up(1);
      await page.waitForTimeout(100);
    }
    await expect(fader(page, "mic3")).toHaveClass(/animating/);
    await expect.poll(() => level(page, "mic3"), { timeout: 5_000 }).toBe(0);
  });

  test("a nudge and a quick second one are no double tap", async ({ page }) => {
    const fingers = await Fingers.on(page);
    const at = await centre(fader(page, "mic3"));
    await fingers.to(1, at);
    await expect(fader(page, "mic3")).toHaveClass(/\bactive\b/);
    // Chrome tells the page of no move under 15 px; from 30 px on it would be no tap anyway.
    await Promise.all([fingers.to(1, right(at, 22)), fingers.up(1), fingers.to(1, right(at, 22))]);
    await page.waitForTimeout(HELD_MS);
    await expect(fader(page, "mic3")).not.toHaveClass(/animating/);
    await fingers.up(1);
    await wentBy(page, "mic3", way(22, at.width));
  });

  /** `mic3` goes with a tab, comes back, and takes what the server tells again. */
  async function awayAndBack(page: Page, meanwhile: () => Promise<void>): Promise<void> {
    // Not a tap: a finger may be down.
    const open = (label: string) =>
      page.locator(".category-tab", { hasText: label }).evaluate((el) => (el as HTMLElement).click());
    await open("Stems");
    await expect(strip(page, "mic3")).toHaveCount(0);
    await meanwhile();
    await open("Mics");
    await expect(fader(page, "mic3")).not.toHaveClass(/animating|active/);
    // After the guard of a release.
    await page.waitForTimeout(1_000);
    desk.send({ cmd: "SetLevel", id: "mic3", level_db: LEVEL.mic3 });
    await expect.poll(() => level(page, "mic3")).toBe(LEVEL.mic3);
  }

  test("a tab opened while a fader or a pan goes home leaves the page alive", async ({ page }) => {
    await fader(page, "mic3").dblclick();
    await expect(fader(page, "mic3")).toHaveClass(/animating/);
    await awayAndBack(page, () => page.waitForTimeout(HELD_MS));
    desk.send({ cmd: "SetPan", id: "mic3", pan: 0 });
    const pan = strip(page, "mic3").locator(".pan-slider");
    await expect(pan).toHaveValue("0");
    await pan.dispatchEvent("dblclick");
    await expect(pan).toHaveClass(/animating/);
    await awayAndBack(page, () => page.waitForTimeout(HELD_MS));
  });

  test("a tab opened while a finger holds a fader lets it go", async ({ page }) => {
    const fingers = await Fingers.on(page);
    const at = await centre(fader(page, "mic3"));
    await fingers.to(1, at);
    await page.waitForTimeout(HELD_MS);
    await fingers.to(1, right(at, 5));
    // The finger stays: its events go to an element that is no more, and Leptos
    // has dropped the closures it would call (a page error, without harm).
    await awayAndBack(page, () => page.waitForTimeout(HELD_MS));
  });

  test("what the server tells does not move a fader under a finger", async ({ page }) => {
    const fingers = await Fingers.on(page);
    const at = await centre(fader(page, "mic3"));
    await fingers.to(1, at);
    await page.waitForTimeout(HELD_MS);
    desk.send({ cmd: "SetLevel", id: "mic3", level_db: 6 });
    desk.send({ cmd: "SetLevel", id: "mic2", level_db: -10 });
    // The other fader shows that both have arrived.
    await expect.poll(() => level(page, "mic2")).toBe(-10);
    expect(await level(page, "mic3")).toBe(LEVEL.mic3);
    await fingers.to(1, right(at, 20));
    await wentBy(page, "mic3", way(20, at.width));
    await fingers.up(1);
  });

  test("a pan moved meanwhile does not open a held fader to the server", async ({ page }) => {
    const fingers = await Fingers.on(page);
    const at = await centre(fader(page, "mic3"));
    const pan = await centre(strip(page, "mic3").locator(".pan-slider"));
    await fingers.to(1, at);
    await fingers.to(2, pan);
    await page.waitForTimeout(HELD_MS);
    await fingers.to(2, right(pan, pan.width / 5));
    await fingers.up(2);
    // Longer than the guard after a release.
    await page.waitForTimeout(1_000);
    desk.send({ cmd: "SetLevel", id: "mic3", level_db: 6 });
    desk.send({ cmd: "SetLevel", id: "mic2", level_db: -10 });
    await expect.poll(() => level(page, "mic2")).toBe(-10);
    await fingers.up(1);
    await page.waitForTimeout(100);
    expect(await level(page, "mic3")).toBe(LEVEL.mic3);
  });

  test("a pan goes with its own finger, and not after the browser took it", async ({ page }) => {
    const fingers = await Fingers.on(page);
    const pan = strip(page, "mic3").locator(".pan-slider");
    const value = async () => Number(await pan.inputValue());
    const [a, b] = [await centre(fader(page, "mic2")), await centre(pan)];
    await fingers.to(1, a);
    await fingers.to(2, b);
    await page.waitForTimeout(HELD_MS);
    await fingers.to(2, right(b, b.width / 10));
    await expect.poll(value).toBeGreaterThanOrEqual(59);
    expect(await value()).toBeLessThanOrEqual(60);
    await fingers.up(1);
    await fingers.to(2, right(b, b.width / 5));
    await page.waitForTimeout(100);
    expect(await value()).toBeGreaterThanOrEqual(69);
    expect(await value()).toBeLessThanOrEqual(70);
    await fingers.up(2);

    await page.waitForTimeout(600);
    await fingers.to(1, b);
    await fingers.taken();
    await page.waitForTimeout(HELD_MS);
    await expect(pan, "nobody holds it").not.toHaveClass(/\bactive\b/);
  });

  test("an EQ slider and the limiter go with their own finger", async ({ page }) => {
    const fingers = await Fingers.on(page);
    await tab(page, "Main");
    await menu(strip(page, "mic3"), "EQ");
    const eq = page.locator(".eq-modal");
    const gain = eq.locator(".eq-slider-gain").first();
    const thumb = (at: Locator, of: string) =>
      at.locator(of).evaluate((el) => parseFloat((el as HTMLElement).style.left));
    const middle = await centre(gain);
    const started = await thumb(gain, ".eq-slider-thumb");
    await fingers.to(1, await centre(eq.locator(".eq-title")));
    await fingers.to(2, middle);
    await fingers.taken();
    await page.waitForTimeout(HELD_MS);
    await expect(gain, "nobody holds it").not.toHaveClass(/\bactive\b/);
    expect(await thumb(gain, ".eq-slider-thumb")).toBe(started);
    // Held, it goes with the second finger; nothing is sent when it is back where it was.
    await fingers.to(1, await centre(eq.locator(".eq-title")));
    await fingers.to(2, middle);
    await page.waitForTimeout(HELD_MS);
    await fingers.to(2, right(middle, middle.width / 10));
    await expect.poll(() => thumb(gain, ".eq-slider-thumb")).toBeCloseTo(started + 10, 0);
    await fingers.up(1);
    await fingers.to(2, middle);
    await expect.poll(() => thumb(gain, ".eq-slider-thumb")).toBeCloseTo(started, 0);
    await fingers.up(2);
    await page.locator(".eq-close-btn").click();

    await page.getByTestId("global-volume-fader").locator(".limiter-btn-small").click();
    const track = page.locator(".limiter-slider-track");
    const at = await centre(track);
    const before = await thumb(track, ".limiter-slider-thumb");
    await fingers.to(1, right(at, -40));
    await page.waitForTimeout(HELD_MS);
    await fingers.to(2, right(at, 40));
    await fingers.to(2, right(at, 60));
    await page.waitForTimeout(HELD_MS);
    expect(await thumb(track, ".limiter-slider-thumb"), "the second finger").toBe(before);
    await fingers.taken();
    await expect(track, "nobody holds it").not.toHaveClass(/\bactive\b/);
  });
});
