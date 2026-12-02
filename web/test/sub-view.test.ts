import { describe, expect, test } from "bun:test";
import { parseSubView, subAct, subEntryLine, subHeadLine } from "../src/sub-view";

const view = {
  key: "call_1", thread: "t1", title: "Survey the connectors", state: "working", live: true, meta: "Claude Code · Explore · Haiku · 3 steps · 1.2k tokens", took: "40 s",
  where: "Claude Code subagent (Explore) inside this thread's agent", model: "Haiku", ask: "Survey the connectors", outcome: "",
  act: "task-stop", value: "a1", label: "Stop", more: 2,
  entries: [
    { id: "a0", kind: "user", text: "Survey the connectors and report", at: 1 },
    { id: "call_1/u1", kind: "tool", text: "J3.pdf", at: 2, tool: { name: "Read", summary: "J3.pdf", state: "done", result: "12 pages" } },
    { id: "call_1/u2", kind: "tool", text: "grep", at: 3, tool: { name: "Bash", summary: "grep -n J3 *.kicad_sch", state: "failed" } },
    { id: "a3", kind: "assistant", text: "J3 is a 2x5 header.", at: 4 },
    { id: "a4", kind: "note", label: "reported", tone: "info", text: "Three connectors, one unpopulated.", at: 5 },
    { id: "a5", kind: "note", label: "ended", tone: "error", text: "stopped", at: 6 },
  ],
};

describe("a subagent's own view (hub feature `subview`, present/panels.rs sub_view)", () => {
  test("the hub's view, as thread.sub answers it", () => {
    const v = parseSubView({ thread: "t1", key: "call_1", view })!;
    expect(v.title).toBe("Survey the connectors");
    expect(v.live).toBe(true);
    expect(v.more).toBe(2);
    expect(v.entries.map((e) => e.kind)).toEqual(["user", "tool", "tool", "assistant", "note", "note"]);
    expect(v.entries[1].tool).toEqual({ name: "Read", summary: "J3.pdf", state: "done", result: "12 pages" });
  });

  test("steps no longer kept: no view", () => {
    expect(parseSubView({ thread: "t1", key: "call_1", view: null })).toBeNull();
    expect(parseSubView(null)).toBeNull();
    expect(parseSubView({ title: "x" })).toBeNull();
  });

  test("the head: state and how long, then the hub's meta", () => {
    const v = parseSubView(view)!;
    expect(subHeadLine(v)).toBe("working 40 s · Claude Code · Explore · Haiku · 3 steps · 1.2k tokens");
    expect(subHeadLine({ ...v, took: "", meta: "" })).toBe("working");
    expect(subHeadLine({ ...v, state: "completed" }, (s) => s.toUpperCase())).toBe("COMPLETED 40 s · Claude Code · Explore · Haiku · 3 steps · 1.2k tokens");
  });

  test("each step: asked, a tool call with its state, what it said, what it reported, how it ended", () => {
    const l = parseSubView(view)!.entries.map(subEntryLine);
    expect(l[0]).toEqual({ role: "asked", label: "", text: "Survey the connectors and report", state: "", bad: false });
    expect(l[1]).toEqual({ role: "tool", label: "Read", text: "J3.pdf", state: "done", bad: false });
    expect(l[2]).toEqual({ role: "tool", label: "Bash", text: "grep -n J3 *.kicad_sch", state: "failed", bad: true });
    expect(l[3]).toEqual({ role: "said", label: "", text: "J3 is a 2x5 header.", state: "", bad: false });
    expect(l[4]).toEqual({ role: "note", label: "reported", text: "Three connectors, one unpopulated.", state: "", bad: false });
    expect(l[5]).toEqual({ role: "note", label: "ended", text: "stopped", state: "", bad: true });
  });

  test("Stop is offered while it works, with the hub's own act; never once it ended", () => {
    const v = parseSubView(view)!;
    expect(subAct(v)).toEqual({ thread: "t1", act: "task-stop", value: "a1" });
    expect(subAct({ ...v, live: false })).toBeNull();
    expect(subAct({ ...v, act: "", label: "" })).toBeNull();
  });
});
