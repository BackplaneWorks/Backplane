import { afterAll, beforeEach, describe, expect, mock, test } from "bun:test";
import { readFileSync } from "node:fs";
import { join } from "node:path";

mock.module("virtual:i18n", () => ({ CATALOGS: {} }));

class El {
  className = ""; type = ""; textContent = ""; attrs: Record<string, string> = {}; kids: El[] = []; press: Array<() => void> = [];
  constructor(readonly tag: string) {}
  setAttribute(k: string, v: string): void { this.attrs[k] = v; }
  append(...n: El[]): void { this.kids.push(...n); }
  replaceChildren(...n: El[]): void { this.kids = n; }
  addEventListener(_: string, fn: () => void): void { this.press.push(fn); }
  all(): El[] { return [this, ...this.kids.flatMap((k) => k.all())]; }
  has(id: string): boolean { return this.all().some((e) => e.attrs["data-testid"] === id); }
  button(text: string): El | undefined { return this.all().find((e) => e.tag === "button" && e.textContent === text); }
}
const own = globalThis as Record<string, unknown>;
const page = own.document, place = own.location;
let reloads = 0;
own.document = { createElement: (t: string) => new El(t) };
own.location = { reload: () => { reloads++; } };
afterAll(() => { own.document = page; own.location = place; });

const turn = async (): Promise<void> => { for (let i = 0; i < 6; i++) await Promise.resolve(); };

/** A pane whose chunk comes, or not, when the test says so. A fresh module each time: the chunk is kept for the page's life. */
let copy = 0;
async function rig() {
  const modLazy = await import(`../src/viewers/viewer-lazy.ts?${copy++}`) as typeof import("../src/viewers/viewer-lazy");
  const { mountViewerPane, prefetchViewerPane, shouldPrefetchViewer, ViewerPrefetchGate, loadTerminalChunk } = modLazy;
  const did: string[] = [], tries: Array<{ n: number; ok: () => void; fail: (e?: Error) => void }> = [];
  const termTries: Array<{ n: number; ok: () => void; fail: (e?: Error) => void }> = [];
  let onState: (s: string) => void = () => {}, now = "reconnecting";
  const api = { hub: { getState: () => now, onState: (f: (s: string) => void) => { onState = f; } }, closeViewer: () => { did.push("closed"); } };
  const mod = { mountViewerPane: (c: El) => {
    c.replaceChildren(new El("real"));
    return { open: (...a: unknown[]) => { did.push(`open ${a.map((x) => JSON.stringify(x) ?? "-").join(" ")}`); }, close: () => { did.push("close"); }, reconcileHas: (h: unknown) => { did.push(`has ${JSON.stringify(h)}`); }, refreshHeader: () => { did.push("header"); } };
  } };
  const termMod = { mountTerminalPane: () => ({ setTheme() {}, destroy() {} }) };
  const load = (n: number) => new Promise((ok, no) => { tries.push({ n, ok: () => ok(mod), fail: (e = new TypeError("gone")) => no(e) }); });
  const termLoad = (n: number) => new Promise((ok, no) => { termTries.push({ n, ok: () => ok(termMod), fail: (e = new TypeError("term gone")) => no(e) }); });
  const el = new El("div");
  const mount = (c = el) => mountViewerPane(c as never, api as never, () => { did.push("ready"); }, load as never, termLoad as never);
  const prefetch = (conn?: { saveData?: boolean; effectiveType?: string } | null) => prefetchViewerPane(load as never, conn);
  return { el, did, tries, termTries, termLoad, loadTerminalChunk, mount, prefetch, shouldPrefetchViewer, ViewerPrefetchGate, state: (s: string) => { now = s; onState(s); } };
}

