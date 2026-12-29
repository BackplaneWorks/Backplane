import { describe, expect, mock, test } from "bun:test";

mock.module("virtual:i18n", () => ({ CATALOGS: { en: {} } }));

const { mountDiffPane } = await import("../src/viewers/diff-pane");

function createMiniDom() {
  let bodyReplaceCalls = 0;
  let queryCalls = 0;
  const scrolled: any[] = [];

  class MiniEl {
    tagName: string;
    className = "";
    textContent = "";
    title = "";
    type = "";
    value = "";
    hidden = false;
    tabIndex = 0;
    clientWidth = 1200;
    scrollTop = 0;
    selected = false;
    disabled = false;
    rows = 3;
    placeholder = "";
    parentElement: MiniEl | null = null;
    children: MiniEl[] = [];
    dataset: Record<string, string> = {};
    attrs = new Map<string, string>();
    listeners = new Map<string, Array<(e: any) => void>>();
    classList = {
      add: (...cs: string[]) => {
        const s = new Set(this.className.split(/\s+/).filter(Boolean));
        for (const c of cs) s.add(c);
        this.className = [...s].join(" ");
      },
      remove: (...cs: string[]) => {
        const s = new Set(this.className.split(/\s+/).filter(Boolean));
        for (const c of cs) s.delete(c);
        this.className = [...s].join(" ");
      },
      contains: (c: string) => this.className.split(/\s+/).includes(c),
    };
    constructor(tag: string) { this.tagName = tag.toUpperCase(); }
    get childElementCount() { return this.children.filter((c) => c.tagName !== "#TEXT").length; }
    get nextElementSibling(): MiniEl | null {
      if (!this.parentElement) return null;
      const i = this.parentElement.children.indexOf(this);
      for (let j = i + 1; j < this.parentElement.children.length; j++) {
        if (this.parentElement.children[j].tagName !== "#TEXT") return this.parentElement.children[j];
      }
      return null;
    }
    setAttribute(k: string, v: string) { this.attrs.set(k, v); }
    getAttribute(k: string) { return this.attrs.get(k) ?? null; }
    appendChild(c: MiniEl) {
      if (c.tagName === "#FRAG") {
        for (const ch of c.children) { ch.parentElement = this; this.children.push(ch); }
        c.children = [];
      } else {
        if (c.parentElement) c.remove();
        c.parentElement = this;
        this.children.push(c);
      }
      return c;
    }
    append(...cs: MiniEl[]) { for (const c of cs) this.appendChild(c); }
    replaceChildren(...cs: MiniEl[]) {
      if (this.className.includes("bp-diff-body")) bodyReplaceCalls++;
      for (const ch of this.children) ch.parentElement = null;
      this.children = [];
      this.append(...cs);
    }
    remove() {
      if (!this.parentElement) return;
      const i = this.parentElement.children.indexOf(this);
      if (i >= 0) this.parentElement.children.splice(i, 1);
      this.parentElement = null;
    }
    after(n: MiniEl) {
      if (!this.parentElement) return;
      if (n.parentElement) n.remove();
      const i = this.parentElement.children.indexOf(this);
      n.parentElement = this.parentElement;
      this.parentElement.children.splice(i + 1, 0, n);
    }
    addEventListener(t: string, fn: (e: any) => void) {
      const a = this.listeners.get(t) ?? [];
      a.push(fn);
      this.listeners.set(t, a);
    }
    dispatch(t: string, ev: any = {}) {
      ev.target ??= this;
      ev.preventDefault ??= () => {};
      ev.stopPropagation ??= () => {};
      let cur: MiniEl | null = this;
      while (cur) {
        for (const fn of cur.listeners.get(t) ?? []) fn(ev);
        cur = cur.parentElement;
      }
    }
    matches(sel: string): boolean {
      const parts = sel.split(",").map((s) => s.trim());
      return parts.some((p) => {
        if (p === "textarea" || p === "select" || p === "input") return this.tagName === p.toUpperCase();
        const mAttr = /^([^[\]]*)\[([^=\]]+)(?:="([^"]*)")?\]$/.exec(p);
        let clsPart = p;
        if (mAttr) {
          clsPart = mAttr[1];
          const k = mAttr[2];
          const v = mAttr[3];
          const val = k.startsWith("data-") ? this.dataset[k.slice(5)] : this.attrs.get(k);
          if (val === undefined) return false;
          if (v !== undefined && val !== v) return false;
        }
        if (!clsPart) return true;
        return clsPart.split(".").filter(Boolean).every((c) => this.classList.contains(c));
      });
    }
    closest(sel: string): MiniEl | null {
      let cur: MiniEl | null = this;
      while (cur) {
        if (cur.matches(sel)) return cur;
        cur = cur.parentElement;
      }
      return null;
    }
    querySelectorAll(sel: string): MiniEl[] {
      queryCalls++;
      const out: MiniEl[] = [];
      const walk = (n: MiniEl) => {
        for (const c of n.children) {
          if (c.matches(sel)) out.push(c);
          walk(c);
        }
      };
      walk(this);
      return out;
    }
    querySelector(sel: string): MiniEl | null { return this.querySelectorAll(sel)[0] ?? null; }
    scrollIntoView(opts?: unknown) { scrolled.push({ el: this, opts }); }
    focus() {}
  }

  function serialize(n: MiniEl): string {
    if (n.tagName === "#TEXT") return n.textContent;
    const cls = n.className.split(/\s+/).filter(Boolean).join(" ");
    const attrs: string[] = [];
    if (cls) attrs.push(`class="${cls}"`);
    if (n.title) attrs.push(`title="${n.title}"`);
    if (n.type) attrs.push(`type="${n.type}"`);
    if (n.disabled) attrs.push("disabled");
    for (const k of Object.keys(n.dataset).sort()) attrs.push(`data-${k}="${n.dataset[k]}"`);
    for (const k of [...n.attrs.keys()].sort()) attrs.push(`${k}="${n.attrs.get(k)}"`);
    const open = attrs.length ? `<${n.tagName} ${attrs.join(" ")}>` : `<${n.tagName}>`;
    const inner = n.children.length ? n.children.map(serialize).join("") : n.textContent;
    return `${open}${inner}</${n.tagName}>`;
  }

  const winListeners = new Map<string, Array<(e: any) => void>>();
  const doc: any = {
    visibilityState: "visible",
    createElement: (tag: string) => new MiniEl(tag),
    createDocumentFragment: () => new MiniEl("#FRAG"),
    createTextNode: (t: string) => { const n = new MiniEl("#TEXT"); n.textContent = t; return n; },
  };
  const win: any = {
    setTimeout,
    clearTimeout,
    addEventListener: (t: string, fn: any) => {
      const a = winListeners.get(t) ?? [];
      a.push(fn);
      winListeners.set(t, a);
    },
    removeEventListener: (t: string, fn: any) => {
      const a = winListeners.get(t);
      if (!a) return;
      const i = a.indexOf(fn);
      if (i >= 0) a.splice(i, 1);
    },
    dispatch: (t: string, ev: any = {}) => {
      for (const fn of [...(winListeners.get(t) ?? [])]) fn(ev);
    },
  };
  return {
    MiniEl,
    doc,
    win,
    serialize,
    getBodyReplaces: () => bodyReplaceCalls,
    resetBodyReplaces: () => { bodyReplaceCalls = 0; },
    getQueryCalls: () => queryCalls,
    resetQueryCalls: () => { queryCalls = 0; },
    scrolled,
  };
}

