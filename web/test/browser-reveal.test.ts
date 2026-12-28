import { describe, expect, mock, test } from "bun:test";
mock.module("virtual:i18n", () => ({ CATALOG: {} }));
const { BrowserReveal, REVEAL_KEY, browserOffered, shownAt } = await import("../src/browser-reveal");

const PAGE = "https://fab.example/sign-in";
const tabs = (shown: number, url = PAGE) =>
  JSON.stringify({ event: "tabs", page: "t1", shown, external: false, tabs: [{ id: "tab-1", url, active: true }] });

function memory() {
  const kept = new Map<string, string>();
  return { getItem: (k: string) => kept.get(k) ?? null, setItem: (k: string, v: string) => { kept.set(k, v); } };
}

describe("a thread's Browser opens by itself", () => {
  test("a page shown while another thread was on screen opens when the person comes, once", () => {
    const r = new BrowserReveal();
    expect(r.step("t2", "", false)).toBe(false);
    expect(r.step("t1", tabs(5), false)).toBe(true);
    expect(r.step("t1", tabs(5), true)).toBe(false);
    expect(r.step("t1", tabs(9), true)).toBe(false);
  });

  test("a Browser the person left stays shut in that thread until they open it again", () => {
    const r = new BrowserReveal();
    r.step("t1", tabs(5), true);
    expect(r.step("t1", "", false)).toBe(false);
    expect(r.left("t1")).toBe(true);
    expect(r.step("t1", tabs(8), false)).toBe(false);
    expect(r.step("t2", tabs(8), false)).toBe(true);
    r.step("t1", tabs(8), true);
    expect(r.left("t1")).toBe(false);
    r.went();
    expect(r.step("t1", tabs(9), false)).toBe(true);
  });

  test("leaving the thread is not leaving its Browser", () => {
    const r = new BrowserReveal();
    r.step("t1", tabs(5), true);
    r.went();
    r.step("t1", tabs(5), false);
    expect(r.left("t1")).toBe(false);
  });

  test("what was seen outlives a reload, and is bounded", () => {
    const store = memory();
    const r = new BrowserReveal(store);
    r.step("t1", tabs(5), true);
    r.step("t1", "", false);
    const again = new BrowserReveal(store);
    expect(again.left("t1")).toBe(true);
    expect(again.step("t1", tabs(6), false)).toBe(false);
    for (let i = 0; i < 300; i++) again.step(`x${i}`, tabs(10 + i), false);
    expect((JSON.parse(store.getItem(REVEAL_KEY)!) as unknown[]).length).toBe(256);
    store.setItem(REVEAL_KEY, "{broken");
    expect(new BrowserReveal(store).left("t1")).toBe(false);
  });

  test("a question offers the Browser while a page waits behind it", () => {
    expect(browserOffered(tabs(1), false)).toBe(true);
    expect(browserOffered(tabs(1), true)).toBe(false);
    expect(browserOffered("", false)).toBe(false);
    expect(browserOffered(tabs(1, "about:blank"), false)).toBe(false);
    expect(browserOffered("not json", false)).toBe(false);
  });

  test("a hub that does not say when a page was shown opens nothing", () => {
    expect(shownAt(JSON.stringify({ tabs: [] }))).toBe(0);
    expect(shownAt("null")).toBe(0);
    expect(new BrowserReveal().step("t1", JSON.stringify({ tabs: [{ url: PAGE, active: true }] }), false)).toBe(false);
  });
});
