import { describe, expect, test } from "bun:test";
import { readdirSync, readFileSync, statSync } from "node:fs";
import { join, relative } from "node:path";
import { assetUrl } from "../src/asset-url";

function walkTs(dir: string): string[] {
  const out: string[] = [];
  for (const name of readdirSync(dir)) {
    const full = join(dir, name);
    const st = statSync(full);
    if (st.isDirectory()) out.push(...walkTs(full));
    else if (name.endsWith(".ts")) out.push(full);
  }
  return out;
}

describe("assetUrl", () => {
  test("resolves sibling files inside a versioned /assets/~<hash>/ folder and keeps #attempt", () => {
    const base = "https://hub.example.ts.net/assets/~0123456789abcdef/app.js";
    expect(assetUrl("settings.js", "", base)).toBe(
      "/assets/~0123456789abcdef/settings.js",
    );
    expect(assetUrl("settings.js", "2", base)).toBe(
      "/assets/~0123456789abcdef/settings.js#2",
    );
    expect(assetUrl("/viewer-pane.js", "1", base)).toBe(
      "/assets/~0123456789abcdef/viewer-pane.js#1",
    );
  });

  test("resolves sibling files inside plain /assets/ and falls back cleanly in non-HTTP test environments", () => {
    expect(assetUrl("mgmt.js", "", "https://hub.example/assets/app.js")).toBe(
      "/assets/mgmt.js",
    );
    expect(assetUrl("terminal.js", "", "file:///home/user/web/src/asset-url.ts")).toBe(
      "/assets/terminal.js",
    );
    expect(assetUrl("settings.js", "3")).toBe("/assets/settings.js#3");
  });

  test("a picture of the page's own keeps the start streamer mode knows it by", () => {
    const css = readFileSync(join(import.meta.dir, "..", "src", "shell.css"), "utf8");
    const own = /\.bp-streamer-on [^{]*img:not\(\[src\^="([^"]+)"\]\)/.exec(css)?.[1];
    expect(own).toBeTruthy();
    expect(assetUrl("favicon.svg", "", "https://hub.example.ts.net/assets/~0123456789abcdef/app.js").startsWith(own!)).toBe(true);
  });

  test("no web/src file builds an absolute /assets/*.js address except asset-url.ts", () => {
    const srcRoot = join(import.meta.dir, "..", "src");
    const offenders: string[] = [];
    // Matches literal "/assets/...js" or ["", "assets", ...].join("/")
    const literalRe = /["'`]\/assets\/[^"'`\s]*\.js(?:#[^"'`\s]*)?["'`]/g;
    const joinRe = /\[\s*["']["']\s*,\s*["']assets["']\s*,/g;
    for (const file of walkTs(srcRoot)) {
      const rel = relative(srcRoot, file).replaceAll("\\", "/");
      if (rel === "asset-url.ts") continue;
      const text = readFileSync(file, "utf8");
      const lines = text.split("\n");
      for (let i = 0; i < lines.length; i++) {
        const line = lines[i];
        const trimmed = line.trim();
        if (trimmed.startsWith("//") || trimmed.startsWith("*")) continue;
        if (literalRe.test(line) || joinRe.test(line)) {
          offenders.push(`${rel}:${i + 1}: ${trimmed}`);
        }
        literalRe.lastIndex = 0;
        joinRe.lastIndex = 0;
      }
    }
    expect(offenders).toEqual([]);
  });
});
