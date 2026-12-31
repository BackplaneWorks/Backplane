import { describe, expect, mock, test } from "bun:test";
import { readdirSync, readFileSync, statSync } from "node:fs";
import { join, resolve } from "node:path";
import { installFakeDom } from "./md-swarm.test";

mock.module("virtual:i18n", () => ({ CATALOGS: { en: {} } }));
mock.module("virtual:provider-marks", () => ({ PROVIDER_MARKS: {} }));

const SRC_ROOT = resolve(import.meta.dir, "../src");

function walkTs(dir: string): string[] {
  const out: string[] = [];
  for (const name of readdirSync(dir).sort()) {
    const full = join(dir, name);
    if (statSync(full).isDirectory()) out.push(...walkTs(full));
    else if (name.endsWith(".ts")) out.push(full);
  }
  return out;
}

/** Extract the brace-balanced body of an inline keydown handler starting at `startIdx`, or null if it delegates to a named function. */
function extractInlineHandler(src: string, startIdx: number): string | null {
  const arrowOrFn = src.slice(startIdx, startIdx + 200);
  const openRel = arrowOrFn.indexOf("{");
  const semiRel = arrowOrFn.indexOf(";");
  if (openRel < 0 || (semiRel >= 0 && semiRel < openRel)) return null;
  const open = startIdx + openRel;
  let depth = 0;
  let inStr: string | null = null;
  for (let i = open; i < src.length; i++) {
    const ch = src[i];
    if (inStr) {
      if (ch === "\\") { i++; continue; }
      if (ch === inStr) inStr = null;
      continue;
    }
    if (ch === '"' || ch === "'" || ch === "`") { inStr = ch; continue; }
    if (ch === "{") depth++;
    else if (ch === "}") {
      depth--;
      if (depth === 0) return src.slice(open, i + 1);
    }
  }
  return src.slice(open);
}

function makeKeyEvent(key: string, opts: { isComposing?: boolean; keyCode?: number; shiftKey?: boolean; ctrlKey?: boolean; metaKey?: boolean } = {}): any {
  let prevented = false;
  let stopped = false;
  return {
    type: "keydown",
    key,
    isComposing: opts.isComposing ?? false,
    keyCode: opts.keyCode ?? (key === "Enter" ? 13 : key === "Escape" ? 27 : 0),
    shiftKey: opts.shiftKey ?? false,
    ctrlKey: opts.ctrlKey ?? false,
    metaKey: opts.metaKey ?? false,
    altKey: false,
    get defaultPrevented() { return prevented; },
    preventDefault() { prevented = true; },
    stopPropagation() { stopped = true; },
    get _stopped() { return stopped; },
  };
}

function fireEvent(el: any, type: string, ev: any = { type }): void {
  const list: ((e: any) => void)[] = el._allListeners?.get(type) ?? [];
  for (const fn of list) fn(ev);
  if (type === "keydown" && typeof el.onkeydown === "function") el.onkeydown(ev);
}

function findFirst(root: any, pred: (n: any) => boolean): any {
  if (!root) return null;
  if (pred(root)) return root;
  for (const ch of root.childNodes ?? root.children ?? []) {
    const hit = findFirst(ch, pred);
    if (hit) return hit;
  }
  return null;
}

