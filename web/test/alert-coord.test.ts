import { describe, expect, test } from "bun:test";
import { AlertCoordinator, alertClaimKey, type AlertStorageLike } from "../src/alert-coord";
import { NotifySoundPlayer } from "../src/notify-sound";

function makeSharedStorage(): AlertStorageLike {
  const data = new Map<string, string>();
  return {
    getItem: (k) => data.get(k) ?? null,
    setItem: (k, v) => { data.set(k, v); },
  };
}

function makeFakeClock(start = 10_000) {
  let now = start;
  let nextId = 1;
  const timers = new Map<number, { at: number; fn: () => void }>();
  return {
    now: () => now,
    setTimer: (fn: () => void, ms: number) => {
      const id = nextId++;
      timers.set(id, { at: now + ms, fn });
      return id;
    },
    clearTimer: (id: unknown) => { timers.delete(id as number); },
    advance: (ms: number) => {
      const target = now + ms;
      while (true) {
        let bestId: number | null = null;
        let bestAt = Infinity;
        for (const [id, t] of timers) {
          if (t.at <= target && t.at < bestAt) { bestAt = t.at; bestId = id; }
        }
        if (bestId === null) break;
        const entry = timers.get(bestId)!;
        timers.delete(bestId);
        now = entry.at;
        entry.fn();
      }
      now = target;
    },
  };
}

describe("AlertCoordinator", () => {
  test("focused tab wins immediately and background tab does not duplicate sound or notice", () => {
    const storage = makeSharedStorage();
    const clock = makeFakeClock();
    const tab1 = new AlertCoordinator({
      storage, isFocused: () => true, now: clock.now,
      setTimer: clock.setTimer, clearTimer: clock.clearTimer, tabId: "tab-1", backgroundDelayMs: 80,
    });
    const tab2 = new AlertCoordinator({
      storage, isFocused: () => false, now: clock.now,
      setTimer: clock.setTimer, clearTimer: clock.clearTimer, tabId: "tab-2", backgroundDelayMs: 80,
    });

    const fired: string[] = [];
    const key = alertClaimKey({ key: "ask-42", thread: "t1", kind: "ask", title: "Needs approval" });

    // Both tabs receive the same notify frame
    tab1.run(key, () => fired.push("tab-1"));
    tab2.run(key, () => fired.push("tab-2"));
    expect(fired).toEqual(["tab-1"]);

    clock.advance(200);
    expect(fired).toEqual(["tab-1"]);
  });

  test("if the focused tab closed a second ago, the background tab takes over so no alert is missed", () => {
    const storage = makeSharedStorage();
    const clock = makeFakeClock();
    const tab1 = new AlertCoordinator({
      storage, isFocused: () => true, now: clock.now,
      setTimer: clock.setTimer, clearTimer: clock.clearTimer, tabId: "tab-1", backgroundDelayMs: 80,
    });
    const tab2 = new AlertCoordinator({
      storage, isFocused: () => false, now: clock.now,
      setTimer: clock.setTimer, clearTimer: clock.clearTimer, tabId: "tab-2", backgroundDelayMs: 80,
    });

    const fired: string[] = [];
    // Tab 1 handled an earlier alert, then closed 1 second later
    tab1.run(alertClaimKey({ key: "ask-1" }), () => fired.push("tab-1:ask-1"));
    clock.advance(1000);

    // Next alert arrives after Tab 1 is gone: only Tab 2 receives it
    tab2.run(alertClaimKey({ key: "ask-2" }), () => fired.push("tab-2:ask-2"));
    clock.advance(100);
    expect(fired).toEqual(["tab-1:ask-1", "tab-2:ask-2"]);
  });

  test("two background tabs elect exactly one winner and clear cancels pending background alert", () => {
    const storage = makeSharedStorage();
    const clock = makeFakeClock();
    const tabA = new AlertCoordinator({
      storage, isFocused: () => false, now: clock.now,
      setTimer: clock.setTimer, clearTimer: clock.clearTimer, tabId: "tab-a", backgroundDelayMs: 80,
    });
    const tabB = new AlertCoordinator({
      storage, isFocused: () => false, now: clock.now,
      setTimer: clock.setTimer, clearTimer: clock.clearTimer, tabId: "tab-b", backgroundDelayMs: 100,
    });

    const fired: string[] = [];
    const k1 = alertClaimKey({ key: "done-7" });
    tabA.run(k1, () => fired.push("tab-a"));
    tabB.run(k1, () => fired.push("tab-b"));
    clock.advance(150);
    expect(fired).toEqual(["tab-a"]);

    // Clear arriving during the stagger cancels the pending alert
    const k2 = alertClaimKey({ key: "ask-9" });
    tabA.run(k2, () => fired.push("should-not-fire"));
    tabA.cancel("ask-9");
    clock.advance(150);
    expect(fired).toEqual(["tab-a"]);
  });
});

