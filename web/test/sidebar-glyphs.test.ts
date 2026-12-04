import { describe, expect, mock, test } from "bun:test";
import { readFileSync } from "node:fs";
import { join } from "node:path";

mock.module("virtual:i18n", () => ({ CATALOGS: {} }));
const { GLYPH_PATHS, glyphTone, headGlyphTone, loadSideTab, reorderTabs } = await import("../src/sidebar");

const root = join(import.meta.dir, "..");
const sidebarSrc = readFileSync(join(root, "src/sidebar.ts"), "utf8");
const css = readFileSync(join(root, "src/sidebar-lifecycle.css"), "utf8");
const hubSrc = readFileSync(join(root, "../native/host/src/present/sections.rs"), "utf8");

describe("sidebar glyphs, folds and tabs (2026-12-03)", () => {
  test("every glyph the hub names has a path here", () => {
    const named = new Set<string>();
    for (const m of hubSrc.matchAll(/=> "([a-z-]+)"/g)) named.add(m[1]);
    for (const g of ["circle", "circle-alert", "circle-x", "circle-pause", "circle-play", "user", "message-square", "radio", "clock", "layers", "bell", "archive", "pin", "history", "moon", "folder"]) {
      expect(named.has(g) || g === "folder").toBe(true);
      expect(GLYPH_PATHS[g]?.length ?? 0).toBeGreaterThan(0);
    }
  });
  test("a glyph is coloured by its row's tone and a head's by its list", () => {
    expect([glyphTone({ tone: "bad" }), glyphTone({ tone: "run" }), glyphTone({ tone: "ok" }), glyphTone({ tone: "" })]).toEqual(["bad", "run", "ok", "dim"]);
    expect([headGlyphTone("needs"), headGlyphTone("running"), headGlyphTone("waiting"), headGlyphTone("recent"), headGlyphTone("pinned")]).toEqual(["bad", "run", "wait", "ok", "dim"]);
  });
  test("fold heads lead with ▸/▾ and the glyph; a tab switches on its press, ends a search, starts at the top and is kept", () => {
    expect(sidebarSrc).toContain('chev.textContent = isOpen ? "▾" : "▸"');
    expect(sidebarSrc).toContain("makeGlyph(sec.glyph, headGlyphTone(sec.id)");
    expect(sidebarSrc).toContain('btn.addEventListener("mousedown"');
    expect(sidebarSrc).toContain("this.listEl.scrollTop = 0");
    expect(sidebarSrc).toContain("saveSideTab(tab)");
    expect(loadSideTab()).toBe("focus");
    expect(css).toContain(".bp-row-glyph");
    expect(css).toContain(".bp-sec-chev.bp-sec-chev-lead");
    expect(reorderTabs(["focus", "projects", "crew"], "crew", "focus")).toBe("crew,focus,projects");
    expect(reorderTabs(["focus", "projects", "crew"], "focus", "focus")).toBeNull();
    expect(sidebarSrc).toContain("btn.draggable = true");
    expect(sidebarSrc).toContain('"tabs-order"');
  });
});
