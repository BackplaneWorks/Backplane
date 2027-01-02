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
  insertBefore(n: StubEl, at: StubEl | null): StubEl {
    n.remove();
    n.parentNode = this;
    this.children.splice(at ? this.children.indexOf(at) : this.children.length, 0, n);
    return n;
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

const { SidebarView, botRowWord } = await import("../src/sidebar");

const rows = (n: number) => Array.from({ length: n }, (_, i) => ({ id: `w${i}`, title: `Check the antenna notes, part ${i}`, word: i ? "idle" : "active" }));
const setup = (work: unknown) => {
  body.replaceChildren();
  const host = new StubEl("div");
  body.appendChild(host);
  const folds: string[] = [];
  const opened: string[] = [];
  const sb = new SidebarView(host as unknown as HTMLElement, {
    onSelectThread: (id) => { opened.push(id); },
    onNewThread: () => {},
    onSelectBot: () => {},
    onToggleProjectFold: async (key: string) => { folds.push(key); },
  });
  sb.setData([], [], [
    { id: "bub", name: "Bub", thread: "t-uber", uber: true, work },
    { id: "b1", name: "helper", thread: "t-b1" },
  ] as never, []);
  sb.setActiveTab("crew");
  return { host, folds, opened, sb };
};
const titles = (host: StubEl) => host.querySelectorAll(".bp-thread-title").map((e) => e.textContent).filter((x) => x.startsWith("Check"));
const work = (over: object) => ({ rows: rows(7), few: 5, more: 2, key: "bot:bub", folded: false, running: 1, needs: 0, ...over });

describe("the threads a bot owns, under its row", () => {
  test("a few rows, then the rest on a press", () => {
    const { host } = setup(work({}));
    expect(titles(host).length).toBe(5);
    expect(host.find("bot-more-bub")!.textContent).toBe("2 more");
    host.find("bot-more-bub")!.click();
    expect(titles(host).length).toBe(7);
    expect(host.find("bot-more-bub")!.textContent).toBe("Show fewer");
  });
  test("the open thread shows wherever it is among them, and the count leaves it out", () => {
    const { host, sb } = setup(work({}));
    sb.setSelected("w6");
    expect(titles(host)).toEqual([0, 1, 2, 3, 4, 6].map((i) => `Check the antenna notes, part ${i}`));
    expect(host.find("bot-more-bub")!.textContent).toBe("1 more");
    sb.setSelected("w1");
    expect(titles(host).length).toBe(5);
  });
  test("the chevron folds by the hub's key, and the folded bot says what its threads do", () => {
    const { host, folds } = setup(work({}));
    host.find("project-fold-bub")!.click();
    expect(folds).toEqual(["bot:bub"]);
    expect(titles(host)).toEqual([]);
    expect(botRowWord({ work: work({ folded: true }) } as never)).toEqual({ word: "1 running", tone: "run" });
    expect(botRowWord({ work: work({ folded: true, needs: 1 }) } as never)).toEqual({ word: "Needs you", tone: "bad" });
    expect(botRowWord({ work: work({ folded: true, failed: 1 }) } as never)).toEqual({ word: "Failed", tone: "bad" });
    expect(botRowWord({ work: work({ folded: true, failed: 1, needs: 1 }) } as never).word).toBe("Needs you");
    expect(botRowWord({ work: work({}) } as never).tone).toBe("dim");
  });
  test("a finished row is its dot and its title; what asks, works or failed keeps its word", () => {
    const said = (word: string, tone: string, label: string) => ({ id: word, title: `Check ${word}`, owned: true, word, tone, label, ago: "4m" });
    const { host } = setup(work({ rows: [said("ask", "bad", "Needs you"), said("run", "run", "Working"), said("failed", "bad", "Failed"), said("done", "ok", "Done")], more: 0 }));
    const text = (n: StubEl): string => n.textContent + n.children.map(text).join(" ");
    const row = (w: string) => text(host.find(`thread-row-${w}`)!);
    expect(row("ask")).toContain("Needs you");
    expect(row("run")).toContain("Working");
    expect(row("failed")).toContain("Failed");
    expect(row("done")).not.toContain("Done");
    expect(row("done")).not.toContain("4m");
  });
  test("a bot with none has no chevron, and a thread's row never has a cat", () => {
    const { host } = setup(work({}));
    expect(host.find("project-fold-b1")).toBeNull();
    expect(host.find("project-fold-bub")).not.toBeNull();
    // one cat a bot: as many as with no threads at all
    const cats = (h: StubEl) => h.querySelectorAll(".bp-crew-row-cat").length;
    expect(cats(host)).toBe(cats(setup(null).host));
  });
});
