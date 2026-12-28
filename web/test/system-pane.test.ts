import { expect, mock, test } from "bun:test";
mock.module("virtual:i18n", () => ({ CATALOGS: { en: {} } }));
const { boardState, systemTroubles } = await import("../src/viewers/system-pane");

test("a board that is missing or outside the folder is named so and does not open", () => {
  const b = { title: "Main", path: "m/m.kicad_pcb", rel: "m/m.kicad_pcb" };
  expect(boardState(b)).toEqual({ text: "", opens: true });
  expect(boardState({ ...b, rel: "", missing: true })).toEqual({ text: "Missing", opens: false });
  expect(boardState({ ...b, rel: "", outside: true }).opens).toBe(false);
});

test("a file that cannot be read says why, and a missing assembly its path", () => {
  const s = { title: "x", sch: "x.kicad_mbsch", asm: "a/x.kicad_mbasm", asm_missing: true, unread: [{ file: "x.kicad_mbsch", why: "cut" }] };
  const [read, asm] = systemTroubles(s);
  expect(read).toContain("x.kicad_mbsch");
  expect(read).toContain("not complete");
  expect(asm).toContain("a/x.kicad_mbasm");
});