async function withRichDom(fn: () => Promise<void> | void): Promise<void> {
  const prevDoc = (globalThis as any).document;
  const prevWin = (globalThis as any).window;
  const prevHE = (globalThis as any).HTMLElement;
  const prevTA = (globalThis as any).HTMLTextAreaElement;
  const prevRO = (globalThis as any).ResizeObserver;
  const prevGCS = (globalThis as any).getComputedStyle;
  try {
    installFakeDom();
    let activeEl: any = null;
    Object.defineProperty(document, "activeElement", {
      configurable: true,
      get: () => activeEl,
      set: (v) => { activeEl = v; },
    });
    if (!(document as any).addEventListener) (document as any).addEventListener = () => {};
    if (!(document as any).removeEventListener) (document as any).removeEventListener = () => {};
    (globalThis as any).window = {
      addEventListener: () => {},
      removeEventListener: () => {},
      setTimeout,
      clearTimeout,
      setInterval,
      clearInterval,
    };
    const origCreate = document.createElement.bind(document);
    const sample = origCreate("div");
    const FakeElCtor = Object.getPrototypeOf(sample).constructor;
    if (!Object.getOwnPropertyDescriptor(FakeElCtor.prototype, "value")) {
      Object.defineProperty(FakeElCtor.prototype, "value", {
        configurable: true,
        get(this: any) { return this._v ?? ""; },
        set(this: any, v: string) { this._v = v; },
      });
    }
    (globalThis as any).HTMLElement = FakeElCtor;
    (globalThis as any).HTMLTextAreaElement = FakeElCtor;
    (globalThis as any).ResizeObserver = class { observe() {} disconnect() {} };
    (globalThis as any).getComputedStyle = () => ({ lineHeight: "20px", paddingTop: "0px", paddingBottom: "0px" });
    (document as any).createElement = (tag: string) => {
      const el: any = origCreate(tag);
      if (tag === "dialog") { el.showModal = () => {}; el.close = () => {}; }
      if (!el.dataset) el.dataset = {};
      el._allListeners = new Map<string, ((e: any) => void)[]>();
      el.addEventListener = (name: string, fn: (e: any) => void) => {
        const arr = el._allListeners.get(name) ?? [];
        arr.push(fn);
        el._allListeners.set(name, arr);
      };
      el.removeEventListener = (name: string, fn: (e: any) => void) => {
        const arr = el._allListeners.get(name);
        if (arr) el._allListeners.set(name, arr.filter((f: any) => f !== fn));
      };
      if (!el.removeAttribute) el.removeAttribute = (k: string) => { if (el.attrs) delete el.attrs[k]; };
      el.selectionStart = 0;
      el.selectionEnd = 0;
      el.focus = () => { activeEl = el; };
      el.select = () => {};
      el.setSelectionRange = (s: number, e: number) => { el.selectionStart = s; el.selectionEnd = e; };
      el.getBoundingClientRect = () => ({ left: 0, top: 0, width: 400, height: 100, right: 400, bottom: 100 });
      if (!el.contains) {
        el.contains = (target: any): boolean => {
          if (target === el) return true;
          for (const ch of el.childNodes ?? el.children ?? []) if (ch.contains?.(target)) return true;
          return false;
        };
      }
      return el;
    };
    await fn();
  } finally {
    (globalThis as any).document = prevDoc;
    (globalThis as any).window = prevWin;
    (globalThis as any).HTMLElement = prevHE;
    (globalThis as any).HTMLTextAreaElement = prevTA;
    (globalThis as any).ResizeObserver = prevRO;
    (globalThis as any).getComputedStyle = prevGCS;
  }
}

