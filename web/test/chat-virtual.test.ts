import { describe, expect, mock, test } from "bun:test";
import "./md-swarm.test";
import type { EntryItem } from "../src/chat";

mock.module("virtual:i18n", () => ({ CATALOGS: {} }));

const {
  ChatView,
  computeVirtualWindow,
  VIRTUAL_FALLBACK_WINDOW,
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
  function mountChat(onLoadImage?: (entryId: string, path: string) => Promise<null>) {
    // Ensure global CSS.escape & window exist in Bun fake DOM
    if (typeof (globalThis as any).CSS === "undefined") {
      (globalThis as any).CSS = { escape: (s: string) => s };
    }
    if (typeof (globalThis as any).window === "undefined") {
      (globalThis as any).window = { setTimeout, clearTimeout, getSelection: () => null };
    }
    const container = document.createElement("div");
    let loadOlderCalls = 0;
    const chat = new ChatView(container, {
      onLoadOlder: () => { loadOlderCalls++; },
      onAnswerAsk: () => {},
      onToggleReview: () => {},
      onUnansweredAction: () => {},
      onReplyEntry: () => {},
      onLoadImage: onLoadImage ?? (async () => null),
    });
    const scrollEl = container.childNodes[1] as any;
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
});
