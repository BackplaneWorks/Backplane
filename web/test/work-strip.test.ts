import { describe, expect, test } from "bun:test";
import { parseWork, workOpen, workRowAct, workRowLine } from "../src/work-strip";

const subs = {
  busy: "2 at work", word: "2 at work", live: 2,
  rows: [
    { title: "Survey the connectors", kind: "subagent", state: "working", doing: "Reading J3's datasheet", act: "task-stop", value: "a1", label: "Stop", key: "call_1", meta: "12 steps · 40 s" },
    { title: "kicad-cli pcb drc", kind: "task", state: "working", doing: "", act: "work-cancel", value: "w7", label: "Stop" },
    { title: "mac-heavy", kind: "lock", state: "held", doing: "", act: "lock-release", value: "mac-heavy", label: "Release" },
    { title: "Route the bus", kind: "subagent", state: "completed", doing: "" },
  ],
};

describe("background work (hub feature `work`, the desktop's panel and the phones' strip)", () => {
  test("the hub's subs, as the thread.open part, the reply and the push carry them", () => {
    const w = parseWork(subs)!;
    expect(w.word).toBe("2 at work");
    expect(w.live).toBe(2);
    expect(w.rows.map((r) => r.title)).toEqual(["Survey the connectors", "kicad-cli pcb drc", "mac-heavy", "Route the bus"]);
    expect(w.rows[0].meta).toBe("12 steps · 40 s");
    expect(parseWork({ thread: "t1", subs })!.rows.length).toBe(4);
    // a subagent the hub gives a view (a key and its detail) opens it; a task, a lock, or a subagent without one does not
    expect(w.rows.map((r) => r.sub)).toEqual(["", "", "", ""]);
    expect(parseWork({ rows: [{ title: "S", kind: "subagent", state: "working", doing: "", key: "call_1", detail: { where: "x" } }, { title: "T", kind: "task", state: "working", doing: "", key: "k" }] })!.rows.map((r) => r.sub)).toEqual(["call_1", ""]);
  });

  test("a thread with no background work has no strip", () => {
    expect(parseWork(null)).toBeNull();
    expect(parseWork(undefined)).toBeNull();
    expect(parseWork({ thread: "t1", subs: null })).toBeNull();
    expect(parseWork({ word: "", live: 0, rows: [] })).toBeNull();
    expect(parseWork("x")).toBeNull();
  });

  test("a row says what it is doing, else its kind and state", () => {
    const w = parseWork(subs)!;
    expect(workRowLine(w.rows[0])).toBe("Reading J3's datasheet");
    expect(workRowLine(w.rows[1])).toBe("task · working");
    expect(workRowLine(w.rows[3], (s) => s.toUpperCase())).toBe("SUBAGENT · COMPLETED");
  });

  test("a row's button is the hub's own act; a row that ended has none", () => {
    const w = parseWork(subs)!;
    expect(workRowAct("t1", w.rows[0])).toEqual({ thread: "t1", act: "task-stop", value: "a1" });
    expect(workRowAct("t1", w.rows[1])).toEqual({ thread: "t1", act: "work-cancel", value: "w7" });
    expect(workRowAct("t1", w.rows[2])).toEqual({ thread: "t1", act: "lock-release", value: "mac-heavy" });
    expect(workRowAct("t1", w.rows[3])).toBeNull();
    expect(workRowAct("t1", { ...w.rows[0], act: "open-thread", value: "t9", label: "Open" })).toEqual({ open: "t9" });
    expect(workRowAct("t1", { ...w.rows[0], act: "open-thread", value: "", label: "Open" })).toBeNull();
  });

  test("open while something is at work, shut when all is done, until the person folds it", () => {
    const w = parseWork(subs)!;
    expect(workOpen(w, null)).toBe(true);
    expect(workOpen({ ...w, live: 0 }, null)).toBe(false);
    expect(workOpen(w, false)).toBe(false);
    expect(workOpen({ ...w, live: 0 }, true)).toBe(true);
  });
});
