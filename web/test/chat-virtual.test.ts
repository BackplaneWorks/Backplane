import { describe, expect, mock, test } from "bun:test";
import "./md-swarm.test";
import type { EntryItem } from "../src/chat";

mock.module("virtual:i18n", () => ({ CATALOGS: {} }));

const {
  ChatView,
  computeVirtualWindow,
  pushLinks,
  pushLinkTarget,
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
