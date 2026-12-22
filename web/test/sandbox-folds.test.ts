import { describe, expect, test } from "bun:test";
import { sandboxFolds } from "../src/sandbox-folds";
import type { SandboxRow } from "../src/sandbox";

describe("Settings, Sandbox folds", () => {
  const row = (label: string, more: Partial<SandboxRow> = {}): SandboxRow => ({ label, note: "", buttons: [], ...more }) as SandboxRow;
  test("projects that follow the hub fold away, one with its own profile stays, and no row is lost but the Projects heading", () => {
    const rows = [
      row("Sandbox", { intro: true }), row("Now"), row("Profile"), row("Workspace allows"), row("Strict allows"),
      row("Projects"), row("kiln", { project: "p1" }), row("lathe", { project: "p2", changed: true }),
      // a project may be called like one of the page's own rows
      row("Projects", { project: "p3" }), row("Strict allows", { project: "p4", changed: true }),
      row("What this machine can enforce"), row("Bubblewrap", { mark: "done" }),
    ];
    const f = sandboxFolds(rows);
    expect(f.shown.map((r) => r.label)).toEqual(["Sandbox", "Now", "Profile", "lathe", "Strict allows"]);
    expect(f.projects.map((r) => r.project)).toEqual(["p1", "p3"]);
    expect(f.details.map((r) => r.label)).toEqual(["Workspace allows", "Strict allows", "What this machine can enforce", "Bubblewrap"]);
    expect(f.shown.length + f.projects.length + f.details.length).toBe(rows.length - 1);
  });
});
