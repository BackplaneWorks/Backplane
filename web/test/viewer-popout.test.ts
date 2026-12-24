import { describe, expect, test } from "bun:test";
import { applyPopoutMsg, parseOwnerMsg, parsePopoutHash, parsePopoutMsg, popoutUrl, type PoppedState } from "../src/viewer-popout-model";

const base: PoppedState = { id: "vA1", kind: "board", thread: "t1", path: "", held: true };

describe("viewer pop-out URL (a fragment: the hub serves `/` only)", () => {
  test("round trip, with a file and line", () => {
    const url = popoutUrl({ id: "vA1", owner: "o1", kind: "mech", thread: "t1", target: { path: "mech/bracket.step", line: 3 } });
    expect(url.startsWith("/#bp-popout=vA1&")).toBe(true);
    expect(parsePopoutHash(url.slice(1))).toEqual({ id: "vA1", owner: "o1", kind: "mech", thread: "t1", target: { path: "mech/bracket.step", line: 3 } });
  });
  test("far and project-home threads survive", () => {
    for (const thread of ["p9060e423d1d57f53~t42", "project-home-p1"]) {
      expect(parsePopoutHash(popoutUrl({ id: "v1", owner: "o1", kind: "board", thread }).slice(1))?.thread).toBe(thread);
    }
  });
  test("the ordinary app, and anything malformed, is not a pop-out", () => {
    expect(parsePopoutHash("")).toBeNull();
    expect(parsePopoutHash("#thread=t1")).toBeNull();
    expect(parsePopoutHash("#bp-popout=v1&owner=o1&kind=split&thread=t1")).toBeNull();
    expect(parsePopoutHash("#bp-popout=v1&owner=o1&kind=board&thread=%3Cscript%3E")).toBeNull();
    expect(parsePopoutHash("#bp-popout=v%20x&owner=o1&kind=board&thread=t1")).toBeNull();
  });
});

describe("messages", () => {
  test("the popout takes only its own id; owner hello/gone are for every popout", () => {
    expect(parseOwnerMsg({ t: "open", id: "vA1", owner: "o1", kind: "schematic", thread: "t2" }, "vA1")).toEqual({ t: "open", id: "vA1", owner: "o1", kind: "schematic", thread: "t2" });
    expect(parseOwnerMsg({ t: "open", id: "vB2", owner: "o1", kind: "schematic", thread: "t2" }, "vA1")).toBeNull();
    expect(parseOwnerMsg({ t: "owner-hello", owner: "o2" }, "vA1")).toEqual({ t: "owner-hello", owner: "o2" });
    expect(parseOwnerMsg({ t: "has", id: "vA1", owner: "o1", has: { board: false, x: 1 } }, "vA1")).toEqual({ t: "has", id: "vA1", owner: "o1", has: { board: false } });
    expect(parseOwnerMsg({ t: "eval", id: "vA1", owner: "o1" }, "vA1")).toBeNull();
    expect(parseOwnerMsg("open", "vA1")).toBeNull();
  });
  test("the owner takes only messages addressed to it", () => {
    expect(parsePopoutMsg({ t: "state", id: "vA1", owner: "o1", kind: "gerbers", thread: "t1" }, "o1")?.t).toBe("state");
    expect(parsePopoutMsg({ t: "state", id: "vA1", owner: "o2", kind: "gerbers", thread: "t1" }, "o1")).toBeNull();
    expect(parsePopoutMsg({ t: "dock", id: "vA1", owner: "o1", kind: "mech", thread: "t1", target: { path: "a.step", line: -4 } }, "o1"))
      .toEqual({ t: "dock", id: "vA1", owner: "o1", kind: "mech", thread: "t1", target: { path: "a.step" } });
  });
});

describe("the owner's record of what is popped out", () => {
  test("a reloaded owner adopts a pop-out it does not hold", () => {
    const r = applyPopoutMsg(null, { t: "ready", id: "vA1", owner: "o1", kind: "schematic", thread: "t1" });
    expect(r.next).toEqual({ id: "vA1", kind: "schematic", thread: "t1", path: "", held: false });
    expect(r.effect).toEqual({ do: "changed" });
  });
  test("dock hands the page back; closed forgets it; another id changes nothing", () => {
    expect(applyPopoutMsg(base, { t: "dock", id: "vA1", owner: "o1", kind: "board", thread: "t1", target: { path: "x.kicad_pcb" } }))
      .toEqual({ next: null, effect: { do: "dock", kind: "board", thread: "t1", target: { path: "x.kicad_pcb" } } });
    expect(applyPopoutMsg(base, { t: "closed", id: "vA1", owner: "o1", how: "close" })).toEqual({ next: null, effect: { do: "gone" } });
    expect(applyPopoutMsg(base, { t: "closed", id: "vQ", owner: "o1", how: "close" })).toEqual({ next: base, effect: { do: "none" } });
  });
  test("the window going by itself (OS close) docks back what it showed; kept until that is sure (a reload comes back)", () => {
    const shown = { ...base, kind: "mech", path: "mech/bracket.step" };
    expect(applyPopoutMsg(shown, { t: "closed", id: "vA1", owner: "o1", how: "window" }))
      .toEqual({ next: shown, effect: { do: "lost", kind: "mech", thread: "t1", target: { path: "mech/bracket.step" } } });
    // the same pop-out saying ready again (it reloaded) keeps it popped out
    expect(applyPopoutMsg(shown, { t: "ready", id: "vA1", owner: "o1", kind: "mech", thread: "t1", path: "mech/bracket.step" }).next?.id).toBe("vA1");
  });
});

describe("whole-pane pop-out: tabs, context, the strip's actions", () => {
  test("send / draft from the strip reach the owner; empty text does not; they change nothing popped out", () => {
    const m = parsePopoutMsg({ t: "send", id: "vA1", owner: "o1", thread: "t1", text: "Route the plan" }, "o1");
    expect(m).toEqual({ t: "send", id: "vA1", owner: "o1", thread: "t1", text: "Route the plan" });
    expect(parsePopoutMsg({ t: "draft", id: "vA1", owner: "o1", thread: "t1", text: "  " }, "o1")).toBeNull();
    expect(applyPopoutMsg(base, m!)).toEqual({ next: base, effect: { do: "none" } });
  });
});
