import { describe, expect, test } from "bun:test";
import { PhoneStill } from "../src/phone_still.ts";

function deferred<T>() {
  let resolve!: (v: T) => void;
  let reject!: (e: unknown) => void;
  const promise = new Promise<T>((res, rej) => { resolve = res; reject = rej; });
  return { promise, resolve, reject };
}

class FakeClock {
  now = 0;
  private nextId = 1;
  private timers = new Map<number, { at: number; fn: () => void }>();

  setTimer = (fn: () => void, ms: number) => {
    const id = this.nextId++;
    this.timers.set(id, { at: this.now + ms, fn });
    return id as unknown as ReturnType<typeof setTimeout>;
  };

  clearTimer = (t: ReturnType<typeof setTimeout>) => {
    this.timers.delete(t as unknown as number);
  };

  sleep = (ms: number) =>
    new Promise<void>((res) => {
      this.setTimer(res, ms);
    });

  async flush(): Promise<void> {
    for (let i = 0; i < 6; i++) await Promise.resolve();
  }

  async advance(ms: number): Promise<void> {
    const target = this.now + ms;
    while (true) {
      let earliestId: number | null = null;
      let earliestAt = Infinity;
      for (const [id, entry] of this.timers) {
        if (entry.at <= target && entry.at < earliestAt) {
          earliestAt = entry.at;
          earliestId = id;
        }
      }
      if (earliestId === null) break;
      const entry = this.timers.get(earliestId)!;
      this.timers.delete(earliestId);
      this.now = entry.at;
      entry.fn();
      await this.flush();
    }
    this.now = target;
  }

  pendingCount(): number {
    return this.timers.size;
  }
}

const b = (s: string) => Buffer.from(s);

function setup(opts: {
  capture?: (n: number) => Promise<Buffer | null>;
  active?: () => boolean;
  onBuffered?: () => void;
  idleMs?: number;
  settleMs?: number;
  captureTimeoutMs?: number;
  maxRetries?: number;
} = {}) {
  const clock = new FakeClock();
  const out: Array<{ kind: "cast" | "still"; data: string }> = [];
  let captures = 0;
  const still = new PhoneStill({
    active: opts.active ?? (() => true),
    deliverCast: (jpg) => out.push({ kind: "cast", data: jpg.toString() }),
    deliverStill: (jpg) => out.push({ kind: "still", data: jpg.toString() }),
    onBuffered: opts.onBuffered,
    capture: () => {
      captures++;
      return opts.capture ? opts.capture(captures) : Promise.resolve(b(`sharp-${captures}`));
    },
    setTimer: clock.setTimer,
    clearTimer: clock.clearTimer,
    idleMs: opts.idleMs ?? 1000,
    settleMs: opts.settleMs ?? 100,
    captureTimeoutMs: opts.captureTimeoutMs ?? 2000,
    maxRetries: opts.maxRetries ?? 2,
  });
  return { clock, out, still, captures: () => captures };
}

