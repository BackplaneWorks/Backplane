import { describe, expect, test } from "bun:test";
import { NeedsSoundTracker } from "../src/notify-sound";

describe("NeedsSoundTracker", () => {
  test("never chimes on initial hydration and chimes when a new need arrives", () => {
    const t = new NeedsSoundTracker(3000);
    expect(t.observeSections([{ id: "needs", rows: [{ id: "t1" }] }], 1000)).toBe(false);
    expect(t.observeSections([{ id: "needs", rows: [{ id: "t1" }] }], 5000)).toBe(false);
    expect(t.observeSections([{ id: "needs", rows: [] }], 6000)).toBe(false);
    expect(t.observeSections([{ id: "needs", rows: [{ id: "t2" }] }], 7000)).toBe(true);
    expect(t.observeSections([{ id: "needs", rows: [{ id: "t2" }] }], 12000)).toBe(false);
  });

  test("coalesces bursts within cooldown window", () => {
    const t = new NeedsSoundTracker(3000);
    expect(t.observeSections([{ id: "needs", rows: [] }], 0)).toBe(false);
    expect(t.observeSections([{ id: "needs", rows: [{ id: "t1" }] }], 1000)).toBe(true);
    expect(t.observeSections([{ id: "needs", rows: [{ id: "t1" }, { id: "t2" }] }], 2500)).toBe(false);
    expect(t.observeSections([{ id: "needs", rows: [{ id: "t1" }, { id: "t2" }, { id: "t3" }] }], 4000)).toBe(true);
  });

  test("respects mute toggle and reset on reconnect", () => {
    const t = new NeedsSoundTracker(3000);
    t.observeSections([{ id: "needs", rows: [] }], 0);
    t.setEnabled(false);
    expect(t.observeSections([{ id: "needs", rows: [{ id: "t1" }] }], 5000)).toBe(false);
    expect(t.observeNotifyFrame({ sound: true }, 9000)).toBe(false);

    t.setEnabled(true);
    expect(t.observeNotifyFrame({ sound: false }, 10000)).toBe(false);
    expect(t.observeNotifyFrame({ sound: true }, 10000)).toBe(true);

    t.reset();
    expect(t.observeSections([{ id: "needs", rows: [{ id: "t1" }, { id: "t9" }] }], 20000)).toBe(false);
  });
});
