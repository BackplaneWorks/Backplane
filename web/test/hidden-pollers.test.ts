import { describe, expect, mock, test } from "bun:test";

mock.module("virtual:i18n", () => ({ CATALOGS: { en: {} } }));

const { watchScene } = await import("../src/viewers/sexcrandr");
const { SwarmView } = await import("../src/swarm");
const { SubViewPane } = await import("../src/sub-view");

function makeDomEnv() {
  const docListeners = new Map<string, Set<(...args: any[]) => void>>();
  let hidden = false;

  class El {
    tagName: string;
    className = "";
    textContent = "";
    title = "";
    type = "";
    value = "";
    disabled = false;
    hidden = false;
    placeholder = "";
    rows = 1;
    scrollTop = 0;
    scrollHeight = 0;
    clientHeight = 100;
    style: Record<string, string> = {};
    children: El[] = [];
    parentElement: El | null = null;
    attrs = new Map<string, string>();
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
      toggle: (c: string, force?: boolean) => {
        const has = this.classList.contains(c);
        const on = force === undefined ? !has : force;
        if (on) this.classList.add(c); else this.classList.remove(c);
        return on;
      },
      contains: (c: string) => this.className.split(/\s+/).includes(c),
    };
    constructor(tag: string) { this.tagName = tag.toUpperCase(); }
    setAttribute(k: string, v: string) { this.attrs.set(k, v); }
    getAttribute(k: string) { return this.attrs.get(k) ?? null; }
    appendChild(c: El) { c.parentElement = this; this.children.push(c); return c; }
    append(...cs: (El | string)[]) {
      for (const c of cs) if (typeof c !== "string") this.appendChild(c);
    }
    insertBefore(c: El, ref: El | null) {
      c.parentElement = this;
      const i = ref ? this.children.indexOf(ref) : -1;
      if (i >= 0) this.children.splice(i, 0, c); else this.children.push(c);
      return c;
    }
    removeChild(c: El) {
      const i = this.children.indexOf(c);
      if (i >= 0) this.children.splice(i, 1);
      c.parentElement = null;
      return c;
    }
    replaceChildren(...cs: (El | string)[]) {
      for (const ch of this.children) ch.parentElement = null;
      this.children = [];
      this.append(...cs);
    }
    addEventListener() {}
    removeEventListener() {}
    querySelector(): El | null { return null; }
    querySelectorAll(): El[] { return []; }
    focus() {}
    scrollTo() {}
  }

  let nextTimerId = 1;
  const intervals = new Map<number, { fn: () => void; ms: number }>();

  const fakeSetInterval = (fn: () => void, ms: number) => {
    const id = nextTimerId++;
    intervals.set(id, { fn, ms });
    return id as unknown as ReturnType<typeof setInterval>;
  };
  const fakeClearInterval = (id: any) => {
    intervals.delete(Number(id));
  };

  const doc: any = {
    get hidden() { return hidden; },
    createElement: (tag: string) => new El(tag),
    createTextNode: (t: string) => { const e = new El("#TEXT"); e.textContent = t; return e; },
    addEventListener: (t: string, fn: any) => {
      let s = docListeners.get(t);
      if (!s) { s = new Set(); docListeners.set(t, s); }
      s.add(fn);
    },
    removeEventListener: (t: string, fn: any) => {
      docListeners.get(t)?.delete(fn);
    },
  };
  const win: any = {
    setInterval: fakeSetInterval,
    clearInterval: fakeClearInterval,
    setTimeout,
    clearTimeout,
    addEventListener: () => {},
    removeEventListener: () => {},
  };

  const setHidden = (v: boolean) => {
    hidden = v;
    for (const fn of [...(docListeners.get("visibilitychange") ?? [])]) fn();
  };
  const tickIntervals = () => {
    for (const entry of [...intervals.values()]) entry.fn();
  };
  const visListenerCount = () => docListeners.get("visibilitychange")?.size ?? 0;

  return { doc, win, intervals, fakeSetInterval, fakeClearInterval, setHidden, tickIntervals, visListenerCount };
}

