import { expect, test } from "bun:test";
import { browserAddress, browserTabsOpen } from "../src/viewers/browser-input";

test("the inactive address keeps the host, port and HTTP warning distinct from the path", () => {
  expect(browserAddress("https://parts.example.org/a?q=✓")).toEqual(["parts.example.org", "/a?q=✓"]);
  expect(browserAddress("http://localhost:4000?q")).toEqual(["http://localhost:4000", "?q"]);
  expect(browserAddress("https://user@example.org/")).toEqual(["example.org", "/"]);
  expect(browserAddress("https://[::1]:8090#frag")).toEqual(["[::1]:8090", "#frag"]);
  expect(browserAddress("about:blank")).toEqual(["about:blank", ""]);
  expect(browserAddress("")).toEqual(["", ""]);
});

test("tab disclosure follows new counts and respects the person's choice across info frames", () => {
  expect(browserTabsOpen(0, 1, false)).toBe(false);
  expect(browserTabsOpen(1, 1, true)).toBe(true);
  expect(browserTabsOpen(1, 2, false)).toBe(true);
  expect(browserTabsOpen(2, 2, false)).toBe(false);
  expect(browserTabsOpen(2, 1, true)).toBe(false);
  expect(browserTabsOpen(1, 0, true)).toBe(false);
});
