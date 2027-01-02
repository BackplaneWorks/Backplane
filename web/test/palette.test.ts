import { describe, expect, mock, test } from "bun:test";

mock.module("virtual:i18n", () => ({ CATALOGS: { en: {} } }));

const { buildPaletteItems, filterPaletteItems, rankLabel } = await import("../src/palette-model");
const { CommandPalette } = await import("../src/palette");

function refRankLabel(label: string, q: string): number {
  const query = q.trim().toLowerCase();
  if (!query) return 1;
  const low = label.toLowerCase();
  if (low.startsWith(query)) return 3;
  const words = low.split(/[^a-z0-9]+/i);
  if (words.some((w) => w.startsWith(query))) return 2;
  let pos = 0;
  for (let i = 0; i < query.length; i++) {
    const idx = low.indexOf(query[i], pos);
    if (idx < 0) return 0;
    pos = idx + 1;
  }
  return 1;
}

describe("palette-model: rankLabel without split", () => {
  test("matches split-based rankLabel on 100,000 generated ASCII and Unicode labels and calls split 0 times", () => {
    const tokens = [
      "rev", "PCB", "board", "0402", "SPI_CLK", "café", "naïve", "über",
      "日本語", "基板", "αβγ", "ΔV", "🚀", "a-b", "foo/bar", "x.y", " ", "", "İ", "ß",
    ];
    let s = 0x13579bdf;
    const next = () => {
      s = (Math.imul(s, 1664525) + 1013904223) >>> 0;
      return s;
    };
    const queries = [
      "", "rev", "b", "04", "clk", "a-b", "café", "基板", "α", "rb", "xy", "  REV  ", "z", "i",
    ];

    const origSplit = String.prototype.split;
    let splitCalls = 0;
    for (let i = 0; i < 100_000; i++) {
      const a = tokens[next() % tokens.length];
      const sep = [" ", "-", "_", "/", ".", "・", ""][next() % 7];
      const b = tokens[next() % tokens.length];
      const c = tokens[next() % tokens.length];
      const label = `${a}${sep}${b}${sep}${c}`;
      const q = queries[next() % queries.length];
      const want = refRankLabel(label, q);

      String.prototype.split = function (...args: any[]) {
        splitCalls++;
        return origSplit.apply(this, args as any);
      } as typeof String.prototype.split;
      let got: number;
      try {
        got = rankLabel(label, q);
      } finally {
        String.prototype.split = origSplit;
      }
      if (got !== want) {
        throw new Error(`mismatch for label=${JSON.stringify(label)} q=${JSON.stringify(q)}: got=${got} want=${want}`);
      }
    }
    expect(splitCalls).toBe(0);
  });

  test("a thread the hub found by words that stand apart, and every message it sent, are listed", () => {
    const messages = Array.from({ length: 20 }, (_, i) => ({ thread: `m${i}`, title: "x", text: `bench ${i}`, role: "user" }));
    const rows = filterPaletteItems([], "bench charger", { threads: [{ id: "t1", title: "Charger board for the bench" }], messages } as any);
    expect(rows.length).toBe(21);
    expect(rows[0].action).toEqual({ type: "thread", id: "t1" });
  });

  test("filterPaletteItems matches reference sort order on empty and non-empty queries with duplicates", () => {
    const projects = [
      { id: "p1", title: "Alpha Board" },
      { id: "p2", title: "Beta Sensor" },
    ];
    const threads = [
      { id: "t1", title: "Review rev2", project: "p1", status: "idle", state: "idle" },
      { id: "t2", title: "rev1 urgent", project: "p2", status: "waiting", state: "waiting" },
      { id: "t3", title: "rev1 urgent", project: "p2", status: "waiting", state: "waiting" }, // dup label+place+kind
      { id: "t4", title: "Ask about rev3", project: "p1", status: "asking", state: "asking" },
      { id: "t5", title: "Failed build", project: "p1", status: "failed", state: "failed" },
    ];
    const bots = [{ name: "rev-bot", thread: "t1" }];
    const all = buildPaletteItems({ selectedThreadId: "t1", threads: threads as any, projects: projects as any, bots: bots as any, railItems: [], commands: [] });
    const emptyOut = filterPaletteItems(all, "", null, projects as any, 10);
    expect(emptyOut[0].want).toBe("waiting");
    const qOut = filterPaletteItems(all, "rev", null, projects as any, 10);
    expect(qOut[0].label).toBe("Review rev2");
    expect(qOut[1].label).toBe("rev1 urgent");
    // No duplicate label+place+kind
    const keys = qOut.map((x) => `${x.label}\0${x.place}\0${x.kind}`);
    expect(new Set(keys).size).toBe(keys.length);
  });
});

