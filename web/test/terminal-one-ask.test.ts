import { describe, expect, mock, test } from "bun:test";

const written: string[] = [];
mock.module("../vendor/xterm/xterm.js", () => ({
  Terminal: class {
    cols = 80;
    rows = 24;
    options: Record<string, unknown> = {};
    buffer = { active: { type: "normal", cursorX: 0, cursorY: 0, baseY: 0 } };
    modes = { bracketedPasteMode: false };
    loadAddon() {}
    open() {}
    onData() { return { dispose() {} }; }
    reset() { written.length = 0; }
    write(b: Uint8Array | string) {
      written.push(typeof b === "string" ? b : new TextDecoder().decode(b));
    }
    paste() {}
    focus() {}
    dispose() {}
  },
}));
mock.module("../vendor/xterm/addon-fit.js", () => ({
  FitAddon: class { fit() {} },
}));

const { mountTerminalPane } = await import("../src/viewers/terminal");

function setupDom() {
  class FakeEl {
    tagName: string;
    className = "";
    textContent = "";
    value = "";
    hidden = false;
    disabled = false;
    title = "";
    rel = "";
    href = "";
    id = "";
    children: FakeEl[] = [];
    parentNode: FakeEl | null = null;
    style: Record<string, string> = {};
    attrs: Record<string, string> = {};
    listeners = new Map<string, Array<(e?: any) => void>>();
    classList = {
      add: () => {},
      remove: () => {},
      toggle: () => {},
      contains: () => false,
    };
    constructor(tag: string) { this.tagName = tag.toUpperCase(); }
    setAttribute(k: string, v: string) { this.attrs[k] = v; }
    getAttribute(k: string) { return this.attrs[k] ?? null; }
    append(...ns: any[]) {
      for (const n of ns) {
        if (!n) continue;
        if (typeof n === "string") this.textContent += n;
        else { n.parentNode = this; this.children.push(n); }
      }
    }
    appendChild(n: any) { this.append(n); return n; }
    replaceChildren(...ns: any[]) { this.children = []; this.textContent = ""; this.append(...ns); }
    addEventListener(type: string, fn: (e?: any) => void) {
      const a = this.listeners.get(type) ?? [];
      a.push(fn);
      this.listeners.set(type, a);
    }
    removeEventListener(type: string, fn: (e?: any) => void) {
      const a = this.listeners.get(type) ?? [];
      this.listeners.set(type, a.filter((f) => f !== fn));
    }
    after() {}
    contains() { return false; }
    querySelector() { return null; }
    querySelectorAll() { return []; }
  }

  const prev = {
    document: (globalThis as any).document,
    window: (globalThis as any).window,
    ResizeObserver: (globalThis as any).ResizeObserver,
    requestAnimationFrame: (globalThis as any).requestAnimationFrame,
    cancelAnimationFrame: (globalThis as any).cancelAnimationFrame,
  };
  const head = new FakeEl("head");
  const doc = {
    head,
    body: new FakeEl("body"),
    activeElement: null,
    createElement: (tag: string) => new FakeEl(tag),
    getElementById: () => null,
    addEventListener: () => {},
    removeEventListener: () => {},
  };
  const win = {
    document: doc,
    addEventListener: () => {},
    removeEventListener: () => {},
    setTimeout,
    clearTimeout,
  };
  (globalThis as any).document = doc;
  (globalThis as any).window = win;
  (globalThis as any).ResizeObserver = class { observe() {} disconnect() {} };
  (globalThis as any).requestAnimationFrame = () => 1;
  (globalThis as any).cancelAnimationFrame = () => {};

  return {
    stage: new FakeEl("div") as unknown as HTMLElement,
    restore: () => {
      for (const [k, v] of Object.entries(prev)) {
        if (v === undefined) delete (globalThis as any)[k];
        else (globalThis as any)[k] = v;
      }
    },
  };
}

