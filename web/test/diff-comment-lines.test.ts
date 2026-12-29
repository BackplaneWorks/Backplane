import { describe, expect, mock, test } from "bun:test";

mock.module("virtual:i18n", () => ({ CATALOGS: { en: {} } }));

const { relocateAnchor, snapshotAnchor } = await import("../src/viewers/diff-model");
const { mountDiffPane } = await import("../src/viewers/diff-pane");

function createMiniDom() {
  class El {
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
    parentElement: El | null = null;
    children: El[] = [];
    dataset: Record<string, string> = {};
    attrs = new Map<string, string>();
    listeners = new Map<string, Array<(e: any) => void>>();
    classList = {
      add: (...cs: string[]) => { const s = new Set(this.className.split(/\s+/).filter(Boolean)); for (const c of cs) s.add(c); this.className = [...s].join(" "); },
      remove: (...cs: string[]) => { const s = new Set(this.className.split(/\s+/).filter(Boolean)); for (const c of cs) s.delete(c); this.className = [...s].join(" "); },
      contains: (c: string) => this.className.split(/\s+/).includes(c),
    };
    constructor(tag: string) { this.tagName = tag.toUpperCase(); }
    get isConnected() { return this.parentElement !== null; }
    get childElementCount() { return this.children.filter((c) => c.tagName !== "#TEXT").length; }
    setAttribute(k: string, v: string) { this.attrs.set(k, v); }
    getAttribute(k: string) { return this.attrs.get(k) ?? null; }
    appendChild(c: El) {
      if (c.tagName === "#FRAG") { for (const ch of c.children) { ch.parentElement = this; this.children.push(ch); } c.children = []; }
      else { if (c.parentElement) c.remove(); c.parentElement = this; this.children.push(c); }
      return c;
    }
    append(...cs: El[]) { for (const c of cs) this.appendChild(c); }
    prepend(...cs: El[]) {
      for (const c of cs.reverse()) {
        if (c.parentElement) c.remove();
        c.parentElement = this;
        this.children.unshift(c);
      }
    }
    replaceChildren(...cs: El[]) { for (const ch of this.children) ch.parentElement = null; this.children = []; this.append(...cs); }
    remove() { if (!this.parentElement) return; const i = this.parentElement.children.indexOf(this); if (i >= 0) this.parentElement.children.splice(i, 1); this.parentElement = null; }
    after(n: El) { if (!this.parentElement) return; if (n.parentElement) n.remove(); const i = this.parentElement.children.indexOf(this); n.parentElement = this.parentElement; this.parentElement.children.splice(i + 1, 0, n); }
    addEventListener(t: string, fn: (e: any) => void) { const a = this.listeners.get(t) ?? []; a.push(fn); this.listeners.set(t, a); }
    dispatch(t: string, ev: any = {}) {
      ev.target ??= this; ev.preventDefault ??= () => {}; ev.stopPropagation ??= () => {};
      let cur: El | null = this;
      while (cur) { for (const fn of cur.listeners.get(t) ?? []) fn(ev); cur = cur.parentElement; }
    }
    matches(sel: string): boolean {
      const mAttr = /^([^[\]]*)\[([^=\]]+)(?:="([^"]*)")?\]$/.exec(sel.trim());
      let clsPart = sel.trim();
      if (mAttr) {
        clsPart = mAttr[1];
        const k = mAttr[2], v = mAttr[3];
        const val = k.startsWith("data-") ? (this.dataset[k.slice(5)] ?? this.attrs.get(k)) : this.attrs.get(k);
        if (val === undefined) return false;
        if (v !== undefined && val !== v) return false;
      }
      if (!clsPart) return true;
      const parts = clsPart.split(".");
      if (parts[0] && this.tagName !== parts[0].toUpperCase()) return false;
      return parts.slice(1).filter(Boolean).every((c) => this.classList.contains(c));
    }
    closest(sel: string): El | null { let cur: El | null = this; while (cur) { if (cur.matches(sel)) return cur; cur = cur.parentElement; } return null; }
    querySelectorAll(sel: string): El[] {
      const out: El[] = [];
      const walk = (n: El) => { for (const c of n.children) { if (c.matches(sel)) out.push(c); walk(c); } };
      walk(this);
      return out;
    }
    querySelector(sel: string): El | null { return this.querySelectorAll(sel)[0] ?? null; }
    focus() {}
    setSelectionRange() {}
    scrollIntoView() {}
  }
  const doc: any = {
    visibilityState: "visible",
    activeElement: null,
    createElement: (tag: string) => new El(tag),
    createDocumentFragment: () => new El("#FRAG"),
    createTextNode: (t: string) => { const n = new El("#TEXT"); n.textContent = t; return n; },
  };
  const win: any = { setTimeout, clearTimeout, addEventListener: () => {}, removeEventListener: () => {} };
  return { doc, win };
}

