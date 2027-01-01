import { expect, test } from "bun:test";
import {
  aboutPt, anchored, barY, boxBlock, clipBytes, completed, dragged, gripAt, LETTERS, mainModes, markBlock, MarkBook, placed, rayHit, rectOf, toMm, toPx, wireMarks,
  type DesignMark, type MarkTool, type MarkView,
} from "../src/viewers/design-marks";

// the numbers of the phone apps' tests (mobile/ios/Tests/DesignMarksTests.swift, DesignMarksTest.kt)
const view: MarkView = { w: 390, h: 600, x: 10, y: 20, scale: 4 };
const lens = () => view;

test("the small bar stands clear of the mark, Undo and Send", () => {
  const y = (t: number, b: number) => barY({ l: 100, t, r: 200, b }, 46, 56, 318);
  expect([y(200, 260), y(100, 180), y(109, 279)]).toEqual([132, 202, 272]);
});

test("the modes, in order", () => {
  expect(mainModes(true, true)).toEqual(["move", "select", "Text", "Box", "Arrow"]);
  expect(mainModes(false, false)).toEqual(["move"]);
});

test("a tap places a mark of a thumb's size, all of it in the view", () => {
  for (const p of [[5, 5], [385, 595], [200, 300]] as [number, number][]) for (const t of ["Box", "Text", "Arrow", "Polygon"] as MarkTool[]) {
    const m = placed(t, p, view), r = rectOf(m, view);
    expect(r.l).toBeGreaterThanOrEqual(0); expect(r.t).toBeGreaterThanOrEqual(0); expect(r.r).toBeLessThanOrEqual(390); expect(r.b).toBeLessThanOrEqual(600);
    expect(completed(m)).not.toBeNull();
  }
  expect(toPx(view, placed("Arrow", [200, 300], view).points[1])[0]).toBeCloseTo(200);
  expect(placed("Text", [200, 300], view).letter * view.scale).toBeCloseTo(LETTERS);
});

test("what a finger takes hold of", () => {
  const small = placed("Box", [200, 300], view); // 140..260, 260..340
  const big = { ...small, points: [toMm(view, [50, 100]), toMm(view, [350, 500])] };
  const at = (x: number, y: number, sel: number, only = false) => gripAt([x, y], [big, small], sel, only, lens);
  expect(at(200, 300, -1)).toEqual({ mark: 1, handle: -1 });
  expect(at(60, 480, -1)).toEqual({ mark: 0, handle: -1 });
  expect(at(142, 262, 1)).toEqual({ mark: 1, handle: 0 });
  expect(at(256, 344, 1)).toEqual({ mark: 1, handle: 2 });
  expect(at(60, 480, 1, true)).toBeNull();
  expect(at(20, 30, 1)).toBeNull();
  const tiny = [{ ...small, points: [toMm(view, [190, 290]), toMm(view, [214, 314])] }];
  expect(gripAt([202, 302], tiny, 0, false, lens)).toEqual({ mark: 0, handle: -1 });
  expect(gripAt([182, 282], tiny, 0, false, lens)).toEqual({ mark: 0, handle: 0 });
  expect(gripAt([202, 302], tiny, 0, false, () => null)).toBeNull();
});

test("drags move a mark, a corner, an end, a text box's width", () => {
  const box = placed("Box", [200, 300], view);
  const drag = (handle: number, dx: number, dy: number, m: DesignMark = box) => rectOf(dragged(m, { mark: 0, handle }, dx, dy, view), view);
  expect(drag(-1, 30, -20)).toEqual({ l: 170, t: 240, r: 290, b: 320 });
  expect(drag(0, -10, -12)).toEqual({ l: 130, t: 248, r: 260, b: 340 });
  expect(drag(1, 10, -12)).toEqual({ l: 140, t: 248, r: 270, b: 340 });
  expect(drag(2, 10, 12)).toEqual({ l: 140, t: 260, r: 270, b: 352 });
  expect(drag(3, -10, 12)).toEqual({ l: 130, t: 260, r: 260, b: 352 });
  const text = drag(0, -900, 0, placed("Text", [200, 300], view));
  expect(text.r - text.l).toBeCloseTo(48);
});

