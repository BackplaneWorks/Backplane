import { afterEach, beforeEach, expect, jest, setSystemTime, test } from "bun:test";
import { isTransientSendError, WebOutbox } from "../src/outbox";
import { HubClient, quickestAnswer } from "../src/ws";

class FakeSocket extends EventTarget {
  static readonly OPEN = 1;
  static all: FakeSocket[] = [];
  readyState = 1;
  binaryType = "";
  sent: string[] = [];
  constructor(public url: string) { super(); FakeSocket.all.push(this); }
  send(text: string): void { this.sent.push(text); }
  close(): void { /* a dead line: the close event does not come */ }
  hear(frame: object): void { this.dispatchEvent(new MessageEvent("message", { data: JSON.stringify(frame) })); }
}

const saved: Record<string, unknown> = {};
let win: EventTarget & Record<string, unknown>;
let doc: EventTarget & { hidden: boolean };
let hub: HubClient;
let t = 0;

/** Lets `ms` go by, the clock with it; `each` runs every second. */
async function wait(ms: number, each?: (second: number) => void): Promise<void> {
  for (let i = 1; i <= ms / 1000; i++) {
    setSystemTime(new Date((t += 1000)));
    jest.advanceTimersByTime(1000);
    each?.(i);
    for (let k = 0; k < 5; k++) await Promise.resolve();
  }
}

beforeEach(() => {
  jest.useFakeTimers();
  setSystemTime(new Date((t = 1_800_000_000_000)));
  win = Object.assign(new EventTarget(), {
    location: { protocol: "https:", host: "hub.test", replace: () => {} },
    setTimeout: (f: () => void, ms: number) => setTimeout(f, ms), clearTimeout: (id: Timer) => clearTimeout(id), setInterval: (f: () => void, ms: number) => setInterval(f, ms),
  });
  doc = Object.assign(new EventTarget(), { hidden: false });
  const fakes: Record<string, unknown> = { window: win, document: doc, WebSocket: FakeSocket, fetch: async () => new Response("ok") };
  for (const k in fakes) { saved[k] = (globalThis as Record<string, unknown>)[k]; (globalThis as Record<string, unknown>)[k] = fakes[k]; }
  FakeSocket.all = [];
  hub = new HubClient();
  hub.connect();
  FakeSocket.all[0].hear({ t: "hello" });
});
afterEach(() => {
  hub.disconnect();
  for (const k in saved) (globalThis as Record<string, unknown>)[k] = saved[k];
  setSystemTime();
  jest.useRealTimers();
});

test("a line that is heard every 15 s is left alone", async () => {
  await wait(180_000, (s) => { if (s % 15 === 0) FakeSocket.all[0].hear({ t: "hb" }); });
  expect(FakeSocket.all).toHaveLength(1);
  expect(FakeSocket.all[0].sent).toHaveLength(0);
});

test("a line that died without a close is replaced, and its open calls fail so that they can be sent again", async () => {
  let failed = "";
  await wait(28_000);
  hub.rpc("message.send", {}).catch((e) => { failed = String(e.message); });
  await wait(19_000);
  expect(failed).toBe("Connection closed");
  expect(FakeSocket.all).toHaveLength(2);
  FakeSocket.all[1].hear({ t: "hello" });
  expect(hub.getState()).toBe("connected");
  // the old socket's late close does not take the new one with it
  FakeSocket.all[0].dispatchEvent(Object.assign(new Event("close"), { code: 1006 }));
  await wait(3_000);
  expect(FakeSocket.all).toHaveLength(2);
  expect(hub.getState()).toBe("connected");
});

test("back at the page after a sleep the line is asked at once, and kept when it answers", async () => {
  setSystemTime(new Date((t += 3_600_000)));
  doc.dispatchEvent(new Event("visibilitychange"));
  expect(FakeSocket.all[0].sent).toHaveLength(1);
  FakeSocket.all[0].hear({ t: "hb" });
  await wait(10_000);
  expect(FakeSocket.all).toHaveLength(1);
});

test("a line that died while the person was away for a few seconds is found when they come back", async () => {
  await wait(5_000);
  doc.dispatchEvent(new Event("visibilitychange"));
  expect(FakeSocket.all[0].sent).toHaveLength(1);
  await wait(7_000);
  expect(FakeSocket.all).toHaveLength(2);
});

test("a line heard just now is not asked when the page is looked at again", async () => {
  await wait(1_000);
  doc.dispatchEvent(new Event("visibilitychange"));
  expect(FakeSocket.all[0].sent).toHaveLength(0);
});

