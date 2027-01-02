import { describe, expect, mock, test } from "bun:test";
import { installFakeDom } from "./md-swarm.test";

mock.module("virtual:i18n", () => ({ CATALOGS: { en: {} } }));

const { mountViewerPane } = await import("../src/viewers/viewer-pane");

function setupDom(): () => void {
  const prev = {
    document: (globalThis as any).document,
    window: (globalThis as any).window,
    ResizeObserver: (globalThis as any).ResizeObserver,
    MutationObserver: (globalThis as any).MutationObserver,
    requestAnimationFrame: (globalThis as any).requestAnimationFrame,
    cancelAnimationFrame: (globalThis as any).cancelAnimationFrame,
    localStorage: (globalThis as any).localStorage,
  };
  installFakeDom();
  const origCreate = document.createElement.bind(document);
  (document as any).createElement = (tag: string) => {
    const el: any = origCreate(tag);
    el.getBoundingClientRect = () => ({ width: 800, height: 600, top: 0, left: 0, right: 800, bottom: 600 });
    el.clientWidth = 800;
    el.clientHeight = 600;
    Object.defineProperty(el, "parentElement", { get: () => el.parentNode ?? null, configurable: true });
    if (!el.removeAttribute) el.removeAttribute = (k: string) => { if (el.attrs) delete el.attrs[k]; };
    el.setPointerCapture = () => {};
    el.releasePointerCapture = () => {};
    el.before = () => {};
    if (!el.removeEventListener) el.removeEventListener = () => {};
    el.focus = () => {};
    return el;
  };
  if (!(document as any).documentElement) {
    (document as any).documentElement = document.createElement("html");
  }
  (document as any).addEventListener = () => {};
  (document as any).removeEventListener = () => {};
  (globalThis as any).window = (globalThis as any).window || {};
  (globalThis as any).window.addEventListener = () => {};
  (globalThis as any).window.removeEventListener = () => {};
  (globalThis as any).ResizeObserver = class { observe() {} disconnect() {} };
  (globalThis as any).MutationObserver = class { observe() {} disconnect() {} };
  (globalThis as any).requestAnimationFrame = () => 1;
  (globalThis as any).cancelAnimationFrame = () => {};
  (globalThis as any).localStorage = { getItem: () => null, setItem: () => {}, removeItem: () => {} };
  return () => {
    for (const [k, v] of Object.entries(prev)) {
      if (v === undefined) delete (globalThis as any)[k];
      else (globalThis as any)[k] = v;
    }
  };
}

class FakeSolid3DViewer {
  constructor(_container: HTMLElement, _opts: unknown) {}
  setTheme() {}
  setPreset() {}
  keptToken() { return ""; }
  destroy() {}
}

