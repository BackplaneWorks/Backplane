import { expect, mock, test } from "bun:test";
mock.module("virtual:i18n", () => ({ CATALOGS: { en: {}, es: {}, ja: {} } }));
const { cameraOrder, captureProgress, standinsText, studioBoard, viewerBoard, watchScene } = await import("../src/viewers/sexcrandr");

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

test("studio observes deletion and reloads once after a stable replacement", async () => {
  const phases = ["current", "board", "changed"];
  const events: string[] = [];
  await watchScene(() => true, async () => ({phase: phases.shift() ?? "unavailable"}),
    () => events.push("hide"), () => events.push("render"), async () => {});
  expect(events).toEqual(["hide", "render"]);
});

test("a watch response after leaving Studio or starting another shot is discarded", async () => {
  let active = true;
  let reloads = 0;
  await watchScene(() => active, async () => {
    active = false;
    return {phase: "changed"};
  }, () => {}, () => reloads++, async () => {});
  expect(reloads).toBe(0);
});

test("parts with no 3D model are counted and named", () => {
  expect(standinsText(null)).toBe("");
  expect(standinsText({ count: 2, refs: ["C4", "R1"] })).toBe("No 3D model, drawn as simple shapes (2): C4, R1");
  expect(standinsText({ count: 14, refs: ["C4"] })).toEndWith("(14): C4…");
});