test("steps back: a drag, all of the typing, a delete and a clear are one each; an empty text box is none", () => {
  const b = new MarkBook(), m = placed("Box", [100, 100], view), to = dragged(m, { mark: 0, handle: -1 }, 50, 0, view);
  b.add(m); expect(b.selected).toBe(0);
  for (let i = 1; i < 20; i++) b.drag(0, dragged(m, { mark: 0, handle: -1 }, i, 0, view));
  b.drag(0, m); b.set(0, to); b.undo(); expect(b.marks).toEqual([m]);
  b.undo(); expect(b.marks).toEqual([]); expect(b.canUndo).toBe(false);
  const text = placed("Text", [100, 100], view);
  b.add(text); b.dropEmpty(0); expect(b.marks).toEqual([]); expect(b.canUndo).toBe(false);
  b.add(text); b.write(0, { ...text, label: "a" }, true); b.write(0, { ...text, label: "ab" }, false);
  expect(b.marks[0].label).toBe("ab"); b.undo(); expect(b.marks[0].label).toBe("");
  b.remove(0); b.undo(); expect(b.marks.length).toBe(1);
  b.clear(); b.undo(); expect(b.marks.length).toBe(1);
  for (let i = 0; i < 200; i++) b.add(m);
  expect(b.marks.length).toBe(MarkBook.MOST); expect(b.full).toBe(true);
});

test("a mark on a model keeps its picture when it is about another place", () => {
  const now: MarkView = { w: 390, h: 600, x: 100, y: 50, scale: 2 }, m = placed("Text", [200, 300], view), n = anchored(m, view, [1, 2, 3], now);
  expect(rectOf(n, now).l).toBeCloseTo(rectOf(m, view).l); expect(rectOf(n, now).b).toBeCloseTo(rectOf(m, view).b);
  expect(n.letter * now.scale).toBeCloseTo(m.letter * view.scale); expect(aboutPt(n, now)[0]).toBeCloseTo(aboutPt(m, view)[0]);
  const tri = (z: number) => [-5, -5, z, 5, -5, z, 0, 8, z], mesh = new Float32Array([...tri(20), ...tri(10)]);
  expect(rayHit(mesh, [0, 0, 0], [0, 0, 1])).toBeCloseTo(10);
  expect(rayHit(mesh, [0, 0, 0], [0, 0, -1])).toBeNull();
});

test("what is sent", () => {
  const t: DesignMark = { tool: "Text", points: [[1, 2], [30, 9]], label: "Move this [now]\nplease", letter: 2.5 };
  const a: DesignMark = { tool: "Arrow", points: [[0, 0], [5, 6]], label: "", letter: 0 };
  expect(wireMarks([t], "", true).marks[0]).toMatchObject({ tool: "Text", text_mm: 2.5 });
  const old = wireMarks([t, a], "Look", false);
  expect(old.marks.map((m) => m.tool)).toEqual(["Box", "Arrow"]); expect(old.note).toBe("Look\n1. Move this (now) please");
  expect(markBlock([t, { ...a, label: "here", anchor: [1, 2.5, 0] }], "3D view", "main.kicad_pcb"))
    .toBe("[markup: 3D view main.kicad_pcb, in the picture]\n1. text 1.00,2.00 → 30.00,9.00 mm: Move this (now) please\n2. arrow at model 1.00, -2.50, 0.00 mm: here");
  expect(boxBlock("board a.kicad_pcb", [["refs", ["R3", "C[5]"]], ["nets", []]], ["box: 1 mm"])).toBe("[selection: board a.kicad_pcb]\nrefs: R3, C(5)\nbox: 1 mm");
  expect(boxBlock("board a", [["refs", []]])).toBe("[selection: board a]\nnothing is in the box");
  expect(clipBytes("aéb", 3)).toBe("aé");
});
