import { describe, expect, mock, test } from "bun:test";
import type { BloodSceneItem } from "../src/viewers/kicad-editor";

mock.module("virtual:i18n", () => ({ CATALOGS: { en: {} } }));

const {
  buildDeleteOp,
  buildFlipOp,
  buildLabelOp,
  buildMoveOp,
  buildPropertiesOp,
  buildRotateOp,
  buildTrackOp,
  buildViaOp,
  buildWireOp,
  buildZoneOp,
  extractSheetTree,
  formatCoord,
  isCheckReport,
  normalizeBloodSceneReply,
  parseCheckViolations,
  resolveSheetPath,
  shortcutToAction,
  toolsForDocKind,
  toolToPlotMode,
  unsavedReason,
} = await import("../src/viewers/kicad-editor");

const sampleFootprint: BloodSceneItem = {
  uuid: "11111111-2222-3333-4444-555555555555",
  kind: 1,
  ref: "R1",
  value: "10k",
  net: "VCC",
  angleDeg: 90,
  xNm: 12_500_000,
  yNm: 24_000_000,
};

describe("kicad-editor pure helpers", () => {
  test("provides distinct PCB and Schematic tool palettes with icons and shortcuts", () => {
    const pcb = toolsForDocKind("pcb");
    const sch = toolsForDocKind("schematic");
    expect(pcb.some((t) => t.id === "track")).toBe(true);
    expect(pcb.some((t) => t.id === "via")).toBe(true);
    expect(pcb.some((t) => t.id === "refill")).toBe(true);
    expect(pcb.some((t) => t.id === "wire")).toBe(false);

    expect(sch.some((t) => t.id === "wire")).toBe(true);
    expect(sch.some((t) => t.id === "bus")).toBe(true);
    expect(sch.some((t) => t.id === "label")).toBe(true);
    expect(sch.some((t) => t.id === "track")).toBe(false);

    for (const def of [...pcb, ...sch]) {
      expect(def.icon.length).toBeGreaterThan(0);
      expect(def.shortcut.length).toBeGreaterThan(0);
    }
  });

  test("maps editor tools to plot2d tool modes", () => {
    expect(toolToPlotMode("select")).toBe("select");
    expect(toolToPlotMode("move")).toBe("move");
    expect(toolToPlotMode("wire")).toBe("wire");
    expect(toolToPlotMode("bus")).toBe("bus");
    expect(toolToPlotMode("global_label")).toBe("label");
    expect(toolToPlotMode("track")).toBe("track");
    expect(toolToPlotMode("via")).toBe("via");
    expect(toolToPlotMode("measure")).toBe("measure");
  });

  test("builds kicad.blood.edit ops for move, rotate, flip, delete, and properties", () => {
    expect(buildMoveOp(sampleFootprint, 15.25, 30.5).ops).toEqual([
      { move: { id: sampleFootprint.uuid, at: [15.25, 30.5] } },
    ]);
    expect(buildRotateOp(sampleFootprint, 90).ops).toEqual([
      { set: { id: sampleFootprint.uuid, rot: 180 } },
    ]);
    expect(buildFlipOp(sampleFootprint).ops).toEqual([{ flip: { id: sampleFootprint.uuid } }]);
    expect(buildDeleteOp(sampleFootprint).ops).toEqual([{ delete: { id: sampleFootprint.uuid } }]);

    const prop = buildPropertiesOp(sampleFootprint, {
      xMm: 10,
      yMm: 20,
      rot: 270,
      value: "4.7k",
      fields: { MPN: "RC0603FR-074K7L" },
    });
    expect(prop.ops).toEqual([
      { move: { id: sampleFootprint.uuid, at: [10, 20] } },
      { set: { id: sampleFootprint.uuid, rot: 270, value: "4.7k", fields: { MPN: "RC0603FR-074K7L" } } },
    ]);
  });

  test("builds drawing ops for wire, bus, label, track, via, and zone", () => {
    expect(buildWireOp([[0, 0], [10, 0]], false).ops).toEqual([{ add: { wire: [[0, 0], [10, 0]] } }]);
    expect(buildWireOp([[0, 0], [10, 5]], true).ops).toEqual([{ add: { bus: [[0, 0], [10, 5]] } }]);
    expect(buildLabelOp("SDA", [5, 5], "global").ops).toEqual([
      { add: { label: { text: "SDA", at: [5, 5], type: "global" } } },
    ]);
    expect(buildTrackOp([[0, 0], [5, 0], [5, 5]], "F.Cu", 0.2, "GND").ops).toEqual([
      { add: { track: { start: [0, 0], end: [5, 0], width: 0.2, layer: "F.Cu", net: "GND" } } },
      { add: { track: { start: [5, 0], end: [5, 5], width: 0.2, layer: "F.Cu", net: "GND" } } },
    ]);
    expect(buildViaOp([5, 5], 0.6, 0.3, "GND").ops).toEqual([
      { add: { via: { at: [5, 5], size: 0.6, drill: 0.3, net: "GND" } } },
    ]);
    expect(buildZoneOp([[0, 0], [10, 0], [10, 10]], "B.Cu", "GND").ops).toEqual([
      { add: { zone: { net: "GND", layer: "B.Cu", outline: [[0, 0], [10, 0], [10, 10]] } } },
    ]);
  });

  test("normalizes host kicad.blood.scene FFI items and layers", () => {
    const snap = normalizeBloodSceneReply(
      {
        revision: 4,
        items: [
          { uuid: "u-1", kind: 1, name: "U1", net: "VCC", layer: 12, at_x: 10_000_000, at_y: 20_000_000, angle: 900 },
        ],
        layers: [{ id: 12, name: "F.Cu" }],
      },
      "pcb"
    );
    expect(snap.revision).toBe(4);
    expect(snap.items[0]).toMatchObject({
      uuid: "u-1",
      kind: 1,
      ref: "U1",
      net: "VCC",
      xNm: 10_000_000,
      yNm: 20_000_000,
      angleDeg: 90,
    });
    expect(snap.layers[0]).toMatchObject({ id: 12, name: "F.Cu", visible: true });
  });

  test("extracts hierarchical sheet tree from Blood scene items including multi-instance sheets", () => {
    const sheets = extractSheetTree({
      items: [
        sampleFootprint,
        { uuid: "sheet-1", kind: 27, sheetName: "Channel 1", sheetFile: "channel.kicad_sch" },
        { uuid: "sheet-2", kind: 27, sheetName: "Channel 2", sheetFile: "channel.kicad_sch" },
      ],
      layers: [],
    });
    expect(sheets).toEqual([
      { uuid: "sheet-1", name: "Channel 1", file: "channel.kicad_sch", depth: 1 },
      { uuid: "sheet-2", name: "Channel 2", file: "channel.kicad_sch", depth: 1 },
    ]);
  });

  test("resolves relative child sheet paths against the active schematic directory", () => {
    expect(resolveSheetPath("/proj/boards/qpp/quad_power_profiler.kicad_sch", "channel.kicad_sch"))
      .toBe("/proj/boards/qpp/channel.kicad_sch");
    expect(resolveSheetPath("/proj/fast-computer-condom.kicad_sch", "sch/USB_Output.kicad_sch"))
      .toBe("/proj/sch/USB_Output.kicad_sch");
    expect(resolveSheetPath("/proj/sch/USB_Output.kicad_sch", "../fast-computer-condom.kicad_sch"))
      .toBe("/proj/fast-computer-condom.kicad_sch");
    expect(resolveSheetPath("/proj/sch/USB_Output.kicad_sch", "/proj/fast-computer-condom.kicad_sch"))
      .toBe("/proj/fast-computer-condom.kicad_sch");
  });

  test("parses DRC/ERC violations with coordinates", () => {
    const v = parseCheckViolations({
      violations: [
        { id: "d1", severity: "error", rule: "clearance", description: "Clearance < 0.15mm", at: [12.3, 45.6] },
        { id: "d2", severity: "warning", code: "silk_over_copper", message: "Silkscreen overlaps pad", x_mm: 1, y_mm: 2 },
      ],
    });
    expect(v.length).toBe(2);
    expect(v[0]).toMatchObject({ id: "d1", severity: "error", rule: "clearance", xMm: 12.3, yMm: 45.6 });
    expect(v[1]).toMatchObject({ id: "d2", severity: "warning", rule: "silk_over_copper", xMm: 1, yMm: 2 });
  });

  test("routes keyboard shortcuts per document kind and formats coordinates", () => {
    expect(shortcutToAction({ key: "x" }, "pcb")).toEqual({ type: "tool", tool: "track" });
    expect(shortcutToAction({ key: "w" }, "pcb")).toBeNull();
    expect(shortcutToAction({ key: "w" }, "schematic")).toEqual({ type: "tool", tool: "wire" });
    expect(shortcutToAction({ key: "z", ctrlKey: true }, "pcb")).toEqual({ type: "undo" });
    expect(shortcutToAction({ key: "z", ctrlKey: true, shiftKey: true }, "pcb")).toEqual({ type: "redo" });
    expect(shortcutToAction({ key: "s", ctrlKey: true }, "schematic")).toEqual({ type: "save" });
    expect(formatCoord(2.54, "mm")).toBe("2.54 mm");
    expect(formatCoord(2.54, "mil")).toBe("100.0 mil");
  });

  test("applying an untouched form changes nothing, and never blanks a value the scene lacks", () => {
    const bare: BloodSceneItem = { uuid: "u", kind: 1, ref: "R1", xNm: 12_500_000, yNm: 24_000_000, angleDeg: 90 };
    const form = { xMm: 12.5, yMm: 24, rot: 90, value: "", footprint: "", fields: { MPN: "" } };
    expect(buildPropertiesOp(bare, form).ops).toEqual([]);
    expect(buildPropertiesOp(bare, { ...form, rot: 0 }).ops).toEqual([{ set: { id: "u", rot: 0 } }]);
    // Emptying a value that was shown is a real edit.
    expect(buildPropertiesOp({ ...bare, value: "10k" }, form).ops).toEqual([{ set: { id: "u", value: "" } }]);
    expect(buildPropertiesOp(bare, { ...form, yMm: 25 }).ops).toEqual([{ move: { id: "u", at: [12.5, 25] } }]);
  });

  test("only a real report can be a clean one", () => {
    expect(isCheckReport(null)).toBe(false);
    expect(isCheckReport({ ops: [], saved: false })).toBe(false);
    expect(isCheckReport({ violations: [] })).toBe(true);
    const drc = parseCheckViolations({
      violations: [{ type: "clearance", severity: "error", description: "Too close",
        items: [{ description: "Pad 1 of R1", pos: { x: 3, y: 4 } }] }],
      unconnected_items: [{ type: "unconnected_items", severity: "error", items: [] }],
      schematic_parity: [{ type: "missing_footprint", severity: "warning", items: [] }],
    });
    expect(drc.map((v) => v.rule)).toEqual(["clearance", "unconnected_items", "missing_footprint"]);
    expect(drc[0]).toMatchObject({ xMm: 3, yMm: 4, items: ["Pad 1 of R1"] });
    expect(parseCheckViolations({ sheets: [{ violations: [{ type: "pin_not_connected" }] }] }).length).toBe(1);
  });

  test("an edit KiCad did not save says why", () => {
    expect(unsavedReason({ saved: "/b.kicad_pcb" })).toBe("");
    expect(unsavedReason({ saved: false, not_saved: "The person has unsaved work" })).toBe("The person has unsaved work");
    expect(unsavedReason({ ok: true, not_saved: "Nothing to write" })).toBe("Nothing to write");
    expect(unsavedReason({ saved: false })).not.toBe("");
  });

  test("KiCad 10 layer names override legacy IDs on a six-layer board", () => {
    const { layers } = normalizeBloodSceneReply({ layers: [
      { id: 0, name: "F.Cu" }, { id: 4, name: "In1.Cu" }, { id: 6, name: "In2.Cu" },
      { id: 8, name: "In3.Cu" }, { id: 10, name: "In4.Cu" }, { id: 2, name: "B.Cu" },
      { id: 1, name: "F.Mask" }, { id: 3, name: "B.Mask" }, { id: 5, name: "F.SilkS" },
      { id: 31, name: "F.CrtYd" }, { id: 35, name: "F.Fab" },
    ] }, "pcb");
    expect(layers.map(l => l.id)).toEqual([12, 11, 10, 9, 8, 5, 14, 4, 16, 17, 18]);
  });

  test("the layer panel uses the drawing's layer indexes", () => {
    const { layers, presentMask } = normalizeBloodSceneReply({ layers: [{ id: 0, name: "F.Cu" }, { id: 2, name: "B.Cu" }] }, "pcb");
    expect(layers.map((l) => l.id)).toEqual([12, 5]);
    expect(presentMask).toBe((1 << 12) | (1 << 5));
  });
});
