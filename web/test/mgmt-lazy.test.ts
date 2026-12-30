import { afterAll, beforeEach, describe, expect, mock, test } from "bun:test";
import { readFileSync } from "node:fs";
import { join } from "node:path";

mock.module("virtual:i18n", () => ({ CATALOGS: {} }));

class El {
  className = "";
  type = "";
  textContent = "";
  attrs: Record<string, string> = {};
  kids: El[] = [];
  press: Array<(e?: unknown) => void> = [];
  parent: El | null = null;
  constructor(readonly tag: string) {}
  setAttribute(k: string, v: string): void { this.attrs[k] = v; }
  append(...ns: El[]): void {
    for (const n of ns) { n.parent = this; this.kids.push(n); }
  }
  replaceChildren(...ns: El[]): void {
    for (const k of this.kids) k.parent = null;
    this.kids = [];
    this.append(...ns);
  }
  remove(): void {
    if (this.parent) {
      this.parent.kids = this.parent.kids.filter((k) => k !== this);
      this.parent = null;
    }
  }
  addEventListener(_: string, fn: (e?: unknown) => void): void { this.press.push(fn); }
  all(): El[] { return [this, ...this.kids.flatMap((k) => k.all())]; }
  has(id: string): boolean { return this.all().some((e) => e.attrs["data-testid"] === id); }
  button(text: string): El | undefined { return this.all().find((e) => e.tag === "button" && e.textContent === text); }
  text(): string { return this.all().map((e) => e.textContent).join(" "); }
}

const own = globalThis as Record<string, unknown>;
const prevDoc = own.document, prevLoc = own.location;
let reloads = 0;
own.document = { createElement: (t: string) => new El(t) };
own.location = { reload: () => { reloads++; } };
afterAll(() => { own.document = prevDoc; own.location = prevLoc; });

const turn = async (): Promise<void> => { for (let i = 0; i < 8; i++) await Promise.resolve(); };

let copy = 0;
async function rig() {
  const { LazyMgmtStrip } = await import(`../src/mgmt-lazy.ts?${copy++}`) as typeof import("../src/mgmt-lazy");
  const did: string[] = [];
  const tries: Array<{ n: number; ok: () => void; fail: (e?: Error) => void }> = [];
  let onState: (s: string) => void = () => {};
  let now = "reconnecting";
  let realOpen = false;
  const hub = {
    getState: () => now,
    onState: (f: (s: string) => void) => { onState = f; return () => {}; },
  };
  const FakeMgmtStrip = class {
    constructor(_p: unknown, _s: unknown, _cb: unknown) { did.push("construct"); }
    isOpen() { return realOpen; }
    clear() { realOpen = false; did.push("clear"); }
    async watchProject(path: string) { did.push(`watch ${path}`); }
    handleInfo(info: Record<string, unknown>) { did.push(`info ${JSON.stringify(info)}`); }
    getTabs() { return [{ id: "plan", label: "Plan" }]; }
    openTab(id: string) { realOpen = true; did.push(`open ${id}`); }
    closePanel() { realOpen = false; did.push("close"); }
  };
  const mod = { MgmtStrip: FakeMgmtStrip };
  const load = (n: number) => new Promise((ok, no) => {
    tries.push({ n, ok: () => ok(mod), fail: (e = new TypeError("offline")) => no(e) });
  });
  const panelParent = new El("div");
  const stripParent = new El("div");
  const mgmt = new LazyMgmtStrip(
    panelParent as never,
    stripParent as never,
    { hub, getThreadId: () => "t1", getThreadGen: () => 1, onSendText: () => {}, onOpenChange: (o) => did.push(`openChange ${o}`) } as never,
    load as never,
  );
  return { panelParent, mgmt, did, tries, state: (s: string) => { now = s; onState(s); } };
}