describe("diff-pane comment anchoring across diff reloads and single-flight submit", () => {
  test("snapshotAnchor + relocateAnchor tracks shifted lines and returns null when lines are gone", () => {
    const oldRows: any[] = [
      { k: 4, t: "@@ -9,2 +9,3 @@ fn", o: "", n: "" },
      { k: 0, t: "ctx", o: "9", n: "9" },
      { k: 1, t: "const target = 42;", o: "", n: "10" },
    ];
    const snap = snapshotAnchor(oldRows, 2, 2)!;
    expect(snap).toEqual({ side: "new", l0: 10, l1: 10, lines: ["const target = 42;"] });

    // File changed above: row index 2 is now an unrelated deleted line, target moved to new line 15 (row 3)
    const shiftedRows: any[] = [
      { k: 4, t: "@@ -2,3 +2,4 @@ fn", o: "", n: "" },
      { k: 0, t: "earlier", o: "2", n: "2" },
      { k: 2, t: "deletedEarlier", o: "3", n: "" },
      { k: 1, t: "const target = 42;", o: "", n: "15" },
    ];
    expect(relocateAnchor(shiftedRows, snap)).toEqual({ side: "new", l0: 15, l1: 15, a: 3, b: 3 });

    // Target line removed completely -> null (never posts on wrong line)
    const goneRows: any[] = [
      { k: 4, t: "@@ -2,2 +2,2 @@ fn", o: "", n: "" },
      { k: 2, t: "deletedEarlier", o: "3", n: "" },
    ];
    expect(relocateAnchor(goneRows, snap)).toBeNull();
  });

  test("reloaded diff relocates comment, keeps words when lines are gone, and allows one submit at a time", async () => {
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
      const makePage = (lines: any[]) => ({
        summary: "1 file changed", scope: "thread", scopes: [{ id: "thread", label: "Thread", n: 1 }],
        context: 3, comments: [], held: 0, open: 0, undo: "",
        files: [{ name: "a.ts", from: "", status: "modified", add: 1, del: 0, binary: false, acts: ["stage"], lines }],
      });

      let currentPage = makePage([
        { k: 4, t: "@@ -9,2 +9,3 @@ fn", o: "", n: "" },
        { k: 0, t: "ctx", o: "9", n: "9" },
        { k: 1, t: "const target = 42;", o: "", n: "10" },
      ]);
      const posted: any[] = [];
      let releaseCode: (() => void) | null = null;
      let holdNextReview = false;
      let releaseReview: (() => void) | null = null;

      const hub = {
        rpc: async (m: string, p: any) => {
          if (m === "viewer.review") {
            if (holdNextReview) {
              holdNextReview = false;
              await new Promise<void>((r) => { releaseReview = r; });
            }
            return { review: currentPage };
          }
          if (m === "review.code") {
            posted.push(p);
            await new Promise<void>((r) => { releaseCode = r; });
            return { ok: true };
          }
          return {};
        },
      };

      const stage = dom.doc.createElement("div");
      const pane = mountDiffPane(stage, { hub } as any, "t1");
      await new Promise((r) => setTimeout(r, 0));

      // Open composer on row 2 ("const target = 42;", new line 10)
      const plusBtns = stage.querySelectorAll(".bp-diff-plus");
      plusBtns[1].dispatch("click");
      const ta = stage.querySelector(".bp-dc-input")!;
      ta.value = "check this value";
      ta.dispatch("input");

      // 1. Diff reloads with target shifted to line 15 (and row 2 replaced by a deleted line)
      currentPage = makePage([
        { k: 4, t: "@@ -2,3 +2,4 @@ fn", o: "", n: "" },
        { k: 0, t: "earlier", o: "2", n: "2" },
        { k: 2, t: "unrelatedDel", o: "3", n: "" },
        { k: 1, t: "const target = 42;", o: "", n: "15" },
      ]);
      const refreshBtn = stage.querySelectorAll("button").find((b: any) => b.textContent === "Refresh")!;
      refreshBtn.dispatch("click");
      await new Promise((r) => setTimeout(r, 0));

      // Double-click "Start a review": only ONE review.code RPC fires, anchored to relocated line 15!
      const addBtn = stage.querySelector('[data-testid="diff-add-review"]')!;
      addBtn.dispatch("click");
      addBtn.dispatch("click");
      expect(posted.length).toBe(1);
      expect(posted[0]).toMatchObject({ op: "add", file: "a.ts", side: "new", l0: 15, l1: 15, text: "check this value" });
      // Hold trailing load(true) open: opening a new comment while load(true) is in flight must have enabled buttons!
      holdNextReview = true;
      releaseCode?.();
      await new Promise((r) => setTimeout(r, 0));
      stage.querySelectorAll(".bp-diff-plus")[2].dispatch("click");
      const midTa = stage.querySelector(".bp-dc-input")!;
      midTa.value = "typed while reload runs";
      midTa.dispatch("input");
      expect(stage.querySelector('[data-testid="diff-add-review"]')!.disabled).toBe(false);
      releaseReview?.();
      await new Promise((r) => setTimeout(r, 0));
      // Close that composer before test 2
      stage.querySelectorAll("button").find((b: any) => b.textContent === "Cancel")!.dispatch("click");

      // 2. Open composer again, then reload with those lines GONE -> words stay in box, 0 RPCs sent
      stage.querySelectorAll(".bp-diff-plus")[2].dispatch("click");
      const ta2 = stage.querySelector(".bp-dc-input")!;
      ta2.value = "my carefully written note";
      ta2.dispatch("input");

      currentPage = makePage([
        { k: 4, t: "@@ -2,2 +2,2 @@ fn", o: "", n: "" },
        { k: 2, t: "unrelatedDel", o: "3", n: "" },
      ]);
      stage.querySelectorAll("button").find((b: any) => b.textContent === "Refresh")!.dispatch("click");
      await new Promise((r) => setTimeout(r, 0));

      // Words are still in the box and trying to submit sends nothing
      const keptTa = stage.querySelector(".bp-dc-input")!;
      expect(keptTa.value).toBe("my carefully written note");
      stage.querySelector('[data-testid="diff-add-review"]')!.dispatch("click");
      await new Promise((r) => setTimeout(r, 0));
      expect(posted.length).toBe(1);

      pane.destroy();
    } finally {
      Object.assign(globalThis, saved);
    }
  });
});
