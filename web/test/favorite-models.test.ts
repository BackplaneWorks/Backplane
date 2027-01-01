import { describe, expect, test } from "bun:test";
import cases from "../../test/mobile/favorite_models_cases.json";
import { favoriteRows, FavoritePlace, FavoriteTouch, type Box } from "../src/favorite-models";

// test/mobile/favorite_models_cases.json holds this, iOS's FavoriteModels.swift and Android's FavoriteModels.kt to the same answers.
const box = (b: number[]): Box => ({ x: b[0]!, y: b[1]!, w: b[2]!, h: b[3]! });
const duo = box([0, 50, 466, 594]);

describe("rows", () => {
  for (const c of cases.rows) test(c.name, () => {
    expect(favoriteRows(c.favorites, c.provider, c.model).map((r) => [r.name, r.sub, r.on, r.ok])).toEqual(c.want);
  });
});
describe("places", () => {
  for (const c of cases.places) test(c.name, () => {
    const p = new FavoritePlace(box(c.box), box(c.anchor), c.rows, c.row);
    expect({ frame: p.frame, above: p.above, scroll: p.scroll }).toEqual({ ...c.want, frame: box(c.want.frame) });
  });
});
describe("touches", () => {
  for (const c of cases.touches) test(c.name, () => {
    const ok = c.ok as boolean[] | null, place = new FavoritePlace(duo, box([56, 600, 40, 40]), ok?.length ?? 1, 44);
    const touch = new FavoriteTouch(c.touch[0]![0]!, c.touch[0]![1]!);
    let ticks = 0;
    expect(c.touch.map(([x, y]) => { if (touch.move(x!, y!, place, ok, place.start)) ticks++; return touch.hover; })).toEqual(c.hover as (number | null)[]);
    expect(ticks).toBe(c.ticks);
    const end = touch.end(ok);
    expect(end.do === "pick" ? `pick:${end.row}` : end.do).toBe(c.end);
  });
});
test("a long list scrolls under a held finger", () => {
  const p = new FavoritePlace(duo, box([56, 320, 40, 40]), 12, 44), low = p.frame.y + p.frame.h - 10, high = p.frame.y + 10;
  expect(p.rowAt(80, low, p.start)).toBe(0); // the first one is the lowest
  expect(p.scrolls(80, low, p.start)).toBe(0);
  expect(p.scrolls(80, high, p.start)).toBeLessThan(0);
  expect(p.scrolls(80, high, 0)).toBe(0);
  expect(p.rowAt(80, high, 0)).toBe(11);
  expect(p.scrolls(80, low, 0)).toBeGreaterThan(0);
  expect(p.scrolls(400, high, 100)).toBe(0);
  const all = Array<boolean>(12).fill(true), t = new FavoriteTouch(76, 340);
  t.move(80, high, p, all, p.start);
  const first = t.hover!;
  expect(t.move(80, high, p, all, p.start - 44)).toBe(true);
  expect(t.end(all)).toEqual({ do: "pick", row: first + 1 });
  const early = new FavoriteTouch(76, 340);
  early.move(80, low, p, null, 0);
  expect(early.end(all)).toEqual({ do: "cancel" }); // rows that came in under a still finger
});