describe("PhoneStill", () => {
  test("holds cast resolution across short pauses, then delivers one sharp still at rest", async () => {
    const h = setup();

    for (let i = 0; i < 4; i++) {
      h.still.onFrame(b(`edit-${i}`));
      await h.clock.advance(350);
    }
    expect(h.captures()).toBe(0);
    expect(h.out).toEqual([
      { kind: "cast", data: "edit-0" },
      { kind: "cast", data: "edit-1" },
      { kind: "cast", data: "edit-2" },
      { kind: "cast", data: "edit-3" },
    ]);

    await h.clock.advance(650);
    expect(h.captures()).toBe(1);
    expect(h.out.length).toBe(4);
    await h.clock.advance(100);
    expect(h.out).toEqual([
      { kind: "cast", data: "edit-0" },
      { kind: "cast", data: "edit-1" },
      { kind: "cast", data: "edit-2" },
      { kind: "cast", data: "edit-3" },
      { kind: "still", data: "sharp-1" },
    ]);

    await h.clock.advance(3000);
    expect(h.captures()).toBe(1);
    expect(h.out.length).toBe(5);
  });

  test("coalesces Chrome transient capture repaints even when capture takes longer than 200ms", async () => {
    const cap = deferred<Buffer | null>();
    const h = setup({ capture: () => cap.promise });

    h.still.onFrame(b("steady"));
    await h.clock.advance(1000);
    expect(h.captures()).toBe(1);

    await h.clock.advance(350);
    cap.resolve(b("sharp-steady"));
    await h.clock.flush();

    // Chrome emits transient frame A (+2ms), then restores steady frame B (+14ms).
    await h.clock.advance(2);
    h.still.onFrame(b("transient-a"));
    await h.clock.advance(12);
    h.still.onFrame(b("steady"));
    await h.clock.advance(86);

    expect(h.out).toEqual([
      { kind: "cast", data: "steady" },
      { kind: "still", data: "sharp-steady" },
    ]);
    await h.clock.advance(3000);
    expect(h.captures()).toBe(1);
    expect(h.out.length).toBe(2);
  });

  test("discards stale still and re-arms when a real page change arrives during capture or settle", async () => {
    const cap1 = deferred<Buffer | null>();
    const h = setup({ capture: (n) => (n === 1 ? cap1.promise : Promise.resolve(b("sharp-v2"))) });

    h.still.onFrame(b("v1"));
    await h.clock.advance(1000);
    cap1.resolve(b("sharp-v1"));
    await h.clock.flush();

    await h.clock.advance(30);
    h.still.onFrame(b("v2"));
    await h.clock.advance(70);

    expect(h.out).toEqual([
      { kind: "cast", data: "v1" },
      { kind: "cast", data: "v2" },
    ]);

    await h.clock.advance(1100);
    expect(h.out).toEqual([
      { kind: "cast", data: "v1" },
      { kind: "cast", data: "v2" },
      { kind: "still", data: "sharp-v2" },
    ]);
    expect(h.captures()).toBe(2);
  });

  test("user input defers an armed timer and aborts an in-flight capture immediately", async () => {
    const cap1 = deferred<Buffer | null>();
    const h = setup({ capture: (n) => (n === 1 ? cap1.promise : Promise.resolve(b("sharp-after-input"))) });

    h.still.onFrame(b("f1"));
    await h.clock.advance(800);
    h.still.onInput();
    await h.clock.advance(500);
    expect(h.captures()).toBe(0);

    await h.clock.advance(500);
    expect(h.captures()).toBe(1);

    h.still.onFrame(b("f2"));
    h.still.onInput();
    expect(h.out).toEqual([
      { kind: "cast", data: "f1" },
      { kind: "cast", data: "f2" },
    ]);

    cap1.resolve(b("stale-sharp"));
    await h.clock.flush();
    await h.clock.advance(200);
    expect(h.out.length).toBe(2);

    await h.clock.advance(900);
    expect(h.out).toEqual([
      { kind: "cast", data: "f1" },
      { kind: "cast", data: "f2" },
      { kind: "still", data: "sharp-after-input" },
    ]);
  });

  test("bounded capture timeout flushes autonomous updates and discards late resolution", async () => {
    const hung = deferred<Buffer | null>();
    const h = setup({
      capture: (n) => (n === 1 ? hung.promise : Promise.resolve(b("sharp-auto"))),
      captureTimeoutMs: 2000,
    });

    h.still.onFrame(b("v1"));
    await h.clock.advance(1000);
    expect(h.captures()).toBe(1);

    // Autonomous page change arrives while capture is hung.
    await h.clock.advance(500);
    h.still.onFrame(b("auto-v2"));
    expect(h.out).toEqual([{ kind: "cast", data: "v1" }]);

    // After captureTimeoutMs (1500ms more), the buffered frame flushes immediately.
    await h.clock.advance(1500);
    expect(h.out).toEqual([
      { kind: "cast", data: "v1" },
      { kind: "cast", data: "auto-v2" },
    ]);

    // Late resolution of the hung capture is discarded.
    hung.resolve(b("late-v1"));
    await h.clock.flush();
    await h.clock.advance(500);
    expect(h.out.length).toBe(2);

    // Once auto-v2 rests, a fresh capture succeeds.
    await h.clock.advance(600);
    expect(h.out).toEqual([
      { kind: "cast", data: "v1" },
      { kind: "cast", data: "auto-v2" },
      { kind: "still", data: "sharp-auto" },
    ]);
  });

  test("failed capture retries a stationary page with a bound and never loops forever", async () => {
    const h = setup({
      capture: (n) => (n === 1 ? Promise.reject(new Error("transient")) : Promise.resolve(b("sharp-retry"))),
      maxRetries: 2,
    });

    h.still.onFrame(b("still-page"));
    await h.clock.advance(1000);
    expect(h.captures()).toBe(1);
    expect(h.out).toEqual([{ kind: "cast", data: "still-page" }]);

    // Retry fires after idleMs and succeeds.
    await h.clock.advance(1100);
    expect(h.captures()).toBe(2);
    expect(h.out).toEqual([
      { kind: "cast", data: "still-page" },
      { kind: "still", data: "sharp-retry" },
    ]);

    // Permanently failing capture stops after 1 initial + maxRetries attempts.
    let allow = false;
    const failing = setup({
      capture: () => Promise.resolve(allow ? b("sharp-recovered") : null),
      maxRetries: 2,
    });
    failing.still.onFrame(b("broken"));
    await failing.clock.advance(10_000);
    expect(failing.captures()).toBe(3);
    expect(failing.clock.pendingCount()).toBe(0);

    // Subsequent user input resets exhausted retries and re-arms refinement.
    allow = true;
    failing.still.onInput();
    await failing.clock.advance(1100);
    expect(failing.captures()).toBe(4);
    expect(failing.out).toEqual([
      { kind: "cast", data: "broken" },
      { kind: "still", data: "sharp-recovered" },
    ]);
  });

  test("buffering a frame during refinement notifies onBuffered so concurrent manual capture yields", async () => {
    let gen = 0;
    const cap = deferred<Buffer | null>();
    const h = setup({
      capture: (n) => (n === 1 ? cap.promise : Promise.resolve(b("sharp-b"))),
      onBuffered: () => { gen += 1; },
    });

    h.still.onFrame(b("a"));
    const manualGen = ++gen;
    await h.clock.advance(1000);
    // Cast B arrives during refinement.
    h.still.onFrame(b("b"));
    // Concurrent manual capture sees gen advanced and must not cancel refinement.
    expect(gen).not.toBe(manualGen);

    cap.resolve(b("sharp-a"));
    await h.clock.flush();
    await h.clock.advance(100);
    expect(h.out).toEqual([
      { kind: "cast", data: "a" },
      { kind: "cast", data: "b" },
    ]);
    await h.clock.advance(1100);
    expect(h.out).toEqual([
      { kind: "cast", data: "a" },
      { kind: "cast", data: "b" },
      { kind: "still", data: "sharp-b" },
    ]);
  });

  test("reset clears timers, cancels in-flight capture, and forgets castHash", async () => {
    const cap = deferred<Buffer | null>();
    let active = true;
    const h = setup({ active: () => active, capture: () => cap.promise });

    h.still.onFrame(b("same"));
    await h.clock.advance(1000);
    active = false;
    h.still.reset();
    cap.resolve(b("late-still"));
    await h.clock.advance(500);
    expect(h.out).toEqual([{ kind: "cast", data: "same" }]);
    expect(h.clock.pendingCount()).toBe(0);

    active = true;
    h.still.onFrame(b("same"));
    expect(h.out).toEqual([
      { kind: "cast", data: "same" },
      { kind: "cast", data: "same" },
    ]);
  });

  test("failed capture clears refining and flushes any buffered newer frame immediately", async () => {
    const cap = deferred<Buffer | null>();
    const h = setup({ capture: (n) => (n === 1 ? cap.promise : Promise.resolve(b("sharp-ok"))) });

    h.still.onFrame(b("a"));
    await h.clock.advance(1000);
    h.still.onFrame(b("b"));
    cap.reject(new Error("cdp closed"));
    await h.clock.flush();

    expect(h.out).toEqual([
      { kind: "cast", data: "a" },
      { kind: "cast", data: "b" },
    ]);
    await h.clock.advance(1100);
    expect(h.out).toEqual([
      { kind: "cast", data: "a" },
      { kind: "cast", data: "b" },
      { kind: "still", data: "sharp-ok" },
    ]);
  });
});
