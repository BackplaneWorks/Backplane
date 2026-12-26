import { afterAll, afterEach, beforeEach, describe, expect, jest, mock, test } from "bun:test";

mock.module("virtual:i18n", () => ({ CATALOGS: {} }));

type Listener = (ev: { preventDefault?: () => void; stopPropagation?: () => void; key?: string; target?: unknown }) => void;

class StubEl {
  tagName: string;
  className = "";
  textContent = "";
  type = "";
  title = "";
  disabled = false;
  placeholder = "";
  value = "";
  attrs: Record<string, string> = {};
  style: Record<string, string> & { setProperty: (k: string, v: string) => void } = {
    setProperty(k: string, v: string) { this[k] = v; },
  } as never;
  children: StubEl[] = [];
  parentNode: StubEl | null = null;
  listeners: Record<string, Listener[]> = {};
  classList = {
    add: (_c: string) => {},
    remove: (_c: string) => {},
    toggle: (_c: string, _on?: boolean) => {},
    contains: (_c: string) => false,
  };
  constructor(tag: string) { this.tagName = tag.toUpperCase(); }
  setAttribute(k: string, v: string): void { this.attrs[k] = v; }
  getAttribute(k: string): string | null { return this.attrs[k] ?? null; }
  appendChild(c: StubEl): StubEl {
    if (c.tagName === "#FRAGMENT") {
      for (const k of c.children) this.appendChild(k);
      c.children = [];
      return c;
    }
    c.parentNode = this;
    this.children.push(c);
    return c;
  }
  get parentElement(): StubEl | null { return this.parentNode; }
  insertBefore(c: StubEl, at: StubEl): StubEl {
    c.remove();
    c.parentNode = this;
    this.children.splice(this.children.indexOf(at), 0, c);
    return c;
  }
  prepend(c: StubEl): void {
    c.remove();
    c.parentNode = this;
    this.children.unshift(c);
  }
  append(...nodes: (StubEl | string)[]): void {
    for (const n of nodes) if (typeof n !== "string") this.appendChild(n);
  }
  replaceChildren(...nodes: (StubEl | string)[]): void {
    this.children = [];
    this.append(...nodes);
  }
  remove(): void {
    if (!this.parentNode) return;
    this.parentNode.children = this.parentNode.children.filter((c) => c !== this);
    this.parentNode = null;
  }
  addEventListener(type: string, fn: Listener): void {
    (this.listeners[type] ??= []).push(fn);
  }
  removeEventListener(type: string, fn: Listener): void {
    if (this.listeners[type]) this.listeners[type] = this.listeners[type].filter((f) => f !== fn);
  }
  contains(node: unknown): boolean {
    if (node === this) return true;
    return this.children.some((c) => c.contains(node));
  }
  getBoundingClientRect(): { left: number; top: number; bottom: number; right: number; width: number; height: number } {
    return { left: 20, top: 40, bottom: 64, right: 120, width: 100, height: 24 };
  }
  dispatch(type: string): void {
    for (const fn of this.listeners[type] ?? []) fn({ preventDefault() {}, stopPropagation() {}, target: this });
  }
  click(): void { this.dispatch("click"); }
  /** `.class` selectors only (what sidebar.ts render asks for: saving and restoring pane scroll positions). */
  querySelectorAll(sel: string): StubEl[] {
    const cls = sel.startsWith(".") ? sel.slice(1) : "";
    const out: StubEl[] = [];
    const walk = (n: StubEl): void => {
      for (const c of n.children) {
        if (cls && c.className.split(/\s+/).includes(cls)) out.push(c);
        walk(c);
      }
    };
    walk(this);
    return out;
  }
  querySelector(sel: string): StubEl | null {
    return this.querySelectorAll(sel)[0] ?? null;
  }
  find(testId: string): StubEl | null {
    if (this.attrs["data-testid"] === testId) return this;
    for (const c of this.children) {
      const hit = c.find(testId);
      if (hit) return hit;
    }
    return null;
  }
}

// other files in the same run bring their own page
const own = globalThis as Record<string, unknown>;
const page = { document: own.document, window: own.window };
afterAll(() => { own.document = page.document; own.window = page.window; });

const body = new StubEl("body");
const winListeners: Record<string, Listener[]> = {};
(globalThis as Record<string, unknown>).document = {
  body,
  createElement: (tag: string) => new StubEl(tag),
  createElementNS: (_ns: string, tag: string) => new StubEl(tag),
  createDocumentFragment: () => new StubEl("#fragment"),
  createTextNode: (t: string) => { const e = new StubEl("#text"); e.textContent = t; return e; },
};
(globalThis as Record<string, unknown>).window = {
  addEventListener: (type: string, fn: Listener) => { (winListeners[type] ??= []).push(fn); },
  removeEventListener: (type: string, fn: Listener) => { if (winListeners[type]) winListeners[type] = winListeners[type].filter((f) => f !== fn); },
};