describe("hidden-tab pollers pause while document.hidden and resume once on show", () => {
  test("watchScene pauses while hidden, checks immediately on show, and cleans up on abort", async () => {
    const env = makeDomEnv();
    const prevDoc = (globalThis as any).document;
    (globalThis as any).document = env.doc;
    try {
      let alive = true;
      let checks = 0;
      let resolveWait: (() => void) | null = null;
      const ac = new AbortController();

      const loop = watchScene(
        () => alive,
        async () => { checks++; return { phase: "same" }; },
        () => {},
        () => {},
        () => new Promise<void>((r) => { resolveWait = r; }),
        ac.signal,
      );

      // Start hidden: 0 checks while hidden
      env.setHidden(true);
      resolveWait?.();
      await Promise.resolve();
      await Promise.resolve();
      expect(checks).toBe(0);
      expect(env.visListenerCount()).toBe(1);

      // Show: checks immediately without waiting for wait()
      env.setHidden(false);
      await new Promise((r) => setTimeout(r, 0));
      expect(checks).toBe(1);

      // Multiple hide/show cycles: 1 check per show, never duplicate listeners
      for (let i = 0; i < 4; i++) {
        env.setHidden(true);
        resolveWait?.();
        await new Promise((r) => setTimeout(r, 0));
        expect(env.visListenerCount()).toBe(1);
        const before = checks;
        await new Promise((r) => setTimeout(r, 5));
        expect(checks).toBe(before);

        env.setHidden(false);
        await new Promise((r) => setTimeout(r, 0));
        expect(checks).toBe(before + 1);
      }

      // Hide and abort (pane closed): listener removed immediately and loop exits
      env.setHidden(true);
      resolveWait?.();
      await new Promise((r) => setTimeout(r, 0));
      expect(env.visListenerCount()).toBe(1);
      alive = false;
      ac.abort();
      await loop;
      expect(env.visListenerCount()).toBe(0);
    } finally {
      (globalThis as any).document = prevDoc;
    }
  });

  test("SwarmView pauses poll while hidden, refreshes on show, keeps 1 timer across hide/show, stops on hide()", async () => {
    const env = makeDomEnv();
    const saved = {
      document: (globalThis as any).document,
      window: (globalThis as any).window,
      ResizeObserver: (globalThis as any).ResizeObserver,
      MutationObserver: (globalThis as any).MutationObserver,
      IntersectionObserver: (globalThis as any).IntersectionObserver,
    };
    (globalThis as any).document = env.doc;
    (globalThis as any).window = env.win;
    (globalThis as any).ResizeObserver = undefined;
    (globalThis as any).MutationObserver = undefined;
    (globalThis as any).IntersectionObserver = undefined;

    try {
      let loads = 0;
      const roomBoard = {
        room: { id: "r1", title: "Swarm", state: "running", goal: "", members: [] },
        posts: [{ id: "p1", author: "a", body: "hi", at: 1, held: "", attachments: [] }],
        canPost: true,
        canManage: false,
      };
      const container = env.doc.createElement("div");
      const view = new SwarmView(container, {
        onLoad: async () => { loads++; return roomBoard as any; },
        onPost: async () => {},
        onAct: async () => {},
        onOpenThread: () => {},
      });

      view.open("r1");
      await new Promise((r) => setTimeout(r, 0));
      expect(loads).toBe(1);
      expect(env.intervals.size).toBe(1);
      expect(env.visListenerCount()).toBe(1);

      // Hide tab: timer cleared, ticks do 0 loads
      env.setHidden(true);
      expect(env.intervals.size).toBe(0);
      env.tickIntervals();
      await new Promise((r) => setTimeout(r, 0));
      expect(loads).toBe(1);

      // Show tab: immediate refresh + exactly 1 timer
      env.setHidden(false);
      await new Promise((r) => setTimeout(r, 0));
      expect(loads).toBe(2);
      expect(env.intervals.size).toBe(1);
      expect(env.visListenerCount()).toBe(1);

      // 6 hide/show cycles: still strictly 1 timer and 1 listener
      for (let i = 0; i < 6; i++) {
        env.setHidden(true);
        expect(env.intervals.size).toBe(0);
        env.setHidden(false);
        await new Promise((r) => setTimeout(r, 0));
        expect(env.intervals.size).toBe(1);
        expect(env.visListenerCount()).toBe(1);
      }

      // Close swarm pane: 0 timers, 0 listeners, show triggers 0 loads
      const loadsBeforeClose = loads;
      view.hide();
      expect(env.intervals.size).toBe(0);
      expect(env.visListenerCount()).toBe(0);
      env.setHidden(true);
      env.setHidden(false);
      await new Promise((r) => setTimeout(r, 0));
      expect(loads).toBe(loadsBeforeClose);
    } finally {
      Object.assign(globalThis, saved);
    }
  });

  test("SubViewPane pauses poll while hidden, refreshes on show, keeps 1 timer across hide/show, stops on close()", async () => {
    const env = makeDomEnv();
    const saved = {
      document: (globalThis as any).document,
      window: (globalThis as any).window,
      setInterval: globalThis.setInterval,
      clearInterval: globalThis.clearInterval,
      ResizeObserver: (globalThis as any).ResizeObserver,
      MutationObserver: (globalThis as any).MutationObserver,
      IntersectionObserver: (globalThis as any).IntersectionObserver,
    };
    (globalThis as any).document = env.doc;
    (globalThis as any).window = env.win;
    (globalThis as any).setInterval = env.fakeSetInterval;
    (globalThis as any).clearInterval = env.fakeClearInterval;
    (globalThis as any).ResizeObserver = undefined;
    (globalThis as any).MutationObserver = undefined;
    (globalThis as any).IntersectionObserver = undefined;

    try {
      let fetches = 0;
      const liveView = {
        view: {
          key: "k1", thread: "t1", title: "Sub", state: "running", live: true,
          meta: "", took: "1s", where: "", ask: "", outcome: "", act: "", value: "", label: "", more: 0, entries: [],
        },
      };
      const container = env.doc.createElement("div");
      const pane = new SubViewPane(container, async () => { fetches++; return liveView; }, async () => {});

      pane.show("t1", "k1");
      await new Promise((r) => setTimeout(r, 0));
      expect(fetches).toBe(1);
      expect(env.intervals.size).toBe(1);
      expect(env.visListenerCount()).toBe(1);

      // Hide tab: timer cleared, 0 fetches while hidden
      env.setHidden(true);
      expect(env.intervals.size).toBe(0);
      env.tickIntervals();
      await new Promise((r) => setTimeout(r, 0));
      expect(fetches).toBe(1);

      // Show tab: immediate fetch + strictly 1 timer
      env.setHidden(false);
      await new Promise((r) => setTimeout(r, 0));
      expect(fetches).toBe(2);
      expect(env.intervals.size).toBe(1);
      expect(env.visListenerCount()).toBe(1);

      // 6 hide/show cycles: strictly 1 timer and 1 listener
      for (let i = 0; i < 6; i++) {
        env.setHidden(true);
        expect(env.intervals.size).toBe(0);
        env.setHidden(false);
        await new Promise((r) => setTimeout(r, 0));
        expect(env.intervals.size).toBe(1);
        expect(env.visListenerCount()).toBe(1);
      }

      // Close pane: 0 timers, 0 listeners, no further fetches
      const fetchesBeforeClose = fetches;
      pane.close();
      expect(env.intervals.size).toBe(0);
      expect(env.visListenerCount()).toBe(0);
      env.setHidden(true);
      env.setHidden(false);
      await new Promise((r) => setTimeout(r, 0));
      expect(fetches).toBe(fetchesBeforeClose);
    } finally {
      Object.assign(globalThis, saved);
    }
  });
});
