import { describe, expect, test } from "bun:test";
import { commentAnchor, hunkOf, lineTarget, splitRows, type DiffRow } from "../src/viewers/diff-model";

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