const { SidebarView, saveSidebarCache } = await import("../src/sidebar");
const { SidebarSaver, SIDEBAR_SAVE_MS } = await import("../src/sidebar-save");
const { FocusView, FOCUS_SHUT_MS } = await import("../src/focus");

/** What a person sees of a tree: tags, classes, texts, attributes and styles, in order. */
function picture(el: StubEl): unknown {
  return [el.tagName, el.className, el.textContent, el.title, el.disabled, { ...el.attrs },
    Object.entries(el.style).filter(([, v]) => typeof v === "string"), el.children.map(picture)];
}

function sidebar(): { host: StubEl; sb: InstanceType<typeof SidebarView>; draws: () => number } {
  const host = new StubEl("div");
  const sb = new SidebarView(host as unknown as HTMLElement, { onSelectThread: () => {}, onNewThread: () => {}, onSelectBot: () => {} });
  const real = sb.render.bind(sb);
  let n = 0;
  sb.render = () => { n += 1; real(); };
  return { host, sb, draws: () => n };
}

type Args = Parameters<InstanceType<typeof SidebarView>["setData"]>;
type Secs = Parameters<InstanceType<typeof SidebarView>["setSections"]>[0];
const row = (id: string, word: string, title = id) => ({ id, title, word, project: "p1", when: "2m" });
const state = (threads: unknown[], secs: unknown[], projects = [{ id: "p1", title: "Amp" }], bots: unknown[] = []) =>
  ({ projects, threads, bots, secs }) as unknown as { projects: Args[0]; threads: Args[1]; bots: Args[2]; secs: Secs };
const secs = (needs: unknown[], running: unknown[], projects: unknown[]) => [
  { id: "needs", kind: "threads", title: "Needs you", count: needs.length, rows: needs },
  { id: "running", kind: "threads", title: "Running", count: running.length, rows: running },
  { id: "projects", kind: "projects", title: "Projects", rows: projects },
];
const proj = (id: string, title: string, threads: unknown[] = []) => ({ id, title, kind: "project", threads });

const PUSHES: Array<[string, ReturnType<typeof state>]> = [
  ["a thread starts", state([row("t1", "running")], secs([], [row("t1", "running")], [proj("p1", "Amp")]))],
  ["it asks for something", state([row("t1", "needs")], secs([row("t1", "needs")], [], [proj("p1", "Amp")]))],
  ["a second thread", state([row("t1", "needs"), row("t2", "running")], secs([row("t1", "needs")], [row("t2", "running")], [proj("p1", "Amp")]))],
  ["a new title", state([row("t1", "idle", "Better name")], secs([], [], [proj("p1", "Amp", [row("t1", "idle", "Better name")])]))],
  ["a new project", state([row("t1", "idle")], secs([], [], [proj("p1", "Amp"), proj("p2", "Radio")]), [{ id: "p1", title: "Amp" }, { id: "p2", title: "Radio" }])],
  ["a bot", state([], secs([], [], [proj("p1", "Amp")]), undefined, [{ id: "b1", name: "helper", thread: "t-b1" }])],
  ["everything goes", state([], [], [])],
];

describe("the sidebar draws once for a push", () => {
  test("the same sidebar after each push as with the two draws, in half of them", () => {
    const before = sidebar();
    const after = sidebar();
    for (const [name, s] of PUSHES) {
      before.sb.setData(s.projects, s.threads, s.bots, []);
      before.sb.setSections(s.secs, s.bots, [], null, "");
      after.sb.setData(s.projects, s.threads, s.bots, [], false);
      after.sb.setSections(s.secs, s.bots, [], null, "");
      expect([name, picture(after.host)]).toEqual([name, picture(before.host)]);
    }
    expect(before.draws()).toBe(PUSHES.length * 2);
    expect(after.draws()).toBe(PUSHES.length);
  });

  test("Executive Focus draws when it is switched or its count changes, and only then", () => {
    const { sb, host, draws } = sidebar();
    sb.setData([], [], [], []);
    sb.setSections([], [], [], null, "");
    const n = draws();
    sb.setExecutiveFocus(false, 0, () => {});
    expect(draws()).toBe(n);
    sb.setExecutiveFocus(true, 2, () => {});
    expect(draws()).toBe(n + 1);
    const seen = picture(host);
    sb.setExecutiveFocus(true, 2, () => {});
    expect(draws()).toBe(n + 1);
    expect(picture(host)).toEqual(seen);
    sb.setExecutiveFocus(true, 3, () => {});
    sb.setExecutiveFocus(false, 3, () => {});
    expect(draws()).toBe(n + 3);
  });
});

