import { describe, expect, test } from "bun:test";
import { railLayoutEntry, visibleRailEntries, type RailEntry } from "../src/rail";

describe("web viewer rail filtering", () => {
  const sample: RailEntry[] = [
    { id: "board", label: "Board", icon: "circuit-board", group: "design", key: "b", state: "on", present: true },
    { id: "schematic", label: "Schematic", icon: "cpu", group: "design", key: "s", state: "off", present: true },
    { id: "3d", label: "3D", icon: "box", group: "design", key: "3", state: "off" },
    { id: "mech", label: "Mech", icon: "wrench", group: "design", key: "m", state: "off" },
    { id: "split", label: "Split", icon: "layout-panel-left", group: "layout", key: "v", state: "off" },
    { id: "files", label: "Files", icon: "folder", group: "work", key: "f", state: "off" },
    { id: "diff", label: "Diff", icon: "diff", group: "work", key: "d", state: "off" },
    { id: "review", label: "Review", icon: "circle-check", group: "work", key: "r", state: "off" },
    { id: "browser", label: "Browser", icon: "globe", group: "work", key: "w", state: "off" },
    { id: "terminal", label: "Terminal", icon: "terminal", group: "tools", key: "`", state: "off" },
    { id: "commands", label: "Commands", icon: "search", group: "tools", key: "k", state: "off" },
  ];

  test("omits layout entries (Split) and legacy commands while keeping Mech in design", () => {
    const visible = visibleRailEntries(sample);
    expect(visible.map((e) => e.id)).toEqual([
      "board",
      "schematic",
      "3d",
      "mech",
      "files",
      "diff",
      "review",
      "browser",
      "terminal",
    ]);
    expect(visible.filter((e) => e.group === "design").map((e) => e.id)).toEqual([
      "board",
      "schematic",
      "3d",
      "mech",
    ]);
    expect(visible.some((e) => e.group === "layout")).toBe(false);
  });

  test("exposes layout entry metadata for pane-header layout controls", () => {
    const split = railLayoutEntry(sample);
    expect(split?.id).toBe("split");
    expect(split?.group).toBe("layout");
    expect(split?.key).toBe("v");
  });

  test("drops split even from older hubs where group might differ", () => {
    const legacy: RailEntry[] = [
      { id: "board", label: "Board", icon: "circuit-board", group: "design", state: "off" },
      { id: "split", label: "Split", icon: "layout-panel-left", group: "design", state: "off" },
    ];
    expect(visibleRailEntries(legacy).map((e) => e.id)).toEqual(["board"]);
  });
});
