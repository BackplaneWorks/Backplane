import { sidebarDesign, designFiles } from "../src/sidebar-design";
import { describe, expect, mock, test } from "bun:test";
import { installFakeDom } from "./md-swarm.test";

mock.module("virtual:i18n", () => ({ CATALOGS: { en: {} } }));

// Substitute only the lazy editor UI. Its real loader still issues the scene request.
const { KicadWebEditor } = await import("../src/viewers/kicad-editor");
mock.module("/assets/kicad-editor.js", () => ({
  KicadWebEditor: class {
    root = document.createElement("div");
    loadSeq = 0;
    constructor(readonly cb: unknown) {}
    loadScene() { return KicadWebEditor.prototype.loadScene.call(this as any); }
    destroy() { this.root.remove(); }
    setStatus() {}
    renderAll() {}
    renderPanel() {}
    renderTopBar() {}
  },
}));
const { mountViewerPane } = await import("../src/viewers/viewer-pane");

function setupViewerDom(): () => void {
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
    if (tag.toLowerCase() === "canvas") {
      el.width = 800;
      el.height = 600;
      el.getContext = () => ({
        save() {}, restore() {}, scale() {}, translate() {}, clearRect() {}, fillRect() {},
        beginPath() {}, moveTo() {}, lineTo() {}, stroke() {}, fill() {}, arc() {}, rect() {},
        closePath() {}, clip() {}, setLineDash() {}, fillText() {}, measureText: () => ({ width: 10 }),
        setTransform() {}, createLinearGradient: () => ({ addColorStop() {} }),
      });
    }
    return el;
  };
  if (!(document as any).documentElement) {
    (document as any).documentElement = (document as any).createElement("html");
  }
  if (!(document as any).addEventListener) (document as any).addEventListener = () => {};
  if (!(document as any).removeEventListener) (document as any).removeEventListener = () => {};
  if (!(window as any).addEventListener) (window as any).addEventListener = () => {};
  if (!(window as any).removeEventListener) (window as any).removeEventListener = () => {};
  if (!(window as any).matchMedia) (window as any).matchMedia = () => ({ matches: false, addEventListener() {}, removeEventListener() {} });
  (globalThis as any).ResizeObserver = class { observe() {} disconnect() {} };
  (globalThis as any).MutationObserver = class { observe() {} disconnect() {} };
  (globalThis as any).requestAnimationFrame = (fn: () => void) => { fn(); return 1; };
  (globalThis as any).cancelAnimationFrame = () => {};
  if (!(globalThis as any).localStorage) {
    (globalThis as any).localStorage = { getItem: () => null, setItem: () => {}, removeItem: () => {} };
  }
  return () => {
    for (const [k, v] of Object.entries(prev)) {
      if (v === undefined) delete (globalThis as any)[k];
      else (globalThis as any)[k] = v;
    }
  };
}

describe("viewer-pane board-together", () => {
  test("board and schematic ask for viewer.files and viewer.watch together, draw a plot before viewer.files arrives, and survive viewer.files failure or thread switch", async () => {
    const restore = setupViewerDom();
    try {
    const host = document.createElement("div");

    const calls: Array<{ m: string; p: Record<string, unknown>; resolve: (v: unknown) => void; reject: (e: Error) => void }> = [];
    let onFrameCb: ((f: Record<string, unknown>) => void) | null = null;
    const api: any = {
      hub: {
        rpc: (m: string, p: Record<string, unknown> = {}) =>
          new Promise((resolve, reject) => { calls.push({ m, p, resolve, reject }); }),
        onFrame: (fn: (f: Record<string, unknown>) => void) => { onFrameCb = fn; return () => {}; },
        onBinary: () => () => {},
        onState: () => () => {},
        hasFeature: () => false,
        getState: () => "connected",
      },
      onClose: () => {},
      onPageChange: () => {},
    };

    const pane = mountViewerPane(host, api);

    // 1. Open board: BOTH viewer.files AND viewer.watch must be sent before viewer.files resolves!
    pane.open("board", "t1");
    const sent = calls.map((c) => c.m);
    expect(sent).toContain("viewer.files");
    expect(sent).toContain("viewer.watch");

    const vfCall = calls.find((c) => c.m === "viewer.files")!;
    const vwCall = calls.find((c) => c.m === "viewer.watch")!;
    expect(vwCall.p.kind).toBe("board");

    // 2. viewer.watch answers first + plot frame status arrives BEFORE viewer.files resolves -> handled immediately
    vwCall.resolve({ keys: ["plot:t1:board"] });
    await Promise.resolve();
    onFrameCb?.({
      t: "plot",
      key: "plot:t1:board",
      none: "Board empty",
      retryable: false,
    });
    const overlay = host.querySelector(".bp-v-overlay") as any;
    expect(overlay?.className).toContain("is-empty");
    expect(overlay?.textContent).toContain("Board empty");

    // 3. viewer.files fails later -> plot state stays intact (no error overlay)
    vfCall.reject(new Error("files unavailable"));
    await Promise.resolve();
    await Promise.resolve();
    expect(overlay?.className).toContain("is-empty");
    expect(overlay?.className).not.toContain("is-error");

    // 4. Open schematic on t2, then switch to t3 before t2's viewer.files answers -> late t2 answer is ignored
    calls.length = 0;
    pane.open("schematic", "t2");
    const t2Files = calls.find((c) => c.m === "viewer.files" && c.p.thread === "t2")!;
    const t2Watch = calls.find((c) => c.m === "viewer.watch" && c.p.thread === "t2")!;
    expect(t2Files).toBeDefined();
    expect(t2Watch).toBeDefined();

    pane.open("board", "t3");
    t2Files.resolve({ root: "/old/t2", sch: "old-t2.kicad_sch", pcb: "old-t2.kicad_pcb" });
    await Promise.resolve();
    await Promise.resolve();
    expect(host.textContent).not.toContain("old-t2.kicad_pcb");
    expect(host.textContent).not.toContain("old-t2.kicad_sch");

    pane.close();
    } finally { restore(); }
  });

  test("gerbers still waits for viewer.files before calling viewer.watch", async () => {
    const restore = setupViewerDom();
    try {
    const host = document.createElement("div");
    const calls: Array<{ m: string; p: Record<string, unknown>; resolve: (v: unknown) => void }> = [];
    const api: any = {
      hub: {
        rpc: (m: string, p: Record<string, unknown> = {}) =>
          new Promise((resolve) => { calls.push({ m, p, resolve }); }),
        onFrame: () => () => {},
        onBinary: () => () => {},
        onState: () => () => {},
        hasFeature: () => false,
        getState: () => "connected",
      },
      onClose: () => {},
      onPageChange: () => {},
    };

    const pane = mountViewerPane(host, api);
    pane.open("gerbers", "t1");
    expect(calls.map((c) => c.m)).toContain("viewer.files");
    expect(calls.map((c) => c.m)).not.toContain("viewer.watch");

    calls.find((c) => c.m === "viewer.files")!.resolve({ root: "/proj", hasGerbers: true });
    await Promise.resolve();
    await Promise.resolve();
    expect(calls.map((c) => c.m)).toContain("viewer.watch");
    pane.close();
    } finally { restore(); }
  });
});



