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
    scrollTop = 0;
    attrs: Record<string, string> = {};
    style: Record<string, string> = {};
    dataset: Record<string, string> = {};
    children: FakeEl[] = [];
    parentNode: FakeEl | null = null;
    listeners = new Map<string, Array<(e?: any) => void>>();
    classList = {
      toggle: (_c: string, _on?: boolean) => {},
      add: (_c: string) => {},
      remove: (_c: string) => {},
      contains: (_c: string) => false,
    };
    constructor(tag: string) { this.tagName = tag.toUpperCase(); }
    setAttribute(k: string, v: string) { this.attrs[k] = v; }
    getAttribute(k: string) { return this.attrs[k] ?? null; }
    removeAttribute(k: string) { delete this.attrs[k]; }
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
      const list = this.listeners.get(type) ?? [];
      list.push(fn);
      this.listeners.set(type, list);
    }
    removeEventListener(type: string, fn: (e?: any) => void) {
      const list = this.listeners.get(type) ?? [];
      this.listeners.set(type, list.filter((f) => f !== fn));
    }
    dispatchEvent(e: any) {
      for (const fn of this.listeners.get(e.type) ?? []) fn(e);
      return true;
    }
    get lastChild() { return this.children[this.children.length - 1] ?? null; }
    get previousSibling() {
      if (!this.parentNode) return null;
      const i = this.parentNode.children.indexOf(this);
      return i > 0 ? this.parentNode.children[i - 1] : null;
    }
    focus() {}
    scrollIntoView() {}
    querySelector(_sel: string) { return null; }
    querySelectorAll(cls: string): FakeEl[] {
      const want = cls.startsWith(".") ? cls.slice(1) : "";
      const out: FakeEl[] = [];
      const walk = (n: FakeEl) => {
        if (want && n.className.split(/\s+/).includes(want)) out.push(n);
        for (const c of n.children) walk(c);
      };
      walk(this);
      return out;
    }
  }

  const prev = {
    document: (globalThis as any).document,
    window: (globalThis as any).window,
    localStorage: (globalThis as any).localStorage,
    fetch: (globalThis as any).fetch,
    CSS: (globalThis as any).CSS,
    ResizeObserver: (globalThis as any).ResizeObserver,
  };
  const doc = {
    createElement: (tag: string) => new FakeEl(tag),
    createDocumentFragment: () => new FakeEl("div"),
    createTextNode: (t: string) => t,
    addEventListener: () => {},
    removeEventListener: () => {},
    body: new FakeEl("body"),
  };
  const win = {
    document: doc,
    addEventListener: () => {},
    removeEventListener: () => {},
    setTimeout,
    clearTimeout,
    setInterval,
    clearInterval,
  };
  (globalThis as any).document = doc;
  (globalThis as any).window = win;
  (globalThis as any).CSS = { escape: (s: string) => s };
  (globalThis as any).ResizeObserver = class { observe() {} disconnect() {} };
  (globalThis as any).localStorage = { getItem: () => null, setItem: () => {}, removeItem: () => {} };
  (globalThis as any).fetch = () => Promise.resolve({ ok: true, status: 200, headers: new Headers(), arrayBuffer: async () => new ArrayBuffer(0) });

  return {
    root: new FakeEl("div") as unknown as HTMLElement,
    restore: () => {
      for (const [k, v] of Object.entries(prev)) {
        if (v === undefined) delete (globalThis as any)[k];
        else (globalThis as any)[k] = v;
      }
    },
  };
}

function clickRow(stage: any, path: string): void {
  const rows = stage.querySelectorAll(".bp-fx-row");
  const hit = rows.find((r: any) => r.dataset?.path === path);
  if (!hit) throw new Error(`Row ${path} not found`);
  hit.dispatchEvent({ type: "click", preventDefault() {}, stopPropagation() {} });
}

