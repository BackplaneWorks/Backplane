import { expect, test } from "bun:test";
import { kicadDocumentPath } from "../src/viewers/kicad-path";

test("absolute hub paths survive browser document and sheet selection", () => {
  for (const file of ["C:\\work\\board.kicad_pcb", "c:/work/sub.kicad_sch", "\\\\server\\share\\board.kicad_pcb", "\\\\?\\C:\\work\\root.kicad_sch", "/work/a.kicad_sch"]) {
    expect(kicadDocumentPath("C:\\work", file)).toBe(file);
  }
});

test("relative documents use the project root and missing documents stay empty", () => {
  expect(kicadDocumentPath("C:\\work\\", "a.kicad_pcb")).toBe("C:\\work\\a.kicad_pcb");
  expect(kicadDocumentPath("/work/", "sch/b.kicad_sch")).toBe("/work/sch/b.kicad_sch");
  expect(kicadDocumentPath("/work", "")).toBe("");
  expect(kicadDocumentPath(undefined, "a.kicad_pcb")).toBe("a.kicad_pcb");
});
