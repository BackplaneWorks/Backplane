import { describe, expect, it } from "bun:test";
import {
  SheetHierarchyState,
  activeSheetIndex,
  ancestorIndices,
  childSheetsOf,
  cleanSheetPath,
  parentSheetIndex,
  parseSheetRows,
  pickSheetHit,
  resolveProjectSheetPath,
  sheetHitsFor,
  sheetTargetFromInfo,
  isLiveSchematicKey,
  shouldEnterSheetOnClick,
} from "../src/viewers/sheets-model";

const MULTI_ROWS = [
  "0\t0\tmain.kicad_sch\t/proj/main.kicad_sch",
  "1\t0\tPower\t/proj/sub/power.kicad_sch",
  "2\t0\tRegulators\t/proj/sub/../shared/reg.kicad_sch",
  "2\t1\tLoopBack\t/proj/main.kicad_sch",
  "1\t0\tChannel A\t/proj/ch.kicad_sch",
  "1\t0\tChannel B\t/proj/ch.kicad_sch",
].join("\n");

const MULTI_BOXES = [
  "/proj/main.kicad_sch\t10 20 60 50\t70 20 120 50\t70 60 120 90",
  "/proj/sub/power.kicad_sch\t45 45 15 25\t50 25 80 45",
].join("\n");

