import { describe, expect, mock, test } from "bun:test";
import { installFakeDom } from "./md-swarm.test";

mock.module("virtual:i18n", () => ({ CATALOGS: { en: {} } }));

const { MachineSetup } = await import("../src/machine-setup");

describe("MachineSetup hidden-tab polling pause", () => {
  test("pauses machine.setup.page polling while document.hidden is true, resumes on visible, and cleans up on dispose", async () => {
    installFakeDom();
    const origCreate = document.createElement.bind(document);
    (document as any).createElement = (tag: string) => {
      const el: any = origCreate(tag);
      if (!el.dataset) el.dataset = {};
      if (!el.children) Object.defineProperty(el, "children", { get: () => el.childNodes });
      return el;
    };
    let hidden = false;
    Object.defineProperty(document, "hidden", { configurable: true, get: () => hidden });
    const visListeners = new Set<() => void>();
    const origAddDoc = document.addEventListener?.bind(document);
    const origRemDoc = document.removeEventListener?.bind(document);
    (document as any).addEventListener = (t: string, fn: any) => {
      if (t === "visibilitychange") visListeners.add(fn);
      else origAddDoc?.(t, fn);
    };
    (document as any).removeEventListener = (t: string, fn: any) => {
      if (t === "visibilitychange") visListeners.delete(fn);
      else origRemDoc?.(t, fn);
    };

    const timers = new Map<number, () => void>();
    let nextId = 1;
    const origWinSetTimeout = (window as any).setTimeout;
    const origClearTimeout = globalThis.clearTimeout;
    (window as any).setTimeout = (fn: () => void) => {
      const id = nextId++;
      timers.set(id, fn);
      return id;
    };
    (globalThis as any).clearTimeout = (id: any) => {
      if (timers.delete(id)) return;
      origClearTimeout(id);
    };

    try {
      let pageCalls = 0;
      const setup = new MachineSetup({
        allowed: () => true,
        page: async () => {
          pageCalls++;
          return { rows: [{ label: "My Machine", machine: "m1" }], busy: true };
        },
        act: async () => ({ destination: "m1" }),
        terminal: () => {},
      });

      await new Promise((r) => setTimeout(r, 10));
      expect(pageCalls).toBe(1);
      expect(timers.size).toBe(1);
      expect(visListeners.size).toBe(1);

      // Hide tab -> timer must be cleared immediately
      hidden = true;
      for (const fn of [...visListeners]) fn();
      expect(timers.size).toBe(0);

      // Show tab -> refreshes once immediately and schedules a single timer
      hidden = false;
      for (const fn of [...visListeners]) fn();
      await new Promise((r) => setTimeout(r, 10));
      expect(pageCalls).toBe(2);
      expect(timers.size).toBe(1);

      // Dispose -> clears timer and removes visibilitychange listener
      setup.dispose();
      expect(timers.size).toBe(0);
      expect(visListeners.size).toBe(0);
    } finally {
      (window as any).setTimeout = origWinSetTimeout;
      (globalThis as any).clearTimeout = origClearTimeout;
    }
  });
});
