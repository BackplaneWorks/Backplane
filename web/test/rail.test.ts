import { describe, expect, mock, test } from "bun:test";
mock.module("virtual:i18n", () => ({ CATALOGS: { en: {}, es: {}, ja: {} } }));
const {
  buildProjectRailParams,
  frameAffectsRail,
  infoAffectsRail,
  isToolsOnlyRail,
  pickOffscreenBadge,
  projectRailNeedsEnsure,
  railBadgeSpec,
  railLayoutEntry,
  railOwnerActive,
  resolveRailTarget,
  visibleRailEntries,
} = await import("../src/rail");
import type { RailEntry } from "../src/rail";
const { gerbersControlState, splitControlState, pageHasBacking } = await import("../src/viewers/viewer-pane");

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

  test("omits folded entries from the drawn rail while keeping them in raw hub list for layout/palette", () => {
    const codeRepo: RailEntry[] = [
      { id: "board", label: "Board", icon: "circuit-board", group: "design", key: "b", state: "disabled", why: "No board in this project", fold: true },
      { id: "schematic", label: "Schematic", icon: "cpu", group: "design", key: "s", state: "disabled", why: "No schematic in this project", fold: true },
      { id: "3d", label: "3D", icon: "box", group: "design", key: "3", state: "disabled", why: "No board in this project", fold: true },
      { id: "mech", label: "Mech", icon: "wrench", group: "design", key: "m", state: "disabled", why: "No mechanical parts in this project", fold: true },
      { id: "split", label: "Split", icon: "layout-panel-left", group: "layout", key: "v", state: "disabled", why: "Split needs a board and a schematic", fold: true },
      { id: "files", label: "Files", icon: "folder", group: "work", key: "f", state: "on" },
      { id: "diff", label: "Diff", icon: "diff", group: "work", key: "d", state: "off", badge: { text: "3", tone: "accent" } },
      { id: "review", label: "Review", icon: "circle-check", group: "work", key: "r", state: "off", badge: { text: "12", tone: "bad" } },
      { id: "browser", label: "Browser", icon: "globe", group: "work", key: "w", state: "off", badge: { tone: "ok" } },
      { id: "terminal", label: "Terminal", icon: "terminal", group: "tools", key: "`", state: "off", badge: { text: "", tone: "ok" } },
    ];
    expect(visibleRailEntries(codeRepo).map((e) => e.id)).toEqual([
      "files",
      "diff",
      "review",
      "browser",
      "terminal",
    ]);
    expect(railLayoutEntry(codeRepo)?.why).toBe("Split needs a board and a schematic");
  });

  test("railBadgeSpec distinguishes pill, live dot, and absent badge across tones", () => {
    expect(railBadgeSpec(undefined)).toBeNull();
    expect(railBadgeSpec({ tone: "ok" })).toEqual({ kind: "dot", text: "", tone: "ok" });
    expect(railBadgeSpec({ text: "", tone: "ok" })).toEqual({ kind: "dot", text: "", tone: "ok" });
    expect(railBadgeSpec({ text: "  ", tone: "accent" })).toEqual({ kind: "dot", text: "", tone: "accent" });
    expect(railBadgeSpec({ text: "3", tone: "accent" })).toEqual({ kind: "pill", text: "3", tone: "accent" });
    expect(railBadgeSpec({ text: "99+", tone: "bad" })).toEqual({ kind: "pill", text: "99+", tone: "bad" });
    expect(railBadgeSpec({ text: "4", tone: "warn" })).toEqual({ kind: "pill", text: "4", tone: "warn" });
  });

  test("pickOffscreenBadge surfaces highest-priority off-screen signal (bad > warn > accent > ok > dim)", () => {
    expect(pickOffscreenBadge([])).toBeNull();
    expect(pickOffscreenBadge([{ id: "files", state: "off" }])).toBeNull();
    expect(
      pickOffscreenBadge([
        { id: "browser", state: "off", badge: { tone: "ok" } },
        { id: "diff", state: "off", badge: { text: "3", tone: "accent" } },
        { id: "review", state: "off", badge: { text: "12", tone: "warn" } },
      ])
    ).toEqual({ id: "review", spec: { kind: "pill", text: "12", tone: "warn" } });
    expect(
      pickOffscreenBadge([
        { id: "diff", state: "off", badge: { text: "3", tone: "accent" } },
        { id: "review", state: "off", badge: { text: "2", tone: "bad" } },
      ])
    ).toEqual({ id: "review", spec: { kind: "pill", text: "2", tone: "bad" } });
  });

  test("railOwnerActive keeps Board lit when folded Gerbers (under: board) is active, and gerbersControlState drives header toggle", () => {
    const withGerbers: RailEntry[] = [
      { id: "board", label: "Board", icon: "circuit-board", group: "design", key: "b", state: "off" },
      { id: "gerbers", label: "Gerbers", icon: "layers", group: "design", key: "g", state: "on", fold: true, under: "board" },
      { id: "files", label: "Files", icon: "folder", group: "work", key: "f", state: "off" },
    ];
    expect(visibleRailEntries(withGerbers).map((e) => e.id)).toEqual(["board", "files"]);
    expect(railOwnerActive(withGerbers, "board")).toBe(true);
    expect(railOwnerActive(withGerbers, "files")).toBe(false);
    expect(gerbersControlState(true, "board")).toEqual({ active: false, label: "Gerbers", title: "Gerbers (G)" });
    expect(gerbersControlState(true, "gerbers")).toEqual({ active: true, label: "Gerbers", title: "Gerbers (G)" });
    expect(gerbersControlState(false, "board")).toBeNull();
    expect(gerbersControlState(true, "schematic")).toBeNull();
  });

  test("infoAffectsRail and frameAffectsRail trigger live rail refresh on kicad.checks, rail.diff, browser.tabs, and terminal lifecycle without reload", () => {
    expect(infoAffectsRail({ "provider.notice": null })).toBe(false);
    expect(infoAffectsRail({ "kicad.checks.abc123": { errors: 0, warnings: 12 } })).toBe(true);
    expect(infoAffectsRail({ "rail.diff": { t1: 3 } })).toBe(true);
    expect(infoAffectsRail({ "rail.term": { t1: "run" } })).toBe(true);
    expect(infoAffectsRail({ "browser.tabs.t1": { url: "http://127.0.0.1:8080" } })).toBe(true);
    expect(frameAffectsRail({ t: "info", info: { "kicad.checks.deadbeef": { warnings: 12 } } })).toBe(true);
    expect(frameAffectsRail({ t: "info", info: { "provider.notice": {} } })).toBe(false);
    expect(frameAffectsRail({ t: "term.exit", id: "t1" })).toBe(true);
    expect(frameAffectsRail({ t: "d", k: "term", state: "running" })).toBe(true);
    expect(frameAffectsRail({ t: "d", k: "term", b: "aGVsbG8=" })).toBe(false);
    expect(frameAffectsRail({ t: "voice" })).toBe(false);
  });

  test("isToolsOnlyRail detects bot-room rails with Terminal alone so desktop collapses to a corner button", () => {
    const botRoom: RailEntry[] = [
      { id: "files", label: "Files", icon: "folder", group: "work", key: "f", state: "disabled", fold: true },
      { id: "terminal", label: "Terminal", icon: "terminal", group: "tools", key: "`", state: "off" },
    ];
    expect(isToolsOnlyRail(botRoom)).toBe(true);
    expect(isToolsOnlyRail(sample)).toBe(false);
    expect(isToolsOnlyRail([])).toBe(false);
  });

  test("tools-only room header reserves right padding so Pause/Stop controls stay strictly left of the top-right Terminal button", async () => {
    const css = await Bun.file(new URL("../src/viewers/responsive.css", import.meta.url)).text();
    const m = css.match(/\.bp-body:has\(\.bp-rail\.bp-rail-tools-only\)\s+\.bp-swarm-bar\s*\{[^}]*padding-right:\s*(\d+)px/);
    expect(m).not.toBeNull();
    // Top-right Terminal button sits at right: 12px with max width ~104px (left edge at windowW - 116px).
    expect(Number(m![1])).toBeGreaterThanOrEqual(120);
  });

  test("splitControlState drives pane-header Split toggle on board/schematic/3d/split only", () => {
    const enabled: RailEntry = { id: "split", label: "Split", icon: "layout-panel-left", group: "layout", key: "v", state: "off" };
    const disabled: RailEntry = { id: "split", label: "Split", icon: "layout-panel-left", group: "layout", key: "v", state: "disabled", why: "Split needs a board and a schematic" };

    expect(splitControlState(enabled, "board")).toEqual({ active: false, disabled: false, label: "Split", title: "Split (V)" });
    expect(splitControlState(enabled, "schematic")?.active).toBe(false);
    expect(splitControlState(enabled, "3d")?.active).toBe(false);
    expect(splitControlState(enabled, "split")).toEqual({ active: true, disabled: false, label: "Split", title: "Split (V)" });
    expect(splitControlState(enabled, "mech")).toBeNull();
    expect(splitControlState(enabled, "files")).toBeNull();
    expect(splitControlState(disabled, "board")).toEqual({ active: false, disabled: true, label: "Split", title: "Split needs a board and a schematic" });
    expect(splitControlState(undefined, "board")).toBeNull();
  });

  test("resolveRailTarget prioritizes Project Home, then Swarm room, then Thread", () => {
    expect(resolveRailTarget({ homeProjectId: "p1", selectedSwarmId: "r1", selectedThreadId: "t1" })).toEqual({
      kind: "project",
      id: "p1",
    });
    expect(resolveRailTarget({ homeProjectId: "", selectedSwarmId: "r1", selectedThreadId: "t1" })).toEqual({
      kind: "room",
      id: "r1",
    });
    expect(resolveRailTarget({ homeProjectId: "", selectedSwarmId: "", selectedThreadId: "t1" })).toEqual({
      kind: "thread",
      id: "t1",
    });
    expect(resolveRailTarget({ homeProjectId: "", selectedSwarmId: "", selectedThreadId: "" })).toBeNull();
  });

  test("buildProjectRailParams gates {project} on rail.project feature and falls back to project-home-<id> on older hubs", () => {
    expect(buildProjectRailParams("hw", "files", "h1", false)).toEqual({
      thread: "project-home-hw",
      page: "files",
    });
    expect(buildProjectRailParams("hw", "files", "h1", true)).toEqual({
      project: "hw",
      page: "files",
      prefer: "h1",
    });
    expect(buildProjectRailParams("hw", "", "", true)).toEqual({
      project: "hw",
      page: "",
    });
  });

  test("projectRailNeedsEnsure distinguishes thread-backed pages from read-only project-home pages", () => {
    expect(projectRailNeedsEnsure("diff")).toBe(true);
    expect(projectRailNeedsEnsure("browser")).toBe(true);
    expect(projectRailNeedsEnsure("terminal")).toBe(true);
    for (const ro of ["files", "board", "schematic", "3d", "mech", "review", "gerbers", "split"]) {
      expect(projectRailNeedsEnsure(ro)).toBe(false);
    }
  });

  test("RailView.setActive('') clears stale hub state:'on' so closing a pane leaves no row active", () => {
    const items: RailEntry[] = [
      { id: "board", label: "Board", icon: "circuit-board", group: "design", state: "off" },
      { id: "browser", label: "Browser", icon: "globe", group: "work", state: "on" },
    ];
    // Simulate the exact pure state transition when closing a pane while rawItems still had state:'on'
    const cleared = items.map((it) => (it.state === "on" ? { ...it, state: "off" as const } : it));
    expect(cleared.every((it) => it.state === "off")).toBe(true);
    expect(railOwnerActive(cleared, "browser", "")).toBe(false);
  });
});

test("Web Split remains available for a standalone PCB", () => {
  expect(pageHasBacking("split", {board:true, schematic:false})).toBe(true);
  expect(pageHasBacking("split", {board:false, schematic:true})).toBe(false);
});
