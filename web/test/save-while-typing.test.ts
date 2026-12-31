import { describe, expect, mock, test } from "bun:test";

mock.module("virtual:i18n", () => ({ CATALOGS: { en: {} } }));

const { mountFilesExplorer } = await import("../src/viewers/files-explorer");

function createFakeDom() {
  const winListeners = new Map<string, Set<(...a: any[]) => void>>();
  const docListeners = new Map<string, Set<(...a: any[]) => void>>();
  const intervals = new Map<number, () => Promise<void> | void>();
  let nextIntervalId = 1;

  class El {
    tagName: string;
    className = "";
    textContent = "";
    title = "";
    type = "";
    value = "";
    hidden = false;
    disabled = false;
    tabIndex = 0;
    scrollTop = 0;
    draggable = false;
    spellcheck = false;
    placeholder = "";
    style: Record<string, string> = {};
    dataset: Record<string, string> = {};
    attrs = new Map<string, string>();
    children: El[] = [];
    parentElement: El | null = null;
    listeners = new Map<string, Array<(e: any) => void>>();
    onkeydown: ((e: any) => void) | null = null;
    classList = {
      add: (...cs: string[]) => {
        const s = new Set(this.className.split(/\s+/).filter(Boolean));
        for (const c of cs) s.add(c);
        this.className = [...s].join(" ");
      },
      remove: (...cs: string[]) => {
        const s = new Set(this.className.split(/\s+/).filter(Boolean));
        for (const c of cs) s.delete(c);
        this.className = [...s].join(" ");
      },
      toggle: (c: string, force?: boolean) => {
        const has = this.classList.contains(c);
        const on = force === undefined ? !has : force;
        if (on) this.classList.add(c); else this.classList.remove(c);
        return on;
      },
      contains: (c: string) => this.className.split(/\s+/).includes(c),
    };
    constructor(tag: string) { this.tagName = tag.toUpperCase(); }
    get isConnected() { return this.parentElement !== null; }
    get lastChild() { return this.children[this.children.length - 1] ?? null; }
    get previousSibling() {
      if (!this.parentElement) return null;
      const i = this.parentElement.children.indexOf(this);
      return i > 0 ? this.parentElement.children[i - 1] : null;
    }
    setAttribute(k: string, v: string) { this.attrs.set(k, v); }
    getAttribute(k: string) { return this.attrs.get(k) ?? null; }
    appendChild(c: El) {
      if (c.parentElement) {
        const i = c.parentElement.children.indexOf(c);
        if (i >= 0) c.parentElement.children.splice(i, 1);
      }
      c.parentElement = this;
      this.children.push(c);
      return c;
    }
    append(...cs: (El | string)[]) {
      for (const c of cs) if (typeof c !== "string") this.appendChild(c);
    }
    prepend(...cs: (El | string)[]) {
      for (const c of cs.reverse()) {
        if (typeof c === "string") continue;
        c.parentElement = this;
        this.children.unshift(c);
      }
    }
    replaceChildren(...cs: (El | string)[]) {
      for (const ch of this.children) ch.parentElement = null;
      this.children = [];
      this.append(...cs);
    }
    remove() {
      if (!this.parentElement) return;
      const i = this.parentElement.children.indexOf(this);
      if (i >= 0) this.parentElement.children.splice(i, 1);
      this.parentElement = null;
    }
    addEventListener(t: string, fn: (e: any) => void) {
      const a = this.listeners.get(t) ?? [];
      a.push(fn);
      this.listeners.set(t, a);
    }
    removeEventListener(t: string, fn: (e: any) => void) {
      const a = this.listeners.get(t);
      if (!a) return;
      const i = a.indexOf(fn);
      if (i >= 0) a.splice(i, 1);
    }
    click() {
      for (const fn of this.listeners.get("click") ?? []) fn({ stopPropagation() {}, preventDefault() {}, altKey: false, currentTarget: this });
    }
    focus() {}
    scrollIntoView() {}
    contains(n: any): boolean { return n === this || this.children.some((c) => c.contains(n)); }
    getBoundingClientRect() { return { left: 0, top: 0, right: 100, bottom: 20, width: 100, height: 20 }; }
    matches(sel: string): boolean {
      const mAttr = /^([^[\]]*)\[([^=\]]+)(?:="([^"]*)")?\]$/.exec(sel.trim());
      let clsPart = sel.trim();
      if (mAttr) {
        clsPart = mAttr[1];
        const k = mAttr[2], v = mAttr[3];
        const val = k.startsWith("data-") ? (this.dataset[k.slice(5)] ?? this.attrs.get(k)) : this.attrs.get(k);
        if (val === undefined) return false;
        if (v !== undefined && val !== v) return false;
      }
      if (!clsPart) return true;
      const parts = clsPart.split(".");
      if (parts[0] && this.tagName !== parts[0].toUpperCase()) return false;
      return parts.slice(1).filter(Boolean).every((c) => this.classList.contains(c));
    }
    querySelectorAll(sel: string): El[] {
      const out: El[] = [];
      const walk = (n: El) => {
        for (const c of n.children) {
          if (c.matches(sel)) out.push(c);
          walk(c);
        }
      };
      walk(this);
      return out;
    }
    querySelector(sel: string): El | null { return this.querySelectorAll(sel)[0] ?? null; }
  }

  const doc: any = {
    hidden: false,
    activeElement: null,
    createElement: (tag: string) => new El(tag),
    createTextNode: (t: string) => { const e = new El("#TEXT"); e.textContent = t; return e; },
    addEventListener: (t: string, fn: any) => {
      let s = docListeners.get(t);
      if (!s) { s = new Set(); docListeners.set(t, s); }
      s.add(fn);
    },
    removeEventListener: (t: string, fn: any) => { docListeners.get(t)?.delete(fn); },
  };
  const win: any = {
    setTimeout,
    clearTimeout,
    setInterval: (fn: () => void) => {
      const id = nextIntervalId++;
      intervals.set(id, fn);
      return id;
    },
    clearInterval: (id: number) => { intervals.delete(id); },
    addEventListener: (t: string, fn: any) => {
      let s = winListeners.get(t);
      if (!s) { s = new Set(); winListeners.set(t, s); }
      s.add(fn);
    },
    removeEventListener: (t: string, fn: any) => { winListeners.get(t)?.delete(fn); },
    dispatchBeforeUnload: () => {
      const ev = { defaultPrevented: false, returnValue: undefined as any, preventDefault() { this.defaultPrevented = true; } };
      for (const fn of winListeners.get("beforeunload") ?? []) fn(ev);
      return ev;
    },
  };
  const tickPoll = async () => {
    for (const fn of [...intervals.values()]) await fn();
  };
  return { El, doc, win, tickPoll };
}

