import { describe, expect, test } from "bun:test";
import { HiddenDefer } from "../src/hidden-defer";
import { NeedsSoundTracker } from "../src/notify-sound";
import { WebNotifier, type BrowserNotificationLike } from "../src/web-notify";

describe("HiddenDefer", () => {
  test("defers push refreshes while hidden, deduplicates them, and flushes once on visible", () => {
    let hidden = true;
    const defer = new HiddenDefer(() => hidden);

    // 25 pushes while hidden -> all deferred, zero immediate RPCs
    let immediateRpcs = 0;
    for (let i = 0; i < 25; i++) {
      if (!defer.defer("sections")) immediateRpcs++;
      if (!defer.defer("rail")) immediateRpcs++;
      if (!defer.defer("queue")) immediateRpcs++;
      if (!defer.defer("sandbox")) immediateRpcs++;
      if (!defer.defer("bots")) immediateRpcs++;
    }
    expect(immediateRpcs).toBe(0);
    expect(defer.flush()).toEqual([]);

    // Tab becomes visible -> one refresh per stale surface
    hidden = false;
    const flushed = defer.flush();
    expect(flushed.sort()).toEqual(["bots", "queue", "rail", "sandbox", "sections"]);
    expect(defer.flush()).toEqual([]);

    // While visible, pushes run immediately without deferring
    expect(defer.defer("sections")).toBe(false);
    expect(defer.has("sections")).toBe(false);
  });

  test("notifications, sound, and clear frames still run while tab is hidden and refreshes are deferred", () => {
    let hidden = true;
    const defer = new HiddenDefer(() => hidden);
    const tracker = new NeedsSoundTracker(3000);
    const shown: string[] = [];
    const closed: string[] = [];
    const notifier = new WebNotifier({
      onNavigate: () => {},
      getViewedThread: () => "t1",
      env: {
        permission: "granted",
        isDocumentFocused: () => !hidden,
        focusWindow: () => {},
        create: (title, opts) => {
          const tag = String(opts.tag ?? title);
          shown.push(tag);
          const n: BrowserNotificationLike = {
            onclick: null,
            close: () => { closed.push(tag); },
          };
          return n;
        },
      },
    });

    // Simulate incoming notify frame while tab is hidden
    const frame = { k: "notify", key: "ask-1", kind: "ask", thread: "t1", ask: "a1", title: "Needs approval", body: "Run build" };
    expect(tracker.observeNotifyFrame(frame, 10_000)).toBe(true);
    expect(notifier.onNotify(frame)).toBe(true);
    // Meanwhile the accompanying sections refresh IS deferred
    expect(defer.defer("sections")).toBe(true);
    expect(shown).toEqual(["ask-1"]);

    // Incoming clear frame while still hidden dismisses the OS notification immediately
    notifier.onClearFrame({ keys: ["ask-1"] });
    expect(closed).toEqual(["ask-1"]);
  });

  test("returning from hidden rebases sections without a late chime, then chimes on a further needs row while visible", () => {
    const tracker = new NeedsSoundTracker(3000);
    // Initial hydration with empty needs
    expect(tracker.observeSections([{ id: "needs", rows: [] }], 10_000)).toBe(false);

    // Tab was hidden while row r1 arrived; on return, rebase() is called before the flush refreshSections()
    tracker.rebase();
    expect(tracker.observeSections([{ id: "needs", rows: [{ id: "r1" }] }], 70_000)).toBe(false);

    // A further needs row r2 arrives while visible -> chimes once
    expect(tracker.observeSections([{ id: "needs", rows: [{ id: "r1" }, { id: "r2" }] }], 75_000)).toBe(true);
  });

  test("while hidden and something moved, sections polls once after 15 s so a far needs row rings once and not again on return", () => {
    let hidden = true;
    let now = 10_000;
    let nextId = 1;
    const timers = new Map<number, { at: number; fn: () => void }>();
    const setTimer = (fn: () => void, ms: number) => { const id = nextId++; timers.set(id, { at: now + ms, fn }); return id; };
    const clearTimer = (id: unknown) => { timers.delete(id as number); };
    const advance = (ms: number) => {
      const target = now + ms;
      while (true) {
        let bestId: number | null = null, bestAt = Infinity;
        for (const [id, t] of timers) if (t.at <= target && t.at < bestAt) { bestAt = t.at; bestId = id; }
        if (bestId === null) break;
        const t = timers.get(bestId)!; timers.delete(bestId); now = t.at; t.fn();
      }
      now = target;
    };

    const tracker = new NeedsSoundTracker(3000);
    tracker.observeSections([{ id: "needs", rows: [] }], now);
    let sectionsFetches = 0;
    let sounds = 0;
    const farSections = [{ id: "needs", rows: [{ id: "far~t9" }] }];

    const defer = new HiddenDefer(() => hidden, {
      setTimer,
      clearTimer,
      onHiddenSections: () => {
        sectionsFetches++;
        if (tracker.observeSections(farSections, now)) sounds++;
      },
    });

    // 10 pushes while hidden -> only 1 throttled sections poll at 15 s (0 before 15 s)
    for (let i = 0; i < 10; i++) defer.defer("sections");
    advance(14_999);
    expect(sectionsFetches).toBe(0);
    expect(sounds).toBe(0);

    advance(1); // 15_000 ms
    expect(sectionsFetches).toBe(1);
    expect(sounds).toBe(1);

    // Nothing moved after -> no further poll
    advance(60_000);
    expect(sectionsFetches).toBe(1);

    // Tab becomes visible -> return flush does not ring a second time
    defer.defer("sections");
    hidden = false;
    const stale = defer.flush();
    expect(stale).toEqual(["sections"]);
    tracker.rebase();
    if (tracker.observeSections(farSections, now)) sounds++;
    expect(sounds).toBe(1);
  });

  test("a question told by an alert while hidden does not ring again when the list comes 15 s later, a far one in the same list does", () => {
    const needs = (...ids: string[]) => [{ id: "needs", rows: ids.map((id) => ({ id })) }];
    const tracker = new NeedsSoundTracker(3000);
    tracker.observeSections(needs(), 10_000);
    const frame = { kind: "ask", thread: "t1", ask: "a1" };
    expect(tracker.observeNotifyFrame(frame, 11_000)).toBe(true);
    expect(tracker.observeSections(needs("me|t1"), 26_000)).toBe(false);

    expect(tracker.observeNotifyFrame({ ...frame, thread: "t2", ask: "a2" }, 30_000)).toBe(true);
    expect(tracker.observeSections(needs("me|t1", "me|t2", "link|t9"), 45_000)).toBe(true);

    // answered, and later asked again: news again
    tracker.observeSections(needs(), 60_000);
    expect(tracker.observeSections(needs("me|t1"), 75_000)).toBe(true);

    // a finished turn is not a question: what it asks later still rings
    tracker.observeNotifyFrame({ kind: "done", thread: "t3" }, 80_000);
    expect(tracker.observeSections(needs("me|t1", "me|t3"), 95_000)).toBe(true);
  });
});
