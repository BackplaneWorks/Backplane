import { afterEach, beforeEach, expect, test } from "bun:test";
import { keyBytes, TERM_KEYS, termKeys, withCtrl } from "../src/viewers/terminal-keys";

/** The page as far as the row needs it. */
class El {
  children: El[] = []; attrs: Record<string, string> = {}; style: Record<string, string> = {}; className = ""; textContent = ""; type = ""; value = ""; tabIndex = 0; bottom = 740;
  on = new Map<string, Array<(e: unknown) => void>>();
  setAttribute(k: string, v: string) { this.attrs[k] = v; }
  addEventListener(k: string, f: (e: unknown) => void) { this.on.set(k, [...(this.on.get(k) ?? []), f]); }
  removeEventListener(k: string, f: (e: unknown) => void) { this.on.set(k, (this.on.get(k) ?? []).filter((x) => x !== f)); }
  append(c: El) { this.children.push(c); }
  contains(c: unknown): boolean { return c === this || this.children.some((x) => x.contains(c)); }
  getBoundingClientRect() { return { bottom: this.bottom }; }
  blur() { this.fire("compositionend"); } focus() {}
  fire(k: string) { let stopped = false; for (const f of this.on.get(k) ?? []) f({ type: k, preventDefault() {}, stopPropagation() { stopped = true; } }); return stopped; }
}
const real: Record<string, unknown> = {};
const G = globalThis as unknown as Record<string, unknown>;
let root: El, host: El, field: El, sent: string[], view: El & { offsetTop: number; height: number; scale: number }, coarse: boolean;
const start = (modes = {}) => {
  sent = [];
  const term = { modes, input: (d: string) => { sent.push(keys.typed(d)); } };
  const keys = termKeys(root as never, host as never, term);
  const row = keys.el as unknown as El;
  return { keys, press: (id: string) => row.children.find((b) => b.attrs["data-testid"] === `term-key-${id}`)!.fire("click"), ctrl: () => row.children[2]!.attrs["aria-pressed"] };
};
beforeEach(() => {
  for (const k of ["document", "window", "requestAnimationFrame", "cancelAnimationFrame"]) real[k] = G[k];
  root = new El(); host = new El(); field = new El(); root.append(host); host.append(field); coarse = true;
  field.value = "word"; field.blur = () => { host.fire("compositionend"); field.value = ""; }; // as xterm does on blur
  view = Object.assign(new El(), { offsetTop: 0, height: 740, scale: 1 });
  G.document = { createElement: () => new El(), activeElement: field };
  G.window = { visualViewport: view, innerHeight: 740, matchMedia: () => ({ matches: coarse }), setTimeout: (f: () => void) => f() };
  G.requestAnimationFrame = (f: () => void) => { f(); return 0; };
  G.cancelAnimationFrame = () => {};
});
afterEach(() => { for (const k in real) G[k] = real[k]; });

test("the keys of the phone apps, in their order", async () => {
  expect(TERM_KEYS.map((k) => k[1])).toEqual(["Esc", "Tab", "Ctrl", "←", "↑", "→", "↓", "|", "~", "/", "-"]);
  const ios = await Bun.file(new URL("../../mobile/ios/Backplane/TermSurface.swift", import.meta.url)).text();
  const row = ios.match(/for \(title, id\) in \[(.*?)\] \{/)![1]!;
  expect([...row.matchAll(/\("([^"]+)", "([^"]+)"\)/g)].map((m) => [m[2], m[1]])).toEqual(TERM_KEYS.map((k) => [k[0], k[1]]));
});
test("each key sends what the program expects", () => {
  expect(TERM_KEYS.filter((k) => k[0] !== "ctrl").map((k) => keyBytes(k[0], false, false))).toEqual(["\x1b", "\t", "\x1b[D", "\x1b[A", "\x1b[C", "\x1b[B", "|", "~", "/", "-"]);
  expect(keyBytes("up", false, true)).toBe("\x1bOA");
  expect(keyBytes("left", true, true)).toBe("\x1b[1;5D");
  expect(["c", "C", "d", " ", "[", "\\", "?", "\x7f", "\r", "é"].map(withCtrl)).toEqual(["\x03", "\x03", "\x04", "\0", "\x1b", "\x1c", "\x7f", "\b", "\r", "é"]);
});
test("Ctrl is for the next key alone, and a second press takes it back", () => {
  const { keys, press, ctrl } = start();
  press("ctrl"); expect(ctrl()).toBe("true");
  expect(keys.typed("\x1b[?1;2c")).toBe("\x1b[?1;2c"); expect(ctrl()).toBe("true"); // the emulator's own answer
  expect(keys.typed("c")).toBe("\x03"); expect(ctrl()).toBe("false"); expect(keys.typed("c")).toBe("c");
  press("ctrl"); press("ctrl"); expect(keys.typed("c")).toBe("c");
  press("ctrl"); press("right"); expect(sent).toEqual(["\x1b[1;5C"]); expect(ctrl()).toBe("false");
});
test("a word the keyboard holds back: with Ctrl each letter goes at once, and a key waits for the word", () => {
  const { press } = start();
  host.fire("compositionstart"); expect(host.fire("compositionupdate")).toBe(false);
  let before = -1; host.addEventListener("compositionend", () => { if (before < 0) before = sent.length; });
  press("tab"); expect(before).toBe(0); expect(sent).toEqual(["\t"]); expect(field.value).toBe("word");
  press("ctrl"); expect([host.fire("compositionstart"), host.fire("compositionupdate"), host.fire("compositionend")]).toEqual([true, true, true]);
  press("ctrl"); expect(host.fire("compositionstart")).toBe(false);
});
test("the terminal ends where the keyboard begins, and only for a keyboard", () => {
  const { keys } = start();
  const at = (height: number, offsetTop = 0) => { Object.assign(view, { height, offsetTop }); view.fire("resize"); return root.style.paddingBottom ?? ""; };
  expect(at(450)).toBe("290px"); expect(at(450, 100)).toBe("190px"); expect(at(740)).toBe("");
  expect(at(700)).toBe(""); // an address bar
  view.scale = 2; expect(at(370)).toBe(""); view.scale = 1;
  coarse = false; expect(at(450)).toBe(""); coarse = true;
  (G.document as { activeElement: unknown }).activeElement = new El(); expect(at(450)).toBe("");
  keys.destroy(); (G.document as { activeElement: unknown }).activeElement = field; expect(at(450)).toBe("");
});
