import { describe, expect, mock, test } from "bun:test";
mock.module("virtual:i18n", () => ({ CATALOGS: { en: {}, es: {}, ja: {} } }));
import type { MechFile } from "../src/viewers/mech-picker";
const { middle, pickRows, PICK_GROUP_MAX } = await import("../src/viewers/mech-picker");

const parts: MechFile[] = [
  { label: "robot", value: "mech/robot.sc", group: "Assemblies", kind: "Assembly", role: "assembly" },
  { label: "arm", value: "mech/arm.sc", group: "Sub-assemblies", kind: "Sub-assembly", role: "subassembly", on: true },
  { label: "plate", value: "mech/plate.sc", group: "Parts", kind: "Part", role: "part" },
  { label: "plate", value: "mech/plate.step", group: "Exports", kind: "Export", role: "export", folded: true },
  { label: "robot", value: "build/v1/robot.sc", group: "Build outputs", kind: "Build", role: "variant", folded: true },
];

describe("mech picker rows (as GPUI's pick_rows)", () => {
  test("groups in the hub's order, exports and build outputs folded", () => {
    const rows = pickRows(parts, "", new Set());
    expect(rows.filter((r) => r.t === "head").map((r) => (r.t === "head" ? [r.label, r.count, r.shut] : null))).toEqual([
      ["Assemblies", 1, false],
      ["Sub-assemblies", 1, false],
      ["Parts", 1, false],
      ["Exports", 1, true],
      ["Build outputs", 1, true],
    ]);
    expect(rows.filter((r) => r.t === "item").length).toBe(3);
    expect(pickRows(parts, "", new Set(["Exports"])).filter((r) => r.t === "item").length).toBe(4);
  });
  test("a search finds designs first; matching exports and builds stay folded under their count", () => {
    const rows = pickRows(parts, "robot", new Set());
    expect(rows.flatMap((r) => (r.t === "item" ? [r.file.value] : []))).toEqual(["mech/robot.sc"]);
    expect(rows.at(-1)).toEqual({ t: "head", label: "Build outputs", count: 1, shut: true, foldable: true });
    expect(pickRows(parts, "robot", new Set(["Build outputs"])).flatMap((r) => (r.t === "item" ? [r.file.value] : []))).toEqual(["mech/robot.sc", "build/v1/robot.sc"]);
    expect(pickRows(parts, "sub-assembly", new Set()).length).toBe(2);
  });
  test("a long group ends with how many more", () => {
    const many: MechFile[] = Array.from({ length: PICK_GROUP_MAX + 5 }, (_, i) => ({ label: `p${i}`, value: `mech/p${i}.sc`, group: "Parts" }));
    expect(pickRows(many, "", new Set()).at(-1)).toEqual({ t: "more", n: 5 });
  });
  test("paths are cut in the middle, the file name kept", () => {
    expect(middle("mech/a.sc", 40)).toBe("mech/a.sc");
    const m = middle("build/amr_robot/fixed_k_side_anchor_trial/sub/very/deep/part_name.sc", 32);
    expect(m.endsWith("/part_name.sc")).toBe(true);
    expect(m.startsWith("build/")).toBe(true);
    expect(Array.from(m).length).toBeLessThanOrEqual(32);
  });
});
