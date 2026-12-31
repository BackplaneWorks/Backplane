import { expect, test } from "bun:test";
import { PaneDestination } from "../src/viewers/host-pane-state";

test("System keeps its rail button when reconnecting to the assembly or a member board", () => {
  const pane = new PaneDestination("system");
  pane.navigate("mech", "system/rack.kicad_mbasm");
  expect(pane).toMatchObject({ rail: "system", page: "mech", target: { path: "system/rack.kicad_mbasm" } });
  pane.navigate("board", "boards/display.kicad_pcb");
  expect(pane).toMatchObject({ rail: "system", page: "board", target: { path: "boards/display.kicad_pcb" } });
  pane.navigate("system", "");
  expect(pane.target).toBeUndefined();
  expect(pane.page).toBe("system");
});

test("a header refresh retains a linked line until another file is chosen", () => {
  const pane = new PaneDestination("files", { path: "a.txt", line: 23 });
  pane.navigate("files", "a.txt");
  expect(pane.target?.line).toBe(23);
  pane.navigate("files", "b.txt");
  expect(pane.target).toEqual({ path: "b.txt" });
});

test("split panes keep separate selections even on the same viewer page", () => {
  const primary = new PaneDestination("files");
  const secondary = new PaneDestination("system");
  primary.navigate("mech", "part.step");
  secondary.navigate("mech", "system.kicad_mbasm");
  primary.navigate("files", "");
  expect(secondary.target?.path).toBe("system.kicad_mbasm");
  expect(secondary.page).toBe("mech");
});