describe("sidebar design shortcuts", () => {
  async function exercise(run: (f: ReturnType<typeof fixture>) => Promise<void>) {
    const restore = setupViewerDom();
    const f = fixture();
    try { await run(f); } finally { f.close(); restore(); }
  }

  function fixture() {
    const host = document.createElement("div");
    host.classList.add("bp-hidden");
    let thread = "first", generation = 0, rail = "";
    const calls: string[] = [];
    let pane: ReturnType<typeof mountViewerPane> | undefined;
    const state = { detached: false, wait: Promise.resolve(), creating: Promise.resolve() };
    const click = sidebarDesign({
      current: () => thread,
      generation: () => generation,
      visible: (id, kind) => id === thread && rail === kind && (state.detached || !host.classList.contains("bp-hidden")),
      focus: () => {},
      select: async (id, show) => {
        generation++;
        thread = id;
        const files = designFiles(async () => {
          calls.push("viewer.files");
          return { root: "/demo", pcb: "a.kicad_pcb", sch: "a.kicad_sch" };
        });
        show(files);
        await files(); // The management strip needs the same paths.
        await state.wait;
      },
      create: async (project, select) => { await state.creating; await select("new-" + project); },
      open: (kind, id, files) => {
        rail = kind;
        if (!state.detached) host.classList.remove("bp-hidden");
        pane ??= mountViewerPane(host, {
          hub: {
            rpc: (m: string) => {
              calls.push(m);
              if (m === "viewer.files") return Promise.resolve({ root: "/demo", pcb: "a.kicad_pcb", sch: "a.kicad_sch" });
              return new Promise(() => {});
            },
            onFrame: () => () => {}, onBinary: () => () => {}, onState: () => () => {},
            hasFeature: () => false, getState: () => "connected",
          },
          onClose() {}, onPageChange() {},
        } as any);
        pane.open(kind, id, { files });
      },
    });
    return {
      state, click, calls, hide: () => host.classList.add("bp-hidden"), close: () => pane?.close(),
      async check(id: string, kind: string, count = 1) {
        await Bun.sleep(0);
        expect(thread).toBe(id);
        expect(rail).toBe(kind);
        expect(host.classList.contains("bp-hidden")).toBe(state.detached);
        expect(!!host.querySelector(".bp-v-overlay")).toBe(true);
        for (const method of ["viewer.files", "viewer.watch", "kicad.blood.scene"]) {
          expect(calls.filter(m => m === method).length, method).toBe(count);
        }
      },
    };
  }

  for (const kind of ["board", "schematic"] as const) {
    test(kind + " mounts a new pane", () => exercise(async f => {
      await f.click("p", "first", kind);
      await f.check("first", kind);
    }));
    test(kind + " creates a thread", () => exercise(async f => {
      await f.click("p", undefined, kind);
      await f.check("new-p", kind);
    }));
    for (const mode of ["hidden", "other tab", "same tab restored", "pop-out", "already shown"]) {
      test(kind + " from " + mode, () => exercise(async f => {
        await f.click("a", "first", mode === "other tab" ? (kind === "board" ? "schematic" : "board") : kind);
        await Bun.sleep(0);
        f.calls.length = 0;
        if (mode === "hidden") f.hide();
        if (mode === "pop-out") { f.hide(); f.state.detached = true; }
        const id = mode === "already shown" ? "first" : "second";
        await f.click("b", id, kind);
        await f.check(id, kind, id === "first" ? 0 : 1);
      }));
    }
  }
  for (const late of ["thread", "creation"]) {
    test("late " + late + " cannot move the rail", () => exercise(async f => {
      const gate = Promise.withResolvers<void>();
      if (late === "thread") f.state.wait = gate.promise;
      else f.state.creating = gate.promise;
      const old = f.click("p", late === "thread" ? "slow" : undefined, "board");
      await Bun.sleep(0);
      f.state.wait = Promise.resolve();
      f.calls.length = 0;
      await f.click("q", "latest", "schematic");
      gate.resolve();
      await old;
      await f.check("latest", "schematic");
    }));
  }
});
