import { describe, expect, mock, test } from "bun:test";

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

const { SidebarView } = await import("../src/sidebar");

describe("web sidebar crew delete (bot.delete / room.delete)", () => {
  test("right-clicking a deletable bot confirms Delete / Cancel and calls onDeleteBot", async () => {
    body.replaceChildren();
    const host = new StubEl("div");
    body.appendChild(host);
    const deletedBots: string[] = [];
    const sb = new SidebarView(host as unknown as HTMLElement, {
      onSelectThread: () => {},
      onNewThread: () => {},
      onSelectBot: () => {},
      onDeleteBot: async (bot) => { deletedBots.push(bot.id); },
    });

    sb.setData([], [], [
      { id: "bub", name: "Bub", thread: "t-uber", uber: true, delete: false },
      { id: "b1", name: "helper", thread: "t-b1", delete: true, ask: "Delete helper?" },
      { id: "b2", name: "readonly", thread: "t-b2", delete: false },
    ], []);
    sb.setActiveTab("crew");

    // Non-deletable bot does not open a delete menu
    host.find("crew-bot-b2")!.dispatch("contextmenu");
    expect(body.find("crew-bot-delete-b2-menu")).toBeNull();

    // Deletable bot opens menu -> Cancel leaves it alone
    host.find("crew-bot-b1")!.dispatch("contextmenu");
    const actionBtn = body.find("crew-bot-delete-b1-action")!;
    expect(actionBtn).not.toBeNull();
    expect(actionBtn.textContent).toBe("Delete bot");
    actionBtn.click();

    const cancelBtn = body.find("crew-bot-delete-b1-cancel")!;
    expect(cancelBtn).not.toBeNull();
    cancelBtn.click();
    expect(body.find("crew-bot-delete-b1-menu")).toBeNull();
    expect(deletedBots).toEqual([]);

    // Confirm calls onDeleteBot
    host.find("crew-bot-b1")!.dispatch("contextmenu");
    body.find("crew-bot-delete-b1-action")!.click();
    body.find("crew-bot-delete-b1-confirm")!.click();
    await new Promise((r) => setTimeout(r, 10));
    expect(deletedBots).toEqual(["b1"]);
    expect(body.find("crew-bot-delete-b1-menu")).toBeNull();
  });

  test("right-clicking a deletable room confirms and calls onDeleteRoom", async () => {
    body.replaceChildren();
    const host = new StubEl("div");
    body.appendChild(host);
    const deletedRooms: string[] = [];
    const sb = new SidebarView(host as unknown as HTMLElement, {
      onSelectThread: () => {},
      onNewThread: () => {},
      onSelectBot: () => {},
      onSelectRoom: () => {},
      onDeleteRoom: async (room) => { deletedRooms.push(room.id); },
    });

    sb.setData([], [], [], [
      { id: "r1", name: "lab", members: 2, delete: true, ask: "Delete #lab?" },
    ]);
    sb.setActiveTab("crew");

    host.find("crew-room-r1")!.dispatch("contextmenu");
    const actionBtn = body.find("crew-room-delete-r1-action")!;
    expect(actionBtn).not.toBeNull();
    expect(actionBtn.textContent).toBe("Delete room");
    actionBtn.click();
    body.find("crew-room-delete-r1-confirm")!.click();
    await new Promise((r) => setTimeout(r, 10));
    expect(deletedRooms).toEqual(["r1"]);
  });
});

