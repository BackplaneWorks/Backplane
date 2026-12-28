import { expect, mock, test } from "bun:test";
mock.module("virtual:i18n", () => ({ CATALOGS: { en: {}, es: {}, ja: {} } }));
const { foldMove, renderSize } = await import("../src/viewers/studio-live");
type Move = import("../src/viewers/studio-live").Move;

test("moves made while one is on the wire fold into one of each kind, in order", () => {
  const q: Move[] = [];
  foldMove(q, ["orbit", 3, 1]);
  foldMove(q, ["orbit", 4, -2]);
  foldMove(q, ["zoom", 2, 0, 0]);
  foldMove(q, ["zoom", 1.5, 0.1, 0.2]);
  foldMove(q, ["orbit", 1, 1]);
  foldMove(q, ["shot", "top"]);
  foldMove(q, ["shot", "bottom"]);
  foldMove(q, ["set", "ortho", true]);
  foldMove(q, ["set", "mat", false]);
  expect(q).toEqual([["orbit", 7, -1], ["zoom", 3, 0.1, 0.2], ["orbit", 1, 1], ["shot", "bottom"], ["set", "ortho", true], ["set", "mat", false]]);
});

test("a folded zoom stays inside what the hub accepts", () => {
  const q: Move[] = [["zoom", 90, 0, 0]];
  foldMove(q, ["zoom", 5, 0, 0]);
  expect(q[0]![1]).toBe(100);
});

test("the render keeps the pane's shape under a pixel cap", () => {
  expect(renderSize(800, 600, 1)).toEqual([800, 600]);
  expect(renderSize(800, 600, 2)).toEqual([1600, 1200]);
  expect(renderSize(3840, 1080, 1)).toEqual([1920, 540]);
  expect(renderSize(10, 0, 1)).toEqual([128, 128]);
});