/** Faithful model of web/src/viewers/editor.ts (tracks savedText, wasDirty, rebuild via diff()). */
function createFakeEditorModule() {
  const mounted: Array<{
    path: string;
    type(next: string): void;
    triggerSave(): void;
    savedCalls: string[];
    replaceCalls: string[];
    diffCalls: Array<{ mode: string; head: string | null }>;
    destroyed: boolean;
    handle: any;
  }> = [];

  const mod = {
    mountCodeEditor(_host: HTMLElement, o: any) {
      let docText = o.text;
      let savedText = o.text;
      let wasDirty = false;
      const rec = {
        path: o.path as string,
        savedCalls: [] as string[],
        replaceCalls: [] as string[],
        diffCalls: [] as Array<{ mode: string; head: string | null }>,
        destroyed: false,
        type(next: string) {
          docText = next;
          const d = docText !== savedText;
          if (d !== wasDirty) { wasDirty = d; o.onDirty(d); }
        },
        triggerSave() { o.onSave(); },
        handle: null as any,
      };
      const handle = {
        text: () => docText,
        dirty: () => docText !== savedText,
        saved(text: string) {
          rec.savedCalls.push(text);
          savedText = text;
          const d = docText !== savedText;
          if (d !== wasDirty) { wasDirty = d; o.onDirty(d); }
        },
        replace(text: string) {
          rec.replaceCalls.push(text);
          docText = text;
          const d = docText !== savedText;
          if (d !== wasDirty) { wasDirty = d; o.onDirty(d); }
        },
        diff(mode: string, head: string | null) {
          // Mirrors rebuild() in editor.ts: preserves docText, savedText, wasDirty
          rec.diffCalls.push({ mode, head });
        },
        find() {},
        focus() {},
        goto() {},
        destroy() { rec.destroyed = true; },
      };
      rec.handle = handle;
      mounted.push(rec);
      return handle;
    },
  };
  return { mod, mounted, latest: () => mounted[mounted.length - 1] };
}

async function flush() {
  for (let i = 0; i < 6; i++) await new Promise((r) => setTimeout(r, 0));
}