describe("the viewer pane's chunk", () => {
  let r: Awaited<ReturnType<typeof rig>>;
  beforeEach(async () => { r = await rig(); });

  test("nothing is fetched before a pane opens; then what was asked last is done, once", async () => {
    const pane = r.mount();
    pane.refreshHeader();
    expect(r.tries.length).toBe(0);
    pane.open("board", "t1");
    pane.open("mech", "t2", { path: "a.step" });
    pane.refreshHeader();
    pane.reconcileHas({ mech: true });
    expect(r.tries.length).toBe(1);
    expect(r.el.has("viewer-pane-loading")).toBe(true);
    r.tries[0].ok();
    await turn();
    expect(r.did).toEqual(["ready", 'open "mech" "t2" {"path":"a.step"}', "header", 'has {"mech":true}']);
    expect(r.el.kids[0].tag).toBe("real");
    pane.open("diff", "t2");
    pane.close();
    expect(r.did.slice(4)).toEqual(['open "diff" "t2" -', "close"]);
    expect(r.tries.length).toBe(1);
  });

  test("closed before it came: nothing opens", async () => {
    const pane = r.mount();
    pane.open("board", "t1");
    pane.close();
    r.tries[0].ok();
    await turn();
    expect(r.did).toEqual(["ready"]);
    pane.open("files", "t1");
    expect(r.did.at(-1)).toBe('open "files" "t1" -');
  });

  test("it does not come: said with a Retry and a way to close, and asked for again under another name", async () => {
    const pane = r.mount();
    pane.open("board", "t1");
    r.tries[0].fail();
    await turn();
    expect(r.el.has("viewer-pane-failed")).toBe(true);
    r.el.button("×")!.press[0]();
    expect(r.did).toEqual(["closed"]);
    r.el.button("Retry")!.press[0]();
    expect(r.el.has("viewer-pane-loading")).toBe(true);
    expect(r.tries.map((x) => x.n)).toEqual([0, 1]);
    r.tries[1].fail();
    await turn();
    pane.open("diff", "t1"); // opening another page asks too
    expect(r.tries.length).toBe(3);
    r.tries[2].ok();
    await turn();
    expect(r.did.slice(1)).toEqual(["ready", 'open "diff" "t1" -', "header"]);
  });

  test("the connection is back: asked for again without a press, but not for a pane that was closed", async () => {
    const pane = r.mount();
    pane.open("board", "t1");
    r.tries[0].fail();
    await turn();
    r.state("reconnecting");
    expect(r.tries.length).toBe(1);
    r.state("connected");
    expect(r.tries.length).toBe(2);
    r.tries[1].fail();
    await turn();
    pane.close();
    r.state("connected");
    expect(r.tries.length).toBe(2);
  });

  test("the hub answers and the chunk still does not come: the page is to be reloaded; with the connection lost it is a Retry again", async () => {
    r.state("connected");
    r.mount().open("board", "t1");
    r.state("connected"); // the pane listens now
    r.tries[0].fail();
    await turn();
    expect(r.el.button("Retry")).toBeUndefined();
    expect(r.el.all().some((e) => e.textContent.includes("Reload the page"))).toBe(true);
    const before = reloads;
    r.el.button("Reload")!.press[0]();
    expect(reloads).toBe(before + 1);
    expect(r.tries.length).toBe(1);
    // the browser went offline and the page has not noticed yet: asked again, not reloaded into nothing
    const nav = Object.getOwnPropertyDescriptor(navigator, "onLine");
    Object.defineProperty(navigator, "onLine", { value: false, configurable: true });
    r.el.button("Reload")!.press[0]();
    expect([reloads, r.tries.length]).toEqual([before + 1, 2]);
    if (nav) Object.defineProperty(navigator, "onLine", nav); else delete (navigator as { onLine?: boolean }).onLine;
    r.tries[1].fail();
    await turn();
    r.state("reconnecting");
    expect(r.el.button("Reload")).toBeUndefined();
    expect(r.el.button("Retry")).toBeDefined();
    r.state("connected");
    expect(r.tries.length).toBe(3);
  });

  test("a chunk of another build than the page: a reload, whatever the connection does, and no more tries", async () => {
    r.mount().open("board", "t1");
    r.tries[0].fail(new SyntaxError("The requested module './app.js' does not provide an export named 'x'"));
    await turn();
    expect(r.el.button("Reload")).toBeDefined();
    r.state("connected");
    r.state("reconnecting");
    expect(r.el.button("Reload")).toBeDefined();
    expect(r.tries.length).toBe(1);
  });

  test("two panes side by side share one fetch", async () => {
    const other = new El("div");
    r.mount().open("board", "t1");
    r.mount(other).open("schematic", "t1");
    expect(r.tries.length).toBe(1);
    r.tries[0].ok();
    await turn();
    expect(r.did.filter((x) => x.startsWith("open"))).toEqual(['open "board" "t1" -', 'open "schematic" "t1" -']);
  });

  test("the built pages: app.js holds no viewer, and the pane's chunk no second copy of what they share", () => {
    const dist = join(import.meta.dir, "../dist/assets");
    const app = readFileSync(join(dist, "app.js"), "utf8"), pane = readFileSync(join(dist, "viewer-pane.js"), "utf8");
    expect(app).not.toContain("pane-review");
    expect(pane).toContain("pane-review");
    expect(pane).toMatch(/from\s*"\.\/app\.js"/);
    expect(app).toContain("web.clone.retry");
    expect(pane).not.toContain("web.clone.retry");
    expect(pane).not.toContain("terminal.js");
    expect(pane.length).toBeLessThan(300_000);
  });

  test("opening Terminal before viewer-pane loads starts terminal.js in parallel; if early load fails, pane's first try uses a new attempt name and works", async () => {
    const pane = r.mount();
    pane.open("board", "t1");
    expect(r.termTries.length).toBe(0);

    pane.open("terminal", "t1");
    expect(r.tries.length).toBe(1);
    expect(r.termTries.length).toBe(1);
    expect(r.termTries[0].n).toBe(0);

    // Early terminal.js load fails before viewer-pane.js finishes
    r.termTries[0].fail();
    await turn();

    // viewer-pane.js finishes and its own first loadTerminalChunk() call uses attempt #1 (a new name) and succeeds
    r.tries[0].ok();
    await turn();
    const p2 = r.loadTerminalChunk(r.termLoad as never);
    expect(r.termTries.map((x) => x.n)).toEqual([0, 1]);
    r.termTries[1].ok();
    expect((await p2).mountTerminalPane).toBeDefined();
  });

  test("idle prefetch shares its in-flight fetch with a press and skips saveData / 2g lines", async () => {
    expect(r.shouldPrefetchViewer({ saveData: true })).toBe(false);
    expect(r.shouldPrefetchViewer({ effectiveType: "2g" })).toBe(false);
    expect(r.shouldPrefetchViewer({ effectiveType: "slow-2g" })).toBe(false);
    expect(r.shouldPrefetchViewer({ effectiveType: "4g", saveData: false })).toBe(true);
    expect(r.shouldPrefetchViewer(null)).toBe(true);

    // saveData / 2g: prefetch does nothing; open still loads on demand
    r.prefetch({ saveData: true });
    r.prefetch({ effectiveType: "2g" });
    expect(r.tries.length).toBe(0);

    // Normal line: prefetch starts one fetch; pressing open while in flight makes no second fetch
    r.prefetch({ effectiveType: "4g" });
    expect(r.tries.length).toBe(1);
    const pane = r.mount();
    pane.open("files", "t1");
    expect(r.tries.length).toBe(1);
    r.tries[0].ok();
    await turn();
    expect(r.did).toEqual(["ready", 'open "files" "t1" -', "header"]);
  });

  test("a failed idle prefetch stays silent and the next press tries again and shows Retry on failure", async () => {
    r.prefetch({ effectiveType: "4g" });
    expect(r.tries.length).toBe(1);
    r.tries[0].fail();
    await turn();
    expect(r.el.has("viewer-pane-failed")).toBe(false);

    const pane = r.mount();
    pane.open("diff", "t1");
    expect(r.tries.length).toBe(2);
    r.tries[1].fail();
    await turn();
    expect(r.el.has("viewer-pane-failed")).toBe(true);
    r.el.button("Retry")!.press[0]();
    expect(r.tries.length).toBe(3);
    r.tries[2].ok();
    await turn();
    expect(r.did).toEqual(["ready", 'open "diff" "t1" -', "header"]);
  });

  test("ViewerPrefetchGate waits for both base prefetch and first thread drawn, in either order, once", () => {
    let scheduled = 0, ran = 0;
    const g1 = new r.ViewerPrefetchGate((fn) => { scheduled++; fn(); }, () => { ran++; });
    g1.markBasePrefetched();
    expect([scheduled, ran]).toEqual([0, 0]);
    g1.markFirstThreadDrawn();
    expect([scheduled, ran]).toEqual([1, 1]);
    g1.markFirstThreadDrawn();
    expect([scheduled, ran]).toEqual([1, 1]);

    let s2 = 0, r2 = 0;
    const g2 = new r.ViewerPrefetchGate((fn) => { s2++; fn(); }, () => { r2++; });
    g2.markFirstThreadDrawn();
    expect([s2, r2]).toEqual([0, 0]);
    g2.markBasePrefetched();
    expect([s2, r2]).toEqual([1, 1]);
  });
});
