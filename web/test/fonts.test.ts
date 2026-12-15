import { describe, expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import { join } from "node:path";

const WEB_DIR = join(import.meta.dir, "..");
const ROOT = join(WEB_DIR, "..");

function extractVar(css: string, name: string): string {
  const m = new RegExp(`${name}\\s*:\\s*([^;]+);`).exec(css);
  if (!m) throw new Error(`CSS custom property ${name} not found`);
  return m[1].trim();
}

function splitFonts(stack: string): string[] {
  return stack
    .split(",")
    .map((s) => s.trim().replace(/^["']|["']$/g, ""));
}

const CJK_FALLBACKS = ["Noto Sans Mono CJK JP", "Noto Sans CJK JP", "Hiragino Sans", "Yu Gothic"];

describe("web font stacks (issue #2500)", () => {
  for (const [label, path] of [
    ["assets/web/style.css", join(ROOT, "assets/web/style.css")],
    ["web/dist/assets/style.css", join(WEB_DIR, "dist/assets/style.css")],
  ] as const) {
    test(`${label}: --sans puts system/Latin sans fonts before CJK fallbacks`, () => {
      const css = readFileSync(path, "utf8");
      const fonts = splitFonts(extractVar(css, "--sans"));
      const firstLatin = Math.min(
        ...["system-ui", "-apple-system", "Segoe UI"]
          .map((f) => fonts.indexOf(f))
          .filter((i) => i >= 0),
      );
      const lastLatin = Math.max(
        ...["system-ui", "-apple-system", "Segoe UI"].map((f) => fonts.indexOf(f)),
      );
      expect(firstLatin).toBe(0);
      expect(fonts).not.toContain("Noto Sans Mono CJK JP");
      for (const cjk of ["Noto Sans CJK JP", "Hiragino Sans", "Yu Gothic"]) {
        const idx = fonts.indexOf(cjk);
        expect(idx).toBeGreaterThan(lastLatin);
      }
      expect(fonts.at(-1)).toBe("sans-serif");
    });

    test(`${label}: --mono puts Latin monospace fonts before CJK fallbacks`, () => {
      const css = readFileSync(path, "utf8");
      const fonts = splitFonts(extractVar(css, "--mono"));
      const monoCore = ["ui-monospace", "SF Mono", "JetBrains Mono", "Menlo", "Consolas"];
      for (const m of monoCore) {
        expect(fonts.indexOf(m)).toBeGreaterThanOrEqual(0);
      }
      const lastMono = Math.max(...monoCore.map((m) => fonts.indexOf(m)));
      for (const cjk of CJK_FALLBACKS) {
        const idx = fonts.indexOf(cjk);
        if (idx >= 0) expect(idx).toBeGreaterThan(lastMono);
      }
      expect(fonts.at(-1)).toBe("monospace");
    });
  }

  for (const rel of ["src/viewers/terminal.ts", "src/viewers/inline-terminal.ts"]) {
    test(`${rel}: xterm fontFamily puts Latin monospace fonts before CJK fallback`, () => {
      const src = readFileSync(join(WEB_DIR, rel), "utf8");
      const m = /fontFamily:\s*'([^']+)'/.exec(src);
      expect(m).not.toBeNull();
      const fonts = splitFonts(m![1]);
      const cjkIdx = fonts.indexOf("Noto Sans Mono CJK JP");
      expect(cjkIdx).toBeGreaterThan(fonts.indexOf("Consolas"));
      expect(cjkIdx).toBeGreaterThan(fonts.indexOf("JetBrains Mono"));
      expect(fonts.at(-1)).toBe("monospace");
    });
  }
});
