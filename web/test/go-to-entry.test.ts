import { describe, expect, test } from "bun:test";
import { goToEntry } from "../src/go-to-entry";
import { filterPaletteItems, markRange } from "../src/palette-model";

/** A thread of `n` rows, the newest `page` of them held; `older` reads back `page` rows, or up to the message when the hub can. */
function thread(n: number, page: number, reads = false) {
  let from = n - page, asked = 0, gone = 0, on = true;
  const shown: string[] = [];
  const way = {
    wanted: () => on,
    show: (id: string) => { const i = Number(id.slice(1)); if (!(i >= from && i < n)) return false; shown.push(id); return true; },
    cursor: () => (from > 0 ? String(from) : null),
    older: async (until: string) => { asked++; from = Math.max(0, reads ? Math.min(from - page, Number(until.slice(1))) : from - page); },
    gone: () => { gone++; },
  };
  return { way, shown, asked: () => asked, gone: () => gone, leave: () => { on = false; } };
}

describe("going to a message", () => {
  test("held already: no page is read", async () => {
    const t = thread(100, 32);
    expect(await goToEntry("m90", t.way)).toBe(true);
    expect([t.shown, t.asked()]).toEqual([["m90"], 0]);
  });
  test("however far back, also from a hub that reads one page at a time", async () => {
    const old = thread(24_000, 32), now = thread(24_000, 32, true);
    expect(await goToEntry("m3", old.way)).toBe(true);
    expect(old.asked()).toBe(749);
    expect(await goToEntry("m3", now.way)).toBe(true);
    expect(now.asked()).toBe(1);
  });
  test("not in the thread: said once, at the beginning", async () => {
    const t = thread(100, 32);
    t.way.show = () => false;
    expect(await goToEntry("m5", t.way)).toBe(false);
    expect([t.gone(), t.asked()]).toEqual([1, 3]);
  });
  test("a page that cannot be read ends it, and another thread too, and neither says the message is gone", async () => {
    const t = thread(100, 32);
    t.way.older = async () => {};
    expect(await goToEntry("m5", t.way)).toBe(false);
    const u = thread(1000, 32), older = u.way.older;
    u.way.older = async (id) => { await older(id); u.leave(); };
    expect(await goToEntry("m5", u.way)).toBe(false);
    expect([t.gone(), u.gone(), u.asked(), u.shown]).toEqual([0, 0, 1, []]);
  });
  test("a phrase in quotes is marked by its words", () => {
    for (const q of ['"purple lattice"', "\u201cpurple lattice\u201d", '"purple']) expect(markRange("the purple lattice", q)).toEqual([4, 10]);
  });
  test("a found message carries where it is, for the palette to open its thread there", () => {
    const rows = filterPaletteItems([], "word", { messages: [{ thread: "t1", msg: "m7", role: "user", text: "a word" }] });
    expect(rows.map((r) => r.action)).toEqual([{ type: "thread", id: "t1", msg: "m7" }]);
  });
});
