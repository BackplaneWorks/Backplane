import { afterEach, beforeEach, expect, jest, mock, setSystemTime, test } from "bun:test";

mock.module("virtual:i18n", () => ({ CATALOGS: { en: {} } }));
const { HubClient } = await import("../src/ws");
const { mountReviewPane } = await import("../src/viewers/panes");

// The Review page over a real HubClient, a socket that says only what a test makes it say, and a clock that runs as told.

class FakeSocket extends EventTarget {
  static readonly OPEN = 1;
  static all: FakeSocket[] = [];
  readyState = 1;
  binaryType = "";
  sent: Array<{ id: number; m: string; p: Record<string, unknown> }> = [];
  constructor(public url: string) { super(); FakeSocket.all.push(this); }
  send(text: string): void { this.sent.push(JSON.parse(text)); }
  close(): void { /* a dead line: the close event does not come */ }
  hear(frame: object): void { this.dispatchEvent(new MessageEvent("message", { data: JSON.stringify(frame) })); }
}

/** As much of an element as the page touches. */
class El extends EventTarget {
  children: El[] = [];
  parentNode: El | null = null;
  className = "";
  own = "";
  style: Record<string, string> = {};
  classList = { toggle: () => {}, add: () => {}, remove: () => {} };
  setAttribute(): void {}
  focus(): void {}
  get textContent(): string { return this.own + this.children.map((c) => c.textContent).join(" "); }
  set textContent(s: string) { this.own = s; this.children = []; }
  append(...c: Array<El | string>): void { for (const x of c) { const e = typeof x === "string" ? Object.assign(new El(), { own: x }) : x; e.parentNode = this; this.children.push(e); } }
  appendChild(c: El): El { this.append(c); return c; }
  replaceChildren(...c: El[]): void { this.own = ""; this.children = []; this.append(...c); }
  find(text: string): El | undefined { return this.own === text ? this : this.children.map((c) => c.find(text)).find(Boolean); }
}

const saved: Record<string, unknown> = {};
let hub: InstanceType<typeof HubClient>;
let now = 0;
let line: FakeSocket;

/** Lets `ms` go by, the clock with it; the hub is heard every 15 s unless `dead`. */
async function wait(ms: number, dead = false): Promise<void> {
  for (let i = 1; i <= ms / 1000; i++) {
    setSystemTime(new Date((now += 1000)));
    if (!dead && i % 15 === 0) line.hear({ t: "hb" });
    jest.advanceTimersByTime(1000);
    for (let k = 0; k < 40; k++) await Promise.resolve();
  }
}
const settle = async () => { for (let k = 0; k < 40; k++) await Promise.resolve(); };
const asked = () => line.sent.filter((f) => f.m === "review.page");
const open = (thread: string) => { const stage = new El(); return { stage, pane: mountReviewPane(stage as unknown as HTMLElement, { hub } as never, thread) }; };
const answer = (id: number, line_: string) => line.hear({ t: "reply", id, ok: true, result: { report: { line: line_ } } });

beforeEach(() => {
  jest.useFakeTimers();
  setSystemTime(new Date((now = 1_800_000_000_000)));
  const win = Object.assign(new EventTarget(), {
    location: { protocol: "https:", host: "hub.test", replace: () => {} },
    setTimeout: (f: () => void, ms: number) => setTimeout(f, ms), clearTimeout: (id: Timer) => clearTimeout(id), setInterval: (f: () => void, ms: number) => setInterval(f, ms),
  });
  const doc = Object.assign(new EventTarget(), { hidden: false, createElement: () => new El() });
  const fakes: Record<string, unknown> = { window: win, document: doc, WebSocket: FakeSocket, fetch: async () => new Response("ok") };
  for (const k in fakes) { saved[k] = (globalThis as Record<string, unknown>)[k]; (globalThis as Record<string, unknown>)[k] = fakes[k]; }
  FakeSocket.all = [];
  hub = new HubClient();
  hub.connect();
  line = FakeSocket.all[0];
  line.hear({ t: "hello" });
});
afterEach(async () => {
  hub.disconnect();
  await settle();
  for (const k in saved) (globalThis as Record<string, unknown>)[k] = saved[k];
  setSystemTime();
  jest.useRealTimers();
});

test("checks that take 60 s arrive, and the page says meanwhile that they run", async () => {
  const { stage } = open("t1");
  await wait(60_000);
  expect(stage.textContent).toContain("Running the checks…");
  answer(asked()[0].id, "2 errors");
  await settle();
  expect(stage.textContent).toContain("2 errors");
  expect(stage.textContent).not.toContain("Running the checks…");
});

test("checks that never answer end after 3 minutes", async () => {
  const { stage } = open("t1");
  await wait(179_000);
  expect(stage.textContent).toContain("Running the checks…");
  await wait(2_000);
  expect(stage.textContent).toContain("RPC timeout: review.page");
});

test("the BOM, and every other request, still ends after 20 s", async () => {
  const { stage } = open("t1");
  stage.find("BOM")!.dispatchEvent(new Event("click"));
  let other = "";
  hub.rpc("focus.get").catch((e) => { other = String(e.message); });
  await wait(19_000);
  expect(other).toBe("");
  await wait(2_000);
  expect(other).toBe("RPC timeout: focus.get");
  expect(stage.textContent).toContain("RPC timeout: review.page");
});

test("a line that closes ends the checks at once, one that died silently as soon as that is noticed", async () => {
  const { stage } = open("t1");
  await wait(5_000);
  line.dispatchEvent(Object.assign(new Event("close"), { code: 1006 }));
  await settle();
  expect(stage.textContent).toContain("Connection closed");

  await wait(3_000);
  line = FakeSocket.all[1];
  line.hear({ t: "hello" });
  const again = open("t2").stage;
  await wait(46_000, true);
  expect(again.textContent).toContain("Connection closed");
});

test("opened again while they run, the checks are asked once more when they have ended, however often the page was opened", async () => {
  open("t1").pane.destroy();
  await settle();
  open("t1").pane.destroy();
  const { stage } = open("t1");
  open("t2");
  await wait(60_000);
  expect(asked().map((f) => f.p.thread)).toEqual(["t1", "t2"]);
  answer(asked()[0].id, "old");
  await settle();
  expect(asked().map((f) => f.p.thread)).toEqual(["t1", "t2", "t1"]);
  expect(stage.textContent).not.toContain("old");
  // its own three minutes begin now
  await wait(150_000);
  answer(asked()[2].id, "new");
  await settle();
  expect(stage.textContent).toContain("new");
});
