import { describe, expect, mock, test } from "bun:test";

mock.module("virtual:i18n", () => ({ CATALOGS: { en: {} } }));

const { mountFilesExplorer } = await import("../src/viewers/files-explorer");

function makeFakeDom() {
  class FakeEl {
    tagName: string;
    className = "";
    textContent = "";
    value = "";
    hidden = false;
    disabled = false;
    title = "";
    tabIndex = 0;
    attrs: Record<string, string> = {};
    style: Record<string, string> = {};
    dataset: Record<string, string> = {};
    children: FakeEl[] = [];
    parentNode: FakeEl | null = null;
    listeners = new Map<string, Array<(e?: any) => void>>();
    onkeydown: ((e: any) => void) | null = null;
    focused = false;
    classList = {
      toggle: (_c: string, _on?: boolean) => {},
      add: (_c: string) => {},
      remove: (_c: string) => {},
      contains: (_c: string) => false,
    };
    constructor(tag: string) { this.tagName = tag.toUpperCase(); }
    setAttribute(k: string, v: string) { this.attrs[k] = v; }
    getAttribute(k: string) { return this.attrs[k] ?? null; }
    append(...nodes: any[]) {
      for (const n of nodes) {
        if (!n) continue;
        if (typeof n === "string") this.textContent += n;
        else { n.parentNode = this; this.children.push(n); }
      }
    }
    appendChild(n: any) { this.append(n); return n; }
    replaceChildren(...nodes: any[]) { this.children = []; this.textContent = ""; this.append(...nodes); }
    remove() {
      if (this.parentNode) {
        this.parentNode.children = this.parentNode.children.filter((c) => c !== this);
        this.parentNode = null;
      }
    }
    addEventListener(type: string, fn: (e?: any) => void) {
      let arr = this.listeners.get(type);
      if (!arr) { arr = []; this.listeners.set(type, arr); }
      arr.push(fn);
    }
    removeEventListener(type: string, fn: (e?: any) => void) {
      const arr = this.listeners.get(type);
      if (arr) this.listeners.set(type, arr.filter((f) => f !== fn));
    }
    click() {
      for (const fn of this.listeners.get("click") ?? []) fn({ stopPropagation() {}, preventDefault() {}, target: this });
    }
    dispatchEvent(ev: any) {
      for (const fn of this.listeners.get(ev.type) ?? []) fn(ev);
    }
    focus() { this.focused = true; }
    select() {}
    scrollIntoView() {}
    closest() { return null; }
    getBoundingClientRect() { return { left: 0, top: 0, right: 100, bottom: 20, width: 100, height: 20 }; }
    querySelector() { return null; }
    querySelectorAll(sel: string): FakeEl[] {
      const out: FakeEl[] = [];
      const walk = (n: FakeEl) => {
        for (const c of n.children) {
          if (sel.startsWith(".") && c.className.split(/\s+/).includes(sel.slice(1))) out.push(c);
          else if (c.tagName.toLowerCase() === sel.toLowerCase()) out.push(c);
          walk(c);
        }
      };
      walk(this);
      return out;
    }
  }
  const doc = {
    hidden: false,
    body: new FakeEl("body"),
    createElement: (tag: string) => new FakeEl(tag),
    createDocumentFragment: () => new FakeEl("fragment"),
    addEventListener: () => {},
    removeEventListener: () => {},
  };
  return { FakeEl, doc };
}

const flush = () => new Promise((r) => setTimeout(r, 10));