describe("terminal one-ask (term.new with watch: true)", () => {
  test("new hub watches in one term.new call (no term.watch) and deduplicates overlapping pushes", async () => {
    const { stage, restore } = setupDom();
    try {
      written.length = 0;
      const calls: Array<{ m: string; p: Record<string, unknown> }> = [];
      let onFrameCb: ((f: Record<string, unknown>) => void) | null = null;
      const api: any = {
        hub: {
          getState: () => "connected",
          onState: () => () => {},
          onFrame: (fn: (f: Record<string, unknown>) => void) => { onFrameCb = fn; return () => {}; },
          rpc: async (m: string, p: Record<string, unknown> = {}) => {
            calls.push({ m, p });
            if (m === "term.new") {
              return { key: "t1", b: btoa("hello "), g: 1, o: 6, state: "running", watched: true };
            }
            return {};
          },
        },
      };

      const pane = mountTerminalPane(stage, api, "t1", false);
      await new Promise((r) => setTimeout(r, 0));

      // Only term.new was sent (with watch: true), zero term.watch calls
      expect(calls.map((c) => c.m)).toEqual(["term.new"]);
      expect(calls[0].p.watch).toBe(true);
      expect(written.join("")).toBe("hello ");

      // Overlapping push starting at offset 3 ("lo world") trims overlap -> writes only "world"
      onFrameCb?.({ t: "d", k: "term", key: "t1", g: 1, o: 3, b: btoa("lo world"), state: "running" });
      expect(written.join("")).toBe("hello world");

      pane.destroy();
    } finally {
      restore();
    }
  });

  test("older hub without watched: true falls back to term.watch", async () => {
    const { stage, restore } = setupDom();
    try {
      written.length = 0;
      const calls: string[] = [];
      const api: any = {
        hub: {
          getState: () => "connected",
          onState: () => () => {},
          onFrame: () => () => {},
          rpc: async (m: string) => {
            calls.push(m);
            if (m === "term.new") return { key: "t1" }; // older hub omits watched: true
            if (m === "term.watch") return { key: "t1", b: btoa("prompt$ "), g: 1, o: 8, state: "running" };
            return {};
          },
        },
      };

      const pane = mountTerminalPane(stage, api, "t1", false);
      await new Promise((r) => setTimeout(r, 0));

      expect(calls).toEqual(["term.new", "term.watch"]);
      expect(written.join("")).toBe("prompt$ ");
      pane.destroy();
    } finally {
      restore();
    }
  });

  test("closing before term.new { watch: true } resolves sends term.unwatch", async () => {
    const { stage, restore } = setupDom();
    try {
      const calls: string[] = [];
      let resolveNew!: (v: unknown) => void;
      const api: any = {
        hub: {
          getState: () => "connected",
          onState: () => () => {},
          onFrame: () => () => {},
          rpc: (m: string) => {
            calls.push(m);
            if (m === "term.new") return new Promise((r) => { resolveNew = r; });
            return Promise.resolve({});
          },
        },
      };

      const pane = mountTerminalPane(stage, api, "t1", false);
      pane.destroy();
      resolveNew({ key: "t1", b: btoa("late"), g: 1, o: 4, state: "running", watched: true });
      await new Promise((r) => setTimeout(r, 0));

      expect(calls).toEqual(["term.new", "term.unwatch"]);
    } finally {
      restore();
    }
  });

  for (const order of ["A-then-B", "B-then-A"] as const) {
    test(`close and reopen within one round trip (${order}) keeps B watched and receives later output`, async () => {
      const { stage, restore } = setupDom();
      try {
        written.length = 0;
        const watchedAtHub = new Set<string>();
        const calls: string[] = [];
        const frameCbs = new Set<(f: Record<string, unknown>) => void>();
        const pending: Array<(v: unknown) => void> = [];
        const api: any = {
          hub: {
            getState: () => "connected",
            onState: () => () => {},
            onFrame: (fn: (f: Record<string, unknown>) => void) => {
              frameCbs.add(fn);
              return () => { frameCbs.delete(fn); };
            },
            rpc: (m: string, p: Record<string, unknown> = {}) => {
              calls.push(m);
              if (m === "term.new") {
                if (p.watch === true && typeof p.chat === "string") watchedAtHub.add(p.chat);
                return new Promise((r) => { pending.push(r); });
              }
              if (m === "term.unwatch" && typeof p.key === "string") {
                watchedAtHub.delete(p.key);
              }
              return Promise.resolve({});
            },
          },
        };

        const paneA = mountTerminalPane(stage, api, "t1", false);
        paneA.destroy();
        const paneB = mountTerminalPane(stage, api, "t1", false);
        expect(pending.length).toBe(2);

        const snap = { key: "t1", b: btoa("init "), g: 1, o: 5, state: "running", watched: true };
        if (order === "A-then-B") {
          pending[0](snap);
          await new Promise((r) => setTimeout(r, 0));
          pending[1](snap);
          await new Promise((r) => setTimeout(r, 0));
        } else {
          pending[1](snap);
          await new Promise((r) => setTimeout(r, 0));
          pending[0](snap);
          await new Promise((r) => setTimeout(r, 0));
        }

        // A must not have unwatched B's key
        expect(calls.filter((m) => m === "term.unwatch")).toEqual([]);
        expect(watchedAtHub.has("t1")).toBe(true);
        expect(watchedAtHub.size).toBe(1);

        // Later output from the hub reaches B
        for (const fn of frameCbs) {
          fn({ t: "d", k: "term", key: "t1", g: 1, o: 5, b: btoa("live!"), state: "running" });
        }
        expect(written.join("")).toBe("init live!");

        paneB.destroy();
        expect(watchedAtHub.size).toBe(0);
      } finally {
        restore();
      }
    });
  }

  test("destroying pane A after pane B already opened the same key does not unwatch B", async () => {
    const { stage, restore } = setupDom();
    try {
      written.length = 0;
      const watchedAtHub = new Set<string>();
      const api: any = {
        hub: {
          getState: () => "connected",
          onState: () => () => {},
          onFrame: () => () => {},
          rpc: async (m: string, p: Record<string, unknown> = {}) => {
            if (m === "term.new") {
              if (p.watch === true && typeof p.chat === "string") watchedAtHub.add(p.chat);
              return { key: "t1", b: btoa("ok"), g: 1, o: 2, state: "running", watched: true };
            }
            if (m === "term.unwatch" && typeof p.key === "string") watchedAtHub.delete(p.key);
            return {};
          },
        },
      };

      const paneA = mountTerminalPane(stage, api, "t1", false);
      await new Promise((r) => setTimeout(r, 0));
      const paneB = mountTerminalPane(stage, api, "t1", false);
      paneA.destroy();
      await new Promise((r) => setTimeout(r, 0));

      expect(watchedAtHub.has("t1")).toBe(true);
      paneB.destroy();
      expect(watchedAtHub.size).toBe(0);
    } finally {
      restore();
    }
  });
});
