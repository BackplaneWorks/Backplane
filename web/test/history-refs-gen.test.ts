import { describe, expect, mock, test } from "bun:test";

mock.module("virtual:i18n", () => ({ CATALOGS: { en: {} } }));

const { mountViewerPane } = await import("../src/viewers/viewer-pane");

function makeFakeDom() {
  class FakeEl {
    tagName: string;
    className = "";
    textContent = "";
    value = "";
    hidden = false;
    disabled = false;
    title = "";
    tabIndex = 0;
    attrs: Record<string, string> = {};
    style: Record<string, string> = {};
    dataset: Record<string, string> = {};
    children: FakeEl[] = [];
    parentNode: FakeEl | null = null;
    listeners = new Map<string, Array<(e?: any) => void>>();
    classList = {
      toggle: (_c: string, _on?: boolean) => {},
      add: (_c: string) => {},
      remove: (_c: string) => {},
      contains: (_c: string) => false,
    };
    constructor(tag: string) { this.tagName = tag.toUpperCase(); }
    setAttribute(k: string, v: string) { this.attrs[k] = v; }
    getAttribute(k: string) { return this.attrs[k] ?? null; }
    removeAttribute(k: string) { delete this.attrs[k]; }
    append(...nodes: any[]) {
      for (const n of nodes) {
        if (!n) continue;
        if (typeof n === "string") this.textContent += n;
        else { n.parentNode = this; this.children.push(n); }
      }
    }
    appendChild(n: any) { this.append(n); return n; }
    replaceChildren(...nodes: any[]) { this.children = []; this.textContent = ""; this.append(...nodes); }
    remove() {
      if (this.parentNode) {
        this.parentNode.children = this.parentNode.children.filter((c) => c !== this);
        this.parentNode = null;
      }
    }
    addEventListener(type: string, fn: (e?: any) => void) {
      let arr = this.listeners.get(type);
      if (!arr) { arr = []; this.listeners.set(type, arr); }
      arr.push(fn);
    }
    removeEventListener(type: string, fn: (e?: any) => void) {
      const arr = this.listeners.get(type);
      if (arr) this.listeners.set(type, arr.filter((f) => f !== fn));
    }
    focus() {}
    getContext() { return new Proxy({}, { get: () => () => ({ width: 0 }) }); }
    before() {}
    querySelector(sel: string): FakeEl | null {
      const m = sel.match(/^\[data-testid="([^"]+)"\]$/);
      if (!m) return null;
      const walk = (n: FakeEl): FakeEl | null => {
        for (const c of n.children) {
          if (c.attrs["data-testid"] === m[1]) return c;
          const hit = walk(c);
          if (hit) return hit;
        }
        return null;
      };
      return walk(this);
    }
    querySelectorAll(): FakeEl[] { return []; }
    getBoundingClientRect() { return { left: 0, top: 0, right: 400, bottom: 300, width: 400, height: 300 }; }
  }
  const doc = {
    hidden: false,
    documentElement: new FakeEl("html"),
    body: new FakeEl("body"),
    createElement: (tag: string) => new FakeEl(tag),
    createElementNS: (_ns: string, tag: string) => new FakeEl(tag),
    createDocumentFragment: () => new FakeEl("fragment"),
    addEventListener: () => {},
    removeEventListener: () => {},
  };
  return { FakeEl, doc };
}

const flush = () => new Promise((r) => setTimeout(r, 10));

