import { afterEach, expect, mock, test } from "bun:test";

mock.module("virtual:i18n", () => ({ CATALOGS: { en: {} } }));
const { openEditor, opensProgram } = await import("../src/editor");

const g = globalThis as Record<string, unknown>, had = { window: g.window, document: g.document, localStorage: g.localStorage };
// All test files share the page's clock. Opened in the past, the link silences no other test's "unsaved changes" question.
const clock = performance.now;
afterEach(() => { Object.assign(g, had); performance.now = clock; });

test("a link to a local editor leaves nothing: the page knows it while the browser asks, and a second later no more", async () => {
  const el = () => ({ setAttribute() {}, append() {}, remove() {}, classList: { contains: () => false, add() {} } });
  const asked: Array<[string, boolean]> = [];
  performance.now = () => -10_000;
  g.document = { createElement: el, querySelector: () => null, body: el() };
  g.localStorage = { getItem: () => "vscode" };
  g.window = { location: { assign: (uri: string) => asked.push([uri, opensProgram()]) } };
  expect(opensProgram()).toBe(false);
  await openEditor({ rpc: async () => ({ path: "/p/a.rs", line: 3, col: 1, folder: false }) } as never, "t1", "a.rs", 3);
  expect(asked).toEqual([["vscode://file/p/a.rs:3:1", true]]);
  expect(opensProgram(performance.now() + 1_000)).toBe(false);
  performance.now = clock;
  expect(opensProgram()).toBe(false);
});
