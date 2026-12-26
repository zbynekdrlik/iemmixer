import NodeWebSocket from "ws";
import { test, expect } from "./support/fixtures";
import { login } from "./support/session";
import { wsBase } from "./support/wire";

// A client that is gone but whose connection the server never saw close
// (#10, live run 3): on the band's public path the runner lost its sockets
// and the server logged no end of their sessions; the lost listen sessions
// streamed on for at least a minute and a half (a listen tap held), and a
// lost mixer session would keep its mix's solo from clearing. The server
// pings every mixer and listen socket and ends a session that sent it
// nothing, not even a pong, for its silence limit, with its own close code.
// Every browser answers a ping by itself, and so does Node's `ws` unless
// told not to (`autoPong: false`): the sockets below that answer stay open.

/** The close code the server ends a silent client's socket with (`ws_alive::CLOSE_SILENT`). */
const CLOSE_SILENT = 4002;
/** The mixer socket's ping period (listen: a second) and the silence limit of both (`ws_alive::PING_EVERY`, `SILENT_FOR`). */
const PING_EVERY_MS = 10_000;
const SILENT_FOR_MS = 30_000;

/** A runner socket that records its pings, its sound and when and how it opened and closed. */
type Held = {
  ws: NodeWebSocket;
  opened: Promise<void>;
  openedAt: number | null;
  closedAt: number | null;
  code: number | null;
  pings: number;
  /** When each Opus packet came. */
  packets: number[];
};

function held(url: string, cookie: string, answer: boolean): Held {
  const ws = new NodeWebSocket(url, { autoPong: answer, headers: { Cookie: cookie } });
  const h: Held = { ws, opened: Promise.resolve(), openedAt: null, closedAt: null, code: null, pings: 0, packets: [] };
  h.opened = new Promise<void>((resolve, reject) => {
    const timer = setTimeout(() => reject(new Error("a socket did not open within 5 s")), 5_000);
    ws.once("open", () => {
      clearTimeout(timer);
      h.openedAt = Date.now();
      resolve();
    });
    ws.on("error", () => {
      clearTimeout(timer);
      reject(new Error("a socket failed"));
    });
  });
  ws.on("ping", () => {
    h.pings += 1;
  });
  ws.on("message", (_data, isBinary: boolean) => {
    if (isBinary) h.packets.push(Date.now());
  });
  ws.on("close", (code: number) => {
    h.closedAt = Date.now();
    h.code = code;
  });
  return h;
}

test.describe("A client that answers nothing (#10)", () => {
  test("the server ends a mixer and a listen session that answer no ping within 45 s, and keeps those that answer", async ({
    page,
    baseURL,
  }) => {
    test.setTimeout(120_000);
    await page.goto("/");
    const member = await login("member2");
    const engineer = await login("engineer", true);
    const base = wsBase(baseURL);
    const mixer = `${base}/ws/member2?proto=3`;
    const audio = `${base}/ws/audio`;
    const silent = [held(mixer, member.cookie, false), held(audio, engineer.cookie, false)];
    const answering = [held(mixer, member.cookie, true), held(audio, engineer.cookie, true)];
    try {
      await Promise.all([...silent, ...answering].map((h) => h.opened));
      // Both hear the same mix, one place of the two.
      for (const h of [silent[1], answering[1]]) h.ws.send(JSON.stringify({ cmd: "ListenStart", member_id: "member8" }));
      await expect
        .poll(() => silent.every((h) => h.closedAt !== null), { timeout: 55_000, intervals: [250] })
        .toBe(true);
      for (const [k, h] of silent.entries()) {
        const lived = (h.closedAt as number) - (h.openedAt as number);
        expect(lived, `silent socket ${k} lived ${lived} ms`).toBeGreaterThanOrEqual(25_000);
        expect(lived, `silent socket ${k} lived ${lived} ms`).toBeLessThanOrEqual(45_000);
        expect(h.pings, `silent socket ${k} was pinged`).toBeGreaterThanOrEqual(2);
        // A close the server chose, told apart from a dropped connection (1006).
        expect(h.code, `silent socket ${k}'s close code`).toBe(CLOSE_SILENT);
      }
      // Nobody says that the packets arrive, so after some seconds no more are sent: in
      // a slow tunnel they would only be heard later and later. Who answers hears all.
      const gone = silent[1];
      const heard = (gone.packets.at(-1) as number) - (gone.openedAt as number);
      expect(heard, `packets for ${heard} ms`).toBeGreaterThanOrEqual(3_000);
      expect(heard, `packets for ${heard} ms`).toBeLessThanOrEqual(10_000);
      const last = Date.now() - (answering[1].packets.at(-1) as number);
      expect(last, "the one who answers hears it still").toBeLessThan(2_000);
      expect(answering[1].packets.length).toBeGreaterThan(20 * 45);
      // The answering sockets opened with the silent ones: past the silence
      // limit plus a ping period and a margin, a session that did not count
      // their pongs would have closed them too.
      const opened = Math.max(...answering.map((h) => h.openedAt as number));
      const wait = opened + SILENT_FOR_MS + PING_EVERY_MS + 2_000 - Date.now();
      if (wait > 0) await page.waitForTimeout(wait);
      for (const [k, h] of answering.entries()) {
        expect(h.closedAt, `answering socket ${k} is still open`).toBeNull();
        expect(h.pings, `answering socket ${k} was pinged`).toBeGreaterThanOrEqual(4);
      }
    } finally {
      for (const h of [...silent, ...answering]) h.ws.close();
    }
  });
});
