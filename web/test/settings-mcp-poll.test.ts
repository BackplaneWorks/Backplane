import { describe, expect, mock, test } from "bun:test";
import { installFakeDom } from "./md-swarm.test";

mock.module("virtual:i18n", () => ({ CATALOGS: { en: {} } }));
mock.module("virtual:provider-marks", () => ({ PROVIDER_MARKS: {} }));

const { SettingsModal } = await import("../src/settings");

describe("SettingsModal MCP busy polling", () => {
  test("skips renderPane when MCP reply is unchanged, pauses when hidden, and cleans up on close", async () => {
    installFakeDom();
    const origCreate = document.createElement.bind(document);
    (document as any).createElement = (tag: string) => {
      const el: any = origCreate(tag);
      if (!el.removeAttribute) el.removeAttribute = (k: string) => { if (el.attrs) delete el.attrs[k]; };
      if (!el.focus) el.focus = () => {};
      if (!el.select) el.select = () => {};
      if (!el.scrollIntoView) el.scrollIntoView = () => {};
      return el;
    };
    if (!(document as any).createElementNS) {
      (document as any).createElementNS = (_ns: string, tag: string) => document.createElement(tag);
    }
    if (!(globalThis as any).HTMLInputElement) (globalThis as any).HTMLInputElement = class {};
    if (!(document as any).createDocumentFragment) {
      (document as any).createDocumentFragment = () => document.createElement("div");
    }
    let hidden = false;
    Object.defineProperty(document, "hidden", {
      configurable: true,
      get: () => hidden,
    });

    const visListeners = new Set<() => void>();
    const origAddDoc = document.addEventListener?.bind(document);
    const origRemDoc = document.removeEventListener?.bind(document);
    (document as any).addEventListener = (type: string, fn: any) => {
      if (type === "visibilitychange") visListeners.add(fn);
      else origAddDoc?.(type, fn);
    };
    (document as any).removeEventListener = (type: string, fn: any) => {
      if (type === "visibilitychange") visListeners.delete(fn);
      else origRemDoc?.(type, fn);
    };

    if (!(window as any).addEventListener) (window as any).addEventListener = () => {};
    if (!(window as any).removeEventListener) (window as any).removeEventListener = () => {};
    if (!(window as any).setTimeout) (window as any).setTimeout = setTimeout;
    if (!(window as any).clearTimeout) (window as any).clearTimeout = clearTimeout;
    const intervals = new Map<number, () => void>();
    let nextId = 1;
    const origSetInterval = (window as any).setInterval;
    const origClearInterval = (window as any).clearInterval;
    (window as any).setInterval = (fn: () => void) => {
      const id = nextId++;
      intervals.set(id, fn);
      return id;
    };
    (window as any).clearInterval = (id: number) => {
      intervals.delete(id);
    };

    try {
      const root = document.createElement("div");
      let mcpCalls = 0;
      let busy = true;
      const modal = new SettingsModal(root, {
        onOpenChange: () => {},
        onGetSettings: async () => ({}),
        onSetSettings: async () => ({}),
        hasMcp: () => true,
        onMcpPage: async () => {
          mcpCalls++;
          return {
            rows: [
              {
                id: "srv-1",
                kind: "row",
                title: "pcbparts",
                pill: { label: busy ? "Connecting" : "Ready", tone: busy ? "busy" : "ok" },
              },
            ],
            ui: {},
          };
        },
      } as any);

      let renderCount = 0;
      const origRenderPane = (modal as any).renderPane.bind(modal);
      (modal as any).renderPane = () => {
        renderCount++;
        return origRenderPane();
      };

      await modal.open("agents");
      await new Promise((r) => setTimeout(r, 10));
      expect(mcpCalls).toBe(1);
      expect(intervals.size).toBe(1);
      expect(visListeners.size).toBe(1);
      const rendersAfterLoad = renderCount;

      // Poll tick with identical payload -> must NOT re-render the Agents pane
      const tick = [...intervals.values()][0];
      tick();
      await new Promise((r) => setTimeout(r, 10));
      expect(mcpCalls).toBe(2);
      expect(renderCount).toBe(rendersAfterLoad);

      // Hide tab -> interval cleared immediately
      hidden = true;
      for (const fn of [...visListeners]) fn();
      expect(intervals.size).toBe(0);

      // Show tab -> refreshes once and restarts single interval
      hidden = false;
      for (const fn of [...visListeners]) fn();
      await new Promise((r) => setTimeout(r, 10));
      expect(mcpCalls).toBe(3);
      expect(intervals.size).toBe(1);
      expect(renderCount).toBe(rendersAfterLoad);

      // Payload changes (busy -> ok) -> re-renders pane and stops poll + listener
      busy = false;
      const tick2 = [...intervals.values()][0];
      tick2();
      await new Promise((r) => setTimeout(r, 10));
      expect(mcpCalls).toBe(4);
      expect(renderCount).toBe(rendersAfterLoad + 1);
      expect(intervals.size).toBe(0);
      expect(visListeners.size).toBe(0);

      // Re-enter busy and close modal -> stops poll and listener immediately
      busy = true;
      await (modal as any).loadMcp();
      expect(intervals.size).toBe(1);
      expect(visListeners.size).toBe(1);
      modal.close();
      expect(intervals.size).toBe(0);
      expect(visListeners.size).toBe(0);
    } finally {
      (window as any).setInterval = origSetInterval;
      (window as any).clearInterval = origClearInterval;
    }
  });
});