describe("cards that wait for the person", () => {
  test("they stay through every draw, in place of \"Nothing needs you\", and go when there is none", () => {
    const { sb, host } = sidebar();
    const card = new StubEl("div");
    card.setAttribute("data-testid", "m7-live-cards");
    const clear = () => host.querySelector(".bp-focus-clear");
    const quiet = secs([], [], [proj("p1", "Amp")]) as unknown as Secs;
    sb.setSections(quiet, [], [], null, "");
    expect(clear()?.style.display).toBe("");
    sb.setCards(card as unknown as HTMLElement);
    for (const [name, s] of PUSHES) {
      sb.setData(s.projects, s.threads, s.bots, []);
      sb.setSections(s.secs, s.bots, [], null, "");
      expect([name, host.find("m7-live-cards") === card]).toEqual([name, true]);
    }
    sb.setSections(quiet, [], [], null, "");
    expect(clear()?.style.display).toBe("none");
    expect(card.parentNode).toBe(clear()!.parentNode);
    sb.setCards(null);
    expect(host.find("m7-live-cards")).toBeNull();
    expect(clear()?.style.display).toBe("");
    sb.setSections(quiet, [], [], null, "");
    expect(host.find("m7-live-cards")).toBeNull();
  });
});

describe("the saved sidebar", () => {
  beforeEach(() => { jest.useFakeTimers(); });
  afterEach(() => { jest.useRealTimers(); });

  test("written at once, then once in ten seconds with the newest list", () => {
    let list = 1;
    const wrote: number[] = [];
    const s = new SidebarSaver(() => { wrote.push(list); return true; }, () => 100);
    s.changed();
    for (list = 2; list < 20; list++) s.changed();
    expect(wrote).toEqual([1]);
    jest.advanceTimersByTime(SIDEBAR_SAVE_MS);
    expect(wrote).toEqual([1, 20]);
    jest.advanceTimersByTime(SIDEBAR_SAVE_MS * 3);
    expect(wrote.length).toBe(2);
  });

  test("written when the page is left or hidden, if something waits", () => {
    let n = 0;
    const s = new SidebarSaver(() => { n += 1; return true; }, () => 100);
    s.changed();
    s.flush();
    expect(n).toBe(1);
    s.changed();
    s.flush();
    expect(n).toBe(2);
    jest.advanceTimersByTime(SIDEBAR_SAVE_MS * 2);
    expect(n).toBe(2);
  });

  test("a refused list is not tried again until it is clearly smaller", () => {
    let size = 10_000;
    let n = 0;
    const s = new SidebarSaver(() => { n += 1; return size < 9_500; }, () => size);
    const next = () => { s.changed(); jest.advanceTimersByTime(SIDEBAR_SAVE_MS); s.flush(); };
    next();
    size = 10_500; next();
    size = 9_400; next();
    expect(n).toBe(1);
    size = 8_900; next();
    expect(n).toBe(2);
    size = 9_400; next();
    expect(n).toBe(3);
  });

  test("nothing is written after signing out", () => {
    let n = 0;
    const s = new SidebarSaver(() => { n += 1; return true; }, () => 100);
    s.changed();
    s.changed();
    s.stop();
    s.flush();
    s.changed();
    jest.advanceTimersByTime(SIDEBAR_SAVE_MS * 2);
    expect(n).toBe(1);
  });

  test("a full storage is told, not thrown", () => {
    const cache = { projects: [], threads: [], bots: [], rooms: [], sections: [] } as never;
    expect(saveSidebarCache({ setItem: () => {} }, cache)).toBe(true);
    expect(saveSidebarCache({ setItem: () => { throw new Error("quota"); } }, cache)).toBe(false);
  });
});

describe("Executive Focus asks the hub", () => {
  beforeEach(() => { jest.useFakeTimers(); });
  afterEach(() => { jest.useRealTimers(); });

  function focus() {
    let asked = 0;
    const counts: number[] = [];
    const hub = { rpc: async () => { asked += 1; return { enabled: true, soloCalendar: false, rhythm: "adaptive", pendingCount: asked }; } };
    const view = new FocusView(hub as never, (s) => { counts.push(s.pendingCount); });
    return { view, counts, asked: () => asked };
  }

  test("shut: at once, then once in ten seconds, and the count follows", async () => {
    const f = focus();
    for (let i = 0; i < 10; i++) f.view.refreshSoon();
    expect(f.asked()).toBe(1);
    jest.advanceTimersByTime(FOCUS_SHUT_MS);
    await Promise.resolve(); await Promise.resolve();
    expect(f.asked()).toBe(2);
    expect(f.counts).toEqual([1, 2]);
    jest.advanceTimersByTime(FOCUS_SHUT_MS * 3);
    expect(f.asked()).toBe(2);
  });

  test("opening asks at once, and open every push does", async () => {
    const f = focus();
    f.view.refreshSoon();
    f.view.refreshSoon();
    await f.view.open();
    expect(f.view.isOpen()).toBe(true);
    expect(f.asked()).toBe(2);
    f.view.refreshSoon();
    f.view.refreshSoon();
    expect(f.asked()).toBe(4);
    f.view.close();
    f.view.refreshSoon();
    expect(f.asked()).toBe(4);
  });
});
