import { expect, test } from "bun:test";
import { restCaret } from "../src/viewers/terminal-caret";

const wait = (ms: number) => new Promise((r) => setTimeout(r, ms));
function box() {
  const on = new Map<string, () => void>(), names = new Set<string>();
  const host = {
    classList: { add: (n: string) => names.add(n), remove: (n: string) => names.delete(n) },
    addEventListener: (e: string, f: () => void) => on.set(e, f),
    removeEventListener: (e: string, f: () => void) => { if (on.get(e) === f) on.delete(e); },
  } as unknown as HTMLElement;
  return { host, on, rests: () => names.has("bp-caret-rest") };
}

test("the caret rests once the terminal is left alone, and every sign of the person wakes it", async () => {
  const b = box(), stop = restCaret(b.host, 40);
  expect(b.rests()).toBe(false);
  await wait(80);
  expect(b.rests()).toBe(true);
  for (const e of ["keydown", "pointerdown", "paste", "compositionstart", "focusin"]) {
    b.on.get(e)!();
    expect(b.rests()).toBe(false);
    await wait(80);
    expect(b.rests()).toBe(true);
  }
  stop();
});

test("typing keeps it blinking", async () => {
  const b = box(), stop = restCaret(b.host, 150);
  for (let i = 0; i < 10; i++) { await wait(25); b.on.get("keydown")!(); expect(b.rests()).toBe(false); }
  stop();
});

test("a closed terminal leaves no timer and no listener", async () => {
  const b = box();
  restCaret(b.host, 30)();
  expect(b.on.size).toBe(0);
  await wait(60);
  expect(b.rests()).toBe(false);
});

test("the three terminals of the web app use it, and the style stops the blink", async () => {
  const read = (p: string) => Bun.file(new URL(p, import.meta.url)).text();
  const uses = (s: string) => s.split("restCaret(host)").length - 1;
  expect(uses(await read("../src/viewers/terminal.ts"))).toBe(2);
  expect(uses(await read("../src/viewers/inline-terminal.ts"))).toBe(1);
  expect(await read("../src/shell.css")).toContain(".bp-caret-rest .xterm-cursor { animation:none !important; }");
});
