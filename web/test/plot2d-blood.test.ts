import { describe, expect, test } from "bun:test";
import {
  applyLayerPreset,
  layerHidden,
  LAYER_PRESETS,
  sanitizeGlyphText,
  snapToGridMm,
} from "../src/viewers/plot2d";
import {
  bloodLayerIndexAndColor,
  decodeBloodFfiSceneFrame,
  decodeBloodSceneFrame,
} from "../src/viewers/cbor";

describe("plot2d Backplane-eCAD extensions", () => {
  test("applyLayerPreset computes front, back, copper, silk, and all masks", () => {
    const present = (1 << 5) | (1 << 12) | (1 << 16) | (1 << 22) | (1 << 23);
    expect(LAYER_PRESETS.map((p) => p.id)).toEqual([
      "all",
      "front",
      "back",
      "copper",
      "silk",
    ]);

    const all = applyLayerPreset("all", present);
    expect(all.off).toBe(0);
    expect(all.lift).toBe(255);

    const front = applyLayerPreset("front", present);
    expect((front.off >>> 5) & 1).toBe(1); // B.Cu hidden
    expect((front.off >>> 12) & 1).toBe(0); // F.Cu visible
    expect((front.off >>> 22) & 1).toBe(0); // Edge.Cuts visible
    expect(front.lift).toBe(12);

    const back = applyLayerPreset("back", present);
    expect((back.off >>> 12) & 1).toBe(1); // F.Cu hidden
    expect((back.off >>> 5) & 1).toBe(0); // B.Cu visible
    expect(back.lift).toBe(5);

    const copper = applyLayerPreset("copper", present);
    expect((copper.off >>> 16) & 1).toBe(1); // F.SilkS hidden
    expect((copper.off >>> 12) & 1).toBe(0); // F.Cu visible
    expect((copper.off >>> 23) & 1).toBe(0); // Vias visible
  });

  test("snapToGridMm rounds to nearest grid increment", () => {
    const [x, y] = snapToGridMm(10.12, 20.64, 1.27);
    expect(x).toBeCloseTo(10.16, 4);
    expect(y).toBeCloseTo(20.32, 4);
    expect(snapToGridMm(1.23, 4.56, 0)).toEqual([1.23, 4.56]);
  });

  test("sanitizeGlyphText removes replacement chars and control bytes", () => {
    expect(sanitizeGlyphText("  U1\uFFFD · \x07routing\x00  ")).toBe("U1 · routing");
  });

  test("decodeBloodSceneFrame converts mm primitives into Plot2DFrame chunks", () => {
    const frame = decodeBloodSceneFrame({
      key: "blood:board.kicad_pcb",
      fam: "pcb",
      thickMm: 1.6,
      prims: [
        {
          kind: "line",
          layer: 12,
          color: 0xc83434,
          widthMm: 0.25,
          ptsMm: [10, 20, 30, 40],
          info: 1,
        },
        {
          kind: "circle",
          layer: 23,
          color: 0xe0e0e0,
          widthMm: 0.6,
          ptsMm: [30, 40],
          filled: true,
          info: 2,
        },
        {
          kind: "poly",
          layer: 12,
          color: 0xc83434,
          ptsMm: [0, 0, 5, 0, 5, 5, 0, 5],
          filled: true,
          info: 3,
        },
      ],
    });

    expect(frame.key).toBe("blood:board.kicad_pcb");
    expect(frame.thick).toBe(1600);
    expect(frame.chunks.length).toBe(3);
    expect(frame.box).toEqual([0, 0, 30_000, 40_000]);
  });

  test("decodeBloodFfiSceneFrame decodes host kicad.blood.scene nm payload", () => {
    const frame = decodeBloodFfiSceneFrame(
      {
        info: { kind: 1, revision: 4, x0: 0, y0: 0, x1: 50_000_000, y1: 30_000_000 },
        layers: [
          { id: 0, name: "F.Cu" },
          { id: 44, name: "Edge.Cuts" },
        ],
        points: [
          { x: 0, y: 0 },
          { x: 50_000_000, y: 0 },
          { x: 50_000_000, y: 30_000_000 },
          { x: 0, y: 30_000_000 },
        ],
        primitives: [
          {
            kind: 1,
            layer: 0,
            item: 7,
            flags: 0,
            x0: 5_000_000,
            y0: 5_000_000,
            x1: 25_000_000,
            y1: 5_000_000,
            x2: 0,
            y2: 0,
            width: 250_000,
            first: 0,
            count: 0,
          },
          {
            kind: 4,
            layer: 44,
            item: 8,
            flags: 0,
            x0: 0,
            y0: 0,
            x1: 0,
            y1: 0,
            x2: 0,
            y2: 0,
            width: 100_000,
            first: 0,
            count: 4,
          },
        ],
      },
      "blood:ffi:test"
    );

    expect(frame.key).toBe("blood:ffi:test");
    expect(frame.fam).toBe("pcb");
    expect(frame.box).toEqual([0, 0, 50_000, 30_000]);
    expect(frame.chunks.length).toBe(2);
    expect(frame.chunks.map((c) => c.layer).sort((a, b) => a - b)).toEqual([12, 22]);
  });

  test("additional copper and user layer visibility never wraps onto base layers", () => {
    const [inner] = bloodLayerIndexAndColor(16, "In7.Cu");
    const [user] = bloodLayerIndexAndColor(39, "User.1");
    const masks = { off: 1, dim: 0, lift: 255, hidden: new Set([user]) };
    expect(layerHidden(masks, 0)).toBe(true);
    expect(layerHidden(masks, inner)).toBe(false);
    expect(layerHidden(masks, user)).toBe(true);
    expect(layerHidden(masks, user % 32)).toBe(false);
  });

  test("bloodLayerIndexAndColor maps inner copper, paste, fab, user, and unknown layers accurately", () => {
    expect(bloodLayerIndexAndColor(0, "F.Cu")[0]).toBe(12);
    expect(bloodLayerIndexAndColor(31, "B.Cu")[0]).toBe(5);
    expect(bloodLayerIndexAndColor(1, "In1.Cu")[0]).toBe(11);
    expect(bloodLayerIndexAndColor(2, "In2.Cu")[0]).toBe(10);
    expect(bloodLayerIndexAndColor(6, "In6.Cu")[0]).toBe(6);
    expect(bloodLayerIndexAndColor(39, "F.Mask")[0]).toBe(14);
    expect(bloodLayerIndexAndColor(35, "F.Paste")[0]).toBe(15);
    expect(bloodLayerIndexAndColor(34, "B.Paste")[0]).toBe(2);
    expect(bloodLayerIndexAndColor(49, "F.Fab")[0]).toBe(18);
    expect(bloodLayerIndexAndColor(48, "B.Fab")[0]).toBe(0);
    expect(bloodLayerIndexAndColor(40, "Dwgs.User")[0]).toBe(19);
    expect(bloodLayerIndexAndColor(41, "Cmts.User")[0]).toBe(20);
    expect(bloodLayerIndexAndColor(45, "Margin")[0]).toBe(21);
    expect(bloodLayerIndexAndColor(44, "Edge.Cuts")[0]).toBe(22);
    expect(bloodLayerIndexAndColor(999, "Custom.Unknown")[0]).toBe(19); // Dwgs.User, never F.Cu
  });

  test("decodeBloodFfiSceneFrame decodes KB_PRIM_TEXT (kind 5) into frame.texts", () => {
    const frame = decodeBloodFfiSceneFrame({
      info: { kind: 3, revision: 1, x0: 0, y0: 0, x1: 100_000_000, y1: 80_000_000 },
      layers: [{ id: 2011, name: "Reference" }],
      primitives: [
        {
          kind: 5,
          layer: 2011,
          item: 1,
          flags: 8,
          x0: 12_000_000,
          y0: 34_000_000,
          x1: 1_270_000,
          y1: 1_270_000,
          x2: 900,
          y2: 0,
          width: 150_000,
          first: 0,
          count: 2,
          text: "U1\uFFFD",
        },
      ],
    });
    expect(frame.fam).toBe("sch");
    expect(frame.texts?.length).toBe(1);
    expect(frame.texts?.[0].text).toBe("U1");
    expect(frame.texts?.[0].x).toBe(12_000);
    expect(frame.texts?.[0].y).toBe(34_000);
    expect(frame.texts?.[0].angleDeg).toBe(90);
  });
});