function makeRichPage(nowSec: number) {
  // File 1: has a foldable stretch of 16 context lines (>12 triggers foldContext), 2 hunks, comments under rows
  const linesA: any[] = [
    { k: 4, t: "@@ -1,22 +1,23 @@ fnAlpha", o: "", n: "", h: "a0", a: ["stage", "discard"] },
    { k: 0, t: "ctx0", o: "1", n: "1" },
    { k: 2, t: "oldA", o: "2", n: "", i: 0, c: ["c1"] },
    { k: 1, t: "newA1", o: "", n: "2", i: 1, c: ["c2"] },
    { k: 1, t: "newA2", o: "", n: "3", i: 2 },
  ];
  for (let i = 0; i < 16; i++) {
    linesA.push({ k: 0, t: `fold_ctx_${i}`, o: String(3 + i), n: String(4 + i) });
  }
  linesA.push(
    { k: 1, t: "afterFold", o: "", n: "20", i: 3 },
    { k: 4, t: "@@ -40,4 +41,5 @@ fnAlpha2", o: "", n: "", h: "a1", a: ["stage"] },
    { k: 0, t: "ctxH2", o: "40", n: "41" },
    { k: 2, t: "delH2", o: "41", n: "", i: 4 },
    { k: 1, t: "addH2", o: "", n: "42", i: 5, c: ["c3"] },
    { k: 1, t: "addH2b", o: "", n: "43", i: 6 },
  );

  // File 2: starts open, will be toggled shut/open during the differential run
  const linesB: any[] = [
    { k: 4, t: "@@ -1,4 +1,5 @@ fnBeta", o: "", n: "", h: "b0", a: ["stage"] },
    { k: 0, t: "b_ctx", o: "1", n: "1" },
    { k: 1, t: "b_add1", o: "", n: "2", i: 0, c: ["c4"] },
    { k: 1, t: "b_add2", o: "", n: "3", i: 1 },
    { k: 4, t: "@@ -20,3 +22,4 @@ fnBeta2", o: "", n: "", h: "b1", a: ["stage"] },
    { k: 2, t: "b_del", o: "20", n: "", i: 2 },
    { k: 1, t: "b_new", o: "", n: "22", i: 3 },
  ];

  // File 3: single hunk with meta line
  const linesC: any[] = [
    { k: 4, t: "@@ -1,3 +1,4 @@ fnGamma", o: "", n: "", h: "c0", a: ["stage"] },
    { k: 1, t: "g_1", o: "", n: "1", i: 0 },
    { k: 1, t: "g_2", o: "", n: "2", i: 1 },
    { k: 3, t: "\\ No newline at end of file", o: "", n: "" },
  ];

  return {
    summary: "3 files changed",
    scope: "thread",
    scopes: [{ id: "thread", label: "Thread", n: 3 }],
    context: 3,
    held: 1,
    open: 2,
    undo: "",
    comments: [
      { id: "c1", file: "src/a.ts", side: "old", l0: 2, l1: 2, place: "a.ts:2", by: "alex", at: nowSec, state: "open", text: "check old line", replies: [] },
      { id: "c2", file: "src/a.ts", side: "new", l0: 2, l1: 2, place: "a.ts:2", by: "sam", at: nowSec, state: "held", text: "pending note", replies: [] },
      { id: "c3", file: "src/a.ts", side: "new", l0: 42, l1: 42, place: "a.ts:42", by: "alex", at: nowSec, state: "open", text: "second hunk note", replies: [] },
      { id: "c4", file: "src/b.ts", side: "new", l0: 2, l1: 2, place: "b.ts:2", by: "sam", at: nowSec, state: "open", text: "beta comment", replies: [] },
    ],
    files: [
      { name: "src/a.ts", from: "", status: "modified", add: 5, del: 2, binary: false, acts: ["stage"], lines: linesA },
      { name: "src/b.ts", from: "", status: "modified", add: 3, del: 1, binary: false, acts: ["stage"], lines: linesB },
      { name: "src/c.ts", from: "", status: "added", add: 2, del: 0, binary: false, acts: ["stage"], lines: linesC },
    ],
  };
}

