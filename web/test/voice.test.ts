import { afterEach, beforeEach, expect, mock, test } from "bun:test";
import type { VoiceController as Controller } from "../src/voice";

// The catalogs come from the build (build.ts); without them the English in the code is what is said.
mock.module("virtual:i18n", () => ({ default: { en: {} }, CATALOGS: { en: {} } }));
const { VoiceController } = await import("../src/voice");

// A microphone, a hub and its upload address in plain objects: no sound, no browser, and nothing here waits for a time.
type Reply = { ok: boolean; status: number };
const g = globalThis as unknown as Record<string, unknown>;
const kept: Record<string, unknown> = {};
let posts: { end: boolean; answer: (r: Reply | null) => void }[];
let rpcs: string[], errors: string[], recording: boolean, live: boolean, proc: { onaudioprocess: ((ev: unknown) => void) | null };
const OK: Reply = { ok: true, status: 200 };
const refused = (status: number): Reply => ({ ok: false, status });
const settle = async () => { for (let i = 0; i < 50; i++) await Promise.resolve(); };
/** 200 ms of sound: one piece. */
const speak = () => proc.onaudioprocess!({ inputBuffer: { getChannelData: () => new Float32Array(3200).fill(0.1) } });
/** Answers the piece under way; null: the line broke. */
const answer = async (r: Reply | null) => { posts.at(-1)!.answer(r); await settle(); };

beforeEach(() => {
  posts = []; rpcs = []; errors = []; recording = live = false;
  for (const k of ["window", "fetch", "navigator"]) kept[k] = g[k];
  proc = { onaudioprocess: null };
  const node = { connect() {}, disconnect() {} };
  Object.assign(proc, node);
  class AudioContext { sampleRate = 16000; destination = node; createMediaStreamSource() { return node; } createScriptProcessor() { return proc; } async close() {} }
  g.window = { AudioContext, location: { origin: "http://hub" } };
  Object.defineProperty(globalThis, "navigator", { configurable: true, writable: true, value: { mediaDevices: { getUserMedia: async () => ({ getTracks: () => [] }) } } });
  g.fetch = (_: string, o: { headers: Record<string, string> }) => new Promise((done, fail) =>
    posts.push({ end: o.headers["X-Voice-End"] === "1", answer: (r) => (r ? done(r) : fail(new Error("line"))) }));
});
afterEach(() => { for (const k of ["window", "fetch"]) g[k] = kept[k]; Object.defineProperty(globalThis, "navigator", { configurable: true, writable: true, value: kept.navigator }); });

async function dictating(): Promise<Controller> {
  // as the hub does it: one session at a time, over when it is told to stop
  const rpc = async (m: string) => {
    rpcs.push(m);
    if (m === "voice.stop") { live = false; return {}; }
    if (live) throw new Error("already listening: stop the other dictation first");
    live = true; return { session: "key" };
  };
  const v = new VoiceController({ rpc, getState: () => "connected" } as never, {
    getThreadId: () => "t1", getDraft: () => "", getCaret: () => 0, setDraft() {}, setLevel() {},
    setRecording: (on) => { recording = on; }, showError: (m) => { errors.push(m); },
  });
  await v.start(); await settle();
  return v;
}

for (const [name, reply] of [["is refused", refused(409)], ["meets a broken line", null]] as const) {
  test(`a piece that ${name} after the stop is told once, and the hub is stopped`, async () => {
    const v = await dictating();
    speak(); speak(); await settle();
    void v.stop(); await settle();
    expect(errors).toEqual([]);
    await answer(reply);
    expect(errors).toEqual(["The end of what you said did not reach the hub."]);
    expect(posts.length).toBe(1); // no hole: what comes after it is not sent
    expect(rpcs).toEqual(["voice.start", "voice.stop"]);
  });
}
test("the last piece of all is told of too", async () => {
  const v = await dictating();
  void v.stop(); await settle();
  expect(posts.at(-1)!.end).toBe(true);
  await answer(null);
  expect(errors.length).toBe(1);
});
test("two minutes are over: said in words, the hub is stopped, and the next dictation starts", async () => {
  const v = await dictating();
  speak(); await settle(); await answer(refused(413));
  expect(errors).toEqual(["Dictation stops after 2 minutes. What you said after that was not heard."]);
  expect(recording).toBe(false);
  await v.start(); await settle();
  expect(rpcs).toEqual(["voice.start", "voice.stop", "voice.start"]);
  expect(errors.length).toBe(1);
  expect(recording).toBe(true);
});
test("all of it arrived, was thrown away by the person, or the hub ended it: nothing is said", async () => {
  let v = await dictating();
  speak(); await settle(); await answer(OK); void v.stop(); await settle(); await answer(OK);
  expect(live).toBe(false);
  v = await dictating();
  speak(); await settle(); v.cancel(); await answer(null);
  v = await dictating();
  speak(); await settle(); v.handleFrame({ ev: "view", thread: "t1", view: { on: false } }); await answer(refused(403));
  expect(errors).toEqual([]);
});
test("the connection is lost while somebody speaks: it is said, once, and the piece under way says it no second time", async () => {
  const v = await dictating();
  speak(); await settle();
  v.lineLost(); v.lineLost();
  expect([recording, errors]).toEqual([false, ["The end of what you said did not reach the hub."]]);
  await answer(null);
  expect(errors).toHaveLength(1);
});

test("the connection is lost and nobody dictates: nothing is said", async () => {
  const v = await dictating();
  v.cancel(); await settle();
  v.lineLost();
  expect(errors).toEqual([]);
});

test("dictated text stays in composer when auto-send is disabled and session ends", async () => {
  let draft = "";
  const sent: string[] = [];
  const rpc = async (m: string) => {
    rpcs.push(m);
    if (m === "message.send") sent.push(draft);
    if (m === "voice.stop") { live = false; return {}; }
    live = true; return { session: "key" };
  };
  const v = new VoiceController({ rpc, getState: () => "connected" } as never, {
    getThreadId: () => "t1",
    getDraft: () => draft,
    getCaret: () => draft.length,
    setDraft: (t) => { draft = t; },
    setLevel() {},
    setRecording: (on) => { recording = on; },
    showError: (m) => { errors.push(m); },
  });
  await v.start(); await settle();
  v.handleFrame({ ev: "edit", thread: "t1", del: 0, ins: "Review this draft." });
  v.handleFrame({ ev: "view", thread: "t1", view: { on: false, auto_send: false } });
  await settle();
  expect(draft).toBe("Review this draft.");
  expect(sent).toEqual([]);
  expect(recording).toBe(false);
});