describe("files-explorer editor-together", () => {
  test("starts loading editor.js in parallel with files.load for code files, skips it for binary/markdown, and drops late answers on file switch", async () => {
    const { root: stage, restore } = makeFakeDom();
    try {
      const loadCalls: Array<{ path: string; resolve: (v: any) => void; reject: (e: Error) => void }> = [];
      let editorLoads = 0;
      let editorMounts: string[] = [];
      let resolveEditor!: (v: any) => void;
      let rejectEditor!: (e: Error) => void;

      const api: any = {
        hub: {
          rpc: (m: string, p: Record<string, unknown> = {}) => {
            if (m === "files.entries") {
              return Promise.resolve({
                entries: [
                  { name: "main.rs", dir: false, size: 12 },
                  { name: "other.rs", dir: false, size: 8 },
                  { name: "README.md", dir: false, size: 10 },
                  { name: "fw.bin", dir: false, size: 100 },
                ],
              });
            }
            if (m === "files.git") return Promise.resolve({ branch: "main", badges: {} });
            if (m === "files.load") {
              return new Promise((resolve, reject) => {
                loadCalls.push({ path: String(p.path), resolve, reject });
              });
            }
            return Promise.resolve({});
          },
          onFrame: () => () => {},
          onState: () => () => {},
          hasFeature: () => false,
          getState: () => "connected",
        },
        onPageChange: () => {},
      };

      const fakeEditorMod = {
        mountCodeEditor: (_host: HTMLElement, opts: { path: string; text: string }) => {
          editorMounts.push(`${opts.path}:${opts.text}`);
          return {
            text: () => opts.text,
            saved: () => {},
            diff: () => {},
            goto: () => {},
            setTheme: () => {},
            destroy: () => {},
          };
        },
      };

      const fx = mountFilesExplorer(stage, api, "t1", false, undefined, undefined, () => {
        editorLoads++;
        return new Promise((r, rej) => { resolveEditor = r; rejectEditor = rej; });
      });

      await new Promise((r) => setTimeout(r, 0));

      // 1. Open markdown file: editorLoader must NOT be called
      clickRow(stage, "README.md");
      expect(editorLoads).toBe(0);
      loadCalls.shift()!.resolve({ sha: "s0", text: "# hi", size: 4, binary: false, truncated: false });
      await Promise.resolve();
      await Promise.resolve();
      expect(editorLoads).toBe(0);

      // 2. Open known binary file: editorLoader must NOT be called
      clickRow(stage, "fw.bin");
      expect(editorLoads).toBe(0);

      // 3. Open code file: BOTH files.load AND editorLoader start BEFORE files.load resolves!
      clickRow(stage, "main.rs");
      expect(loadCalls.length).toBe(1);
      expect(loadCalls[0].path).toBe("main.rs");
      expect(editorLoads).toBe(1);

      // Editor resolves BEFORE files.load; when files.load finishes, editor mounts with the loaded text
      resolveEditor(fakeEditorMod);
      await Promise.resolve();
      expect(editorMounts).toEqual([]);
      loadCalls.shift()!.resolve({ sha: "s1", text: "fn main() {}", size: 12, binary: false, truncated: false });
      await new Promise((r) => setTimeout(r, 0));
      expect(editorMounts).toEqual(["main.rs:fn main() {}"]);

      // 4. Switch away before a second code file finishes -> late answers are dropped
      editorMounts = [];
      clickRow(stage, "other.rs");
      const otherLoad = loadCalls.shift()!;
      const otherEdResolve = resolveEditor;
      clickRow(stage, "README.md");
      otherEdResolve(fakeEditorMod);
      otherLoad.resolve({ sha: "s2", text: "stale", size: 5, binary: false, truncated: false });
      await Promise.resolve();
      await Promise.resolve();
      expect(editorMounts).toEqual([]);

      // 5. Failing files.load when editor also fails causes no unhandled rejection
      let unhandled = 0;
      const onU = () => { unhandled++; };
      process.on("unhandledRejection", onU);
      try {
        clickRow(stage, "other.rs");
        const failLoad = loadCalls.shift()!;
        const failEd = rejectEditor;
        failEd(new Error("chunk failed"));
        failLoad.reject(new Error("file too large"));
        await new Promise((r) => setTimeout(r, 10));
        expect(unhandled).toBe(0);
      } finally {
        process.off("unhandledRejection", onU);
      }

      fx.destroy();
    } finally {
      restore();
    }
  });
});