describe("one sound for all tabs", () => {
  const needs = (...ids: string[]) => [{ id: "needs", rows: ids.map((id) => ({ id: `me|${id}` })) }];
  const ask = (thread: string) => ({ kind: "ask", key: `ask-${thread}`, thread, ask: `a-${thread}` });
  /** A browser with one storage and one clock. A tab: `used` (somebody clicked in it), `front`, and for a hidden one the `phase` of the whole second its timers are rounded up to. */
  function browser(storage: AlertStorageLike | null = makeSharedStorage()) {
    const clock = makeFakeClock(100_000);
    const sounds: Array<[string, number]> = [];
    const tab = (name: string, o: { used?: boolean; front?: boolean; phase?: number; delay?: number } = {}) => {
      const coord = new AlertCoordinator({
        storage, tabId: name, now: clock.now, isFocused: () => o.front === true, backgroundDelayMs: o.delay ?? 80, clearTimer: clock.clearTimer,
        setTimer: (fn, ms) => {
          if (o.phase === undefined) return clock.setTimer(fn, ms);
          const due = clock.now() + ms;
          return clock.setTimer(fn, Math.ceil((due - o.phase) / 1000) * 1000 + o.phase - clock.now());
        },
      });
      const player = new NotifySoundPlayer(coord);
      Object.assign(player as unknown as Record<string, unknown>, { unlocked: o.used === true, playNow: async () => { sounds.push([name, clock.now() - 100_000]); } });
      player.onSections(needs());
      return player;
    };
    return { clock, tab, sounds, who: () => sounds.map(([n]) => n) };
  }

  test("a background tab nobody clicked in leaves the sound to the used one, whichever hears first", () => {
    for (const first of [0, 1]) {
      const b = browser();
      const tabs = [b.tab("restored"), b.tab("used", { used: true })];
      if (first) tabs.reverse();
      for (const t of tabs) t.onNotifyFrame(ask("t1"));
      b.clock.advance(5000);
      expect(b.who()).toEqual(["used"]);
    }
  });

  test("a restored tab in front may not play either: the used one behind it rings", () => {
    const b = browser();
    for (const t of [b.tab("front", { front: true }), b.tab("used", { used: true })]) t.onNotifyFrame(ask("t1"));
    b.clock.advance(5000);
    expect(b.who()).toEqual(["used"]);
  });

  test("only tabs nobody clicked in: one of them still tries, and it does not hold back a used tab afterwards", () => {
    const b = browser();
    const restored = [b.tab("a"), b.tab("b")];
    for (const t of restored) t.onNotifyFrame(ask("t1"));
    b.clock.advance(2200);
    expect(b.who()).toEqual(["a"]);
    const used = b.tab("used", { used: true, front: true });
    used.onNotifyFrame(ask("t2"));
    expect(b.who()).toEqual(["a", "used"]);
  });

  test("a tab that is muted or at volume 0 leaves the sound to another", () => {
    const b = browser();
    const muted = b.tab("muted", { used: true, front: true }); muted.setEnabled(false);
    const silent = b.tab("silent", { used: true, front: true }); silent.setVolume(0);
    const other = b.tab("other", { used: true });
    for (const t of [muted, silent, other]) t.onNotifyFrame(ask("t1"));
    b.clock.advance(5000);
    expect(b.who()).toEqual(["other"]);
  });

  test("two background tabs ring as often as one alone, also with timers rounded to a second", () => {
    for (const gaps of [[1000], [3050], [1000, 2100], [2900, 200, 3000]]) {
      const rings = (...phases: Array<number | undefined>): number => {
        const b = browser();
        const tabs = phases.map((phase, i) => b.tab(`t${i}`, { used: true, phase, delay: 80 + i * 20 }));
        for (const [i, gap] of [0, ...gaps].entries()) {
          b.clock.advance(gap);
          for (const t of tabs) t.onNotifyFrame(ask(`x${i}`));
        }
        b.clock.advance(5000);
        return b.sounds.length;
      };
      const plain = new NotifySoundPlayer(); // as without other tabs: its own cooldown, by the alerts' times
      let now = 100_000; let alone = 0; const real = Date.now;
      Object.assign(plain as unknown as Record<string, unknown>, { playNow: async () => { alone++; } });
      try { Date.now = () => now; for (const [i, gap] of [0, ...gaps].entries()) { now += gap; plain.onNotifyFrame(ask(`x${i}`)); } } finally { Date.now = real; }
      expect([gaps, rings(undefined), rings(undefined, undefined), rings(0, 950), rings(700, 10)]).toEqual([gaps, alone, alone, alone, alone]);
    }
  });

  test("hidden tabs, whose timers go off a second late: the used one is still before the untouched one", () => {
    for (const [restored, used] of [[0, 999], [500, 499], [999, 0], [100, 100]]) {
      const b = browser();
      const tabs = [b.tab("restored", { phase: restored }), b.tab("used", { used: true, phase: used })];
      for (const t of tabs) t.onNotifyFrame(ask("t1"));
      b.clock.advance(6000);
      expect(b.who()).toEqual(["used"]);
    }
  });

  test("a question one tab rang for is no news when another finds it in its list much later; answered and asked again it is", () => {
    const b = browser();
    const [x, y] = [b.tab("x", { used: true, front: true }), b.tab("y", { used: true })];
    x.onNotifyFrame(ask("t1"));
    x.onSections(needs("t1"));
    b.clock.advance(15_000);
    y.onSections(needs("t1"));
    b.clock.advance(1000);
    expect(b.who()).toEqual(["x"]);
    for (const t of [x, y]) t.onSections(needs());
    b.clock.advance(5000);
    y.onSections(needs("t1"));
    b.clock.advance(1000);
    expect(b.who()).toEqual(["x", "y"]);
  });

  test("the same thread asks again before any list showed it answered: it rings", () => {
    const b = browser();
    const x = b.tab("x", { used: true });
    x.onNotifyFrame(ask("t1"));
    b.clock.advance(10_000);
    x.onNotifyFrame({ ...ask("t1"), key: "second", ask: "a-2" });
    b.clock.advance(1000);
    expect(b.sounds.length).toBe(2);
  });

  test("an untouched tab that found a question first does not make it old for the used one", () => {
    const b = browser();
    const [restored, used] = [b.tab("restored"), b.tab("used", { used: true })];
    restored.onSections(needs("t9"));
    b.clock.advance(10_000);
    used.onSections(needs("t9"));
    b.clock.advance(1000);
    expect(b.who()).toEqual(["restored", "used"]);
  });

  test("no storage: every tab rings for itself, with its own cooldown", () => {
    const b = browser(null);
    const tabs = [b.tab("a", { used: true }), b.tab("b", { used: true })];
    for (const id of ["t1", "t2"]) { for (const t of tabs) t.onNotifyFrame(ask(id)); b.clock.advance(1000); }
    expect(b.who()).toEqual(["a", "b"]);
  });
});