describe("web schematic sub-sheet model", () => {
  it("parses pre-order rows, boxes in um (normalized min/max), and parent-relative paths", () => {
    const sheets = parseSheetRows(MULTI_ROWS, MULTI_BOXES, "/proj/sub/power.kicad_sch\tU1\tR1");
    expect(sheets.length).toBe(6);
    expect(sheets[1].boxUm).toEqual([10_000, 20_000, 60_000, 50_000]);
    expect(sheets[2].file).toBe("/proj/shared/reg.kicad_sch");
    expect(sheets[2].boxUm).toEqual([15_000, 25_000, 45_000, 45_000]);
    expect(sheets[1].refs.has("U1")).toBe(true);
    expect(sheets[4].id).not.toBe(sheets[5].id);
  });

  it("hit-tests direct non-cycle child sheet boxes and selects smallest overlapping box", () => {
    const sheets = parseSheetRows(MULTI_ROWS, MULTI_BOXES);
    const rootHits = sheetHitsFor(sheets, 0);
    expect(pickSheetHit(rootHits, 30_000, 35_000)).toBe(sheets[1].id);
    expect(pickSheetHit(rootHits, 90_000, 35_000)).toBe(sheets[4].id);
    expect(pickSheetHit(rootHits, 90_000, 75_000)).toBe(sheets[5].id);
    expect(pickSheetHit(rootHits, 5_000, 5_000)).toBeNull();

    // Nested Power -> Regulators hits; cycle LoopBack is excluded
    const powerHits = sheetHitsFor(sheets, 1);
    expect(powerHits.length).toBe(1);
    expect(pickSheetHit(powerHits, 25_000, 35_000)).toBe(sheets[2].id);
    expect(pickSheetHit(powerHits, 65_000, 35_000)).toBeNull();

    // Smallest nested box wins
    const ov = parseSheetRows(
      "0\t0\tr.kicad_sch\t/p/r.kicad_sch\n1\t0\tBig\t/p/big.kicad_sch\n1\t0\tSmall\t/p/small.kicad_sch",
      "/p/r.kicad_sch\t0 0 100 100\t20 20 40 40",
    );
    const ovHits = sheetHitsFor(ov, 0);
    expect(pickSheetHit(ovHits, 30_000, 30_000)).toBe(ov[2].id);
    expect(pickSheetHit(ovHits, 5_000, 5_000)).toBe(ov[1].id);
  });

  it("tracks multi-level parent, ancestors, and multi-instance sheet selection", () => {
    const sheets = parseSheetRows(MULTI_ROWS, MULTI_BOXES);
    expect(activeSheetIndex(sheets, "", "", "/proj")).toBe(0);
    expect(activeSheetIndex(sheets, "/proj/shared/reg.kicad_sch", "", "/proj")).toBe(2);
    expect(parentSheetIndex(sheets, 2)).toBe(1);
    expect(parentSheetIndex(sheets, 1)).toBe(0);
    expect(parentSheetIndex(sheets, 0)).toBe(-1);
    expect(ancestorIndices(sheets, 2)).toEqual([0, 1, 2]);
    // Multi-instance disambiguation
    expect(activeSheetIndex(sheets, "/proj/ch.kicad_sch", sheets[5].id, "/proj")).toBe(5);
    expect(activeSheetIndex(sheets, "/proj/ch.kicad_sch", "", "/proj", "Channel B")).toBe(5);
  });

  it("scopes SheetHierarchyState per project root, guards stale gens, and resets on reconnect", () => {
    const state = new SheetHierarchyState();
    expect(state.receive("", "/projA", "5", MULTI_ROWS, MULTI_BOXES)).toBe(true);
    expect(state.sheetsFor("/projA").length).toBe(6);
    expect(state.sheetsFor("/projB").length).toBe(0);
    // Non-empty slot (history/tile) is ignored
    expect(state.receive("tile-1", "/projA", "9", "0\t0\tx\t/projA/x.kicad_sch")).toBe(false);
    // Stale older gen is ignored
    expect(state.receive("", "/projA", "2", "0\t0\told\t/projA/old.kicad_sch")).toBe(false);
    expect(state.sheetsFor("/projA").length).toBe(6);
    // Reconnect resets generation floor
    state.resetGenerations();
    expect(state.receive("", "/projA", "1", "0\t0\tfresh\t/projA/fresh.kicad_sch")).toBe(true);
    expect(state.sheetsFor("/projA").length).toBe(1);
  });

  it("resolves inspector Open sheet targets including parent-relative and Windows paths, and rejects escapes", () => {
    const sheets = parseSheetRows(MULTI_ROWS, MULTI_BOXES);
    expect(sheetTargetFromInfo("sheet;name=Channel B;file=ch.kicad_sch", sheets, 0, "/proj/main.kicad_sch", "/proj"))
      .toEqual({ idOrPath: sheets[5].id, name: "Channel B" });
    expect(sheetTargetFromInfo("sheet;name=Regulators;file=../shared/reg.kicad_sch", sheets, 1, "/proj/sub/power.kicad_sch", "/proj"))
      .toEqual({ idOrPath: sheets[2].id, name: "Regulators" });
    expect(sheetTargetFromInfo("sheet;name=Evil;file=../../etc/passwd.kicad_sch", sheets, 1, "/proj/sub/power.kicad_sch", "/proj"))
      .toBeNull();
    expect(sheetTargetFromInfo("symbol;ref=R1;value=10k", sheets, 0, "/proj/main.kicad_sch", "/proj"))
      .toBeNull();

    // Windows paths
    expect(cleanSheetPath("C:\\proj\\sub\\..\\io.kicad_sch")).toBe("C:/proj/io.kicad_sch");
    expect(resolveProjectSheetPath("sub\\io.kicad_sch", "C:\\proj\\main.kicad_sch", "C:\\proj")).toBe("C:/proj/sub/io.kicad_sch");
    const winSheets = parseSheetRows("0\t0\tmain.kicad_sch\tC:\\proj\\main.kicad_sch\n1\t0\tIO\tC:\\proj\\sub\\io.kicad_sch", "C:\\proj\\main.kicad_sch\t10 10 50 40");
    expect(pickSheetHit(sheetHitsFor(winSheets, 0), 25_000, 25_000)).toBe(winSheets[1].id);
  });

  it("preserves edge sheet-pin/wire single-click probing while entering sheet on body click or any double-click", () => {
    expect(shouldEnterSheetOnClick(false, null)).toBe(true);
    expect(shouldEnterSheetOnClick(false, 1)).toBe(true);  // sheet fill
    expect(shouldEnterSheetOnClick(false, 3)).toBe(true);  // sheet border
    expect(shouldEnterSheetOnClick(false, 22)).toBe(false); // sheet pin on edge
    expect(shouldEnterSheetOnClick(false, 14)).toBe(false); // wire on edge
    expect(shouldEnterSheetOnClick(true, 22)).toBe(true);   // double-click enters
    expect(shouldEnterSheetOnClick(true, 14)).toBe(true);
    expect(isLiveSchematicKey("1|/proj|")).toBe(true);
    expect(isLiveSchematicKey("1|/proj|/proj/sub/power.kicad_sch")).toBe(true);
    expect(isLiveSchematicKey("1|/proj|git\tHEAD~1\tsub/power.kicad_sch")).toBe(false);
    expect(isLiveSchematicKey("1|/proj|diff\nabc\t1\tsub/power.kicad_sch")).toBe(false);
  });
});