test("a big scene on its way is not taken for silence", async () => {
  hub.rpc("kicad.blood.scene", {}, 120_000).catch(() => {});
  await wait(90_000);
  expect(FakeSocket.all).toHaveLength(1);
});

test("the quickest answer is kept for as long as the connection", async () => {
  const now = performance.now.bind(performance);
  let at = 0;
  performance.now = () => at;
  try {
    for (const [id, ms] of [[0, 40], [1, 6], [2, 90]]) {
      const answer = hub.rpc("focus.get");
      at += ms;
      FakeSocket.all[0].hear({ t: "reply", id: JSON.parse(FakeSocket.all[0].sent[id]).id, ok: true, result: {} });
      await answer;
      expect(quickestAnswer).toBe(id ? 6 : 40);
    }
  } finally { performance.now = now; }
  hub.disconnect();
  hub = new HubClient();
  hub.connect();
  expect(quickestAnswer).toBe(Infinity);
});

test("a refusal has the person's words and keeps its code", async () => {
  hub.words = (english) => (english === "gone" ? "weg" : english);
  const said: string[] = [];
  for (const m of ["viewer.review", "files.list"]) hub.rpc(m, {}).catch((e) => { said.push(`${e.message}|${e.code}`); });
  const ids = FakeSocket.all[0].sent.map((s) => JSON.parse(s).id as number);
  FakeSocket.all[0].hear({ t: "reply", id: ids[0], ok: false, error: "gone", errorCode: "folder-silent" });
  FakeSocket.all[0].hear({ t: "reply", id: ids[1], ok: false, error: "no such path" });
  await Promise.resolve(); await Promise.resolve();
  expect(said).toEqual(["weg|folder-silent", "no such path|undefined"]);
});

/** Sends `text` as the app's outbox does; the line lives, and the hub answers with `reply` after `after` ms. */
async function sentAndAnswered(text: string, after: number, reply: object): Promise<{ outbox: WebOutbox; errors: string[] }> {
  const outbox = new WebOutbox(), errors: string[] = [], socket = FakeSocket.all[0];
  outbox.push({ thread: "t1", text, clientId: "c1", at: 1 });
  outbox.markInFlight("c1");
  hub.rpc("message.send", { thread: "t1", text, clientId: "c1" }).then(() => outbox.ack("c1"), (e) => {
    errors.push(String(e.message));
    if (isTransientSendError(e)) outbox.clearInFlight("c1");
    else outbox.fail("c1", e.message);
  });
  const { id } = JSON.parse(socket.sent[0]) as { id: number };
  await wait(after, (s) => { if (s % 15 === 0) socket.hear({ t: "hb" }); });
  expect(outbox.bubbleEntries("t1", true, [])[0]).toMatchObject({ localState: "sending", text });
  for (let i = 0; i < 2; i++) socket.hear({ t: "reply", id, ...reply });
  await wait(1000);
  return { outbox, errors };
}

test("a message the hub refuses after 45 s says so once, in the hub's words, and keeps its text", async () => {
  const { outbox, errors } = await sentAndAnswered("look at the regulator", 45_000, { ok: false, error: "The agent could not start: no space left." });
  expect(errors).toEqual(["The agent could not start: no space left."]);
  expect(outbox.bubbleEntries("t1", true, [])[0]).toMatchObject({ localState: "failed", localWhy: errors[0], text: "look at the regulator" });
  expect(outbox.next()).toBeNull(); // it is not sent again unless the person says so
});

test("a message the hub takes after 45 s is sent", async () => {
  const { outbox, errors } = await sentAndAnswered("look at the regulator", 45_000, { ok: true, result: {} });
  expect(errors).toEqual([]);
  expect(outbox.all()).toHaveLength(0);
});

test("a message without any answer waits again after five minutes, another request fails after 20 s", async () => {
  const outcome: Record<string, string> = {};
  for (const m of ["message.send", "ping"] as const) hub.rpc(m as "message.send", {}).catch((e) => { outcome[m] = e.message; });
  const hb = (s: number): void => { if (s % 15 === 0) FakeSocket.all[0].hear({ t: "hb" }); };
  await wait(21_000, hb);
  expect(outcome).toEqual({ ping: "RPC timeout: ping" });
  await wait(280_000, hb);
  expect(outcome["message.send"]).toBe("RPC timeout: message.send");
});