describe("files-explorer: file operations after unmount (thread switch)", () => {
  function setup(find?: (q?: string) => Promise<unknown>) {
    const dom = makeFakeDom();
    const saved = {
      document: (globalThis as any).document,
      window: (globalThis as any).window,
      localStorage: (globalThis as any).localStorage,
      Element: (globalThis as any).Element,
      CSS: (globalThis as any).CSS,
    };
    (globalThis as any).document = dom.doc;
    (globalThis as any).Element = dom.FakeEl;
    (globalThis as any).CSS = { escape: (s: string) => s };
    (globalThis as any).localStorage = { getItem: () => null, setItem: () => {}, removeItem: () => {} };
    (globalThis as any).window = {
      setInterval: () => 1,
      clearInterval: () => {},
      setTimeout: globalThis.setTimeout.bind(globalThis),
      clearTimeout: globalThis.clearTimeout.bind(globalThis),
      addEventListener: () => {},
      removeEventListener: () => {},
      innerWidth: 1200,
      innerHeight: 800,
    };

    const rpcs: Array<{ m: string; p: any }> = [];
    const errors: string[] = [];
    let pendingTrash: { resolve: (v: any) => void; reject: (e: Error) => void } | null = null;

    const hub: any = {
      rpc: async (m: string, p: any) => {
        rpcs.push({ m, p });
        if (m === "files.find" && find) return find(p.q);
        if (m === "files.entries") return { entries: [{ name: "board.kicad_pcb", dir: false, size: 100 }] };
        if (m === "files.git") return { badges: {}, branch: "main" };
        if (m === "files.act" && p.op === "trash") {
          return await new Promise((resolve, reject) => { pendingTrash = { resolve, reject }; });
        }
        return {};
      },
    };

    const stage = dom.doc.createElement("div");
    const pane = mountFilesExplorer(
      stage as any,
      { hub, onError: (msg: string) => errors.push(msg) } as any,
      "t1",
      () => {},
    );

    const cleanup = () => {
      pane.destroy();
      Object.assign(globalThis, saved);
    };
    return { stage, pane, rpcs, errors, getPendingTrash: () => pendingTrash, cleanup };
  }

  function textOf(n: any): string {
    return (n.textContent || "") + (n.children ?? []).map(textOf).join("");
  }

  function triggerTrash(stage: any) {
    // Open context menu on first tree row, click "Move to Trash", then confirm
    const row = stage.querySelectorAll(".bp-fx-row")[0];
    expect(row).toBeDefined();
    row.dispatchEvent({ type: "contextmenu", preventDefault() {}, clientX: 10, clientY: 10 });
    const menuBtns = stage.querySelectorAll("button").filter((b: any) => b.getAttribute("role") === "menuitem" && textOf(b).includes("Trash"));
    expect(menuBtns.length).toBeGreaterThan(0);
    menuBtns[0].click();
    const confirmBtns = stage.querySelectorAll("button").filter((b: any) => b.getAttribute("role") !== "menuitem" && textOf(b).includes("Move to Trash"));
    expect(confirmBtns.length).toBeGreaterThan(0);
    confirmBtns[0].click();
  }

  test("typing during a slow project listing shares it and searches only the latest text", async () => {
    let finish!: (v: unknown) => void;
    const list = new Promise(resolve => { finish = resolve; });
    const env = setup(q => q ? Promise.resolve({ files: [], q }) : list);
    try {
      await flush();
      const input = env.stage.querySelectorAll(".bp-fx-filter")[0];
      const callbacks: (() => Promise<void>)[] = [];
      (window as any).setTimeout = (cb: () => Promise<void>) => callbacks.push(cb);
      const type = (text: string) => {
        input.value = text;
        input.listeners.get("input")![0]();
        return callbacks.pop()!();
      };
      const a = type("f4"), b = type("f49"), c = type("f499");
      finish({ files: [], more: true });
      await Promise.all([a, b, c]);
      expect(env.rpcs.filter(r => r.m === "files.find").map(r => r.p.q)).toEqual([undefined, "f499"]);
    } finally { env.cleanup(); }
  });

  test("unmounting while trash is in flight skips stale follow-up RPCs on resolve", async () => {
    const env = setup();
    try {
      await flush();
      triggerTrash(env.stage);
      await flush();
      expect(env.getPendingTrash()).not.toBeNull();

      const countBeforeDestroy = env.rpcs.length;
      env.pane.destroy();

      env.getPendingTrash()!.resolve({});
      await flush();

      // After destroy, no follow-up files.entries / files.git RPCs should be sent for the left thread
      expect(env.rpcs.length).toBe(countBeforeDestroy);
    } finally {
      env.cleanup();
    }
  });

  test("unmounting while trash is in flight still surfaces hub refusal via api.onError with filename", async () => {
    const env = setup();
    try {
      await flush();
      triggerTrash(env.stage);
      await flush();
      expect(env.getPendingTrash()).not.toBeNull();

      env.pane.destroy();

      env.getPendingTrash()!.reject(new Error("Permission denied"));
      await flush();

      expect(env.errors.length).toBe(1);
      expect(env.errors[0]).toContain("board.kicad_pcb");
      expect(env.errors[0]).toContain("Permission denied");
    } finally {
      env.cleanup();
    }
  });
});
