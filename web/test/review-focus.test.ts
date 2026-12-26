import { describe, expect, mock, test } from "bun:test";
import { resolveReviewFocus, type ReviewSceneItemLike } from "../src/viewers/review-focus";

mock.module("virtual:i18n", () => ({ CATALOGS: { en: {} } }));
const { matchesReviewFocusPath } = await import("../src/viewers/kicad-editor");

const ITEMS: ReviewSceneItemLike[] = [
  { uuid: "u1", ref: "U1", net: "USB_DP", xNm: 10_000_000, yNm: 20_000_000, x0Nm: 8_000_000, y0Nm: 18_000_000, x1Nm: 12_000_000, y1Nm: 22_000_000 },
  { uuid: "t1", net: "USB_DP", x0Nm: 12_000_000, y0Nm: 20_000_000, x1Nm: 25_000_000, y1Nm: 20_000_000 },
  { uuid: "r1", ref: "R1", net: "GND", xNm: 50_000_000, yNm: 50_000_000 },
];

describe("review-focus pure resolver", () => {
  test("resolves nets, footprints, callouts by ref/net/xy, legend, and auto-zoom bbox", () => {
    const res = resolveReviewFocus(
      {
        title: "USB differential pair review",
        nets: ["USB_DP"],
        footprints: ["U1"],
        dim_others: true,
        show_ratsnest: true,
        show_legend: true,
        callouts: [
          { ref: "U1", label: "Check ESD distance" },
          { net: "USB_DP", label: "90R diff pair" },
          { x: 18, y: 24, label: "Via stitch here" },
        ],
      },
      ITEMS
    );

    expect(res.active).toBe(true);
    expect(res.title).toBe("USB differential pair review");
    expect(res.dimOthers).toBe(true);
    expect(res.showRatsnest).toBe(true);
    expect(Array.from(res.focusedItemIndices).sort()).toEqual([0, 1]);
    expect(res.callouts.length).toBe(3);
    expect(res.callouts[0]).toMatchObject({ xMm: 10, yMm: 20, label: "Check ESD distance" });
    expect(res.callouts[1]).toMatchObject({ xMm: 10, yMm: 20, label: "90R diff pair" });
    expect(res.callouts[2]).toMatchObject({ xMm: 18, yMm: 24, label: "Via stitch here" });
    expect(res.legend.map((l) => `${l.kind}:${l.name}:${l.count}`)).toEqual(["net:USB_DP:2", "footprint:U1:1"]);
    expect(res.bboxMm).not.toBeNull();
    expect(res.bboxMm![0]).toBeLessThan(8);
    expect(res.bboxMm![2]).toBeGreaterThan(25);
  });

  test("honors explicit bbox focus and clears cleanly when inactive", () => {
    const explicit = resolveReviewFocus(
      { active: true, nets: ["GND"], focus: [1, 2, 30, 40] },
      ITEMS
    );
    expect(explicit.bboxMm).toEqual([1, 2, 30, 40]);

    const cleared = resolveReviewFocus(null, ITEMS);
    expect(cleared.active).toBe(false);
    expect(cleared.focusedItemIndices.size).toBe(0);
    expect(cleared.callouts).toEqual([]);
    expect(cleared.bboxMm).toBeNull();
  });

  test("matchesReviewFocusPath filters pushes to the active document path", () => {
    expect(matchesReviewFocusPath("/proj/a.kicad_pcb", "/proj/a.kicad_pcb")).toBe(true);
    expect(matchesReviewFocusPath("/proj/b.kicad_pcb", "/proj/a.kicad_pcb")).toBe(false);
    expect(matchesReviewFocusPath(undefined, "/proj/a.kicad_pcb")).toBe(true);
    expect(matchesReviewFocusPath("C:\\proj\\a.kicad_pcb", "C:/proj/a.kicad_pcb")).toBe(true);
  });
});
