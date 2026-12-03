import { describe, expect, mock, test } from "bun:test";
import { readFileSync } from "node:fs";
import { join } from "node:path";

mock.module("virtual:i18n", () => ({ CATALOGS: {} }));
const { statusPillOf } = await import("../src/sidebar");

const root = join(import.meta.dir, "..");
const sidebarSrc = readFileSync(join(root, "src/sidebar.ts"), "utf8");
const appSrc = readFileSync(join(root, "src/app.ts"), "utf8");
const lifecycleCss = readFileSync(join(root, "src/sidebar-lifecycle.css"), "utf8");

describe("SidebarView lifecycle parity (Wire v1)", () => {
  test("statusPillOf handles Background, Limit, and hardware wait tags cleanly", () => {
    expect(statusPillOf({ label: "Background", tone: "wait" })).toEqual({ icon: "◌", label: "Background", tone: "wait" });
    expect(statusPillOf({ label: "Limit", tone: "wait" })).toEqual({ icon: "◌", label: "Limit", tone: "wait" });
    expect(statusPillOf({ label: "Fab", tone: "wait" })).toEqual({ icon: "◷", label: "Fab", tone: "wait" });
    expect(statusPillOf({ label: "Parts", tone: "wait" })).toEqual({ icon: "◷", label: "Parts", tone: "wait" });
    expect(statusPillOf({ label: "Print", tone: "wait" })).toEqual({ icon: "◷", label: "Print", tone: "wait" });
    expect(statusPillOf({ label: "Review", tone: "wait" })).toEqual({ icon: "◷", label: "Review", tone: "wait" });
    expect(statusPillOf({ label: "Bench", tone: "wait" })).toEqual({ icon: "◷", label: "Bench", tone: "wait" });
  });

  test("sidebar.ts renders Waiting section, compact Running, unread Recent, due-wait actions, and Bench age/settle", () => {
    expect(sidebarSrc).toContain('sec.kind === "waiting"');
    expect(sidebarSrc).toContain("renderWaitingProjectRow");
    expect(sidebarSrc).toContain("bp-run-compact");
    expect(sidebarSrc).toContain("bp-row-unread");
    expect(sidebarSrc).toContain("bp-row-read");
    expect(sidebarSrc).toContain("bp-wait-due-acts");
    expect(sidebarSrc).toContain("bp-proj-status-need");
    expect(sidebarSrc).toContain("bp-proj-status-run");
    expect(sidebarSrc).toContain("bp-proj-age");
    expect(sidebarSrc).toContain("bp-proj-settle-btn");
    expect(sidebarSrc).toContain("sec.headAction");
    expect(sidebarSrc).toContain("appendSectionSummary");
    expect(sidebarSrc).toContain('sec.kind === "note"');
    expect(sidebarSrc).toContain("renderNoteSection");
    expect(sidebarSrc).toContain("bp-status-word");
    expect(sidebarSrc).toContain("bp-side-tabs");
    expect(sidebarSrc).toContain("bp-crew-dock");
    expect(appSrc).toContain("onSidebarAct");
    expect(lifecycleCss).toContain(".bp-run-compact");
    expect(lifecycleCss).toContain(".bp-wait-proj-row");
    expect(lifecycleCss).toContain(".bp-proj-settle-btn");
    expect(lifecycleCss).toContain(".bp-side-tabs");
    expect(lifecycleCss).toContain(".bp-status-word");
    expect(lifecycleCss).toContain(".bp-crew-dock");
    // Hard gate G2: no bordered status pills or bordered head actions in lifecycle CSS
    expect(lifecycleCss).not.toContain(".bp-status-pill.bp-pill-bad");
  });
});
