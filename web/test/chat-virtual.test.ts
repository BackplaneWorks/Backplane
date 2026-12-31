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
      if (!("childElementCount" in proto)) Object.defineProperty(proto, "childElementCount", { get() { return this.childNodes.filter((c: any) => c.nodeType === 1).length; } });
      proto.contains ??= function (node: any): boolean {
        return node === this || this.childNodes.some((c: any) => c === node || c.contains?.(node));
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

  const named = (host: string, bare = "t1798640000-101") => ({
    ref: "backplane://thread/" + bare, text: "Review", kind: "thread", open: "backplane://thread/" + host + "~" + bare,
  });
  for (const [first, second, bare] of [["lab", "desk", "t1798640000-102"], ["desk", "lab", "t1798640000-103"]]) {
    test(`a live paragraph on ${second} never borrows a link from ${first}`, () => {
      const { chat, listEl, scrollEl } = mountChat();
      const opened: string[] = [];
      (chat as any).cb.onOpenLink = (href: string) => opened.push(href);
      const teach = (host: string) => {
        const link = named(host, bare);
        chat.setThread({ id: host + "~t1" } as any, [{ id: "reply", kind: "assistant", at: 1, text: bare, links: [link] }], false, null, null);
        expect(listEl.querySelector(".bp-link-pill").getAttribute("data-bp-link")).toBe(link.open);
      };
      const draft = (host: string) => {
        chat.setThread({ id: host + "~t2" } as any, [], false, null, null);
        chat.setParas([{ id: "p1", text: bare }]);
        return scrollEl.querySelector(".bp-live-paras").querySelector(".bp-link-pill");
      };
      teach(first);
      chat.setThread({ id: second + "~t1" } as any, [{ id: "m", kind: "user", at: 1, text: bare }], false, null, null);
      expect(listEl.querySelector(".bp-link-pill").getAttribute("data-bp-link")).toBeNull();
      const unknown = draft(second);
      expect(unknown.textContent).toBe("thread");
      expect(unknown.getAttribute("data-bp-link")).toBeNull();
      expect(unknown.tagName).toBe("SPAN");
      teach(second);
      for (const host of [first, second]) {
        const live = draft(host);
        expect(live.textContent).toBe("Review");
        live.dispatchEvent({ type: "click", preventDefault() {} });
        expect(opened.pop()).toBe(named(host, bare).open);
      }
    });
  }

  test("the same label can change destination or become missing", () => {
    const { chat, listEl } = mountChat();
    const draw = (host: string, state = "ok") => {
      chat.setThread({ id: "t1" } as any, [{ id: "m", kind: "assistant", at: 1, text: named(host).ref + "#m2",
        links: [{ ...named(host), state }] }], false, null, null);
      return listEl.querySelector(".bp-link-pill");
    };
    expect(draw("lab").getAttribute("data-bp-link")).toBe(named("lab").open + "#m2");
    expect(draw("desk").getAttribute("data-bp-link")).toBe(named("desk").open + "#m2");
    expect(draw("desk", "missing").classList.contains("is-missing")).toBe(true);
  });

  test("the 65th name and a local draft remember the local answer even after a remote one", () => {
    const { chat, listEl, scrollEl } = mountChat();
    const bare = "t1798640000-104";
    const local = named("lab", bare); // a local message can name a destination on another machine
    for (const [id, answer] of [["t1", local], ["desk~t1", named("desk", bare)]] as const) {
      chat.setThread({ id } as any, [{ id: "a", kind: "assistant", at: 1, text: bare, links: [answer] }], false, null, null);
    }
    const ids = Array.from({ length: 64 }, (_, i) => "t1798640000-" + i);
    const links = ids.map(id => ({ ref: "backplane://thread/" + id, text: "Other", kind: "thread" }));
    chat.setThread({ id: "t2" } as any, [
      { id: "b", kind: "assistant", at: 2, text: [...ids, bare].join(" "), links },
    ], false, null, null);
    const pills = listEl.querySelectorAll(".bp-link-pill");
    expect(pills.length).toBe(65);
    expect(pills[64].getAttribute("data-bp-link")).toBe(local.open);
    chat.setParas([{ id: "p1", text: local.ref + "#m3" }]);
    const live = scrollEl.querySelector(".bp-live-paras").querySelector(".bp-link-pill");
    expect(live.textContent).toBe(local.text);
    expect(live.getAttribute("data-bp-link")).toBe(local.open + "#m3");
  });

  const thought = (id: string, text = "Checking **status**"): EntryItem =>
    ({ id, kind: "note", label: "thinking", tone: "thinking", folds: true, text, at: 1 });
  const call = (id: string): EntryItem => ({ id, kind: "tool", tool: { name: "Bash" }, text: "pwd", at: 2 });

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

  test("a failure or reconnect notice is never stamped Finished", () => {
    for (const tone of ["error", "info"]) {
      const { chat, listEl } = mountChat();
      const at = 1798756753000;
      chat.setThread({ id: "t1" } as any, [{ id: "n", kind: "note", tone, text: "connection closed", at }], false, null, null);
      const stamp = listEl.querySelector(".bp-entry-time").textContent;
      expect(stamp).toContain(":");
      expect(stamp).not.toContain("Finished");
      chat.setThread({ id: "t2" } as any, [{ id: "a", kind: "assistant", text: "done", at }], false, null, null);
      expect(listEl.querySelector(".bp-entry-time").textContent).toContain("Finished");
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

  test("sent and reply pictures whose ask failed are asked for again on the next connection, not after the thread is closed", async () => {
    const asked: string[] = [];
    const { chat } = mountChat(async (_, path) => { asked.push(path); return null; });
    (chat as any).cb.hub = { hasFeature: () => true, rpc: async (_: string, p: { id: string }) => { asked.push(p.id); throw new Error("Not connected to hub"); } };
    const entries: EntryItem[] = [
      { id: "u", kind: "user", text: "Look", at: 1, attachments: [{ id: "sent.png", name: "sent.png", mime: "image/png" }] },
      { id: "a", kind: "assistant", text: "Done", at: 2, images: ["/p/reply.png"] },
    ];
    const settle = () => new Promise((r) => setTimeout(r, 0));
    chat.setThread({ id: "t1" } as any, entries, false, null, null);
    await settle();
    expect(asked.sort()).toEqual(["/p/reply.png", "sent.png"]);
    chat.connected();
    await settle();
    expect(asked.sort()).toEqual(["/p/reply.png", "/p/reply.png", "sent.png", "sent.png"]);
    chat.setThread(null, [], false, null, null);
    chat.connected();
    expect(asked.length).toBe(4);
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

  test("refresh keeps a detached reader in place, reaching the end or switching clears unread", () => {
    const { chat, container, scrollEl } = mountChat();
    const thread = { id: "t1" } as any;
    chat.setThread(thread, makeEntries(100), false, null, null);
    const button = container.childNodes.find((e: any) => e.className.includes("bp-to-latest-bar")).childNodes[0];
    scrollEl.scrollTop = 1100;
    scrollEl.dispatchEvent({ type: "scroll" });
    chat.setThread(thread, [...makeEntries(15, "history"), ...makeEntries(103)], false, null, null);
    expect(button.getAttribute("aria-label")).toContain("3");
    expect(scrollEl.scrollTop).toBe(1100);
    expect(button.classList.contains("bp-unread")).toBe(true);
    scrollEl.scrollTop = scrollEl.scrollHeight - scrollEl.clientHeight;
    scrollEl.dispatchEvent({ type: "scroll" });
    expect(button.classList.contains("bp-unread")).toBe(false);
    scrollEl.scrollTop = 1100;
    scrollEl.dispatchEvent({ type: "scroll" });
    chat.setThread({ id: "t2" } as any, makeEntries(100, "new"), false, null, null);
    expect(button.classList.contains("bp-hidden")).toBe(true);
    expect(scrollEl.scrollTop).toBe(scrollEl.scrollHeight);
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

    expect(latestBtn.classList.contains("bp-unread")).toBe(false);
    // A completed reply while scrolled up leaves the viewport in place.
    chat.upsertEntry({ id: "a1", kind: "assistant", text: "Complete reply", at: 1700009001000 });
    expect(scrollEl.scrollTop).toBe(4000);
    expect(latestBtn.classList.contains("bp-unread")).toBe(true);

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
    expect(latestBtn.classList.contains("bp-unread")).toBe(false);
  });

  function pinToEnd(el: HTMLElement) {
    // Model the browser's clamping, including writes after a change of height.
    let top = el.scrollHeight - el.clientHeight;
    Object.defineProperty(el, "scrollTop", {
      get: () => top,
      set: (y: number) => { top = Math.max(0, Math.min(y, el.scrollHeight - el.clientHeight)); },
    });
    el.dispatchEvent(new Event("scroll"));
  }

  test("one Latest click during momentum cancels scrolling and follows until new input", () => {
    for (const input of ["wheel", "touch"]) {
      const { chat, container, scrollEl } = mountChat();
      chat.setThread({ id: "t1" } as any, makeEntries(100), false, null, null);
      pinToEnd(scrollEl);
      const button = container.childNodes.find((e: any) => e.className.includes("bp-to-latest-bar")).childNodes[0];
      const bottom = () => scrollEl.scrollHeight - scrollEl.clientHeight;
      scrollEl.scrollTo = ({ top, behavior }: ScrollToOptions) => {
        expect(behavior).toBe("instant");
        scrollEl.scrollTop = top;
      };
      const tick = () => {
        if (input === "wheel") scrollEl.dispatchEvent({ type: "wheel", deltaY: -120 });
        scrollEl.scrollTop -= 200;
        scrollEl.dispatchEvent({ type: "scroll" });
      };
      tick();
      expect(button.classList.contains("bp-hidden")).toBe(false);
      const pointer = { isPrimary: true, button: 0, pointerId: 42 };
      button.setPointerCapture = (id: number) => expect(id).toBe(42);
      button.dispatchEvent({ type: "pointerdown", ...pointer });
      expect(scrollEl.scrollTop).toBe(bottom());
      expect(button.classList.contains("bp-hidden")).toBe(false);
      button.dispatchEvent({ type: "pointerup", ...pointer });
      // Chromium can suppress the click that stopped a fling.
      if (input === "wheel") button.dispatchEvent({ type: "click" });
      expect(button.classList.contains("bp-hidden")).toBe(true);
      tick();
      tick();
      expect(scrollEl.scrollTop).toBe(bottom());
      expect(button.classList.contains("bp-hidden")).toBe(true);
      Object.defineProperty(scrollEl, "scrollHeight", { value: scrollEl.scrollHeight + 200 });
      chat.upsertEntry({ id: "extra", kind: "assistant", text: "Reply", at: 1 });
      expect(scrollEl.scrollTop).toBe(bottom());
      scrollEl.dispatchEvent({ type: "pointerdown" });
      tick();
      expect(scrollEl.scrollTop).toBe(bottom() - 200);
      expect(button.classList.contains("bp-hidden")).toBe(false);
    }
  });

  test("a refresh that changes row heights keeps a pinned thread at the end", () => {
    const { chat, scrollEl } = mountChat();
    chat.setThread({ id: "t1" } as any, makeEntries(30), false, null, null);
    pinToEnd(scrollEl);
    Object.defineProperty(scrollEl, "scrollHeight", { value: 4600 });
    chat.refreshLocale();
    expect(scrollEl.scrollTop).toBe(scrollEl.scrollHeight - scrollEl.clientHeight);
  });

  test("a history page arriving after Latest follows the measured end", () => {
    const { chat, scrollEl } = mountChat();
    chat.setThread({ id: "t1" } as any, makeEntries(30), true, null, null);
    pinToEnd(scrollEl);
    chat.prependEntries(makeEntries(80, "older"), false);
    expect(scrollEl.scrollTop).toBe(scrollEl.scrollHeight - scrollEl.clientHeight);
  });

  test("a focused plan editor does not lose Latest on prepend", () => {
    const { chat, listEl, scrollEl } = mountChat();
    chat.setThread({ id: "t1" } as any, makeEntries(30), true, null, null);
    pinToEnd(scrollEl);
    const input = document.createElement("textarea");
    input.className = "bp-plan-revise-input";
    listEl.lastElementChild.appendChild(input);
    const previous = globalThis.HTMLTextAreaElement;
    try {
      (globalThis as any).HTMLTextAreaElement = input.constructor;
      (document as any).activeElement = input;
      (chat as any).planRevisingId = "draft";
      chat.prependEntries(makeEntries(80, "older"), false);
      expect(scrollEl.scrollTop).toBe(scrollEl.scrollHeight - scrollEl.clientHeight);
    } finally {
      (document as any).activeElement = null;
      globalThis.HTMLTextAreaElement = previous;
    }
  });

  test("showing a browser button above the viewport keeps the visible message anchored", () => {
    const { chat, listEl, scrollEl } = mountChat();
    chat.setThread({ id: "t1" } as any, makeEntries(30), false, null, null);
    scrollEl.scrollTop = 500;
    scrollEl.dispatchEvent({ type: "scroll" });
    scrollEl.getBoundingClientRect = () => ({ top: 0, bottom: 800, height: 800 });
    for (const el of listEl.children) {
      const id = el.getAttribute("data-entry-id");
      if (!id) continue;
      el.getBoundingClientRect = () => {
        const top = Number(id.slice(2)) * 100 - scrollEl.scrollTop + (listEl.classList.contains("bp-browser-offered") ? 32 : 0);
        return { top, bottom: top + 100, height: 100 };
      };
    }
    chat.setBrowserOffered(true);
    expect(scrollEl.scrollTop).toBe(532);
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
});
