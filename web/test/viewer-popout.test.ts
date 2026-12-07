import { describe, expect, test } from "bun:test";
import {
  applyPopoutMsg,
  canPopOut,
  parseOwnerMsg,
  parsePopoutHash,
  parsePopoutMsg,
  popoutFeatures,
  popoutTabs,
  popoutTitle,
  popoutUrl,
  type PoppedState,
} from "../src/viewer-popout-model";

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

describe("what may pop out", () => {
  test("viewer pages yes, the layout pseudo-kinds no", () => {
    for (const k of ["board", "schematic", "3d", "gerbers", "mech", "files", "diff", "review", "browser", "terminal"]) expect(canPopOut(k)).toBe(true);
    for (const k of ["split", "layout", "commands", ""]) expect(canPopOut(k)).toBe(false);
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
  test("ready keeps our held window; a second pop-out is ignored", () => {
    const r = applyPopoutMsg(base, { t: "ready", id: "vA1", owner: "o1", kind: "board", thread: "t1" });
    expect(r.next?.held).toBe(true);
    expect(applyPopoutMsg(base, { t: "ready", id: "vZ9", owner: "o1", kind: "mech", thread: "t1" })).toEqual({ next: base, effect: { do: "none" } });
  });
  test("a reloaded owner adopts a pop-out it does not hold", () => {
    const r = applyPopoutMsg(null, { t: "ready", id: "vA1", owner: "o1", kind: "schematic", thread: "t1" });
    expect(r.next).toEqual({ id: "vA1", kind: "schematic", thread: "t1", path: "", held: false });
    expect(r.effect).toEqual({ do: "changed" });
  });
  test("state inside the pop-out moves the rail; the same state is no change", () => {
    const r = applyPopoutMsg(base, { t: "state", id: "vA1", owner: "o1", kind: "gerbers", thread: "t1" });
    expect(r.next?.kind).toBe("gerbers");
    expect(r.effect.do).toBe("changed");
    expect(applyPopoutMsg(base, { t: "state", id: "vA1", owner: "o1", kind: "board", thread: "t1" }).effect.do).toBe("none");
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
  test("`how` defaults to the pop-out's own close", () => {
    expect(parsePopoutMsg({ t: "closed", id: "vA1", owner: "o1" }, "o1")).toEqual({ t: "closed", id: "vA1", owner: "o1", how: "close" });
    expect(parsePopoutMsg({ t: "closed", id: "vA1", owner: "o1", how: "window" }, "o1")?.t).toBe("closed");
  });
});

describe("window", () => {
  test("features: sized like the pane, clamped", () => {
    expect(popoutFeatures(700, 800, 100, 50)).toBe("popup=yes,width=700,height=800,left=140,top=90");
    expect(popoutFeatures(100, 100, -500, -500)).toBe("popup=yes,width=480,height=360,left=0,top=0");
  });
  test("title", () => {
    expect(popoutTitle("Board", "ecc83-pp.kicad_pcb", "Amp")).toBe("Board · ecc83-pp.kicad_pcb — Amp — Backplane");
    expect(popoutTitle("Diff", "", "")).toBe("Diff — Backplane");
  });
});

describe("whole-pane pop-out: tabs, context, the strip's actions", () => {
  const rail = [
    { id: "board", label: "Board" },
    { id: "gerbers", label: "Gerbers", under: "board", fold: true },
    { id: "schematic", label: "Schematic", state: "disabled", why: "No schematic" },
    { id: "split", label: "Split", group: "layout" },
    { id: "files", label: "Files" },
    { id: "commands", label: "Commands" },
    { id: "terminal", label: "Terminal", group: "tools" },
  ];
  test("tabs: the rail's pages, sub-pages under their owner, layout rows out; disabled kept with why", () => {
    const tabs = popoutTabs(rail, "gerbers");
    expect(tabs.map((x) => x.id)).toEqual(["board", "schematic", "files", "terminal"]);
    expect(tabs.find((x) => x.id === "board")?.active).toBe(true);
    expect(tabs.find((x) => x.id === "schematic")).toMatchObject({ disabled: true, why: "No schematic", active: false });
    expect(popoutTabs(rail, "files").filter((x) => x.active).map((x) => x.id)).toEqual(["files"]);
  });
  test("ctx carries thread / project / root to the pop-out it names", () => {
    expect(parseOwnerMsg({ t: "ctx", id: "vA1", owner: "o1", thread: "t1", title: "Amp", project: "Bench", root: "/home/user/amp" }, "vA1"))
      .toEqual({ t: "ctx", id: "vA1", owner: "o1", thread: "t1", title: "Amp", project: "Bench", root: "/home/user/amp" });
    expect(parseOwnerMsg({ t: "ctx", id: "vA1", owner: "o1", thread: "<x>" }, "vA1")).toBeNull();
  });
  test("send / draft from the strip reach the owner; empty text does not; they change nothing popped out", () => {
    const m = parsePopoutMsg({ t: "send", id: "vA1", owner: "o1", thread: "t1", text: "Route the plan" }, "o1");
    expect(m).toEqual({ t: "send", id: "vA1", owner: "o1", thread: "t1", text: "Route the plan" });
    expect(parsePopoutMsg({ t: "draft", id: "vA1", owner: "o1", thread: "t1", text: "  " }, "o1")).toBeNull();
    expect(applyPopoutMsg(base, m!)).toEqual({ next: base, effect: { do: "none" } });
  });
  test("title names thread and project", () => {
    expect(popoutTitle("Board", "ecc83-pp.kicad_pcb", "Browser test", "Browser fixture")).toBe("Board · ecc83-pp.kicad_pcb — Browser test — Browser fixture — Backplane");
  });
});
