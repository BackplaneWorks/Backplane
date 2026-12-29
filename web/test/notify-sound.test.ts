import { afterEach, beforeEach, describe, expect, test } from "bun:test";
import { clampNotifyVolume, NOTIFY_SOUND_REST_MS, NOTIFY_SOUND_WAKE_MS, NotifySoundPlayer, notifyVolumeGain } from "../src/notify-sound";

type Fn = (...a: any[]) => void;
const SOUND_MS = 80;
const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));
const REST = NOTIFY_SOUND_REST_MS + 60;

/** What a browser's context does: it only starts with a gesture, a suspend takes a moment and says "running" until then. */
class FakeContext {
  static all: FakeContext[] = [];
  static refuse = false; // wakes by a gesture alone, also after it was awake once
  static gesture = false;
  state = "suspended";
  destination = {};
  heard = 0;
  lost = 0;
  suspends = 0;
  gains: number[] = [];
  private waiting: Fn[] = [];
  constructor() { FakeContext.all.push(this); }
  private started = false;
  resume(): Promise<void> {
    if (FakeContext.gesture || (this.started && !FakeContext.refuse)) {
      this.started = true;
      return sleep(5).then(() => { this.state = "running"; for (const w of this.waiting.splice(0)) w(); });
    }
    return new Promise((r) => this.waiting.push(r));
  }
  suspend(): Promise<void> { this.suspends++; return sleep(5).then(() => { this.state = "suspended"; }); }
  decodeAudioData = async () => ({ duration: SOUND_MS / 1000 });
  createGain() {
    const g = { gain: { value: 1 }, connect: () => {} };
    return g;
  }
  createBufferSource() {
    let lastGain = 1;
    const src = { buffer: null, onended: null as Fn | null, connect: (dest?: { gain?: { value: number } }) => { if (dest?.gain) lastGain = dest.gain.value; }, start: () => {
      this.gains.push(lastGain);
      void sleep(10).then(() => { this.state === "running" ? this.heard++ : this.lost++; });
      setTimeout(() => src.onended?.(), SOUND_MS);
    } };
    return src;
  }
}

let listeners: Record<string, Set<Fn>>;
let plain: number;
let plainVolumes: number[];
const saved: Record<string, unknown> = {};
const press = () => { FakeContext.gesture = true; for (const fn of [...(listeners.pointerdown ?? [])]) fn(); FakeContext.gesture = false; };

beforeEach(() => {
  FakeContext.all = []; FakeContext.refuse = false; FakeContext.gesture = false; listeners = {}; plain = 0; plainVolumes = [];
  const g = globalThis as Record<string, unknown>;
  for (const k of ["window", "Audio", "fetch"]) saved[k] = g[k];
  g.window = {
    AudioContext: FakeContext,
    addEventListener: (k: string, fn: Fn) => (listeners[k] ??= new Set()).add(fn),
    removeEventListener: (k: string, fn: Fn) => listeners[k]?.delete(fn),
  };
  // as WebKit: only an element that was loaded in a gesture may play without one
  g.Audio = class { preload = ""; src = ""; currentTime = 0; volume = 1; ok = false; load() { this.ok ||= FakeContext.gesture; } play = async () => { if (!this.ok) throw new Error("NotAllowedError"); plain++; plainVolumes.push(this.volume); }; };
  g.fetch = async () => ({ ok: true, arrayBuffer: async () => new ArrayBuffer(1) });
});
afterEach(() => { Object.assign(globalThis, saved); });

const opened = () => { const p = new NotifySoundPlayer(); p.installUnlockListeners(); press(); return { p, ctx: FakeContext.all[0] }; };

/** Chrome and Firefox have requestIdleCallback, WebKit has not. */
const idleBrowser = (): Fn[] => {
  const idle: Fn[] = [];
  ((globalThis as Record<string, unknown>).window as Record<string, unknown>).requestIdleCallback = (fn: Fn) => { idle.push(fn); };
  return idle;
};

