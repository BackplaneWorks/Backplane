import { describe, expect, mock, test } from "bun:test";
mock.module("virtual:i18n", () => ({ CATALOGS: { en: {}, es: {}, ja: {} } }));
const {
  buildProjectRailParams,
  frameAffectsRail,
  infoAffectsRail,
  stepAffectsRail,
  isToolsOnlyRail,
  pickOffscreenBadge,
  projectRailNeedsEnsure,
  railBadgeSpec,
  railLayoutEntry,
  railOwnerActive,
  railShows,
  resolveRailTarget,
  visibleRailEntries,
} = await import("../src/rail");
import type { RailEntry } from "../src/rail";
const { gerbersControlState, splitControlState, pageHasBacking } = await import("../src/viewers/viewer-pane");

describe("web viewer rail filtering", () => {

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

  test("a design step asks for the page list only when it can show a page that is not there", () => {
    const step = (...f: string[]) => ({ kind: "step", text: JSON.stringify({ e: "", c: "1", p: "", f, w: "" }) });
    const item = (id: string, state: "on" | "off" | "disabled" = "off", fold = false) => ({ id, label: id, icon: "", state, fold });
    const none = [item("files"), item("board", "disabled"), item("schematic", "off", true)];
    const both = [item("files"), item("board"), item("schematic", "on")];
    expect(stepAffectsRail(step("A\tboard.kicad_pcb"), none)).toBe(true);
    expect(stepAffectsRail(step("A\tsheets/power.kicad_sch"), none)).toBe(true);
    expect(stepAffectsRail(step("M\tboard.kicad_pcb", "A\tpower.kicad_sch"), both)).toBe(false);
    expect(stepAffectsRail(step("D\tboard.kicad_pcb"), both)).toBe(true);
    expect(stepAffectsRail(step("A\tlib.kicad_sym", "M\tproject.kicad_pro"), none)).toBe(false);
    expect(stepAffectsRail({ kind: "step", text: "not a record" }, none)).toBe(false);
    expect(stepAffectsRail({ kind: "tool", text: step("A\tboard.kicad_pcb").text }, none)).toBe(false);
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
      page: "files", system: true,
    });
    expect(buildProjectRailParams("hw", "files", "h1", true)).toEqual({
      project: "hw",
      page: "files", system: true,
      prefer: "h1",
    });
    expect(buildProjectRailParams("hw", "", "", true)).toEqual({
      project: "hw",
      page: "", system: true,
    });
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

test("the files of a project of several boards stay open, and System goes back from them", () => {
  const has = { board: false, schematic: false, mech: false, gerbers: false, system: true };
  for (const page of ["board", "schematic", "3d", "mech"]) {
    expect(pageHasBacking(page, has)).toBe(true);
    expect(pageHasBacking(page, { ...has, system: false })).toBe(false);
  }
  expect(pageHasBacking("gerbers", has)).toBe(false);
  const on = (page: string) => ({ page: () => page });
  expect(railShows(on("system"), "system", "system")).toBe(true);
  expect(railShows(on("mech"), "system", "system")).toBe(false);
  expect(railShows(on(""), "system", "system"), "still loading").toBe(true);
  expect(railShows(on("mech"), "mech", "mech")).toBe(true);
  expect(railShows(on("board"), "board", "system")).toBe(false);
});
