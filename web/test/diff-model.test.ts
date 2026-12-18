import { describe, expect, test } from "bun:test";
import {
  actLabel, commentAnchor, effectiveMode, foldContext, headerParts, hunkOf, hunkStops, lineTarget, splitRows, statusBadge, unplaced,
  type DiffFile, type DiffRow, type ReviewPage,
} from "../src/viewers/diff-model";

const head = (h: string, a: string[] = ["stage", "discard"]): DiffRow => ({ k: 4, t: "@@ -1,4 +1,5 @@ fn main() {", o: "", n: "", h, a });
const ctx = (o: number, n: number, i: number): DiffRow => ({ k: 0, t: `c${o}`, o: String(o), n: String(n), i });
const del = (o: number, i: number): DiffRow => ({ k: 2, t: `d${o}`, o: String(o), n: "", i });
const add = (n: number, i: number): DiffRow => ({ k: 1, t: `a${n}`, o: "", n: String(n), i });
const LINES: DiffRow[] = [head("h1"), ctx(1, 1, 0), del(2, 1), del(3, 2), add(2, 3), ctx(4, 3, 4), head("h2", ["unstage"]), ctx(20, 19, 0), add(20, 1), add(21, 2), { k: 3, t: "\\ No newline at end of file", o: "", n: "", i: 3 }];

describe("diff-model: two columns from the hub's rows", () => {
  test("context on both sides, a removal beside the addition that replaced it, the rest alone", () => {
    const s = splitRows(LINES);
    expect(s.map((r) => (r.full ? `=${r.full.k}` : `${r.left?.t ?? "·"}|${r.right?.t ?? "·"}`))).toEqual(
      ["=4", "c1|c1", "d2|a2", "d3|·", "c4|c4", "=4", "c20|c20", "·|a20", "·|a21", "=3"]);
    expect(s[2].li).toBe(2); expect(s[2].ri).toBe(4); expect(s[3].ri).toBe(-1); expect(s[7].li).toBe(-1);
    expect(splitRows([])).toEqual([]);
  });
});

describe("diff-model: unchanged stretches", () => {
  test("a long run keeps three lines at each end, none at a header or the file's end, and never hides a comment", () => {
    const run = (n: number, from = 1) => Array.from({ length: n }, (_, i) => ctx(from + i, from + i, i));
    const lines = [head("h"), ...run(20), add(21, 20), ...run(20, 22)];
    expect(foldContext(lines)).toEqual([{ from: 1, to: 17 }, { from: 25, to: 41 }]);
    const mid = [head("h"), add(1, 0), ...run(20, 2), add(22, 21)];
    expect(foldContext(mid)).toEqual([{ from: 5, to: 18 }]);
    expect(foldContext([head("h"), add(1, 0), ...run(9, 2), add(11, 10)])).toEqual([]);
    const noted = [head("h"), add(1, 0), ...run(20, 2), add(22, 21)];
    noted[11] = { ...noted[11], c: ["k1"] };
    expect(foldContext(noted)).toEqual([{ from: 5, to: 10 }, { from: 12, to: 18 }]);
  });
});

describe("diff-model: what a selection names", () => {
  test("a comment's lines are the new side's, or the old side's for removed lines only", () => {
    expect(commentAnchor(LINES, 4, 1)).toEqual({ side: "new", l0: 1, l1: 2 });
    expect(commentAnchor(LINES, 2, 3)).toEqual({ side: "old", l0: 2, l1: 3 });
    expect(commentAnchor(LINES, 8, 9)).toEqual({ side: "new", l0: 20, l1: 21 });
    expect(commentAnchor(LINES, 0, 0)).toBeNull();
    expect(commentAnchor(LINES, 10, 10)).toBeNull();
  });
  test("staging lines names the hunk and the changed lines' indices, inside one hunk", () => {
    expect(lineTarget(LINES, 1, 4)).toEqual({ hunk: "h1", acts: ["stage", "discard"], lines: [1, 2, 3] });
    expect(lineTarget(LINES, 9, 9)).toEqual({ hunk: "h2", acts: ["unstage"], lines: [2] });
    expect(lineTarget(LINES, 5, 5)).toBeNull();
    expect(lineTarget(LINES, 4, 8)).toBeNull();
    expect(hunkOf(LINES, 9)).toBe(6); expect(hunkOf(LINES, 0)).toBe(0);
  });
});

describe("diff-model: words and places", () => {
  const file = (name: string, lines: DiffRow[]): DiffFile => ({ name, from: "", status: "modified", add: 0, del: 0, binary: false, acts: [], lines });
  const page: ReviewPage = {
    summary: "", scope: "thread", scopes: [], context: 3, held: 1, open: 0, undo: "", files: [file("a.rs", LINES), file("b.rs", [head("h3")])],
    comments: [
      { id: "k1", file: "a.rs", side: "new", l0: 1, l1: 1, place: "a.rs:1", text: "x", by: "person", at: 0, state: "held", placed: true, hunk: "", snip: "", replies: [] },
      { id: "k2", file: "a.rs", side: "new", l0: 90, l1: 90, place: "a.rs:90", text: "x", by: "person", at: 0, state: "open", placed: false, hunk: "", snip: "", replies: [] },
      { id: "k3", file: "gone.rs", side: "new", l0: 1, l1: 1, place: "gone.rs:1", text: "x", by: "person", at: 0, state: "open", placed: false, hunk: "", snip: "", replies: [] },
    ],
  };
  test("the stops of next and previous change, a header's parts, a status letter", () => {
    expect(hunkStops(page.files)).toEqual([[0, 0], [0, 6], [1, 0]]);
    expect(headerParts("@@ -1,4 +1,5 @@ fn main() {")).toEqual({ range: "@@ -1,4 +1,5 @@", context: "fn main() {" });
    expect(headerParts("@@ -1 +1 @@")).toEqual({ range: "@@ -1 +1 @@", context: "" });
    expect(statusBadge("added")).toEqual({ letter: "A", tone: "add" }); expect(statusBadge("renamed").letter).toBe("R"); expect(statusBadge("x").letter).toBe("M");
  });
  test("Discard since the thread began is called Revert", () => {
    expect(actLabel("discard", "thread")).toBe("Discard"); expect(actLabel("discard", "thread", "file")).toBe("Discard file"); expect(actLabel("discard", "unstaged", "lines")).toBe("Discard lines");
    expect(actLabel("stage", "unstaged", "file")).toBe("Stage file"); expect(actLabel("unstage", "staged")).toBe("Unstage");
  });
  test("comments whose lines left the diff are listed with their file, or above the page", () => {
    expect(unplaced(page, "a.rs").map((c) => c.id)).toEqual(["k2"]);
    expect(unplaced(page, null).map((c) => c.id)).toEqual(["k3"]);
  });
  test("two columns need the room", () => {
    expect(effectiveMode("split", 1200)).toBe("split"); expect(effectiveMode("split", 500)).toBe("unified"); expect(effectiveMode("unified", 1200)).toBe("unified");
  });
});