describe("diff-pane: in-place j/k stepping and line-drag selection", () => {
  test("j/k and drag move focus, selection, and selbar with 0 body rebuilds and 0 DOM queries", async () => {
    const dom = createMiniDom();
    const saved = {
      document: (globalThis as any).document,
      window: (globalThis as any).window,
      localStorage: (globalThis as any).localStorage,
      ResizeObserver: (globalThis as any).ResizeObserver,
    };
    (globalThis as any).document = dom.doc;
    (globalThis as any).window = dom.win;
    (globalThis as any).localStorage = { getItem: () => "unified", setItem: () => {} };
    (globalThis as any).ResizeObserver = undefined;

    try {
      const page = makeRichPage(Math.floor(Date.now() / 1000));
      const stage = dom.doc.createElement("div");
      const handle = mountDiffPane(stage, { hub: { rpc: async () => ({ review: page }) } } as any, "t1");
      await new Promise((r) => setTimeout(r, 0));

      const root = stage.querySelector(".bp-diff-pane")!;
      const body = stage.querySelector(".bp-diff-body")!;
      const hunks = body.querySelectorAll(".bp-dh");
      const rows = body.querySelectorAll(".bp-dr");
      const g1 = rows[1].querySelector(".bp-diff-no")!;
      const g3 = rows[3].querySelector(".bp-diff-no")!;

      dom.resetBodyReplaces();
      dom.resetQueryCalls();
      dom.scrolled.length = 0;

      // Press j twice, then k once: 0 body rebuilds, 0 querySelector calls
      root.dispatch("keydown", { key: "j" });
      expect(hunks[0].classList.contains("is-focus")).toBe(true);
      expect(hunks[1].classList.contains("is-focus")).toBe(false);
      expect(dom.scrolled.length).toBe(1);
      expect(dom.scrolled[0]).toEqual({ el: hunks[0], opts: { block: "center" } });

      root.dispatch("keydown", { key: "j" });
      expect(hunks[0].classList.contains("is-focus")).toBe(false);
      expect(hunks[1].classList.contains("is-focus")).toBe(true);

      root.dispatch("keydown", { key: "k" });
      expect(hunks[0].classList.contains("is-focus")).toBe(true);
      expect(dom.getBodyReplaces()).toBe(0);
      expect(dom.getQueryCalls()).toBe(0);

      // Drag from row 1 to row 3 in src/a.ts: 0 body rebuilds, 0 querySelector calls
      g1.dispatch("mousedown", { button: 0 });
      g3.dispatch("mouseover", {});
      dom.win.dispatch("mouseup");
      expect(rows[1].classList.contains("is-picked")).toBe(true);
      expect(rows[2].classList.contains("is-picked")).toBe(true);
      expect(rows[3].classList.contains("is-picked")).toBe(true);
      expect(dom.getBodyReplaces()).toBe(0);
      expect(dom.getQueryCalls()).toBe(0);
      expect(body.querySelectorAll(".bp-diff-selbar").length).toBe(1);

      handle.destroy();
    } finally {
      Object.assign(globalThis, saved);
    }
  });

  for (const mode of ["unified", "split"] as const) {
    test(`differential HTML equality vs full render across randomized steps (${mode})`, async () => {
      const dom = createMiniDom();
      const saved = {
        document: (globalThis as any).document,
        window: (globalThis as any).window,
        localStorage: (globalThis as any).localStorage,
        ResizeObserver: (globalThis as any).ResizeObserver,
      };
      (globalThis as any).document = dom.doc;
      (globalThis as any).window = dom.win;
      let storedMode: string = mode;
      (globalThis as any).localStorage = {
        getItem: () => storedMode,
        setItem: (_k: string, v: string) => { storedMode = v; },
      };
      (globalThis as any).ResizeObserver = undefined;

      try {
        const nowSec = Math.floor(Date.now() / 1000);
        const page = makeRichPage(nowSec);
        const stageFast = dom.doc.createElement("div");
        const stageOracle = dom.doc.createElement("div");
        const fast = mountDiffPane(stageFast, { hub: { rpc: async () => ({ review: page }) } } as any, "t1");
        const oracle = mountDiffPane(stageOracle, { hub: { rpc: async () => ({ review: page }) } } as any, "t1");
        await new Promise((r) => setTimeout(r, 0));

        const rootFast = stageFast.querySelector(".bp-diff-pane")!;
        const bodyFast = stageFast.querySelector(".bp-diff-body")!;
        const rootOracle = stageOracle.querySelector(".bp-diff-pane")!;
        const bodyOracle = stageOracle.querySelector(".bp-diff-body")!;

        // Shut src/b.ts initially on both panes so shut-file expansion via j/k is exercised
        const shutBtnFast = bodyFast.querySelectorAll(".bp-diff-tog")[1];
        const shutBtnOracle = bodyOracle.querySelectorAll(".bp-diff-tog")[1];
        shutBtnFast.dispatch("click");
        shutBtnOracle.dispatch("click");

        // Force oracle to do a full render without changing any logical state (toggles mode twice)
        const forceFullRenderOracle = () => {
          rootOracle.dispatch("keydown", { key: "v" });
          rootOracle.dispatch("keydown", { key: "v" });
        };

        const assertEqual = (label: string) => {
          forceFullRenderOracle();
          expect(dom.serialize(bodyFast), label).toBe(dom.serialize(bodyOracle));
        };

        assertEqual("initial");

        // Deterministic PRNG (Mulberry32)
        let seed = mode === "unified" ? 1234567 : 7654321;
        const rand = () => {
          seed |= 0; seed = (seed + 0x6d2b79f5) | 0;
          let t = Math.imul(seed ^ (seed >>> 15), 1 | seed);
          t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
          return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
        };
        const pick = <T,>(arr: T[]): T => arr[Math.floor(rand() * arr.length)];

        const guttersOf = (body: any) => body.querySelectorAll(".bp-diff-no[data-ri]").filter((g: any) => Number(g.dataset.ri) >= 0);

        for (let stepIdx = 0; stepIdx < 120; stepIdx++) {
          const op = rand();
          if (op < 0.25) {
            // j or k
            const key = rand() < 0.6 ? "j" : "k";
            rootFast.dispatch("keydown", { key });
            rootOracle.dispatch("keydown", { key });
            assertEqual(`step ${stepIdx}: key ${key}`);
          } else if (op < 0.45) {
            // click or shift-click a gutter (and release)
            const gf = guttersOf(bodyFast);
            const go = guttersOf(bodyOracle);
            expect(gf.length).toBe(go.length);
            if (gf.length === 0) continue;
            const idx = Math.floor(rand() * gf.length);
            const shiftKey = rand() < 0.4;
            gf[idx].dispatch("mousedown", { button: 0, shiftKey });
            go[idx].dispatch("mousedown", { button: 0, shiftKey });
            assertEqual(`step ${stepIdx}: mousedown shift=${shiftKey}`);
            dom.win.dispatch("mouseup");
            assertEqual(`step ${stepIdx}: mouseup after click shift=${shiftKey}`);
          } else if (op < 0.78) {
            // drag across 1..5 gutters (both forward and backward, including across comments and across files)
            const gf = guttersOf(bodyFast);
            const go = guttersOf(bodyOracle);
            if (gf.length < 2) continue;
            const start = Math.floor(rand() * gf.length);
            gf[start].dispatch("mousedown", { button: 0 });
            go[start].dispatch("mousedown", { button: 0 });
            assertEqual(`step ${stepIdx}: drag start`);
            const hops = 1 + Math.floor(rand() * 5);
            for (let h = 0; h < hops; h++) {
              const curGf = guttersOf(bodyFast);
              const curGo = guttersOf(bodyOracle);
              const next = Math.floor(rand() * curGf.length);
              curGf[next].dispatch("mouseover", {});
              curGo[next].dispatch("mouseover", {});
              assertEqual(`step ${stepIdx}: drag hop ${h}`);
            }
            dom.win.dispatch("mouseup");
            assertEqual(`step ${stepIdx}: drag mouseup`);
          } else if (op < 0.88) {
            // toggle a file shut/open
            const togsF = bodyFast.querySelectorAll(".bp-diff-tog");
            const togsO = bodyOracle.querySelectorAll(".bp-diff-tog");
            const idx = Math.floor(rand() * togsF.length);
            togsF[idx].dispatch("click");
            togsO[idx].dispatch("click");
            assertEqual(`step ${stepIdx}: toggle file ${idx}`);
          } else if (op < 0.94) {
            // open a fold if any exists
            const foldsF = bodyFast.querySelectorAll(".bp-diff-fold");
            const foldsO = bodyOracle.querySelectorAll(".bp-diff-fold");
            if (foldsF.length > 0) {
              const idx = Math.floor(rand() * foldsF.length);
              foldsF[idx].dispatch("click");
              foldsO[idx].dispatch("click");
              assertEqual(`step ${stepIdx}: open fold`);
            }
          } else {
            // Escape
            rootFast.dispatch("keydown", { key: "Escape" });
            rootOracle.dispatch("keydown", { key: "Escape" });
            assertEqual(`step ${stepIdx}: Escape`);
          }
        }

        fast.destroy();
        oracle.destroy();
      } finally {
        Object.assign(globalThis, saved);
      }
    });
  }
});
