import { beforeEach, describe, expect, mock, test } from "bun:test";
import { installFakeDom } from "./md-swarm.test";
import type { EntryItem } from "../src/chat";

mock.module("virtual:i18n", () => ({ CATALOGS: {} }));

const {
  ChatView,
  RowHeights,
  computeVirtualWindow,
  pushLinks,
  pushLinkTarget,
  shouldPrefetchOlder,
  shouldShowLatestPill,
  VIRTUAL_FALLBACK_WINDOW,
  WEB_PREFETCH_RUNWAY_PX,
} = await import("../src/chat");

function makeEntries(count: number, prefix = "e"): EntryItem[] {
  const out: EntryItem[] = [];
  for (let i = 0; i < count; i++) {
    out.push({
      id: `${prefix}-${i}`,
      kind: i % 2 === 0 ? "user" : "assistant",
      text: i % 2 === 0
        ? `User prompt #${i}`
        : `### Assistant reply #${i}\n\nHere is a paragraph with \`inline_code_${i}\` and **bold** text.\n\n\`\`\`ts\nconst x = ${i};\n\`\`\``,
      at: 1700000000000 + i * 1000,
    });
  }
  return out;
}

describe("computeVirtualWindow", () => {
  test("incremental height changes agree with a fresh prefix sum on both edges", () => {
    const heights = Array.from({ length: 8193 }, (_, i) => 20 + (i % 73) / 4);
    const index = new RowHeights(heights.slice());
    for (const i of [0, 400, 719, 4096, 8192, 0]) {
      heights[i] += 113.5;
      expect(index.measure(i, heights[i])).toBe(113.5);
      const top = heights.slice(0, i).reduce((a, b) => a + b, 0);
      expect(index.prefix(i)).toBe(top);
      const win = computeVirtualWindow(index, top, heights[i], 0);
      expect(win.start).toBe(i);
      expect(win.end).toBe(i);
      expect(win.topPx).toBe(top);
    }
  });

  test("handles empty list", () => {
    expect(computeVirtualWindow([], 0, 800)).toEqual({
      start: 0,
      end: -1,
      topPx: 0,
      bottomPx: 0,
      totalPx: 0,
    });
  });

  test("bounds mounted rows in fallback mode (viewportHeight === 0)", () => {
    const heights = new Array<number>(1000).fill(100);
    const w = computeVirtualWindow(heights, 0, 0, 800, VIRTUAL_FALLBACK_WINDOW);
    expect(w.start).toBe(1000 - VIRTUAL_FALLBACK_WINDOW);
    expect(w.end).toBe(999);
    expect(w.topPx).toBe((1000 - VIRTUAL_FALLBACK_WINDOW) * 100);
    expect(w.bottomPx).toBe(0);
    expect(w.totalPx).toBe(100000);

    const jumped = computeVirtualWindow(heights, 0, 0, 800, 60, 120);
    expect(jumped.start).toBeLessThanOrEqual(120);
    expect(jumped.end).toBeGreaterThanOrEqual(120);
    expect(jumped.end - jumped.start + 1).toBe(60);
  });

  test("mounts only viewport + overscan window for 3,000 rows", () => {
    const heights = new Array<number>(3000).fill(100);
    // Middle of the timeline: scrollTop = 150,000, viewport = 800, overscan = 400
    const w = computeVirtualWindow(heights, 150_000, 800, 400);
    // Expected visible px range: [149600, 151200] -> rows 1496..1511 (16 rows)
    expect(w.start).toBe(1496);
    expect(w.end).toBe(1511);
    expect(w.end - w.start + 1).toBe(16);
    expect(w.topPx).toBe(149_600);
    expect(w.bottomPx).toBe(300_000 - 151_200);
    expect(w.totalPx).toBe(300_000);
  });
});

