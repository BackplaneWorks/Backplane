// Setup's code comes as a chunk: what the hub says, a press and a failure while it is on its way.
import { afterAll, beforeEach, describe, expect, mock, test } from "bun:test";
import { readFileSync } from "node:fs";
import { join } from "node:path";

mock.module("virtual:i18n", () => ({ CATALOGS: {} }));

class El {
  className = ""; type = ""; textContent = ""; tabIndex = 0; isConnected = true;
  attrs: Record<string, string> = {}; kids: El[] = []; parent: El | null = null;
  press: Array<() => void> = [];
  constructor(readonly tag: string) {}
  setAttribute(k: string, v: string): void { this.attrs[k] = v; }
  getAttribute(k: string): string | null { return this.attrs[k] ?? null; }
  hasAttribute(k: string): boolean { return k in this.attrs; }
  append(...ns: El[]): void { for (const n of ns) { n.parent = this; this.kids.push(n); } }
  replaceChildren(...ns: El[]): void { this.kids = []; this.append(...ns); }
  remove(): void { if (this.parent) this.parent.kids = this.parent.kids.filter((k) => k !== this); this.isConnected = false; }
  addEventListener(type: string, fn: () => void): void { if (type === "click") this.press.push(fn); }
  contains(n: unknown): boolean { return n === this || this.kids.some((k) => k.contains(n)); }
  querySelectorAll(): El[] { return []; }
  focus(): void {}
  all(): El[] { return [this, ...this.kids.flatMap((k) => k.all())]; }
  button(text: string): El | undefined { return this.all().find((e) => e.tag === "button" && e.textContent === text); }
}

const own = globalThis as Record<string, unknown>;
const before = { document: own.document, location: own.location, window: own.window };
let body = new El("body");
let keys: Array<(e: unknown) => void> = [];
let reloads = 0;
beforeEach(() => {
  body = new El("body"); keys = []; reloads = 0;
  own.document = {
    createElement: (t: string) => new El(t), activeElement: null, body,
    addEventListener: (_: string, fn: (e: unknown) => void) => { keys.push(fn); },
    removeEventListener: (_: string, fn: (e: unknown) => void) => { keys = keys.filter((x) => x !== fn); },
  };
  own.window = {};
  own.location = { reload: () => { reloads++; } };
});
afterAll(() => { Object.assign(own, before); });

const { LazyOnboardOverlay } = await import("../src/onboard-lazy");
const turn = async (): Promise<void> => { for (let i = 0; i < 20; i++) await Promise.resolve(); };
const covers = (): number => body.kids.filter((k) => k.attrs["data-testid"] === "ob-cover").length;
const SETUP = { id: "setup" };

function rig(answers: Array<Record<string, unknown>>, connected = true) {
  const sent: Array<Record<string, unknown>> = []; const did: unknown[] = []; const banner: unknown[] = []; const coveredAtDraw: number[] = [];
  let loads = 0; let give!: () => void; let refuse!: (e: unknown) => void;
  class Overlay {
    private up = false;
    show(tour: { id: string }) { this.up = true; coveredAtDraw.push(covers()); did.push(["show", tour.id]); }
    async open(mode: string) { this.up = true; did.push(["open", mode]); }
    async refresh() { did.push("refresh"); }
    isOpen() { return this.up; }
  }
  const lazy = new LazyOnboardOverlay({
    rpc: async (method, params) => { if (method === "onboard.act") { sent.push(params); return { resume: { label: "Continue setup" } }; } return answers.length > 1 ? answers.shift()! : answers[0]!; },
    onClose: () => {}, onOpenAccounts: () => {}, onResumeChange: (r) => banner.push(r?.label ?? null),
  }, () => connected, () => { loads++; return new Promise((res, rej) => { give = () => res({ OnboardOverlay: Overlay } as never); refuse = rej; }); });
  return { lazy, sent, did, banner, coveredAtDraw, loads: () => loads, give: () => give(), refuse: (e: unknown) => refuse(e) };
}

describe("LazyOnboardOverlay", () => {
  test("no setup to show: nothing is fetched and nothing covers the page", async () => {
    const r = rig([{ tour: null }]);
    await r.lazy.refresh();
    expect([r.loads(), covers(), r.lazy.isOpen()]).toEqual([0, 0, false]);
  });

  test("a setup covers the page at once, and the newest answer is drawn before the cover goes", async () => {
    const r = rig([{ tour: SETUP }, { tour: { id: "project" } }]);
    void r.lazy.refresh(); await turn();
    expect([covers(), r.lazy.isOpen()]).toEqual([1, true]);
    void r.lazy.refresh(); await turn();
    r.give(); await turn();
    expect(r.did).toEqual([["show", "project"]]);
    expect(r.coveredAtDraw).toEqual([1]);
    expect([r.loads(), covers(), r.lazy.isOpen(), keys.length]).toEqual([1, 0, true, 0]);
    await r.lazy.refresh();
    expect(r.did.at(-1)).toBe("refresh");
  });

  test("setup ended elsewhere before the code came: the cover goes and nothing opens", async () => {
    const r = rig([{ tour: SETUP }, { tour: null }]);
    void r.lazy.refresh(); await turn();
    await r.lazy.refresh();
    expect(covers()).toBe(0);
    r.give(); await turn();
    expect([r.did, covers()]).toEqual([[], 0]);
  });

  test("the banner fetches ahead; a press before it is here opens setup once", async () => {
    const r = rig([{ tour: null, resume: { label: "Continue setup" } }]);
    void r.lazy.refresh(); await turn();
    expect([r.loads(), covers(), r.banner]).toEqual([1, 0, ["Continue setup"]]);
    void r.lazy.open("resume"); void r.lazy.open("resume"); await turn();
    expect(covers()).toBe(1);
    r.give(); await turn();
    expect([r.did, r.loads(), covers()]).toEqual([[["open", "resume"]], 1, 0]);
  });

  test("not reachable: Retry fetches again", async () => {
    const r = rig([{ tour: SETUP }], false);
    void r.lazy.refresh(); await turn();
    r.refuse(new TypeError("network")); await turn();
    body.button("Retry")!.press[0]!(); await turn();
    expect(r.loads()).toBe(2);
    r.give(); await turn();
    expect([r.did, covers()]).toEqual([[["show", "setup"]], 0]);
  });

  test("the hub was updated since the page was loaded: Reload, and setup can be skipped for now", async () => {
    const r = rig([{ tour: SETUP }], false);
    void r.lazy.refresh(); await turn();
    r.refuse(new SyntaxError("app.js does not provide an export")); await turn();
    body.button("Reload")!.press[0]!();
    expect(reloads).toBe(1);
    body.button("Skip setup")!.press[0]!(); await turn();
    expect([covers(), r.sent.map((s) => s.action), r.banner.at(-1)]).toEqual([0, ["ob-skip"], "Continue setup"]);
    await r.lazy.refresh();
    expect(covers()).toBe(0);
  });

  test("built bundles: app.js holds neither setup's pages nor the usage panel", () => {
    const js = (n: string): string => readFileSync(join(import.meta.dir, "../dist/assets", n), "utf8");
    for (const [chunk, mark] of [["onboard.js", "onboard-overlay"], ["usage-popover.js", "bp-usage-spark"]] as const) {
      expect(js("app.js")).not.toContain(mark);
      expect(js(chunk)).toContain(mark);
      expect(js(chunk)).toContain('from"./app.js"');
    }
  });
});
