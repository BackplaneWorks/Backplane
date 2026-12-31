import { describe, expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import { join } from "node:path";

describe("terminal.js disposes xterm's ScreenDprMonitor on close", () => {
  test("built terminal.js registers _screenDprMonitor on CoreBrowserService so dispose() removes its resize and media-query listeners", () => {
    const bundle = readFileSync(join(import.meta.dir, "../dist/assets/terminal.js"), "utf8");
    // Without the fix, CoreBrowserService sets `this._screenDprMonitor = new ...(this._window)` without `this.register(...)`,
    // leaking 1 window.resize + 1 MediaQueryList.change listener on every Terminal open/close.
    expect(bundle).toMatch(/this\._screenDprMonitor\s*=\s*this\.register\(new [A-Za-z0-9_$]+\(this\._window\)\)/);
    expect(bundle).not.toMatch(/this\._screenDprMonitor\s*=\s*new [A-Za-z0-9_$]+\(this\._window\)/);
  });
});