describe("CommandPalette: ArrowDown/ArrowUp move active mark without rebuilding", () => {
  test("arrows move .active, scroll into view, keep mouse mark working, and redraw when list changes on input", async () => {
    const scrolled: unknown[] = [];
    class MiniEl {
      tagName: string;
      className = "";
      textContent = "";
      value = "";
      placeholder = "";
      autocomplete = "";
      spellcheck = false;
      type = "";
      attrs = new Map<string, string>();
      children: MiniEl[] = [];
      listeners = new Map<string, Array<(e: any) => void>>();
      classList = {
        toggle: (cls: string, force?: boolean) => {
          const set = new Set(this.className.split(/\s+/).filter(Boolean));
          if (force === undefined ? !set.has(cls) : force) set.add(cls);
          else set.delete(cls);
          this.className = [...set].join(" ");
        },
        contains: (cls: string) => this.className.split(/\s+/).includes(cls),
      };
      constructor(tag: string) { this.tagName = tag.toUpperCase(); }
      setAttribute(k: string, v: string) { this.attrs.set(k, v); }
      getAttribute(k: string) { return this.attrs.get(k) ?? null; }
      appendChild(c: MiniEl) {
        if (c.tagName === "#FRAG") { this.children.push(...c.children); c.children = []; }
        else this.children.push(c);
        return c;
      }
      append(...cs: MiniEl[]) { for (const c of cs) this.appendChild(c); }
      replaceChildren(...cs: MiniEl[]) { this.children = []; this.append(...cs); }
      remove() {}
      showModal() {}
      close() {}
      removeAttribute(k: string) { this.attrs.delete(k); }
      focus() {}
      select() {}
      addEventListener(t: string, fn: (e: any) => void) {
        const a = this.listeners.get(t) ?? [];
        a.push(fn);
        this.listeners.set(t, a);
      }
      dispatch(t: string, ev: any = {}) {
        ev.preventDefault ??= () => {};
        ev.stopPropagation ??= () => {};
        for (const fn of this.listeners.get(t) ?? []) fn(ev);
      }
      scrollIntoView(opts?: unknown) { scrolled.push({ el: this, opts }); }
    }

    const origDoc = (globalThis as any).document;
    const origWin = (globalThis as any).window;
    const origHTMLEl = (globalThis as any).HTMLElement;
    (globalThis as any).HTMLElement = MiniEl;
    (globalThis as any).document = {
      activeElement: null,
      createElement: (tag: string) => new MiniEl(tag),
      createDocumentFragment: () => new MiniEl("#FRAG"),
      createTextNode: (t: string) => { const n = new MiniEl("#TEXT"); n.textContent = t; return n; },
    };
    (globalThis as any).window = { setTimeout, clearTimeout };

    try {
      const root = new MiniEl("div");
      let stateCalls = 0;
      let threadList = [
        { id: "t1", title: "Alpha", project: "", status: "idle", state: "idle" },
        { id: "t2", title: "Beta", project: "", status: "idle", state: "idle" },
        { id: "t3", title: "Gamma", project: "", status: "idle", state: "idle" },
      ];
      const pal = new CommandPalette(root as any, {
        getState: () => {
          stateCalls++;
          return { selectedThreadId: "t1", threads: threadList as any, projects: [], bots: [], railItems: [], commands: [] };
        },
        onSearch: async () => ({}),
        onExecute: () => {},
      });

      pal.open();
      expect(stateCalls).toBe(1);
      const box = root.children[0].children[0];
      const input = box.children[0].children[0];
      const list = box.children[1];
      const initialRows = list.children.slice();
      expect(initialRows.length).toBeGreaterThan(2);
      expect(initialRows[0].classList.contains("active")).toBe(true);

      // ArrowDown and ArrowUp must NOT call getState() or replace row DOM nodes
      input.dispatch("keydown", { key: "ArrowDown" });
      expect(stateCalls).toBe(1);
      expect(list.children[0]).toBe(initialRows[0]);
      expect(list.children[1]).toBe(initialRows[1]);
      expect(initialRows[0].classList.contains("active")).toBe(false);
      expect(initialRows[1].classList.contains("active")).toBe(true);
      expect(initialRows[1].getAttribute("aria-selected")).toBe("true");
      expect(scrolled.length).toBe(1);
      expect(scrolled[0]).toEqual({ el: initialRows[1], opts: { block: "nearest" } });

      input.dispatch("keydown", { key: "ArrowUp" });
      expect(stateCalls).toBe(1);
      expect(initialRows[0].classList.contains("active")).toBe(true);
      expect(scrolled.length).toBe(2);

      // Mouse hover still moves mark accurately
      initialRows[2].dispatch("mouseenter");
      expect(initialRows[2].classList.contains("active")).toBe(true);
      expect(initialRows[0].classList.contains("active")).toBe(false);

      // If state changes meanwhile, next input redraws the updated list
      threadList = [{ id: "t9", title: "ZebraNew", project: "", status: "idle", state: "idle" }];
      input.value = "Z";
      input.dispatch("input");
      expect(stateCalls).toBe(2);
      expect(list.children.some((r) => r.children.some((c) => c.textContent === "ZebraNew"))).toBe(true);
      pal.close();

      // The rows stay while the hub looks for the next letters; Enter waits for its answer.
      const answers = new Map<string, (r: any) => void>();
      const ran: any[] = [];
      const found = new CommandPalette(root as any, {
        getState: () => ({ selectedThreadId: "", threads: [{ id: "z1", title: "Zebra crossing", project: "", status: "idle", state: "idle" }] as any, projects: [], bots: [], railItems: [], commands: [] }),
        onSearch: (q) => new Promise((ok) => { answers.set(q, ok); }),
        onExecute: (a) => { ran.push(a); },
      });
      found.open();
      const box2 = root.children[root.children.length - 1].children[0];
      const input2 = box2.children[0].children[0], list2 = box2.children[1];
      const type = (v: string) => { input2.value = v; input2.dispatch("input"); };
      const wait = (ms: number) => new Promise((ok) => setTimeout(ok, ms));
      const texts = () => list2.children.map((r) => r.textContent || r.children.map((c) => c.textContent).join(" "));
      type("Z");
      const before = list2.children.slice();
      expect(texts().join()).toContain("Zebra crossing");
      type("Ze");
      expect(list2.children).toEqual(before);
      expect(input2.getAttribute("aria-activedescendant")).toBe(null);
      input2.dispatch("keydown", { key: "Enter" });
      expect(ran).toEqual([]);
      await wait(60);
      type("Zeb"); // another letter: the Enter before it is forgotten
      await wait(60);
      answers.get("Ze")!({ threads: [], projects: [], messages: [] });
      answers.get("Zeb")!({ threads: [], projects: [], messages: [] });
      await wait(0);
      expect(ran).toEqual([]);
      expect(texts().join()).toContain("Zebra crossing");
      type("Zebr");
      input2.dispatch("keydown", { key: "Enter" });
      await wait(450);
      expect(list2.children.length).toBe(1);
      expect(list2.children[0].className).toBe("bp-palette-empty");
      answers.get("Zebr")!({ threads: [{ id: "z2", title: "Zebra far away" }], projects: [], messages: [] });
      await wait(0);
      expect(ran).toEqual([{ type: "thread", id: "z2" }]);
      expect(found.isOpen()).toBe(false);
    } finally {
      (globalThis as any).document = origDoc;
      (globalThis as any).window = origWin;
      (globalThis as any).HTMLElement = origHTMLEl;
    }
  });
});