describe("3D viewer starts solid3d.js before viewer.files", () => {
  test("solid3d.js load starts immediately alongside viewer.files and before viewer.files resolves", async () => {
    const restore = setupDom();
    try {
      const events: string[] = [];
      let resolveFiles!: (v: unknown) => void;
      let resolveSolid!: (v: { Solid3DViewer: typeof FakeSolid3DViewer }) => void;
      let watchCalled = false;

      const api: any = {
        hub: {
          hasFeature: () => false,
          onFrame: () => () => {},
          onBinary: () => () => {},
          onState: () => () => {},
          getState: () => "connected",
          rpc: (m: string) => {
            events.push(`rpc:${m}`);
            if (m === "viewer.files") return new Promise((r) => { resolveFiles = r; });
            if (m === "viewer.watch") { watchCalled = true; return Promise.resolve({ keys: ["3d:1"] }); }
            return Promise.resolve({});
          },
        },
        closeViewer: () => {},
        setRailHas: () => {},
      };

      const loadSolid = () => {
        events.push("loadSolid");
        return new Promise<{ Solid3DViewer: typeof FakeSolid3DViewer }>((r) => { resolveSolid = r; });
      };

      const container = document.createElement("div");
      const pane = mountViewerPane(container, api, loadSolid as any);
      pane.open("3d", "t1");

      // Both loadSolid and viewer.files must have started BEFORE viewer.files resolves
      expect(events).toEqual(["loadSolid", "rpc:viewer.files"]);
      expect(watchCalled).toBe(false);

      resolveSolid({ Solid3DViewer: FakeSolid3DViewer });
      resolveFiles({ root: "/proj", pcb: "board.kicad_pcb", sexcrandr: false });
      await new Promise((r) => setTimeout(r, 10));

      expect(watchCalled).toBe(true);
      pane.close();
    } finally {
      restore();
    }
  });

  test("a failed solid3d.js load shows the error overlay and retries on the next open", async () => {
    const restore = setupDom();
    try {
      let solidCalls = 0;
      const api: any = {
        hub: {
          hasFeature: () => false,
          onFrame: () => () => {},
          onBinary: () => () => {},
          onState: () => () => {},
          getState: () => "connected",
          rpc: async (m: string) => {
            if (m === "viewer.files") return { root: "/proj", pcb: "board.kicad_pcb", sexcrandr: false };
            if (m === "viewer.watch") return { keys: ["3d:1"] };
            return {};
          },
        },
        closeViewer: () => {},
        setRailHas: () => {},
      };

      const loadSolid = async () => {
        solidCalls++;
        if (solidCalls === 1) throw new Error("solid chunk failed");
        return { Solid3DViewer: FakeSolid3DViewer };
      };

      const container = document.createElement("div");
      const pane = mountViewerPane(container, api, loadSolid as any);
      pane.open("3d", "t1");
      await new Promise((r) => setTimeout(r, 10));
      expect(solidCalls).toBe(1);
      // Error overlay is shown
      const html = (container as any).innerHTML || (container as any).textContent || "";
      expect(html).toContain("solid chunk failed");

      // Next open retries and succeeds
      pane.open("3d", "t1");
      await new Promise((r) => setTimeout(r, 10));
      expect(solidCalls).toBe(2);
      pane.close();
    } finally {
      restore();
    }
  });
});

test("a warm SolidCraft frame gets each new path and read-only flag, even after a read-only import", async () => {
  const restore = setupDom();
  try {
    const frames: HTMLIFrameElement[] = [];
    const messages: unknown[] = [];
    const create = document.createElement.bind(document);
    (document as any).createElement = (tag: string) => {
      const el: any = create(tag);
      if (tag === "iframe") {
        frames.push(el);
        el.contentWindow = { postMessage: (msg: unknown) => messages.push(msg) };
      }
      return el;
    };
    let notify!: (ev: unknown) => void;
    (window as any).addEventListener = (name: string, cb: typeof notify) => {
      if (name === "message") notify = cb;
    };
    const api: any = {
      hub: {
        hasFeature: () => false,
        onFrame: () => () => {}, onBinary: () => () => {}, onState: () => () => {},
        getState: () => "connected",
        rpc: async (method: string) => method === "solidcraft.web.status" ? { installed: true } : {},
      },
      closeViewer() {}, setRailHas() {},
    };
    const pane = mountViewerPane(document.createElement("div"), api);
    const open = async (path: string) => {
      pane.open("mech", "t1", { path });
      await new Promise((resolve) => setTimeout(resolve, 0));
    };
    const ready = () => notify({ origin: window.location.origin, source: frames.at(-1)!.contentWindow, data: { type: "bp:solidcraft:ready" } });
    await open("first.sc");
    await open("second.sc"); // Initial frame never reported ready.
    expect(frames).toHaveLength(2);
    ready();
    await open("other.step.gz");
    ready();
    await open("third.sc");
    expect(frames).toHaveLength(2);
    expect(messages).toEqual([
      { type: "bp:solidcraft:open", thread: "t1", path: "other.step.gz", readonly: true, links: [] },
      { type: "bp:solidcraft:open", thread: "t1", path: "third.sc", readonly: false, links: [] },
    ]);
    pane.close();
  } finally {
    restore();
  }
});