describe("LazyMgmtStrip chunk", () => {
  let r: Awaited<ReturnType<typeof rig>>;
  beforeEach(async () => { reloads = 0; r = await rig(); });

  test("watchProject and handleInfo before load merge into one object (later keys win, unrelated keys dropped)", async () => {
    await r.mgmt.watchProject("/proj/a");
    expect(r.tries.length).toBe(0);
    r.mgmt.handleInfo({ "other.key": "ignored" });
    expect(r.tries.length).toBe(0);
    r.mgmt.handleInfo({ "mgmt.plan": "v1", "kicad.checks.drc": "old", "unrelated": "x" });
    r.mgmt.handleInfo({ "mgmt.plan": "v2" });
    expect(r.tries.length).toBe(1);
    r.tries[0].ok();
    await turn();
    expect(r.did).toEqual([
      "construct",
      'info {"mgmt.plan":"v2","kicad.checks.drc":"old"}',
      "watch /proj/a",
    ]);
    expect(r.mgmt.getTabs().map((x) => x.id)).toEqual(["plan"]);
  });

  test("openTab before chunk arrives coalesces, and closePanel cancels pending open", async () => {
    r.mgmt.openTab("bom");
    r.mgmt.openTab("plan");
    expect(r.tries.length).toBe(1);
    expect(r.mgmt.isOpen()).toBe(true);
    expect(r.panelParent.has("mgmt-chunk-loading")).toBe(true);
    r.mgmt.closePanel();
    expect(r.mgmt.isOpen()).toBe(false);
    r.tries[0].ok();
    await turn();
    expect(r.did).toEqual(["openChange true", "openChange false", "construct"]);
    expect(r.mgmt.isOpen()).toBe(false);
  });

  test("offline failure offers Retry and version mismatch offers Reload", async () => {
    r.mgmt.openTab("plan");
    r.tries[0].fail();
    await turn();
    expect(r.panelParent.has("mgmt-chunk-failed")).toBe(true);
    expect(r.panelParent.text()).toContain("The hub is not reachable. Try again.");
    expect(r.panelParent.button("Retry")).toBeDefined();

    r.panelParent.button("Retry")!.press[0]();
    expect(r.tries.map((t) => t.n)).toEqual([0, 1]);
    r.tries[1].fail(new SyntaxError("missing export"));
    await turn();
    expect(r.panelParent.text()).toContain("Reload the page");
    r.panelParent.button("Reload")!.press[0]();
    expect(reloads).toBe(1);
  });

  test("once the page is up, a project without its strip fetches the chunk, and again after a try that failed", async () => {
    await r.mgmt.watchProject("/proj/a");
    expect(r.tries.length).toBe(0);
    r.mgmt.prefetch();
    r.tries[0].fail();
    await turn();
    expect(r.panelParent.kids.length).toBe(0);
    await r.mgmt.watchProject("/proj/b");
    expect(r.tries.length).toBe(2);
    r.tries[1].fail();
    await turn();
    r.state("connected");
    expect(r.tries.length).toBe(3);
    r.tries[2].ok();
    await turn();
    expect(r.did).toEqual(["construct", "watch /proj/b"]);
  });

  test("the window a page popped out into asks for the chunk itself", () => {
    const app = readFileSync(join(import.meta.dir, "..", "src", "app.ts"), "utf8");
    const popout = app.slice(app.indexOf("runPopoutWindow(spec, hub"));
    expect(popout.indexOf("mgmt.prefetch()")).toBeGreaterThan(popout.indexOf("new LazyMgmtStrip("));
  });

  test("built bundles: app.js has no mgmt/plan-canvas code and mgmt.js shares app.js exports", () => {
    const appJs = readFileSync(join(import.meta.dir, "../dist/assets/app.js"), "utf8");
    const mgmtJs = readFileSync(join(import.meta.dir, "../dist/assets/mgmt.js"), "utf8");
    expect(appJs).not.toContain("bp-plan-canvas");
    expect(appJs).not.toContain("bp-mgmt-panel");
    expect(mgmtJs).toContain("bp-plan-canvas");
    expect(mgmtJs).toContain("bp-mgmt-panel");
    expect(mgmtJs).toMatch(/from\s*"\.\/app\.js"/);
  });
});
