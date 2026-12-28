import { expect, test } from "bun:test";
import { KICAD_ICON_NAMES, kicadGlyph } from "../src/viewers/kicad-icons";

test("every EDA icon has its own valid path data", () => {
  const seen = new Set<string>();
  for (const name of KICAD_ICON_NAMES) {
    const g = kicadGlyph(name);
    const all = (g.s ?? "") + "|" + (g.f ?? "");
    expect(seen.has(all)).toBe(false);
    seen.add(all);
    for (const d of [g.s, g.f]) if (d !== undefined) {
      expect(d).toMatch(/^M[-\d.\sMmLlHhVvCcSsAaZz]+$/);
    }
  }
});