describe("the notification sound's audio context", () => {
  test("sleeps while nothing plays: after the first gesture and after a sound", async () => {
    const { p, ctx } = opened();
    await sleep(20);
    expect(ctx.state).toBe("running");
    await sleep(REST);
    expect(ctx.state).toBe("suspended");
    p.playTest();
    await sleep(40);
    expect([ctx.state, ctx.heard, ctx.lost]).toEqual(["running", 1, 0]);
    await sleep(SOUND_MS + REST);
    expect([ctx.state, ctx.suspends, plain, FakeContext.all.length]).toEqual(["suspended", 2, 0, 1]);
  });

  test("a sound that overlaps another keeps it awake until both have ended", async () => {
    const { p, ctx } = opened();
    await sleep(REST + 20);
    p.playTest();
    await sleep(SOUND_MS - 20);
    p.playTest();
    await sleep(SOUND_MS);
    expect([ctx.heard, ctx.lost, ctx.suspends]).toEqual([2, 0, 1]);
    await sleep(REST + 60);
    expect([ctx.state, ctx.suspends]).toEqual(["suspended", 2]);
  });

  test("a sound in the very moment it is put to sleep is heard", async () => {
    const { p, ctx } = opened();
    const suspend = ctx.suspend.bind(ctx);
    ctx.suspend = () => { const s = suspend(); if (ctx.suspends === 1) p.playTest(); return s; }; // `state` still says running
    await sleep(REST + 60);
    expect([ctx.suspends, ctx.heard, ctx.lost, plain]).toEqual([1, 1, 0, 0]);
  });

  test("a browser that will not wake it: the sound comes the plain way, and it is never put to sleep again", async () => {
    const { p, ctx } = opened();
    await sleep(REST + 20);
    FakeContext.refuse = true;
    p.playTest();
    await sleep(NOTIFY_SOUND_WAKE_MS + 40);
    expect([ctx.heard, plain]).toEqual([0, 1]);
    p.playTest(); // still no gesture: again the plain way
    await sleep(NOTIFY_SOUND_WAKE_MS + 40);
    expect([ctx.heard, plain]).toEqual([0, 2]);
    press();
    await sleep(REST + 20);
    expect([ctx.state, ctx.suspends]).toEqual(["running", 1]);
    p.playTest();
    await sleep(SOUND_MS + REST);
    expect([ctx.state, ctx.suspends, ctx.heard, ctx.lost, plain]).toEqual(["running", 1, 1, 0, 2]);
  });

  test("a sound before the first gesture waits for it, as ever, and then it sleeps", async () => {
    const p = new NotifySoundPlayer();
    p.installUnlockListeners();
    p.playTest();
    await sleep(NOTIFY_SOUND_WAKE_MS + 60);
    const ctx = FakeContext.all[0];
    expect([ctx.heard, plain]).toEqual([0, 0]);
    press();
    await sleep(40);
    expect([ctx.heard, plain]).toEqual([1, 0]);
    await sleep(SOUND_MS + REST);
    expect(ctx.state).toBe("suspended");
  });

  test("Chrome and Firefox open no context, not at the first gesture and not for a sound", async () => {
    idleBrowser();
    const { p } = opened();
    p.playTest();
    await sleep(20);
    p.playTest();
    await sleep(20);
    expect([FakeContext.all.length, plain]).toEqual([0, 2]);
  });

  test("Android keeps the context: opened when the page is idle, not inside the first gesture, and it plays the sounds", async () => {
    const idle = idleBrowser();
    const agent = Object.getOwnPropertyDescriptor(navigator, "userAgent");
    Object.defineProperty(navigator, "userAgent", { value: "Mozilla/5.0 (Linux; Android 10; K) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Mobile Safari/537.36", configurable: true });
    try {
      const { p } = opened();
      expect([idle.length, FakeContext.all.length]).toEqual([1, 0]);
      FakeContext.gesture = true;
      idle[0]();
      await sleep(20);
      p.playTest();
      await sleep(40);
      p.playTest();
      await sleep(40);
      expect([FakeContext.all.length, FakeContext.all[0].heard, plain]).toEqual([1, 2, 0]);
    } finally {
      if (agent) Object.defineProperty(navigator, "userAgent", agent); else delete (navigator as unknown as Record<string, unknown>).userAgent;
    }
  });

  test("a context that a sound from before the first gesture opened there is woken when the page is idle", async () => {
    const idle = idleBrowser();
    const p = new NotifySoundPlayer();
    p.installUnlockListeners();
    p.playTest();
    press();
    const ctx = FakeContext.all[0];
    expect([idle.length, ctx.state]).toEqual([1, "suspended"]);
    FakeContext.gesture = true; // Chrome and Firefox remember that there was one
    idle[0]();
    await sleep(40);
    expect([ctx.heard, plain, FakeContext.all.length]).toEqual([1, 0, 1]);
  });

  test("a browser there that refuses the element gets the context, and when it refuses that too, one inside the next gesture", async () => {
    idleBrowser();
    const { p } = opened();
    (globalThis as Record<string, unknown>).Audio = class { load() {} async play() { throw new Error("NotAllowedError"); } };
    (p as unknown as { spare: unknown }).spare = null;
    p.playTest();
    await sleep(NOTIFY_SOUND_WAKE_MS + 40);
    const ctx = FakeContext.all[0];
    expect([ctx.state, ctx.heard]).toEqual(["suspended", 0]);
    press();
    await sleep(20);
    expect(ctx.state).toBe("running");
    p.playTest();
    await sleep(40);
    expect(ctx.heard).toBe(1);
  });

  test("a sound that cannot be loaded still lets it sleep", async () => {
    (globalThis as Record<string, unknown>).fetch = async () => ({ ok: false });
    const { p, ctx } = opened();
    p.playTest();
    await sleep(40);
    expect(plain).toBe(1);
    await sleep(REST);
    expect(ctx.state).toBe("suspended");
  });

  test("volume scales both AudioContext GainNode and plain HTMLAudioElement and mutes cleanly at 0%", async () => {
    expect(clampNotifyVolume(-10)).toBe(0);
    expect(clampNotifyVolume(140)).toBe(100);
    expect(clampNotifyVolume(Number.NaN)).toBe(100);
    expect(notifyVolumeGain(0)).toBe(0);
    expect(notifyVolumeGain(50)).toBeCloseTo(0.25, 6);
    expect(notifyVolumeGain(100)).toBe(1);

    // Web Audio GainNode path
    const { p, ctx } = opened();
    await sleep(20);
    p.setVolume(50);
    p.playTest();
    await sleep(40);
    expect(ctx.heard).toBe(1);
    expect(ctx.gains[0]).toBeCloseTo(0.25, 6);

    // 0% produces silence without waking or playing
    p.setVolume(0);
    p.playTest();
    await sleep(40);
    expect(ctx.heard).toBe(1);
    expect(plain).toBe(0);

    // Plain HTMLAudioElement path (Chrome/Firefox desktop)
    idleBrowser();
    const { p: p2 } = opened();
    p2.setVolume(40);
    p2.playTest();
    await sleep(20);
    expect(plain).toBe(1);
    expect(plainVolumes[0]).toBeCloseTo(0.16, 6);

    p2.setVolume(0);
    p2.playTest();
    await sleep(20);
    expect(plain).toBe(1);
  });
});