describe("files-explorer saveDoc while typing, switching tabs, double Ctrl+S, reload, diff, and poll", () => {
  function setup(initialFiles: Record<string, { text: string; sha: string }>) {
    const dom = createFakeDom();
    const saved = {
      document: (globalThis as any).document,
      window: (globalThis as any).window,
      localStorage: (globalThis as any).localStorage,
      CSS: (globalThis as any).CSS,
      setInterval: globalThis.setInterval,
      clearInterval: globalThis.clearInterval,
    };
    (globalThis as any).document = dom.doc;
    (globalThis as any).window = dom.win;
    (globalThis as any).localStorage = { getItem: () => null, setItem: () => {} };
    (globalThis as any).CSS = { escape: (s: string) => s };
    (globalThis as any).clearInterval = dom.win.clearInterval;

    const disk = new Map(Object.entries(initialFiles).map(([k, v]) => [k, { ...v }]));
    const pendingSaves: Array<{
      path: string; text: string; base: string;
      resolve: (r: { sha?: string; conflict?: boolean }) => void;
    }> = [];
    let shaSeq = 1;

    const hub = {
      rpc: async (m: string, p: any) => {
        if (m === "files.entries") {
          return { entries: [...disk.keys()].map((name) => ({ dir: false, size: disk.get(name)!.text.length, name })) };
        }
        if (m === "files.git") {
          if (p.path) return { head: "git-head" };
          return { badges: {}, branch: "main", root: "/repo" };
        }
        if (m === "files.load") {
          const f = disk.get(p.path)!;
          if (!f) throw new Error("no such file");
          if (p.sha && p.sha === f.sha) return { unchanged: true, sha: f.sha };
          return { sha: f.sha, text: f.text, size: f.text.length, binary: false, truncated: false };
        }
        if (m === "files.act" && p.op === "save") {
          return await new Promise((resolve) => {
            pendingSaves.push({ path: p.path, text: p.text, base: p.base, resolve });
          });
        }
        return {};
      },
    };

    const fakeEd = createFakeEditorModule();
    const stage = dom.doc.createElement("div");
    const firstFile = Object.keys(initialFiles)[0];
    const pane = mountFilesExplorer(
      stage,
      { hub } as any,
      "t1",
      () => {},
      { path: firstFile },
      undefined,
      async () => fakeEd.mod,
    );

    const commitNextSave = (mode: "ok" | "conflict" = "ok") => {
      const s = pendingSaves.shift()!;
      const cur = disk.get(s.path)!;
      if (mode === "conflict" || (s.base && s.base !== cur.sha)) {
        s.resolve({ conflict: true, sha: cur.sha });
        return { conflict: true, sha: cur.sha };
      }
      const nextSha = `sha-${++shaSeq}`;
      disk.set(s.path, { text: s.text, sha: nextSha });
      s.resolve({ sha: nextSha });
      return { conflict: false, sha: nextSha };
    };

    const cleanup = () => {
      pane.destroy();
      Object.assign(globalThis, saved);
    };
    return { dom, stage, disk, pendingSaves, fakeEd, commitNextSave, cleanup };
  }

  test("a save after deletion offers to recreate the file and checks again before writing", async () => {
    const env = setup({ "a.ts": { text: "first", sha: "old" } });
    try {
      await flush();
      const ed = env.fakeEd.latest();
      ed.type("mine");
      ed.triggerSave();
      env.disk.delete("a.ts");
      env.pendingSaves.shift()!.resolve({ conflict: true, sha: "" });
      await flush();
      const bar = env.stage.querySelector(".bp-fx-conflict")!;
      expect(bar.hidden).toBe(false);
      expect(bar.querySelector(".bp-fx-cfmsg")!.textContent).toContain("a.ts");
      expect(ed.handle.dirty()).toBe(true);
      expect(env.pendingSaves).toHaveLength(0);
      bar.querySelector("button")!.click();
      expect(env.pendingSaves[0].base).toBe("");
      expect(env.pendingSaves[0].text).toBe("mine");
      env.pendingSaves.shift()!.resolve({ conflict: true, sha: "returned" });
      await flush();
      expect(bar.querySelectorAll("button").map(b => b.textContent)).toContain("Compare");
      expect(ed.handle.dirty()).toBe(true);
    } finally { env.cleanup(); }
  });

  test("a failed Reload explains why the old edits are still there", async () => {
    const env = setup({ "a.ts": { text: "first", sha: "old" } });
    try {
      await flush();
      const ed = env.fakeEd.latest();
      ed.type("mine");
      ed.triggerSave();
      env.commitNextSave("conflict");
      await flush();
      env.disk.delete("a.ts");
      const bar = env.stage.querySelector(".bp-fx-conflict")!;
      bar.querySelectorAll("button").find(b => b.textContent === "Reload")!.click();
      await flush();
      expect(env.stage.querySelector(".bp-fx-toast")!.textContent).toContain("no such file");
      expect(bar.hidden).toBe(false);
      expect(ed.handle.text()).toBe("mine");
      expect(ed.handle.dirty()).toBe(true);
    } finally { env.cleanup(); }
  });

  test("typing during an in-flight save keeps dirty=true, Save enabled, beforeunload active, and blocks 3s poller overwrite", async () => {
    const env = setup({ "a.ts": { text: "v0", sha: "sha-0" } });
    try {
      await flush();
      const ed = env.fakeEd.latest();
      expect(ed.path).toBe("a.ts");

      // Edit to v1 and save
      ed.type("v1");
      ed.triggerSave();
      expect(env.pendingSaves.length).toBe(1);
      expect(env.pendingSaves[0].text).toBe("v1");

      // Type more while save is in flight
      ed.type("v1 + typed-during-save");

      // Save finishes for v1
      env.commitNextSave("ok");
      await flush();

      // Save button MUST remain enabled, beforeunload MUST warn, and text MUST be preserved
      const saveBtn = env.stage.querySelector('[data-testid="files-save"]')!;
      expect(saveBtn.disabled).toBe(false);
      expect(env.dom.win.dispatchBeforeUnload().defaultPrevented).toBe(true);
      expect(ed.handle.text()).toBe("v1 + typed-during-save");
      expect(ed.handle.dirty()).toBe(true);

      // Even if file changes on disk while those edits are unsaved, 3s poll MUST NOT overwrite editor
      env.disk.set("a.ts", { text: "external-change", sha: "sha-ext" });
      await env.dom.tickPoll();
      await flush();
      expect(ed.replaceCalls.length).toBe(0);
      expect(ed.handle.text()).toBe("v1 + typed-during-save");
      expect(env.stage.querySelector(".bp-fx-conflict")!.hidden).toBe(false);
    } finally {
      env.cleanup();
    }
  });

  test("two Ctrl+S saves while typing serialize so later text and sha win with no false conflict", async () => {
    const env = setup({ "a.ts": { text: "v0", sha: "sha-0" } });
    try {
      await flush();
      const ed = env.fakeEd.latest();

      ed.type("v1");
      ed.triggerSave();
      expect(env.pendingSaves.length).toBe(1);
      expect(env.pendingSaves[0]).toMatchObject({ text: "v1", base: "sha-0" });

      // Type v2 and press Ctrl+S again while first save is still in flight
      ed.type("v1 + v2");
      ed.triggerSave();
      // Must NOT send a second concurrent save with stale sha-0
      expect(env.pendingSaves.length).toBe(1);

      // First save completes -> second save automatically fires with updated sha-2
      const r1 = env.commitNextSave("ok");
      await flush();
      expect(env.pendingSaves.length).toBe(1);
      expect(env.pendingSaves[0]).toMatchObject({ text: "v1 + v2", base: r1.sha });

      const r2 = env.commitNextSave("ok");
      await flush();
      expect(r2.conflict).toBe(false);
      expect(env.disk.get("a.ts")).toEqual({ text: "v1 + v2", sha: r2.sha });
      expect(env.stage.querySelector(".bp-fx-conflict")!.hidden).toBe(true);
      expect(env.stage.querySelector('[data-testid="files-save"]')!.disabled).toBe(true);

      // Queued Overwrite after conflict: first overwrite clears d.conflict, queued second uses d.sha (no empty-base false conflict)
      env.disk.set("a.ts", { text: "disk-x", sha: "sha-disk-x" });
      ed.type("mine-1");
      ed.triggerSave();
      env.commitNextSave("conflict");
      await flush();
      const owBtn = env.stage.querySelector(".bp-fx-conflict")!.querySelectorAll("button").find((b) => b.textContent === "Overwrite")!;
      owBtn.click(); // starts overwrite with base="sha-disk-x"
      ed.type("mine-2");
      owBtn.click(); // queues a second overwrite while first is in flight
      const ow1 = env.commitNextSave("ok");
      await flush();
      expect(env.pendingSaves[0]).toMatchObject({ text: "mine-2", base: ow1.sha });
      expect(env.commitNextSave("ok").conflict).toBe(false);
      await flush();
      expect(env.disk.get("a.ts")?.text).toBe("mine-2");
    } finally {
      env.cleanup();
    }
  });

  test("switching tabs during an in-flight save does not corrupt the other tab or drop post-save edits", async () => {
    const env = setup({
      "a.ts": { text: "a0", sha: "sha-a0" },
      "b.ts": { text: "b0", sha: "sha-b0" },
    });
    try {
      await flush();
      const edA = env.fakeEd.latest();
      edA.type("a1");
      edA.triggerSave();
      edA.type("a1 + extra");

      // Switch to b.ts while a.ts save is still in flight
      const rowB = env.stage.querySelector('.bp-fx-row[data-path="b.ts"]')!;
      rowB.click();
      await flush();
      const edB = env.fakeEd.latest();
      expect(edB.path).toBe("b.ts");
      expect(edB.handle.dirty()).toBe(false);
      const bSavedBefore = edB.savedCalls.length;

      // a.ts save finishes while b.ts is active
      env.commitNextSave("ok");
      await flush();

      // b.ts MUST stay clean and untouched
      expect(edB.savedCalls.length).toBe(bSavedBefore);
      expect(edB.handle.dirty()).toBe(false);
      expect(env.stage.querySelector(".bp-fx-crumb.is-file")!.textContent).toBe("b.ts");

      // Switching back to a.ts preserves "a1 + extra" as dirty
      env.stage.querySelectorAll(".bp-fx-tab")[0].click();
      await flush();
      const edA2 = env.fakeEd.latest();
      expect(edA2.path).toBe("a.ts");
      expect(edA2.handle.text()).toBe("a1 + extra");
      expect(edA2.handle.dirty()).toBe(true);
    } finally {
      env.cleanup();
    }
  });

  test("conflict arriving after tab switch does not show over b.ts, and Reload during save is not clobbered", async () => {
    const env = setup({
      "a.ts": { text: "a0", sha: "sha-a0" },
      "b.ts": { text: "b0", sha: "sha-b0" },
    });
    try {
      await flush();
      const edA = env.fakeEd.latest();
      edA.type("a1");
      edA.triggerSave();

      // Switch to b.ts, then a.ts save returns conflict
      env.stage.querySelector('.bp-fx-row[data-path="b.ts"]')!.click();
      await flush();
      env.disk.set("a.ts", { text: "disk-newer", sha: "sha-disk" });
      env.commitNextSave("conflict");
      await flush();

      // Conflict bar must NOT show on b.ts
      expect(env.stage.querySelector(".bp-fx-conflict")!.hidden).toBe(true);

      // Switch back to a.ts -> conflict bar appears
      env.stage.querySelectorAll(".bp-fx-tab")[0].click();
      await flush();
      expect(env.stage.querySelector(".bp-fx-conflict")!.hidden).toBe(false);

      // Click Overwrite (starts save), then immediately click Reload before save resolves
      const conflictBtns = env.stage.querySelector(".bp-fx-conflict")!.querySelectorAll("button");
      const reloadBtn = conflictBtns.find((b) => b.textContent === "Reload")!;
      const overwriteBtn = conflictBtns.find((b) => b.textContent === "Overwrite")!;
      overwriteBtn.click();
      expect(env.pendingSaves.length).toBe(1);
      reloadBtn.click();
      await flush();

      // Editor now has "disk-newer"
      const edA2 = env.fakeEd.latest();
      expect(edA2.handle.text()).toBe("disk-newer");
      expect(edA2.handle.dirty()).toBe(false);

      // Stale overwrite reply resolves -> must NOT clobber reloaded text/dirty state
      env.pendingSaves.shift()!.resolve({ sha: "sha-stale" });
      await flush();
      expect(edA2.handle.text()).toBe("disk-newer");
      expect(edA2.handle.dirty()).toBe(false);
    } finally {
      env.cleanup();
    }
  });

  test("toggling split diff view during an in-flight save preserves post-save edits and dirty state", async () => {
    const env = setup({ "a.ts": { text: "v0", sha: "sha-0" } });
    try {
      await flush();
      const ed = env.fakeEd.latest();
      ed.type("v1");
      ed.triggerSave();

      // Toggle Split diff while save is in flight
      const splitBtn = env.stage.querySelectorAll(".bp-fx-segb").find((b) => b.textContent === "Split")!;
      splitBtn.click();
      await flush();
      expect(ed.diffCalls.length).toBe(1);
      expect(ed.diffCalls[0].mode).toBe("split");

      // Type after rebuild, then let save resolve
      ed.type("v1 + after-split");
      env.commitNextSave("ok");
      await flush();
      expect(ed.handle.text()).toBe("v1 + after-split");
      expect(ed.handle.dirty()).toBe(true);
      expect(env.stage.querySelector('[data-testid="files-save"]')!.disabled).toBe(false);
    } finally {
      env.cleanup();
    }
  });
});
