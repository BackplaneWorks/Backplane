import { afterAll, afterEach, beforeEach, describe, expect, jest, mock, test } from "bun:test";

mock.module("virtual:i18n", () => ({ CATALOGS: {} }));

type Listener = (ev: { preventDefault?: () => void; stopPropagation?: () => void; key?: string; target?: unknown }) => void;

class StubEl {
  tagName: string;
  scrollTop = 0;
  static height = 200;
  get clientHeight(): number { return StubEl.height; }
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
    add: (...cs: string[]) => { for (const c of cs) if (!this.classList.contains(c)) this.className = `${this.className} ${c}`.trim(); },
    remove: (...cs: string[]) => { this.className = this.className.split(" ").filter((c) => !cs.includes(c)).join(" "); },
    toggle: (c: string, on = !this.classList.contains(c)) => { if (on) this.classList.add(c); else this.classList.remove(c); },
    contains: (c: string) => this.className.split(" ").includes(c),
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
  get firstChild(): StubEl | null { return this.children[0] ?? null; }
  replaceWith(c: StubEl): void {
    const at = this.parentNode;
    if (!at) return;
    at.children[at.children.indexOf(this)] = c;
    c.parentNode = at;
    this.parentNode = null;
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
  focus(): void {}
  select(): void {}
  /** `.class` selectors only (what sidebar.ts render asks for: saving and restoring pane scroll positions). */
  querySelectorAll(sel: string): StubEl[] {
    const cls = sel.split(", ").map((x) => x.replace(/^(input)?\./, ""));
    const out: StubEl[] = [];
    const walk = (n: StubEl): void => {
      for (const c of n.children) {
        if (cls.some((x) => c.className.split(/\s+/).includes(x))) out.push(c);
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

function sidebar(onToggleProjectFold?: (key: string) => Promise<boolean>): { host: StubEl; sb: InstanceType<typeof SidebarView>; draws: () => number } {
  const host = new StubEl("div");
  const sb = new SidebarView(host as unknown as HTMLElement, { onToggleProjectFold, onSelectThread: () => {}, onNewThread: () => {}, onSelectBot: () => {} });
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
  test("successive refreshes in one task retain the pane scroll offset", async () => {
    const { host, sb } = sidebar();
    const body = () => host.querySelector(".bp-pane-body")!;
    sb.setSections(PUSHES[0][1].secs, [], []);
    body().scrollTop = 925;
    sb.render();
    sb.render();
    await Promise.resolve();
    expect(body().scrollTop).toBe(925);
  });

  test("a hidden sidebar refresh does not overwrite a saved offset with zero", () => {
    const { host, sb } = sidebar();
    const body = () => host.querySelector(".bp-pane-body")!;
    sb.setSections(PUSHES[0][1].secs, [], []);
    body().scrollTop = 925;
    body().dispatch("scroll");
    const previous = globalThis.ResizeObserver;
    let reveal: (() => void) | undefined;
    try {
      (globalThis as any).ResizeObserver = class {
        constructor(private cb: ResizeObserverCallback) {}
        observe(target: StubEl) {
          reveal = () => this.cb([{ target } as any], this as any);
        }
        unobserve() {}
        disconnect() {}
      };
      StubEl.height = 0;
      body().scrollTop = 0;
      sb.render();
      expect(body().scrollTop).toBe(0);
      StubEl.height = 200;
      reveal?.();
      expect(body().scrollTop).toBe(925);

      // Opening a tab can redraw all the panes before the observer fires.
      StubEl.height = 0;
      sb.render();
      StubEl.height = 200;
      sb.render();
      expect(body().scrollTop).toBe(925);
    } finally {
      StubEl.height = 200;
      globalThis.ResizeObserver = previous;
    }
  });

  test("the same sidebar after each push as with the two draws, in half of them", () => {
    const before = sidebar();
    const after = sidebar();
    for (const [name, s] of PUSHES) {
      before.sb.setData(s.projects, s.threads, s.bots, []);
      before.sb.render();
      before.sb.setSections(s.secs, s.bots, [], null, "");
      before.sb.render();
      after.sb.setData(s.projects, s.threads, s.bots, [], false);
      after.sb.setSections(s.secs, s.bots, [], null, "");
      expect([name, picture(after.host)]).toEqual([name, picture(before.host)]);
    }
    expect(before.draws()).toBeGreaterThanOrEqual(PUSHES.length * 2);
    expect(after.draws()).toBeLessThanOrEqual(PUSHES.length);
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

describe("a project's swarms and rooms", () => {
  test("a failed section request leaves project rooms reachable in the fallback list", () => {
    const { sb, host } = sidebar();
    const rooms = [{ id: "r1", name: "Layout", project: "p1" }, { id: "r2", name: "Bots", project: "" }];
    sb.setSections(null, [], rooms as never);
    sb.setData([{ id: "p1", title: "Amp" }], [], [], rooms as never);
    sb.setActiveTab("crew");
    expect(host.find("crew-room-r2")).not.toBeNull();
    expect(host.find("crew-room-r1")).not.toBeNull();

    const row = { ...proj("p1", "Amp"), rooms: [{ id: "h|r1", name: "Layout", project: "Amp" }] };
    sb.setSections([{ id: "projects", kind: "projects", title: "Projects", rows: [row] }] as unknown as Secs, [], rooms as never);
    expect(host.find("crew-room-r1")).toBeNull();
    expect(host.find("project-room-r1")).not.toBeNull();
  });
  test("they are in its tree and fold with it; a room of no one project is in Crew", () => {
    const { sb, host } = sidebar();
    const rooms = [{ id: "r1", name: "Layout", project: "p1" }, { id: "r2", name: "Bots", project: "" }];
    const p = (folded: boolean) => ({ ...proj("p1", "Amp"), key: "p1", fold: "sidebar.fold.p1", folded, under: 2,
      swarms: [{ id: "h|s1", title: "Router", kind: "swarm", state: "active", word: "running", working: 2 }], rooms: [{ id: "h|r1", name: "Layout", project: "Amp" }] });
    const texts = (el: StubEl): string => el.textContent + el.children.map(texts).join(" ");
    for (const folded of [false, true, false]) {
      sb.setData([{ id: "p1", title: "Amp" }], [], [], rooms as unknown as Args[3]);
      sb.setSections([{ id: "projects", kind: "projects", title: "Projects", rows: [p(folded)] }] as unknown as Secs, [], rooms as never, null, "");
      expect(Boolean(host.find("project-room-r1"))).toBe(!folded);
      expect(texts(host).includes("Router")).toBe(!folded);
      expect(host.find("crew-room-r1")).toBeNull();
      expect(host.find("crew-room-r2")).not.toBeNull();
    }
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
    const hub = { rpcHeld: async () => { asked += 1; return { enabled: true, soloCalendar: false, rhythm: "adaptive", pendingCount: asked }; } };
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

/** Two threads under a project, one of them running; `extra` changes the running one's row. */
const running = (extra: object = {}) => {
  const t1 = { ...row("t1", "working"), activity: 1, ago: "now", ...extra };
  return secs([], [t1], [proj("p1", "Amp", [{ ...t1 }, row("t2", "idle")])]) as unknown as Secs;
};
const thread = (id: string, extra: object = {}) => ({ id, title: id, project: "p1", state: "working", updatedAt: Date.now() / 1000, ...extra });
const all = (el: StubEl): StubEl[] => [el, ...el.children.flatMap(all)];

describe("what the hub sends draws only what it changes", () => {
  test("a large project folds before the RPC answers and unfolds without rebuilding the list", async () => {
    const keys: string[] = [];
    let accept = true;
    const { sb, host, draws } = sidebar(async (key) => { keys.push(key); return accept; });
    const page = (prefix: string) => Array.from({ length: 60 }, (_, i) => row(prefix + i, "idle"));
    const expanded = { ...proj("p1", "Amp", page("active")), nav: "desk/p1", fold: "project-fold",
      swarms: [{ id: "s1", kind: "swarm", title: "Working", working: 1, members: 2 }], rooms: [{ id: "h|r1", name: "Layout", members: 2 }],
      folded: false, under: 1561, done: page("settled"), doneCount: 1500, doneOpen: true, doneToggle: "proj-done:desk/p1" };
    const closed = { ...proj("p1", "Amp"), nav: "desk/p1", fold: "project-fold", folded: true, under: 1561, swarms: [], rooms: [] };
    const rest = Array.from({ length: 8 }, (_, i) => proj("other" + i, "Other", page("other" + i)));
    const push = (p: typeof closed | typeof expanded) => sb.setSections(secs([], [], [p, ...rest]) as unknown as Secs, [], []);
    push(expanded);
    const chev = all(host).find((e) => e.attrs["data-testid"] === "project-fold-p1")!;
    const group = chev.parentElement!.parentElement!;
    const n = draws();
    for (let i = 0; i < 3; i++) {
      chev.click();
      expect(chev.attrs["aria-expanded"]).toBe("false");
      expect(group.classList.contains("bp-folded")).toBe(true);
      push(closed);
      chev.click();
      expect(chev.attrs["aria-expanded"]).toBe("true");
      expect(group.classList.contains("bp-folded")).toBe(false);
      push(expanded);
      expect(draws()).toBe(n);
      expect(host.contains(group)).toBe(true);
    }
    expect(keys).toEqual(Array(6).fill("desk/p1"));
    accept = false;
    chev.click();
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(chev.attrs["aria-expanded"]).toBe("true");
    expect(group.classList.contains("bp-folded")).toBe(false);
    accept = true;
    chev.click();
    push(closed);
    push(expanded); // reopened on a second device
    expect(all(host).find((e) => e.attrs["data-testid"] === "project-fold-p1")?.attrs["aria-expanded"]).toBe("true");
  });

  test("a message of a running thread draws nothing, and the same list 150 ms later neither", () => {
    const { sb, host, draws } = sidebar();
    const push = (n: number) => {
      sb.setData([], [thread("t1", { updatedAt: Date.now() / 1000 + n }), thread("t2")] as unknown as Args[1], [], []);
      sb.setSections(running({ activity: n }), [], [], null, "");
    };
    push(1);
    sb.setSelected("t1");
    const n = draws(), els = all(host);
    for (let i = 2; i < 50; i++) push(i);
    expect(draws()).toBe(n);
    expect(all(host).every((el, i) => el === els[i])).toBe(true);
  });

  test("what one row says draws that row alone, wherever it is listed, and it answers a click", () => {
    const { sb, host, draws } = sidebar();
    sb.setSections(running(), [], [], null, "");
    const n = draws(), els = all(host), t2 = host.find("thread-row-t2");
    sb.setSections(running({ ago: "1m", detail: "runs the tests" }), [], [], null, "");
    expect(draws()).toBe(n);
    const rows = all(host).filter((el) => el.attrs["data-testid"] === "thread-row-t1");
    expect(rows.length).toBe(2);
    for (const el of rows) expect([els.includes(el), el.listeners.click.length, all(el).some((x) => x.textContent === "1m")]).toEqual([false, 1, true]);
    expect(host.find("thread-row-t2")).toBe(t2);
    expect(all(host).filter((el) => !els.includes(el)).every((el) => rows.some((r2) => all(r2).includes(el)))).toBe(true);
  });

  test("a name being typed for a folder stays through the messages of other threads", () => {
    const host = new StubEl("div");
    const sb = new SidebarView(host as unknown as HTMLElement, { onSelectThread: () => {}, onNewThread: () => {}, onSelectBot: () => {}, onFolderAct: () => {} });
    const list = (ago: string) => secs([], [{ ...row("t1", "working"), ago }], [{ ...proj("p1", "Amp"), key: "p1", folders: [{ id: "f1", title: "Old", project: "p1", open: true, count: 0, threads: [] }] }]) as unknown as Secs;
    sb.setSections(list("now"), [], [], null, "");
    all(host).find((el) => el.className === "bp-folder-act")!.click();
    const box = all(host).find((el) => el.tagName === "INPUT" && el.value === "Old")!;
    box.value = "New na";
    sb.setData([], [thread("t1")] as unknown as Args[1], [], []);
    sb.setSections(list("1m"), [], [], null, "");
    sb.setSections(list("2m")!.slice(1), [], [], null, "");
    expect(all(host).includes(box)).toBe(true);
    for (const fn of box.listeners.blur) fn({});
    expect([all(host).includes(box), all(host).some((el) => el.textContent.startsWith("NEEDS YOU")), all(host).some((el) => el.textContent === "2m")]).toEqual([false, false, true]);
  });

  test("a pane or a row being dragged stays, and the news is there with the first after the drop", () => {
    const { sb, host } = sidebar();
    sb.setSections(running(), [], [], null, "");
    const head = host.find("sidebar-tab-focus")!;
    head.dispatch("dragstart");
    sb.setSections(running({ title: "new" }), [], [], null, "");
    sb.setSections([], [], [], null, "");
    expect(host.find("sidebar-tab-focus")).toBe(head);
    expect(host.find("thread-row-t1")).not.toBe(null);
    head.dispatch("dragend");
    sb.setSections([], [], [], null, "");
    expect(host.find("thread-row-t1")).toBe(null);
  });

  test("after each of 3,000 random pushes the sidebar is the one a whole draw makes", () => {
    let seed = 7;
    const rnd = (n: number) => { seed = (seed * 48271) % 2147483647; return seed % n; };
    const pick = <T,>(...xs: T[]): T => xs[rnd(xs.length)];
    const IDS = ["t1", "t2", "t3", "t4", "t5", "b1t"];
    const content = new Map<string, Record<string, unknown>>(IDS.map((id) => [id, row(id, "idle")]));
    const threads = new Map<string, Record<string, unknown>>(IDS.map((id) => [id, thread(id)]));
    const shape = { needs: [] as string[], running: ["t1"], recent: ["t2"], open: true, p1: ["t1", "t2"], done: ["t3"], doneOpen: true, folder: ["t4"], folded: false, age: "3d", faded: false, swarm: { id: "s1", title: "swarm", kind: "swarm", working: 1, members: 3, need: null as unknown }, room: { id: "h|r1", name: "room", members: 2 }, mark: null as unknown, wait: "due", tabs: null as unknown };
    const bots = [{ id: "b1", name: "helper", thread: "b1t", mood: "", note: "" }];
    const rowsOf = (ids: string[]) => ids.map((id) => ({ ...content.get(id) }));
    const list = () => [
      { id: "needs", kind: "threads", title: "Needs you", count: shape.needs.length, rows: rowsOf(shape.needs) },
      { id: "running", kind: "threads", title: "Running", count: shape.running.length, rows: rowsOf(shape.running) },
      { id: "waiting", kind: "waiting", title: "Waiting", rows: [{ id: "p9", key: "p9", kind: "project", title: "Case", waitTag: "Fab", waitWhen: shape.wait }, { ...content.get("t5") }] },
      { id: "recent", kind: "threads", title: "Recent", fold: true, open: shape.open, toggle: "sec:recent", count: 5, rows: rowsOf(shape.recent) },
      { id: "active", kind: "projects", title: "Recent", rows: [
        { ...proj("p1", "Amp", rowsOf(shape.p1)), key: "p1", mark: shape.mark, folded: shape.folded, age: shape.age, swarms: [{ ...shape.swarm }], rooms: [{ ...shape.room }], done: rowsOf(shape.done), doneCount: shape.done.length, doneOpen: shape.doneOpen, doneToggle: "done:p1",
          folders: [{ id: "f1", title: "Tests", project: "p1", open: true, count: 1, threads: rowsOf(shape.folder).map((r2) => ({ ...r2, faded: shape.faded })) }] }, proj("p2", "Radio")] },
    ] as unknown as Secs;
    const change = (o: Record<string, unknown>) => Object.assign(o, pick<object>({ ago: pick("now", "1m", "2m") }, { title: pick("a", "b b", "swarm x") }, { word: pick("idle", "needs", "failed", "working") }, { status: pick("active", "idle", "blocked") }, { state: pick("working", "needs", "done", "failed", "idle") }, { label: pick("Input", "Working", "") }, { detail: pick("", "runs", "asks") }, { unread: pick(true, false) }, { activity: rnd(1e6) }, { pinned: pick(true, false) }, { mark: pick(null, { short: "mini" }) }, { updatedAt: Date.now() / 1000 - pick(0, 200, 4000) }, { icon: pick("", "cpu") }, { off: pick(false, false, true) }, { waiting: pick(0, 1) }));
    const a = sidebar(), b = sidebar();
    let same = 0, whole = 0, step = 0;
    const both = (fn: (sb: typeof a.sb) => void) => { fn(a.sb); fn(b.sb); };
    const check = () => { b.sb.render(); expect([step, picture(a.host)]).toEqual([step, picture(b.host)]); };
    for (; step < 3000; step++) {
      const kind = rnd(20), id = pick(...IDS);
      if (kind < 9) { change(content.get(id)!); if (threads.has(id)) change(threads.get(id)!); }
      else if (kind < 11) threads.set(id, change({ ...threads.get(id)! }) as Record<string, unknown>);
      else if (kind === 11) { const l = pick(shape.needs, shape.running, shape.recent, shape.p1, shape.done, shape.folder), i = l.indexOf(id); if (i < 0) l.push(id); else l.splice(i, 1); }
      else if (kind === 12) Object.assign(shape, pick<object>({ open: !shape.open }, { doneOpen: !shape.doneOpen }, { folded: !shape.folded }, { age: pick("3d", "4d") }, { faded: !shape.faded }, { mark: pick(null, { short: "mini" }) }, { wait: pick("due", "in 3d") }));
      else if (kind === 13 && rnd(3) === 0) Object.assign(shape.room, pick<object>({ name: pick("room", "lab") }, { members: rnd(4) }));
      else if (kind === 13) Object.assign(shape.swarm, pick<object>({ working: rnd(3) }, { state: pick("", "paused", "done") }, { title: pick("swarm", "other") }));
      else if (kind === 14) Object.assign(bots[0], pick<object>({ mood: pick("", "work", "wait", "sleep") }, { note: pick("", "busy") }));
      else if (kind === 15) { const sel = pick(...IDS, "", "t9"); both((sb) => sb.setSelected(sel)); }
      else if (kind === 16) shape.tabs = pick<unknown>(null, [{ id: "projects", title: "Projects", count: rnd(3) }, { id: "focus", title: "Focus", count: rnd(3), open: rnd(2) === 0 }, { id: "crew", title: "Crew", count: 0 }]);
      else if (kind === 17) threads.delete(id);
      else if (kind === 18) threads.set(id, thread(id));
      const th = [...threads.values()].map((x) => ({ ...x })) as unknown as Args[1], bs = bots.map((x) => ({ ...x })) as unknown as Args[2], n = a.draws();
      both((sb) => sb.setData([{ id: "p1", title: "Amp" }], th, bs, []));
      check();
      if (rnd(4)) { const secsNow = JSON.stringify(list()), tabs = JSON.stringify(shape.tabs); both((sb) => sb.setSections(JSON.parse(secsNow), bs, [], JSON.parse(tabs), "")); check(); }
      if (a.draws() === n) same++; else whole++;
    }
    expect(same).toBeGreaterThan(1000);
    expect(whole).toBeGreaterThan(300);
  }, 60000);
});

describe("a press in the sidebar never falls into nothing", () => {
  test("a room's row hands its room over, and app.ts gives every press the sidebar calls without looking", async () => {
    const host = new StubEl("div");
    const pressed: string[] = [];
    const sb = new SidebarView(host as unknown as HTMLElement, { onSelectThread: () => {}, onNewThread: () => {}, onSelectBot: () => {}, onSelectRoom: (r) => { pressed.push(r.name); } });
    sb.setSections([], [], [{ id: "r1", name: "lab" }], null, "");
    sb.render();
    host.find("crew-room-r1")!.click();
    expect(pressed).toEqual(["lab"]);

    const read = (p: string) => Bun.file(new URL(p, import.meta.url)).text();
    const [side, app] = [await read("../src/sidebar.ts"), await read("../src/app.ts")];
    const called = new Set([...side.matchAll(/this\.cb\.(on\w+)\?\.\(/g)].map((m) => m[1]!));
    // one the sidebar asks for elsewhere (`if (this.cb.onNewRoom)`) draws no control without it
    const asked = (n: string) => new RegExp(`this\\.cb\\.${n}\\b(?!\\?\\.\\()`).test(side);
    expect([...called].filter((n) => !asked(n) && !new RegExp(`^    ${n}[:(]`, "m").test(app))).toEqual([]);
  });

  test("a room without a page says so by its name", async () => {
    const { roomHasNoPage } = await import("../src/linkroom");
    expect(roomHasNoPage("lab")).toBe("The web app has no page for a room yet. Open #lab in the desktop app or on your phone.");
  });
});
