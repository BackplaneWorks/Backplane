import { expect, mock, test } from "bun:test";
mock.module("virtual:i18n", () => ({ CATALOGS: { en: {}, es: {}, ja: {} } }));
const { cameraOrder, captureProgress, studioBoard, viewerBoard } = await import("../src/viewers/sexcrandr");

test("the selected board wins, split ignores a schematic and STEP stays in Mech", () => {
  expect(studioBoard("boards/b.KICAD_PCB", "a.kicad_pcb")).toBe("boards/b.KICAD_PCB");
  expect(studioBoard("a.kicad_sch", "a.kicad_pcb")).toBe("a.kicad_pcb");
  expect(studioBoard("frame.step", undefined)).toBe("");
  expect(studioBoard("a.kicad_pcb.bak", undefined)).toBe("");
});

test("Split and legacy 3D keep an explicit Altium selection in a mixed project", () => {
  const selected = "boards/control.PcbDoc";
  const project = "other.kicad_pcb";
  expect(viewerBoard(selected, project)).toBe(selected);
  expect(viewerBoard(selected)).toBe(selected);
  expect(studioBoard(selected, project)).toBe("");
  expect(viewerBoard("control.SchDoc", selected)).toBe(selected);
  expect(studioBoard("control.SchDoc", selected)).toBe("");
});

test("studio progress includes the first sample and handles uncounted stages", () => {
  expect(captureProgress({phase:"samples",step:0,total:32})).toContain("0/32");
  expect(captureProgress({phase:"samples",step:5,total:32})).toContain("5/32");
  expect(captureProgress({phase:"denoise"})).not.toContain("/");
});

test("studio orders supported views by solid shortcuts and retains extra shots", () => {
  expect(cameraOrder(["corner", "right", "hero", "top", "left", "front"]))
    .toEqual(["hero", "top", "front", "right", "left", "corner"]);
});