describe("viewer-pane history refs generation guard", () => {
  test("stale viewer.refs reply or failure after A -> B -> A does not overwrite newer refs", async () => {
    const dom = makeFakeDom();
    const saved = {
      document: (globalThis as any).document,
      window: (globalThis as any).window,
      MutationObserver: (globalThis as any).MutationObserver,
      ResizeObserver: (globalThis as any).ResizeObserver,
      localStorage: (globalThis as any).localStorage,
      requestAnimationFrame: (globalThis as any).requestAnimationFrame,
      cancelAnimationFrame: (globalThis as any).cancelAnimationFrame,
    };
    (globalThis as any).document = dom.doc;
    (globalThis as any).localStorage = { getItem: () => null, setItem: () => {}, removeItem: () => {} };
    (globalThis as any).MutationObserver = class { observe() {} disconnect() {} };
    (globalThis as any).ResizeObserver = class { observe() {} disconnect() {} };
    (globalThis as any).requestAnimationFrame = () => 1;
    (globalThis as any).cancelAnimationFrame = () => {};
    (globalThis as any).window = {
      setInterval: () => 1,
      clearInterval: () => {},
      setTimeout: globalThis.setTimeout.bind(globalThis),
      clearTimeout: globalThis.clearTimeout.bind(globalThis),
      addEventListener: () => {},
      removeEventListener: () => {},
      devicePixelRatio: 1,
      requestAnimationFrame: () => 1,
      cancelAnimationFrame: () => {},
    };

    try {
      const pendingRefs: Array<{ thread: string; resolve: (v: any) => void; reject: (e: Error) => void }> = [];
      let curThread = "t1";
      const hub: any = {
        getState: () => "connected",
        hasFeature: () => false,
        onFrame: () => () => {},
        onBinary: () => () => {},
        onPush: () => () => {},
        onState: () => () => {},
        rpc: (m: string, p: any) => {
          if (m === "viewer.refs") {
            return new Promise((resolve, reject) => {
              pendingRefs.push({ thread: p.thread, resolve, reject });
            });
          }
          if (m === "viewer.watch") return Promise.resolve({ ok: true });
          if (m === "viewer.files") return Promise.resolve({ pcb: "a.kicad_pcb" });
          return Promise.resolve({});
        },
      };

      const container = dom.doc.createElement("div");
      const pane = mountViewerPane(container as any, {
        hub,
        getThreadId: () => curThread,
        closeViewer: () => {},
      } as any);

      // Open t1 -> t2 -> t1 so two viewer.refs for t1 are in flight
      curThread = "t1";
      pane.open("board", "t1");
      curThread = "t2";
      pane.open("board", "t2");
      curThread = "t1";
      pane.open("board", "t1");

      expect(pendingRefs.length).toBe(3);
      expect(pendingRefs[0].thread).toBe("t1");
      expect(pendingRefs[2].thread).toBe("t1");

      // Newer t1 request resolves first with 2 commits
      pendingRefs[2].resolve({
        refs: [
          { commit: "2222222", label: "latest" },
          { commit: "1111111", label: "older" },
        ],
      });
      await flush();
      expect(container.querySelector('[data-testid="history-label"]')?.textContent).toBe("2 saved");

      // Older t1 request resolves late with stale 1 commit -> must be ignored
      pendingRefs[0].resolve({ refs: [{ commit: "0000000", label: "stale" }] });
      await flush();
      expect(container.querySelector('[data-testid="history-label"]')?.textContent).toBe("2 saved");

      // Another A -> B -> A where the older t1 request rejects late -> must NOT wipe newer refs
      curThread = "t2";
      pane.open("board", "t2");
      curThread = "t1";
      pane.open("board", "t1");
      const olderT1 = pendingRefs[4];
      curThread = "t2";
      pane.open("board", "t2");
      curThread = "t1";
      pane.open("board", "t1");
      const newestT1 = pendingRefs[6];

      newestT1.resolve({ refs: [{ commit: "3333333", label: "newest" }] });
      await flush();
      expect(container.querySelector('[data-testid="history-label"]')?.textContent).toBe("1 saved");

      olderT1.reject(new Error("timeout"));
      await flush();
      expect(container.querySelector('[data-testid="history-label"]')?.textContent).toBe("1 saved");

      pane.close();
    } finally {
      Object.assign(globalThis, saved);
    }
  });
});
