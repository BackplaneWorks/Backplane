import { expect, test } from "bun:test";
import { ReadPlace } from "../src/viewers/terminal-place";

/** As much of xterm as the reader's place needs: rows, how many are above the screen, and the row at the top. */
class Term {
  rows: string[] = []; high = 4; top = 0; type = "normal";
  get base() { return Math.max(0, this.rows.length - this.high); }
  get buffer() { const t = this; return { active: { type: t.type, baseY: t.base, viewportY: t.top, length: t.rows.length,
    getLine: (y: number) => (y in t.rows ? { isWrapped: false, translateToString: () => t.rows[y]! } : undefined) } }; }
  scrollToLine(y: number) { this.top = y; }
  /** A snapshot: a blank screen, then these rows, with the end in sight. */
  draw(rows: string[]) { this.rows = rows; this.top = this.base; }
}
const lines = (n: number, m: number): string[] => Array.from({ length: m - n + 1 }, (_, i) => `line ${n + i}`);
let clock = 0;
const start = (rows: string[], top: number) => { const t = new Term(), p = new ReadPlace(t, () => clock); clock = 0; t.draw(rows); t.top = top; return { t, p }; };

test("who has scrolled up reads the same line after the older lines came again", () => {
  const { t, p } = start(lines(1, 60), 20);
  p.hold(); t.draw(lines(57, 60)); p.back(); // the screen alone
  clock = 100; p.hold(); t.draw(lines(56, 60)); p.back(); // one more step of a drag
  clock = 250; p.hold(); t.draw(lines(11, 60)); p.back();
  expect(t.rows[t.top]).toBe("line 21");
});
test("who reads at the end stays at the end", () => {
  const { t, p } = start(lines(1, 60), 56);
  p.hold(); t.draw(lines(1, 60)); p.back();
  expect(t.top).toBe(56);
});
test("equal lines and empty ones are told apart by their place", () => {
  const rows = ["make", "", "ok", "make", "", "ok", "make", "", "ok", "a", "b", "c", "d"];
  for (const top of [1, 2, 3, 4, 5]) {
    const { t, p } = start(rows, top);
    p.hold(); t.draw(["older", ...rows]); p.back();
    expect(t.top).toBe(top + 1);
  }
});
test("a line that wraps at the new width is found by its beginning", () => {
  const { t, p } = start([...lines(1, 5), "a long line of words that goes on", ...lines(6, 20)], 5);
  p.hold(); t.draw([...lines(1, 5), "a long line of wor", "ds that goes on", ...lines(6, 20)]); p.back();
  expect(t.rows[t.top]).toBe("a long line of wor");
});
test("typing, a full-screen program and time let go of the place", () => {
  let { t, p } = start(lines(1, 60), 20);
  p.hold(); p.drop(); t.draw(lines(1, 60)); p.back(); expect(t.top).toBe(56);
  ({ t, p } = start(lines(1, 60), 20)); t.type = "alternate"; p.hold(); t.draw(lines(1, 60)); p.back(); expect(t.top).toBe(56);
  ({ t, p } = start(lines(1, 60), 20)); p.hold(); clock = 4_000; t.draw(lines(1, 60)); p.back(); expect(t.top).toBe(56);
});
