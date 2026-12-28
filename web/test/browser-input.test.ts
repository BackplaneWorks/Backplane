import { describe, expect, test } from "bun:test";
import { CLAIM_AGAIN_MS, claimDue, keyTakesOver, mapClickToPageCoords, mapKeyToBrowserOp, normalizeBrowserUrl, SerialQueue } from "../src/viewers/browser-input";

describe("browser-input", () => {
  test("maps click coordinates inside object-fit:contain top-aligned image to 0..1000", () => {
    // Container 800x600, image 1280x720 -> scale = 800/1280 = 0.625 -> rendered 800x450 at (0,0)
    const box = { left: 100, top: 50, width: 800, height: 600, naturalWidth: 1280, naturalHeight: 720 };
    expect(mapClickToPageCoords(100, 50, box)).toEqual({ x: 0, y: 0 });
    expect(mapClickToPageCoords(500, 275, box)).toEqual({ x: 500, y: 500 });
    expect(mapClickToPageCoords(900, 500, box)).toEqual({ x: 1000, y: 1000 });
    // Below rendered height (y=550 > 50+450) -> null (outside image)
    expect(mapClickToPageCoords(500, 550, box)).toBeNull();
  });

  test("a typed address: a colon after the host is part of the page, one in the host is a port or no address", () => {
    const opens: [string, string][] = [
      ["example.com", "https://example.com"],
      ["en.wikipedia.org/wiki/Special:Search", "https://en.wikipedia.org/wiki/Special:Search"],
      ["example.com/a?t=12:30", "https://example.com/a?t=12:30"],
      ["example.com?next=http://x.org", "https://example.com?next=http://x.org"],
      ["example.com#a:b", "https://example.com#a:b"],
      ["example.com:8080/x", "http://example.com:8080/x"],
      ["example.com:8080?x=1", "http://example.com:8080?x=1"],
      ["localhost:3000/a:b", "http://localhost:3000/a:b"],
      ["localhost?a=b", "http://localhost?a=b"],
      ["app.localhost#section:1", "http://app.localhost#section:1"],
      ["127.0.0.1/a:b", "http://127.0.0.1/a:b"],
      ["127.example.com", "https://127.example.com"],
      ["0.0.0.0:3000/a:b", "http://0.0.0.0:3000/a:b"],
      ["[::1]:3000/x", "http://[::1]:3000/x"],
      ["[::1]/a:b", "http://[::1]/a:b"],
      ["[2001:db8::1]/a:b", "https://[2001:db8::1]/a:b"],
      ["[2001:db8::1]:8080/a:b", "http://[2001:db8::1]:8080/a:b"],
      ["https://example.com/a:b", "https://example.com/a:b"],
      ["http://user:pass@example.com:8080/a", "http://user:pass@example.com:8080/a"],
      ["http://[::1]:3000/a:b", "http://[::1]:3000/a:b"],
      ["  https://example.com/a:b\n", "https://example.com/a:b"],
      ["about:blank", "about:blank"],
      ["ABOUT:BLANK", "about:blank"],
      ["about:credits", "about:credits"],
    ];
    for (const [typed, url] of opens) expect(normalizeBrowserUrl(typed)).toBe(url);
    for (const s of [
      "",
      "   ",
      "two words",
      "example.com\t/a",
      "example.com\n/a",
      "http://example.com\nfoo",
      "http://example.com foo",
      "java\tscript:alert(1)",
      "javascript:alert(1)",
      "javascript:alert(1)//x",
      "javascript:1:alert(1)",
      "file:///etc/passwd",
      "data:text/html,x",
      "mailto:a@b.c",
      "ftp://example.com",
      "chrome://settings",
      "http://",
      "https://",
      "http:///etc/passwd",
      "https://\\evil.com",
      "http://user@",
      "http://:80",
      "http://example.com:99999/x",
      "http://example.com:abc/x",
      "http://example.com:0/x",
      "http://[::1]evil.com",
      "http://[not-an-ip]/x",
      "http://a@b@evil.com",
      "https://.localhost",
      "//evil.com",
      "\\\\evil.com",
      "/etc/passwd",
      "?a=b",
      "#a:b",
      "example.com\\foo",
      "localhost\\evil.com",
      "user:pass@example.com",
      "user@example.com",
      "localhost:pass@evil.com",
      "127.0.0.1@evil.com",
      "[::1]:pass@evil.com",
      ":8080/x",
      "example.com:x/1",
      "example.com:/1",
      "example.com:0/1",
      "example.com:65536/1",
      "example.com:80:90",
      "localhost:abc",
      "[::1]evil.com",
      "[::1]:abc",
      "[not-an-ip]:80",
      ".localhost",
    ]) {
      expect(normalizeBrowserUrl(s)).toBe("");
    }
  });

  test("maps stage keyboard events and shortcuts to browser ops", () => {
    expect(mapKeyToBrowserOp({ key: "a" })).toEqual({ op: "type", text: "a" });
    expect(mapKeyToBrowserOp({ key: "Enter" })).toEqual({ op: "press", key: "Enter" });
    expect(mapKeyToBrowserOp({ key: "a", ctrlKey: true })).toEqual({
      op: "press",
      key: "ControlOrMeta+a",
    });
    expect(mapKeyToBrowserOp({ key: "z", metaKey: true, shiftKey: true })).toEqual({
      op: "press",
      key: "Shift+ControlOrMeta+z",
    });
    expect(mapKeyToBrowserOp({ key: "Shift" })).toBeNull();
  });

  test("SerialQueue executes operations strictly in FIFO order", async () => {
    const q = new SerialQueue();
    const order: number[] = [];
    const p1 = q.enqueue(async () => {
      await new Promise((r) => setTimeout(r, 25));
      order.push(1);
    });
    const p2 = q.enqueue(async () => {
      order.push(2);
    });
    const p3 = q.enqueue(async () => {
      order.push(3);
    });
    await Promise.all([p1, p2, p3]);
    expect(order).toEqual([1, 2, 3]);
  });

  test("takeover goes first, is said again while the person goes on, and again after a hand-back", () => {
    expect(claimDue(false, -Infinity, 0)).toBe(true);
    expect(claimDue(true, 1000, 1000 + CLAIM_AGAIN_MS - 1)).toBe(false);
    expect(claimDue(true, 1000, 1000 + CLAIM_AGAIN_MS)).toBe(true);
    // the hub gave the page back in between: at once
    expect(claimDue(false, 1000, 1001)).toBe(true);
  });

  test("Tab and Escape leave a page that the agent has", () => {
    expect(["Tab", "Escape"].some(keyTakesOver)).toBe(false);
    expect(["a", "Enter", "ArrowDown"].every(keyTakesOver)).toBe(true);
  });
});