describe("Web IME / composition handling (r124)", () => {
  test("isImeEvent detects both isComposing and Safari post-compositionend keyCode 229", async () => {
    const { isImeEvent } = await import("../src/dom");
    expect(isImeEvent({ isComposing: true, keyCode: 13 } as KeyboardEvent)).toBe(true);
    expect(isImeEvent({ isComposing: false, keyCode: 229 } as KeyboardEvent)).toBe(true);
    expect(isImeEvent({ isComposing: false, keyCode: 13 } as KeyboardEvent)).toBe(false);
  });

  test("guard: every keydown handler in web/src checking Enter or Escape uses isImeEvent", () => {
    const offenders: string[] = [];
    const re = /(?:addEventListener\(\s*"keydown"\s*,|\.onkeydown\s*=)/g;
    for (const file of walkTs(SRC_ROOT)) {
      const src = readFileSync(file, "utf8");
      const rel = file.slice(SRC_ROOT.length + 1);
      for (const m of src.matchAll(re)) {
        const idx = m.index!;
        const line = src.slice(0, idx).split("\n").length;
        const body = extractInlineHandler(src, idx);
        if (body) {
          if (/["'](Enter|Escape)["']/.test(body) && !body.includes("isImeEvent(")) {
            offenders.push(`${rel}:${line}`);
          }
        } else {
          const afterComma = src.slice(idx + m[0].length, src.indexOf("\n", idx));
          if (/\b(repoKey|onKey|keydown|onDocKeyDown|keyHandler|onKeyDown|onKeyDownBound|keys|menuKeys)\b/.test(afterComma)) {
            if (!src.includes("isImeEvent(")) offenders.push(`${rel}:${line} (delegated)`);
          }
        }
      }
    }
    expect(offenders).toEqual([]);
  });

  test("CommandPalette ignores Enter, Escape, and ArrowDown during composition and Safari keyCode 229", () => withRichDom(async () => {
    const { CommandPalette } = await import("../src/palette");
    const root: any = document.createElement("div");
    let executed: any = null;
    const pal = new CommandPalette(root, {
      getState: () => ({
        threads: [{ id: "t1", title: "Alpha", project: "p1", active: false, busy: false, updated: 1 }],
        projects: [{ id: "p1", name: "Proj", path: "/p1", active: true }],
        railItems: [],
        bots: [],
        rooms: [],
        skills: [],
        selectedThreadId: null,
        hasActiveProject: true,
        viewOpen: false,
        canStop: false,
        settled: false,
        theme: "dark",
      }),
      onExecute: (act: any) => { executed = act; },
      onSearch: async () => [],
    } as any);
    pal.open();
    const input = findFirst(root, (n) => n.tagName === "INPUT");
    expect(input).toBeTruthy();

    fireEvent(input, "keydown", makeKeyEvent("Enter", { isComposing: true }));
    expect(executed).toBeNull();
    expect(pal.isOpen()).toBe(true);

    // Safari order: compositionend, then keydown Enter with keyCode 229
    fireEvent(input, "compositionend", { type: "compositionend" });
    fireEvent(input, "keydown", makeKeyEvent("Enter", { isComposing: false, keyCode: 229 }));
    expect(executed).toBeNull();
    expect(pal.isOpen()).toBe(true);

    fireEvent(input, "keydown", makeKeyEvent("Escape", { isComposing: true }));
    expect(pal.isOpen()).toBe(true);

    // Real Enter outside composition still selects
    fireEvent(input, "keydown", makeKeyEvent("Enter", { isComposing: false, keyCode: 13 }));
    expect(executed).not.toBeNull();
  }));

  test("ComposerView setDraft acts at once (thread switch & send) while afterComposition waits for compositionend + next task", () => withRichDom(async () => {
    const { ComposerView } = await import("../src/composer");
    const root: any = document.createElement("div");
    const comp = new ComposerView(root, {
      onSend: () => {},
      onStop: () => {},
      onDraftChange: () => {},
    } as any);
    const ta = (comp as any).textarea;
    expect(ta).toBeTruthy();

    // 1. Thread switch while composing: setDraft shows new thread's draft at once, AND the waiting step
    //    for the old thread still runs (via flushAfterComposition) and saves returned text to the old thread's draft
    const drafts = new Map<string, string>();
    let selected = "t-old";
    ta.value = "にほん";
    fireEvent(ta, "compositionstart", { type: "compositionstart" });
    comp.afterComposition(() => {
      // Step re-reads selected thread; since we switched away, it saves to t-old's draft without touching t-new
      const cur = selected === "t-old" ? comp.getDraft() : (drafts.get("t-old") ?? "");
      drafts.set("t-old", `${cur} + returned`.trim());
      if (selected === "t-old") comp.setDraft(drafts.get("t-old")!, false, false);
    });
    drafts.set("t-old", comp.getDraft());
    selected = "t-new";
    comp.setDraft("new thread draft", false, false);
    expect(ta.value).toBe("new thread draft");
    await new Promise((r) => setTimeout(r, 5));
    expect(drafts.get("t-old")).toBe("にほん + returned");
    expect(ta.value).toBe("new thread draft");

    // 2. Send button while composing: setDraft("") empties the box at once
    ta.value = "おくります";
    fireEvent(ta, "compositionstart", { type: "compositionstart" });
    comp.setDraft("", false);
    expect(ta.value).toBe("");

    // 3. Same-thread arrival + two waiting steps during composition: waits until compositionend + next task
    //    (Firefox final input), keeps BOTH committed composed word AND runs both queued steps in order
    ta.value = "でんげん";
    fireEvent(ta, "compositionstart", { type: "compositionstart" });
    const order: string[] = [];
    comp.afterComposition(() => {
      order.push("first");
      comp.setDraft(`${comp.getDraft()}\n\narrived 1`, false, false);
    });
    comp.afterComposition(() => {
      order.push("second");
      comp.setDraft(`${comp.getDraft()}\n\narrived 2`, false, false);
    });
    expect(order).toEqual([]);
    expect(ta.value).toBe("でんげん");

    // Firefox order: compositionend, then final input commits the kanji, then next task runs both steps
    fireEvent(ta, "compositionend", { type: "compositionend" });
    expect(order).toEqual([]);
    ta.value = "電源";
    fireEvent(ta, "input", { type: "input" });
    await new Promise((r) => setTimeout(r, 5));
    expect(order).toEqual(["first", "second"]);
    expect(ta.value).toBe("電源\n\narrived 1\n\narrived 2");

    // 4. Blur clears composing flag and runs waiting steps; destroy() also runs waiting steps instead of dropping them
    let blurRan = false;
    fireEvent(ta, "compositionstart", { type: "compositionstart" });
    comp.afterComposition(() => { blurRan = true; });
    fireEvent(ta, "blur", { type: "blur" });
    await new Promise((r) => setTimeout(r, 5));
    expect(blurRan).toBe(true);

    let destroyRan = false;
    fireEvent(ta, "compositionstart", { type: "compositionstart" });
    comp.afterComposition(() => { destroyRan = true; });
    comp.destroy();
    expect(destroyRan).toBe(true);
  }));

  test("SwarmView composer ignores Enter during composition and Safari keyCode 229", () => withRichDom(async () => {
    const { SwarmView } = await import("../src/swarm");
    const root: any = document.createElement("div");
    let posted = 0;
    const sw = new SwarmView(root, {
      onFetchBoard: async () => ({ room: { id: "r1", title: "Room", members: [] }, posts: [], gen: 1 }),
      onPost: async () => { posted++; },
      onClose: () => {},
    } as any);
    await sw.open("r1");
    const inp = (sw as any).inputEl;
    expect(inp).toBeTruthy();
    inp.value = "こんにちは";

    fireEvent(inp, "keydown", makeKeyEvent("Enter", { isComposing: true }));
    expect(posted).toBe(0);

    fireEvent(inp, "compositionend", { type: "compositionend" });
    fireEvent(inp, "keydown", makeKeyEvent("Enter", { isComposing: false, keyCode: 229 }));
    expect(posted).toBe(0);
    sw.hide();
  }));

  test("AddProjectDialog clone-name input is not rebuilt mid-composition", () => withRichDom(async () => {
    const { AddProjectDialog } = await import("../src/addproject");
    const root: any = document.createElement("div");
    let destCalls = 0;
    const hub: any = {
      rpc: async (m: string) => {
        if (m === "clone.repos") return { repos: [], connected: true };
        if (m === "clone.dest") {
          destCalls++;
          return { ok: true, repo: "org/repo", dest: "/home/user/repo", destShown: "~/repo", parent: "/home/user" };
        }
        return {};
      },
      onState: () => () => {},
      getState: () => "connected",
      hasFeature: () => true,
    };
    const modal = new AddProjectDialog(root, { hub, onAdded: () => {} } as any);
    modal.open();
    (modal as any).mode = "clone";
    (modal as any).render();
    (modal as any).repoText = "https://github.com/org/repo";
    (modal as any).dest = { ok: true, repo: "org/repo", dest: "/home/user/repo", destShown: "~/repo", parent: "/home/user" };
    (modal as any).renderDest();

    const nameIn = findFirst((modal as any).destEl, (n) => n.getAttribute?.("data-testid") === "clone-name");
    expect(nameIn).toBeTruthy();
    nameIn.focus();

    fireEvent(nameIn, "compositionstart", { type: "compositionstart" });
    nameIn.value = "でんげん";
    fireEvent(nameIn, "input", { type: "input" });
    // Even if a hub dest reply arrives mid-composition, renderDest must not tear down nameIn
    (modal as any).renderDest();
    const sameIn = findFirst((modal as any).destEl, (n) => n.getAttribute?.("data-testid") === "clone-name");
    expect(sameIn).toBe(nameIn);
    expect(destCalls).toBe(0);

    fireEvent(nameIn, "compositionend", { type: "compositionend" });
    const afterIn = findFirst((modal as any).destEl, (n) => n.getAttribute?.("data-testid") === "clone-name");
    expect(afterIn).toBeTruthy();
    expect(afterIn.value).toBe("でんげん");
  }));

  test("Diff review comment textarea keeps unsaved comment on Escape during composition and Safari keyCode 229", () => withRichDom(async () => {
    const { mountDiffPane } = await import("../src/viewers/diff-pane");
    const stage: any = document.createElement("div");
    const api: any = {
      hub: {
        rpc: async (m: string) => {
          if (m === "viewer.review") {
            return {
              review: {
                scope: "all",
                context: 3,
                branch: "main",
                held: 0,
                comments: [],
                files: [{
                  name: "a.ts",
                  from: "",
                  status: "M",
                  add: 1,
                  del: 0,
                  binary: false,
                  acts: [],
                  lines: [
                    { k: 4, o: "", n: "", h: "@@ -1,1 +1,2 @@", t: "@@ -1,1 +1,2 @@", a: ["stage"] },
                    { k: 1, o: "", n: "2", t: "const x = 1;" },
                  ],
                }],
              },
            };
          }
          return {};
        },
        onState: () => () => {},
        onPush: () => () => {},
      },
      onPush: () => () => {},
      onReconnect: () => () => {},
    };
    const handle = mountDiffPane(stage, api, "t1");
    await new Promise((r) => setTimeout(r, 10));

    // Click the comment button on line 2 to open the review comment composer
    const addBtn = findFirst(stage, (n) => n.className?.includes("bp-diff-plus"));
    expect(addBtn).toBeTruthy();
    fireEvent(addBtn, "click", { stopPropagation() {} });

    const ta = findFirst(stage, (n) => n.className?.includes("bp-dc-input"));
    expect(ta).toBeTruthy();
    ta.value = "ここは修正が必要";
    fireEvent(ta, "input", { type: "input" });

    // Escape during composition must NOT close or lose the comment
    fireEvent(ta, "keydown", makeKeyEvent("Escape", { isComposing: true }));
    expect(findFirst(stage, (n) => n.className?.includes("bp-dc-input"))).toBeTruthy();

    // Safari keyCode 229 Escape must NOT close or lose the comment
    fireEvent(ta, "keydown", makeKeyEvent("Escape", { isComposing: false, keyCode: 229 }));
    expect(findFirst(stage, (n) => n.className?.includes("bp-dc-input"))).toBeTruthy();

    // Normal Escape outside composition still closes
    fireEvent(ta, "keydown", makeKeyEvent("Escape", { isComposing: false, keyCode: 27 }));
    expect(findFirst(stage, (n) => n.className?.includes("bp-dc-input"))).toBeNull();
    (handle as any).destroy?.();
  }));
});
