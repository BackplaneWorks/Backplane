import { afterEach, beforeEach, expect, jest, setSystemTime, test } from "bun:test";
import { HubClient } from "../src/ws";

/** A hub on a made-up clock: `up` says whether it takes connections. */
let up = true;
let revoked = false;
let hangs = false;
/** The line's round trip; 0: it carries nothing any more. */
let trip = 20;
let t = 0;
let dials: number[] = [];
let sockets: Line[] = [];

class Line extends EventTarget {
  static readonly OPEN = 1;
  readyState = 0;
  binaryType = "";
  dead = false;
  constructor(public url: string) {
    super();
    dials.push(t);
    sockets.push(this);
    if (hangs) return;
    setTimeout(() => { if (up) { this.readyState = 1; this.say({ t: "hello" }); } else this.fall(1006); }, 10);
  }
  say(frame: object): void { if (!this.dead && this.readyState === 1) this.dispatchEvent(new MessageEvent("message", { data: JSON.stringify(frame) })); }
  send(text: string): void { const id = JSON.parse(text).id as number; setTimeout(() => this.say({ t: "reply", id, ok: true, result: {} }), trip); }
  fall(code: number): void { this.readyState = 3; this.dispatchEvent(Object.assign(new Event("close"), { code })); }
  close(): void { /* its close event comes late or never */ }
}

const saved: Record<string, unknown> = {};
const clock = performance.now;
const random = Math.random;
let doc: EventTarget & { hidden: boolean };
let win: EventTarget & { setTimeout: (f: () => void, ms: number) => Timer };
let went: string[] = [];
let hub: HubClient;

const STEP = 50;
async function wait(ms: number, each?: () => void): Promise<void> {
  for (let i = 0; i < ms / STEP; i++) {
    setSystemTime(new Date((t += STEP)));
    jest.advanceTimersByTime(STEP);
    each?.();
    for (let k = 0; k < 8; k++) await Promise.resolve();
  }
}
/** The hub goes for `ms`, then takes connections again; how long after that the page is connected. */
async function away(ms: number): Promise<number> {
  up = false;
  sockets.at(-1)!.fall(1006);
  dials = [];
  await wait(ms);
  up = true;
  const back = t;
  while (hub.getState() !== "connected" && t - back < 60_000) await wait(STEP);
  return t - back;
}
/** The computer sleeps: the clock goes on, nothing else does. */
function sleep(ms: number): void { setSystemTime(new Date((t += ms))); }
function look(): void { doc.dispatchEvent(new Event("visibilitychange")); }

beforeEach(async () => {
  jest.useFakeTimers();
  setSystemTime(new Date((t = 1_800_000_000_000)));
  performance.now = () => t;
  up = true; revoked = false; hangs = false; trip = 20; dials = []; sockets = []; went = [];
  win = Object.assign(new EventTarget(), {
    location: { protocol: "https:", host: "hub.test", replace: (to: string) => { went.push(to); } },
    setTimeout: (f: () => void, ms: number) => setTimeout(f, ms), clearTimeout: (id: Timer) => clearTimeout(id), setInterval: (f: () => void, ms: number) => setInterval(f, ms),
  });
  doc = Object.assign(new EventTarget(), { hidden: false });
  const page = async () => {
    if (revoked) return { ok: false, status: 401, text: async () => "" };
    if (!up) throw new Error("refused");
    return { ok: true, status: 200, text: async () => "" };
  };
  const fakes: Record<string, unknown> = { window: win, document: doc, WebSocket: Line, fetch: page };
  for (const k in fakes) { saved[k] = (globalThis as Record<string, unknown>)[k]; (globalThis as Record<string, unknown>)[k] = fakes[k]; }
  hub = new HubClient();
  hub.connect();
  await wait(15_000);
  expect(hub.getState()).toBe("connected");
});
afterEach(() => {
  hub.disconnect();
  for (const k in saved) (globalThis as Record<string, unknown>)[k] = saved[k];
  performance.now = clock;
  Math.random = random;
  setSystemTime();
  jest.useRealTimers();
});

for (const [name, r] of [["shortest", 0], ["middle", 0.5], ["longest", 0.999]] as const) {
  test(`a hub that is back after 3 s or 9 s is found within about a second (${name} waits)`, async () => {
    Math.random = () => r;
    expect(await away(3_000)).toBeLessThanOrEqual(1_150);
    await wait(15_000);
    expect(await away(9_000)).toBeLessThanOrEqual(1_150);
  });
}

test("after a minute the attempts are up to 8 s apart, as before", async () => {
  Math.random = () => 0.999;
  expect(await away(70_000)).toBeLessThanOrEqual(8_100);
  await wait(15_000);
  up = false;
  sockets.at(-1)!.fall(1006);
  const lost = t;
  dials = [];
  await wait(300_000);
  const gaps = dials.map((d, i) => d - (dials[i - 1] ?? lost));
  expect(Math.max(...gaps.filter((_, i) => dials[i] - lost < 60_000))).toBeLessThanOrEqual(1_150);
  expect(gaps.at(-1)).toBeGreaterThan(7_000);
  expect(Math.max(...gaps)).toBeLessThanOrEqual(8_150);
});