describe("web top-bar crew pill (Bub | faces +n ▾) and its switcher", () => {
  const winDispatch = (type: string, ev: Record<string, unknown>) => { for (const fn of winListeners[type] ?? []) fn(ev as never); };
  test("Bub opens in one press, the switcher lists every bot, and a press outside or Escape shuts it", () => {
    body.replaceChildren();
    const host = new StubEl("div");
    const crewHost = new StubEl("div");
    body.append(host, crewHost);
    const picked: string[] = [];
    let shown = 0;
    const sb = new SidebarView(host as unknown as HTMLElement, {
      onSelectThread: () => {},
      onNewThread: () => {},
      onSelectBot: (b) => { picked.push(b.id); },
      onShowSidebar: () => { shown += 1; },
    }, crewHost as unknown as HTMLElement);

    // Bub alone: the pill is Bub and the chevron, and lives in the top bar's host (none of it in the sidebar)
    sb.setData([], [], [{ id: "bub", name: "Bub", thread: "t-uber", uber: true }], []);
    expect(crewHost.find("crew-pill")).not.toBeNull();
    expect(host.find("crew-pill")).toBeNull();
    crewHost.find("crew-pill-uber")!.click();
    expect(picked).toEqual(["bub"]);

    // Bub and four bots: the one that asks shows first; "+1" for the rest
    sb.setData([], [], [
      { id: "bub", name: "Bub", thread: "t-uber", uber: true },
      { id: "b1", name: "fw", thread: "t1", mood: "idle" },
      { id: "b2", name: "critic", thread: "t2", mood: "wait" },
      { id: "b3", name: "docs", thread: "t3", mood: "work" },
      { id: "b4", name: "bom", thread: "t4", mood: "sleep" },
    ], []);
    const toggle = crewHost.find("crew-pill-toggle")!;
    expect(toggle.children.filter((c) => c.className.includes("bp-crew-pill-face")).length).toBe(3);
    expect(toggle.children[0].className).toContain("bp-cat-bounce");
    expect(toggle.children.some((c) => c.textContent === "+1")).toBe(true);
    expect(crewHost.find("crew-pop")).toBeNull();

    crewHost.find("crew-pill-toggle")!.click();
    expect(crewHost.find("crew-pop")).not.toBeNull();
    for (const id of ["bub", "b1", "b2", "b3", "b4"]) expect(crewHost.find(`crew-pop-row-${id}`)).not.toBeNull();
    crewHost.find("crew-pop-row-b2")!.click();
    expect(picked).toEqual(["bub", "b2"]);
    expect(crewHost.find("crew-pop")).toBeNull();

    // a press inside keeps it, outside shuts it; Escape shuts it too
    crewHost.find("crew-pill-toggle")!.click();
    winDispatch("mousedown", { target: crewHost.find("crew-pop") });
    expect(crewHost.find("crew-pop")).not.toBeNull();
    winDispatch("mousedown", { target: host });
    expect(crewHost.find("crew-pop")).toBeNull();
    crewHost.find("crew-pill-toggle")!.click();
    winDispatch("keydown", { key: "Escape" });
    expect(crewHost.find("crew-pop")).toBeNull();

    // Crew › opens the sidebar's Crew tab, unfolding the sidebar
    crewHost.find("crew-pill-toggle")!.click();
    crewHost.find("crew-pop-open-tab")!.click();
    expect(shown).toBe(1);
    expect(host.find("crew-bot-b1")).not.toBeNull();
  });
});

describe("the open thread's row", () => {
  test("says which machine it is on, as the listed rows do", () => {
    body.replaceChildren();
    const host = new StubEl("div");
    body.appendChild(host);
    const sb = new SidebarView(host as unknown as HTMLElement, { onSelectThread: () => {}, onNewThread: () => {}, onSelectBot: () => {} });
    const mark = { short: "cloud-hub-2", name: "alex-cloud-hub-2", away: false };
    sb.setData([], [{ id: "t1", project: "p1", title: "Long soak", state: "idle", updatedAt: 0, mark }], [], []);
    sb.setSections([{ id: "recent", kind: "projects", title: "Recent", count: 1, rows: [{ id: "p1", title: "gnss-receiver", threads: [] }] }] as never, [], []);
    sb.setSelected("t1");
    expect(host.querySelectorAll(".bp-row-machine").map((e) => e.textContent)).toEqual(["cloud-hub-2"]);
  });
});