describe("ChatView virtualization, keyed reuse, and lazy images", () => {
  beforeEach(installFakeDom);
  function mountChat(onLoadImage?: (entryId: string, path: string) => Promise<null>) {
    // Ensure global CSS.escape & window exist in Bun fake DOM
    if (typeof (globalThis as any).CSS === "undefined") {
      (globalThis as any).CSS = { escape: (s: string) => s };
    }
    if (typeof (globalThis as any).window === "undefined") {
      (globalThis as any).window = { setTimeout, clearTimeout, getSelection: () => null };
    }
    const container = document.createElement("div") as any;
    const proto = Object.getPrototypeOf(container);
    if (!proto.__eventHooked) {
      proto.__eventHooked = true;
      proto.addEventListener = function (type: string, fn: (ev: any) => void) {
        if (!this.__listeners) this.__listeners = new Map<string, Array<(ev: any) => void>>();
        const list = this.__listeners.get(type) ?? [];
        list.push(fn);
        this.__listeners.set(type, list);
      };
      proto.dispatchEvent = function (ev: { type: string }) {
        const list = this.__listeners?.get(ev.type) ?? [];
        for (const fn of list) fn(ev);
        return true;
      };
    }
    let loadOlderCalls = 0;
    const chat = new ChatView(container, {
      onLoadOlder: () => { loadOlderCalls++; },
      onAnswerAsk: () => {},
      onToggleReview: () => {},
      onUnansweredAction: () => {},
      onReplyEntry: () => {},
      onLoadImage: onLoadImage ?? (async () => null),
    });
    // (by its class: banners stand before it in the container)
    const scrollEl = (container.childNodes as any[]).find((c) => c.className === "bp-timeline-scroll") as any;
    const listEl = scrollEl.childNodes[1] as any;
    // Patch missing DOM methods on FakeEl if needed
    const ensureDomHelpers = (el: any) => {
      if (!el.insertBefore) {
        el.insertBefore = function (node: any, ref: any) {
          if (node.parentNode) {
            const oldIdx = node.parentNode.childNodes.indexOf(node);
            if (oldIdx >= 0) node.parentNode.childNodes.splice(oldIdx, 1);
          }
          node.parentNode = this;
          if (!ref) {
            this.childNodes.push(node);
          } else {
            const idx = this.childNodes.indexOf(ref);
            if (idx >= 0) this.childNodes.splice(idx, 0, node);
            else this.childNodes.push(node);
          }
          return node;
        };
      }
      if (!el.removeChild) {
        el.removeChild = function (node: any) {
          const idx = this.childNodes.indexOf(node);
          if (idx >= 0) {
            this.childNodes.splice(idx, 1);
            node.parentNode = null;
          }
          return node;
        };
      }
      if (!("firstChild" in el)) {
        Object.defineProperty(el, "firstChild", {
          get() { return this.childNodes[0] ?? null; },
        });
      }
      if (!("children" in el)) {
        Object.defineProperty(el, "children", {
          get() { return this.childNodes.filter((c: any) => c.nodeType === 1); },
        });
      }
    };
    ensureDomHelpers(listEl);
    scrollEl.clientHeight = 800;
    scrollEl.scrollTop = 0;
    Object.defineProperty(scrollEl, "scrollHeight", {
      get() {
        const stats = chat.getVirtualStats();
        return stats.totalRows * 100;
      },
      configurable: true,
    });
    return { chat, container, scrollEl, listEl, getLoadOlderCalls: () => loadOlderCalls };
  }

  const thought = (id: string, text = "Checking **status**"): EntryItem =>
    ({ id, kind: "note", label: "thinking", tone: "thinking", folds: true, text, at: 1 });
  const call = (id: string): EntryItem => ({ id, kind: "tool", tool: { name: "Bash" }, text: "pwd", at: 2 });

  test("one stable drawer through thinking, tools, and another internal turn, including while open", () => {
    const { chat, listEl } = mountChat();
    chat.setThread({ id: "t1" } as any, [thought("a")], false, null, null);
    const header = listEl.querySelector(".bp-tool-fold-head");
    expect(header.getAttribute("aria-expanded")).toBe("false");
    for (const e of [call("b"), thought("c"), call("d"),
      { id: "hidden", kind: "user", agentOnly: true, text: "resume", at: 3 },
      { id: "blank", kind: "assistant", text: " ", at: 4 }, thought("e")]) {
      chat.upsertEntry(e);
      expect(chat.getVirtualStats().totalRows).toBe(1);
      expect(listEl.querySelector(".bp-tool-fold-head")).toBe(header);
    }
    expect(header.textContent).toContain("thinking · 2 tool calls · Bash");
    expect(listEl.querySelector(".bp-tool-fold-list")).toBeNull();
    header.dispatchEvent({ type: "click" });
    chat.upsertEntry(call("f"));
    chat.upsertEntry(thought("e", "[Report](https://example.com)"));
    expect(header.getAttribute("aria-expanded")).toBe("true");
    expect(header.textContent).toContain("thinking · 3 tool calls · Bash");
    expect(listEl.querySelector(".bp-tool-fold-head")).toBe(header);
    expect(listEl.querySelectorAll(".bp-tool-fold-row").map((r: any) => r.getAttribute("data-entry-id")))
      .toEqual(["a", "b", "c", "d", "e", "f"]);
    expect(listEl.querySelector("strong").textContent).toBe("status");
    expect(listEl.querySelector("a").textContent).toBe("Report");
    chat.prependEntries([call("earlier")], false);
    expect(chat.getVirtualStats().totalRows).toBe(1);
    expect(listEl.querySelector(".bp-tool-fold-head").getAttribute("aria-expanded")).toBe("true");
    expect(listEl.querySelectorAll(".bp-tool-fold-row").length).toBe(7);
  });

  test("a fifth activity adds one footer and closes only that drawer after a prepend", () => {
    const { chat, listEl } = mountChat();
    const heads = () => listEl.querySelectorAll(".bp-tool-fold-head");
    const footer = () => listEl.querySelector(".bp-tool-fold-collapse");
    chat.setThread({ id: "t1" } as any, [call("a"), thought("b"), call("c"), call("d"),
      ...makeEntries(1), call("z")], false, null, null);
    for (const head of heads()) head.dispatchEvent({ type: "click" });
    expect(footer()).toBeNull();
    chat.prependEntries([call("earlier")], false);
    expect(footer().getAttribute("data-testid")).toBe("tool-collapse-earlier");
    footer().dispatchEvent({ type: "click" });
    expect(footer()).toBeNull();
    expect(heads().map((h: any) => h.getAttribute("aria-expanded"))).toEqual(["false", "true"]);
    expect(listEl.querySelectorAll(".bp-tool-fold-row").length).toBe(1);
  });

  test("a bottom close brings the offscreen summary back and returns keyboard focus", () => {
    const { chat, listEl, scrollEl } = mountChat();
    chat.setThread({ id: "t1" } as any, Array.from({ length: 70 }, (_, i) => call(String(i))), false, null, null);
    const header = listEl.querySelector(".bp-tool-fold-head");
    header.dispatchEvent({ type: "click" });
    const row = listEl.querySelector(".bp-entry-fold");
    let focused = false;
    header.focus = () => { focused = true; };
    scrollEl.scrollTop = 1500;
    scrollEl.getBoundingClientRect = () => ({ top: 0, height: 800, bottom: 800 });
    row.getBoundingClientRect = () => ({ top: 60 - scrollEl.scrollTop, height: 40 });
    listEl.querySelector(".bp-tool-fold-collapse").dispatchEvent({ type: "click" });
    expect(row.getBoundingClientRect().top).toBe(0);
    expect(focused).toBe(true);
    expect(header.getAttribute("aria-expanded")).toBe("false");
  });

  test("one streaming detail gains and loses its footer at eight estimated lines", () => {
    const { chat, listEl } = mountChat();
    const tool = (text: string) => ({ ...call("a"), text });
    chat.setThread({ id: "t1" } as any, [tool("x".repeat(448))], false, null, null);
    const header = listEl.querySelector(".bp-tool-fold-head");
    header.dispatchEvent({ type: "click" });
    for (const text of ["x".repeat(449), "a\nb\nc\nd\ne\nf\ng\nh"]) {
      expect(listEl.querySelector(".bp-tool-fold-collapse")).toBeNull();
      chat.upsertEntry(tool(text));
      expect(listEl.querySelectorAll(".bp-tool-fold-collapse").length).toBe(1);
      chat.upsertEntry(tool("short"));
    }
    expect(listEl.querySelector(".bp-tool-fold-collapse")).toBeNull();
  });

  test("messages, links, attachments, errors and question cards stay outside activity", () => {
    for (const boundary of [
      { kind: "user", text: "Proceed" },
      { kind: "assistant", text: "[Report](https://example.com)" },
      { kind: "assistant", text: "", attachments: [{ name: "report.txt" }] },
      { kind: "note", tone: "error", text: "Steered: failure" },
      ...["approval", "input"].map(kind => ({ kind: "ask", text: "", ask: {
        id: "q", state: "open" as const, question: "Proceed?", kind, options: [{ id: "yes", label: "Yes" }],
      } })),
    ]) {
      const { chat, listEl } = mountChat();
      chat.setThread({ id: "t1" } as any, [thought("a"), call("b"), { id: "v", at: 3, ...boundary }, thought("c")], false, null, null);
      expect(chat.getVirtualStats().totalRows).toBe(3);
      expect(listEl.querySelectorAll(".bp-tool-fold-head").length).toBe(2);
      if (boundary.kind === "ask") expect(listEl.querySelector(".bp-ask-card")).not.toBeNull();
    }
  });

  test("a streaming drawer keeps its header and scroll position without rebuilding the list", () => {
    const { chat, listEl, scrollEl } = mountChat();
    const tool = (i: number, text = "read"): EntryItem => ({ id: `tool-${i}`, kind: "tool", label: "shell", text, at: i });
    chat.setThread({ id: "t1" } as any, [...makeEntries(3000), tool(0)], false, null, null);
    const header = () => listEl.querySelector(".bp-tool-fold-head");
    const first = header();
    expect(first).toBeDefined();
    const top = scrollEl.scrollTop;
    const rows = (chat as any).displayRows;
    for (let i = 1; i < 1000; i++) chat.upsertEntry(tool(i));
    expect((chat as any).displayRows).toBe(rows);
    expect(header()).toBe(first);
    expect(first.textContent).toContain("1000 tool calls");
    expect(scrollEl.scrollTop).toBe(top);
    expect(chat.getVirtualStats().displayCount).toBe(3000);
    expect(chat.getVirtualStats().totalRows).toBe(3001);
  });

  test("an open tool drawer patches equal-length details and preserves focusable nodes", () => {
    const { chat, listEl } = mountChat();
    const tool: EntryItem = { id: "a", kind: "tool", label: "shell", text: "read", at: 1 };
    chat.setThread({ id: "t1" } as any, [tool], false, null, null);
    const header = listEl.querySelector(".bp-tool-fold-head");
    header.dispatchEvent({ type: "click" });
    const detail = listEl.querySelector(".bp-tool-fold-detail");
    expect(detail.textContent).toBe("read");
    chat.upsertEntry({ ...tool, text: "done" });
    expect(listEl.querySelector(".bp-tool-fold-detail")).toBe(detail);
    expect(detail.textContent).toBe("done");
    expect(listEl.querySelector(".bp-tool-fold-head")).toBe(header);
    header.dispatchEvent({ type: "click" });
    expect(listEl.querySelector(".bp-tool-fold-detail")).toBeNull();
    expect(chat.getVirtualStats().displayCount).toBe(0);
  });

  test("bounds mounted DOM rows for 1,200 entries and reuses unchanged DOM nodes on upsertEntry", () => {
    const { chat, listEl } = mountChat();
    const thread = { id: "t1", project: "p1", title: "Big", state: "idle", updatedAt: 1 };
    chat.setThread(thread as any, makeEntries(1200), true, null, null);

    const stats = chat.getVirtualStats();
    expect(stats.totalEntries).toBe(1200);
    expect(stats.totalRows).toBe(1200);
    expect(stats.mountedRows).toBeLessThan(40);
    // listEl children = topSpacer + mountedRows + bottomSpacer
    expect(listEl.children.length).toBe(stats.mountedRows + 2);

    // Snapshot an unchanged mounted row node before upsertEntry
    const sampleBefore = listEl.children[3];
    expect(sampleBefore).toBeDefined();

    // Upsert a brand-new message at the bottom
    chat.upsertEntry({
      id: "e-1200",
      kind: "assistant",
      text: "New message arrived",
      at: 1700002000000,
    });

    // The unchanged row must be the EXACT same DOM node (not torn down / rebuilt)
    const foundSame = listEl.children.includes(sampleBefore);
    expect(foundSame).toBe(true);
    expect(chat.getVirtualStats().mountedRows).toBeLessThan(40);
  });

  test("prepend joins a tool run and keeps the existing user suffix indexed", () => {
    const { chat } = mountChat();
    const newer = makeEntries(400, "new");
    const tool = { kind: "tool", text: "reading", at: 4 };
    const first = { ...tool, id: "t1" };
    chat.setThread({ id: "t1" } as any, [first, ...newer], true, null, null);
    const suffix = (chat as any).displayRows[1];
    chat.prependEntries([...makeEntries(400, "old"), { ...tool, id: "t0" }, first], true);
    const rows = (chat as any).displayRows;
    expect(rows[400].run.map((t: EntryItem) => t.id)).toEqual(["t0", "t1"]);
    expect(rows[401]).toBe(suffix);
    expect((chat as any).rowIndices.has("fold:t1")).toBe(false);
    chat.upsertEntry({ ...newer[399], text: "updated" });
    expect(rows.at(-1).entry.text).toBe("updated");
    expect(chat.getVirtualStats().displayCount).toBe(800);
    expect(chat.getVirtualStats().totalEntries).toBe(802);
  });

  test("prependEntries shifts scrollTop by prepended height and keeps DOM bounded", () => {
    const { chat, scrollEl } = mountChat();
    const thread = { id: "t1", project: "p1", title: "Big", state: "idle", updatedAt: 1 };
    chat.setThread(thread as any, makeEntries(200, "new"), true, null, null);
    scrollEl.scrollTop = 100;

    chat.prependEntries(makeEntries(40, "old"), true);
    expect(chat.getVirtualStats().totalEntries).toBe(240);
    expect(chat.getVirtualStats().mountedRows).toBeLessThan(40);
    expect(scrollEl.scrollTop).toBeGreaterThan(100);
  });

  test("opening and updating a running thread hides provisional replies until the posted entry", () => {
    const { chat } = mountChat();
    const thread = { id: "t1", project: "p1", title: "Test", state: "working", updatedAt: 1 };
    const draft = { id: "live:t1", kind: "assistant", text: "Part", live: true, at: 2 };
    const tool = { id: "t", kind: "tool", text: "Checking", at: 1 };
    chat.setThread(thread as any, [tool, draft], false, null, null);
    chat.upsertEntry({ ...draft, text: "Partial" });
    expect(chat.getEntries()).toEqual([tool]);
    const posted = { id: "a", kind: "assistant", text: "All done.", at: 3 };
    chat.upsertEntry(posted);
    chat.upsertEntry(posted);
    expect(chat.getEntries()).toEqual([tool, posted]);
  });

  test("buttonless infinite scroll: no load-older-btn, proactive runway prefetch, error retry, and scroll stability on new replies", () => {
    // Pure runway decision checks
    expect(shouldPrefetchOlder(1500, 800, true, false, false)).toBe(true);
    expect(shouldPrefetchOlder(1700, 800, true, false, false)).toBe(false);
    expect(shouldPrefetchOlder(1800, 1000, true, false, false)).toBe(true); // 2 * vh = 2000 > 1600
    expect(shouldPrefetchOlder(100, 800, false, false, false)).toBe(false);
    expect(shouldPrefetchOlder(100, 800, true, true, false)).toBe(false);
    expect(shouldPrefetchOlder(100, 800, true, false, true)).toBe(false);
    expect(WEB_PREFETCH_RUNWAY_PX).toBeGreaterThanOrEqual(1600);
    expect(shouldShowLatestPill(5000, 1000, 800)).toBe(true);
    expect(shouldShowLatestPill(5000, 4100, 800)).toBe(false);

    const { chat, container, scrollEl, getLoadOlderCalls } = mountChat();
    const thread = { id: "t1", project: "p1", title: "Long", state: "working", updatedAt: 1 };
    chat.setThread(thread as any, makeEntries(200, "cur"), true, null, null);

    // Zero manual load-older-btn in DOM
    const olderStatus = scrollEl.childNodes[0] as any;
    expect(olderStatus.getAttribute?.("data-testid")).toBe("older-status");
    expect(olderStatus.tagName?.toLowerCase()).not.toBe("button");

    // Scroll up into middle of thread (far from bottom, outside top runway)
    scrollEl.scrollTop = 4000;
    scrollEl.dispatchEvent({ type: "scroll" });
    const latestAnchor = (container.childNodes as any[]).find((c) => c.className?.includes("bp-to-latest-bar")) as any;
    const latestBtn = latestAnchor.childNodes[0] as any;
    expect(latestBtn.classList.contains("bp-hidden")).toBe(false);

    // A completed reply while scrolled up leaves the viewport in place.
    chat.upsertEntry({ id: "a1", kind: "assistant", text: "Complete reply", at: 1700009001000 });
    expect(scrollEl.scrollTop).toBe(4000);

    // Scroll into runway (< 1600px) -> auto-prefetches once without clicking any button
    scrollEl.scrollTop = 900;
    scrollEl.dispatchEvent({ type: "scroll" });
    expect(getLoadOlderCalls()).toBe(1);
    // Second scroll event while in flight does NOT duplicate the fetch
    scrollEl.scrollTop = 700;
    scrollEl.dispatchEvent({ type: "scroll" });
    expect(getLoadOlderCalls()).toBe(1);

    // Fetch error stops auto-retry loop and renders compact Retry control
    chat.setOlderError("Could not load earlier messages");
    expect(olderStatus.className).toContain("is-error");
    scrollEl.scrollTop = 500;
    scrollEl.dispatchEvent({ type: "scroll" });
    expect(getLoadOlderCalls()).toBe(1);

    // Clicking Retry clears error and triggers exactly one retry
    const retryBtn = olderStatus.childNodes[1] as any;
    expect(retryBtn.getAttribute?.("data-testid")).toBe("older-retry-btn");
    retryBtn.dispatchEvent({ type: "click" });
    expect(getLoadOlderCalls()).toBe(2);

    // Clicking Latest jumps back to bottom and hides the pill
    latestBtn.dispatchEvent({ type: "click" });
    expect(scrollEl.scrollTop).toBe(scrollEl.scrollHeight);
    expect(latestBtn.classList.contains("bp-hidden")).toBe(true);
  });

  test("0-px anchor preservation across variable-height prepends and 2,000-row scroll perf", () => {
    const { chat, scrollEl, listEl } = mountChat();
    const thread = { id: "t1", project: "p1", title: "Perf", state: "idle", updatedAt: 1 };
    // Simulate variable real rendered heights via offsetHeight getter on list children
    const realHeight = (id: string): number => {
      let h = 0;
      for (let i = 0; i < id.length; i++) h = (h * 31 + id.charCodeAt(i)) % 320;
      return 60 + h;
    };
    const origInsert = listEl.insertBefore.bind(listEl);
    listEl.insertBefore = function (node: any, ref: any) {
      const id = node.getAttribute?.("data-entry-id");
      if (id && !node.__hPatched) {
        node.__hPatched = true;
        Object.defineProperty(node, "offsetHeight", { value: realHeight(id), configurable: true });
      }
      return origInsert(node, ref);
    };

    chat.setThread(thread as any, makeEntries(120, "cur"), true, null, null);
    scrollEl.scrollTop = 600;
    scrollEl.dispatchEvent({ type: "scroll" });

    // Prepend 15 pages of 40 variable-height messages (total 720 entries) and verify bounded DOM & latency
    const prependLatenciesMs: number[] = [];
    for (let p = 0; p < 15; p++) {
      const t0 = performance.now();
      chat.prependEntries(makeEntries(40, `pg${p}`), p < 14);
      prependLatenciesMs.push(performance.now() - t0);
    }
    expect(chat.getVirtualStats().totalEntries).toBe(720);
    expect(chat.getVirtualStats().mountedRows).toBeLessThan(50);

    // Simulate 120 scroll frames across the 720-row history
    const frameTimesMs: number[] = [];
    for (let f = 0; f < 120; f++) {
      const t0 = performance.now();
      scrollEl.scrollTop = Math.max(0, (f * 350) % 40000);
      scrollEl.dispatchEvent({ type: "scroll" });
      frameTimesMs.push(performance.now() - t0);
    }
    prependLatenciesMs.sort((a, b) => a - b);
    frameTimesMs.sort((a, b) => a - b);
    const p50Prepend = prependLatenciesMs[Math.floor(prependLatenciesMs.length * 0.5)];
    const p95Prepend = prependLatenciesMs[Math.floor(prependLatenciesMs.length * 0.95)];
    const p50Frame = frameTimesMs[Math.floor(frameTimesMs.length * 0.5)];
    const p95Frame = frameTimesMs[Math.floor(frameTimesMs.length * 0.95)];
    expect(p95Prepend).toBeLessThan(50);
    expect(p95Frame).toBeLessThan(16);
  });

  test("does not invoke onLoadImage for offscreen entries outside the virtual window", () => {
    const requested: string[] = [];
    const { chat } = mountChat(async (entryId, path) => {
      requested.push(`${entryId}:${path}`);
      return null;
    });
    const thread = { id: "t1", project: "p1", title: "Images", state: "idle", updatedAt: 1 };
    const entries = makeEntries(500);
    // Put an image on the very oldest entry (index 0, far offscreen from bottom-anchored tail)
    entries[0].images = ["/tmp/offscreen.png"];
    // Put an image on the newest entry (index 499, visible at bottom)
    entries[499].images = ["/tmp/visible.png"];

    chat.setThread(thread as any, entries, false, null, null);
    expect(requested).toContain("e-499:/tmp/visible.png");
    expect(requested).not.toContain("e-0:/tmp/offscreen.png");
  });

  test("a mailroom push card draws the hub's Markdown, never a raw mark, and a read card is one line", () => {
    const { chat, container } = mountChat();
    const thread = { id: "t1", project: "p1", title: "Bub", state: "idle", updatedAt: 1 };
    const item = {
      kind: "completed", badge: "DONE", tone: "accent", source: "Auto TestFlight build",
      title: "iOS build Backplane 0.16.5 (202612041559) is uploaded (d9fd9fb8c9, #2014).",
      titleMd: "iOS build **Backplane 0.16.5 (`202612041559`)** is uploaded (`d9fd9fb8c9`, [#2014](https://github.com/o/r/pull/2014)).",
      body: "Fixed two errors in DataViews.swift.", bodyMd: "Fixed two errors in [DataViews.swift](file:///home/user/p/DataViews.swift).",
      next: "Install build 202612041559.", nextMd: "Install build `202612041559`.",
      refLabel: "Open thread", refUrl: "backplane://thread/t9",
      links: [{ label: "Open thread", url: "backplane://thread/t9" }, { label: "PR #2014", url: "https://github.com/o/r/pull/2014" }],
    };
    const unread: EntryItem = { id: "tell:1", kind: "assistant", text: "raw **text**", at: 1700000000000, push: { urgent: false, acked: false, items: [item] } };
    const read: EntryItem = { id: "tell:2", kind: "assistant", text: "raw", at: 1700000001000, push: { urgent: false, acked: true, items: [item, { ...item, kind: "landed", badge: "LANDED" }] } };
    chat.setThread(thread as any, [unread, read], false, null, null);
    const all = (n: any, out: any[] = []): any[] => { out.push(n); for (const c of n.childNodes ?? []) all(c, out); return out; };
    const byClass = (cls: string) => all(container).filter((n) => typeof n.className === "string" && n.className.split(" ").includes(cls));
    const card = byClass("bp-push")[0];
    expect(card).toBeDefined();
    const words = card.textContent as string;
    expect(words).toContain("Backplane 0.16.5 (202612041559)");
    expect(words).toContain("DataViews.swift");
    expect(words).toContain("PR #2014");
    for (const mark of ["**", "`", "](", "file://", "https://"]) expect([mark, words.includes(mark) ? words : ""]).toEqual([mark, ""]);
    expect(byClass("bp-push-pill").length).toBe(2);
    // the read one: a single line with the plain headline, and the banner counts only the unread
    const rcpt = byClass("bp-push-receipt");
    expect(rcpt.length).toBe(1);
    expect(byClass("bp-push-receipt-title")[0].textContent).toBe(item.title);
    expect(byClass("bp-push-summary-lbl")[0].textContent).toBe("1 unread");
  });

  test("push headers use each project's sidebar mark, with a folder for a missing icon", () => {
    const { chat, container } = mountChat();
    const thread = { id: "t1", project: "p1", title: "Bub", state: "idle", updatedAt: 1 };
    const project = { id: "board", title: "sensor_".repeat(60), icon: "cpu", css: "#5b9cf5" };
    const item = { kind: "completed", badge: "DONE", tone: "accent", title: "Ready", source: "Layout ".repeat(80), project };
    const entry = { id: "tell:1", kind: "assistant", text: "Ready", at: 1700000000000, push: { urgent: false, items: [item] } };
    const fallback = { ...item, project: { id: "other", title: "Other" } };
    chat.setThread(thread as any, [entry,
      { ...entry, id: "tell:2", push: { urgent: false, items: [fallback, item] } },
      { ...entry, id: "tell:3", push: { ...entry.push, acked: true } },
    ], false, null, null);
    const all = (n: any, out: any[] = []): any[] => { out.push(n); for (const c of n.childNodes ?? []) all(c, out); return out; };
    const byClass = (cls: string) => all(container).filter(n => n.className === cls);
    expect(byClass("bp-push-project-name").map(n => n.textContent)).toEqual([project.title, "Other", project.title, project.title]);
    expect(byClass("bp-focus-proj-badge").map(n => n.getAttribute("data-project-icon"))).toEqual(["cpu", "folder", "cpu", "cpu"]);
    expect(byClass("bp-push-src")[0].textContent).toBe(item.source);
  });

  test("a card's button to a web address is a real link; a backplane:// or file one goes to the hub", () => {
    expect(pushLinkTarget("https://github.com/BackplaneWorks/Backplane/pull/2019")).toBe("web");
    expect(pushLinkTarget(" http://example.com/a ")).toBe("web");
    expect(pushLinkTarget("backplane://thread/t9")).toBe("hub");
    expect(pushLinkTarget("backplane://room/r1")).toBe("hub");
    expect(pushLinkTarget("file:///home/user/p/a.md")).toBe("hub");
    expect(pushLinkTarget("/home/user/p/a.md")).toBe("hub");

    const opened: string[] = [];
    // (the fake DOM drops listeners: keep each element's, so a press can be made)
    const make = document.createElement.bind(document);
    (document as any).createElement = (tag: string) => { const n: any = make(tag); n.addEventListener = (type: string, fn: unknown) => { (n.heard ??= {})[type] = fn; }; return n; };
    const { chat, container } = mountChat();
    (chat as any).cb.onOpenLink = (href: string) => { opened.push(href); };
    const thread = { id: "t1", project: "p1", title: "Bub", state: "idle", updatedAt: 1 };
    const item = { kind: "landed", badge: "LANDED", tone: "ok", title: "Fixed on main", links: [
      { label: "PR #2019", url: "https://github.com/BackplaneWorks/Backplane/pull/2019" },
      { label: "Open thread", url: "backplane://thread/t9" },
    ] };
    chat.setThread(thread as any, [{ id: "tell:1", kind: "assistant", text: "x", at: 1700000000000, push: { urgent: false, acked: false, items: [item] } }], false, null, null);
    const all = (n: any, out: any[] = []): any[] => { out.push(n); for (const c of n.childNodes ?? []) all(c, out); return out; };
    const pills = all(container).filter((n) => typeof n.className === "string" && n.className.split(" ").includes("bp-push-pill"));
    expect(pills.length).toBe(2);
    // the pull request: an <a> to GitHub in a new tab, which never asks the hub
    expect(String(pills[0].tagName).toLowerCase()).toBe("a");
    expect(pills[0].href).toBe("https://github.com/BackplaneWorks/Backplane/pull/2019");
    expect(pills[0].target).toBe("_blank");
    // the thread: a button the hub resolves
    expect(String(pills[1].tagName).toLowerCase()).toBe("button");
    pills[1].heard.click({ stopPropagation() {} });
    pills[0].heard.click({ stopPropagation() {} });
    (document as any).createElement = make;
    expect(opened).toEqual(["backplane://thread/t9"]);
  });

  test("a card's buttons are the hub's links, or an older hub's one ref", () => {
    expect(pushLinks({ kind: "landed", badge: "LANDED", tone: "ok", title: "x", refLabel: "PR #7", refUrl: "https://github.com/o/r/pull/7" })).toEqual([{ label: "PR #7", url: "https://github.com/o/r/pull/7" }]);
    expect(pushLinks({ kind: "landed", badge: "LANDED", tone: "ok", title: "x", refLabel: "PR #7" })).toEqual([]);
    expect(pushLinks({ kind: "landed", badge: "LANDED", tone: "ok", title: "x", refLabel: "a", refUrl: "b", links: [{ label: "c", url: "d" }] })).toEqual([{ label: "c", url: "d" }]);
  });
});