test("the waits differ from page to page", async () => {
  const at = new Set<number>();
  for (const r of [0, 0.5, 0.999]) {
    Math.random = () => r;
    up = false;
    sockets.at(-1)!.fall(1006);
    dials = [];
    await wait(4_000);
    at.add(dials[2] - dials[1]);
    up = true;
    await wait(20_000);
  }
  expect(at.size).toBe(3);
});

test("a hub that says hello and falls at once is not dialled every second for ever", async () => {
  sockets.at(-1)!.fall(1006);
  let hello = 0;
  const crash = (): void => { const s = sockets.at(-1)!; if (s.readyState === 1 && (hello += STEP) >= 300) { hello = 0; s.fall(1006); } };
  await wait(120_000, crash);
  dials = [];
  await wait(480_000, crash);
  expect(dials.length).toBeGreaterThan(50);
  expect(dials.length).toBeLessThan(100);
  // it holds at last: the next loss is a new one
  await wait(20_000);
  expect(hub.getState()).toBe("connected");
  expect(await away(9_000)).toBeLessThanOrEqual(1_150);
});

test("after a sleep a dead line is replaced after 1.5 s", async () => {
  await hub_ask();
  sleep(40_000);
  sockets[0].dead = true;
  look();
  const woke = t;
  while (dials.length < 2 && t - woke < 20_000) await wait(STEP);
  expect(t - woke).toBeLessThanOrEqual(2_200);
  await wait(100);
  expect(hub.getState()).toBe("connected");
});

test("a slow line is not dropped after a sleep, on either event", async () => {
  trip = 1_000;
  await hub_ask();
  for (const event of [look, () => win.dispatchEvent(new Event("online"))]) {
    // the first answer after waking takes three times as long
    trip = 3_000;
    sleep(40_000);
    event();
    await wait(6_000);
    expect(sockets).toHaveLength(1);
  }
});

test("a line on which nothing was answered yet, and one slower than 1.25 s, get the 5 s", async () => {
  for (const known of [false, true]) {
    if (known) { trip = 2_000; await hub_ask(); trip = 4_500; } else trip = 4_500;
    sleep(40_000);
    look();
    await wait(6_000);
    expect(sockets).toHaveLength(1);
  }
});

test("a page that was busy after a sleep takes the answer that lies there before it judges the line", async () => {
  await hub_ask();
  sleep(40_000);
  const line = sockets[0];
  line.send = () => {};
  look();
  // busy for 2.5 s: every timer is due when it is free again, and comes before the hub's answer
  setSystemTime(new Date((t += 2_500)));
  const later: Array<() => void> = [];
  const real = win.setTimeout;
  win.setTimeout = (f, ms) => { later.push(() => real(f, ms)); return 0 as unknown as Timer; }; // set now, it counts from now
  jest.advanceTimersByTime(2_500);
  win.setTimeout = real;
  for (const start of later) start();
  line.say({ t: "reply", id: 0, ok: true, result: {} });
  await wait(6_000);
  expect(sockets).toHaveLength(1);
});

test("the regular look at a silent line still waits 5 s", async () => {
  await hub_ask();
  trip = 4_000;
  await wait(60_000);
  expect(sockets).toHaveLength(1);
});

test("a refused sign-in ends the attempts, by the close code and by the page", async () => {
  revoked = true;
  sockets.at(-1)!.fall(1006);
  dials = [];
  await wait(30_000);
  expect([hub.getState(), went.length, dials.length]).toEqual(["revoked", 1, 0]);
  revoked = false;
  hub.connect();
  await wait(1_000);
  dials = [];
  sockets.at(-1)!.fall(4401);
  await wait(30_000);
  expect([hub.getState(), went.length, dials.length]).toEqual(["revoked", 2, 0]);
});

test("what the hub said about its restart stays until the next hello", async () => {
  sockets.at(-1)!.say({ t: "hub.restarting", reason: "restart", text: "Restarting" });
  up = false;
  sockets.at(-1)!.fall(1006);
  await wait(9_000);
  expect(hub.restarting?.text).toBe("Restarting");
  expect(hub.getState()).toBe("reconnecting");
  up = true;
  await wait(8_000);
  expect(hub.restarting).toBeNull();
});

test("an attempt that hangs is replaced by the regular look, as before", async () => {
  hangs = true;
  sockets.at(-1)!.fall(1006);
  dials = [];
  await wait(30_000);
  expect(dials).toHaveLength(1);
  hangs = false;
  const from = t;
  while (hub.getState() !== "connected" && t - from < 60_000) await wait(STEP);
  expect(t - from).toBeLessThanOrEqual(20_000);
});

async function hub_ask(): Promise<void> {
  const answer = hub.rpc("focus.get");
  await wait(trip + STEP);
  await answer;
}
