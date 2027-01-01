import { afterAll, describe, expect, mock, test } from "bun:test";
import type { AddProjectChunkModule } from "../src/addproject-lazy";

mock.module("virtual:i18n", () => ({ CATALOGS: {} }));

class El {
  className = "";
  type = "";
  textContent = "";
  tabIndex = 0;
  attrs: Record<string, string> = {};
  kids: El[] = [];
  listeners: Record<string, Array<(e?: unknown) => void>> = {};
  parent: El | null = null;
  focused = false;
  disabled = false;
  value = "";
  classList = {
    contains: (name: string) => this.className.split(" ").includes(name),
    add: (name: string) => { this.className += " " + name; },
    toggle: (name: string, on: boolean) => {
      this.className = this.className.split(" ").filter(c => c !== name).join(" ") + (on ? " " + name : "");
    },
  };
  appendChild(child: El): void { this.append(child); }
  showModal(): void {}
  close(): void {}
  querySelector(): null { return null; }
  isConnected = true;
  constructor(readonly tag: string) {}
  setAttribute(k: string, v: string): void { this.attrs[k] = v; }
  getAttribute(k: string): string | null { return this.attrs[k] ?? null; }
  hasAttribute(k: string): boolean { return k in this.attrs; }
  removeAttribute(k: string): void { delete this.attrs[k]; }
  append(...ns: El[]): void {
    for (const n of ns) { n.parent = this; this.kids.push(n); }
  }
  replaceChildren(...ns: El[]): void {
    for (const k of this.kids) k.parent = null;
    this.kids = [];
    this.append(...ns);
  }
  remove(): void {
    if (this.parent) {
      this.parent.kids = this.parent.kids.filter((k) => k !== this);
      this.parent = null;
    }
    this.isConnected = false;
  }
  addEventListener(type: string, fn: (e?: unknown) => void): void {
    (this.listeners[type] ??= []).push(fn);
  }
  removeEventListener(type: string, fn: (e?: unknown) => void): void {
    const arr = this.listeners[type];
    if (arr) this.listeners[type] = arr.filter((x) => x !== fn);
  }
  contains(n: unknown): boolean {
    return n === this || this.kids.some((k) => k.contains(n));
  }
  querySelectorAll(): El[] {
    return this.all().filter((e) => e.tag === "button");
  }
  focus(): void { this.focused = true; }
  all(): El[] { return [this, ...this.kids.flatMap((k) => k.all())]; }
  has(id: string): boolean { return this.all().some((e) => e.attrs["data-testid"] === id); }
}

const own = globalThis as Record<string, unknown>;
const prevDoc = own.document;
const prevLoc = own.location;
const prevWin = own.window;
const prevHtmlEl = own.HTMLElement;
const prevNav = own.navigator;

const docListeners: Record<string, Array<(e?: unknown) => void>> = {};
own.HTMLElement = El;
own.document = {
  createElement: (t: string) => new El(t),
  activeElement: null,
  addEventListener: (t: string, fn: (e?: unknown) => void) => { (docListeners[t] ??= []).push(fn); },
  removeEventListener: (t: string, fn: (e?: unknown) => void) => {
    const arr = docListeners[t];
    if (arr) docListeners[t] = arr.filter((x) => x !== fn);
  },
};
own.window = {
  matchMedia: () => ({ matches: false }),
};
own.location = { reload: () => {} };
own.navigator = { onLine: true };

afterAll(() => {
  own.document = prevDoc;
  own.location = prevLoc;
  own.window = prevWin;
  own.HTMLElement = prevHtmlEl;
  own.navigator = prevNav;
});

const turn = async (): Promise<void> => { for (let i = 0; i < 8; i++) await Promise.resolve(); };

function makeHost(state = "connected") {
  let st = state;
  const listeners: Array<(s: string) => void> = [];
  return {
    setState(next: string) { st = next; for (const fn of listeners) fn(next); },
    host: {
      hub: {
        getState: () => st,
        onState: (fn: (s: string) => void) => { listeners.push(fn); return () => {}; },
      } as any,
      onProjectAdded: () => {},
      onCloneDone: () => {},
    },
  };
}

describe("LazyAddProjectDialog", () => {
  test.each([{ mode: "clone" as const, repo: "org/repo" }, { project: "p3" }])(
    "a press while loading is not lost and does not open twice (%j)", async (target) => {
    const { LazyAddProjectDialog, resetAddProjectChunkCacheForTests } = await import("../src/addproject-lazy");
    resetAddProjectChunkCacheForTests();
    const root = new El("div");
    const { host } = makeHost();

    let resolveLoad!: (m: AddProjectChunkModule) => void;
    let loadCalls = 0;
    let constructed = 0;
    const opened: unknown[] = [];

    class FakeAddProjectDialog {
      private _open = false;
      constructor() { constructed++; }
      open(opts: unknown) { this._open = true; opened.push(opts); }
      isOpen() { return this._open; }
      escape() { this._open = false; }
      refreshLocale() {}
      reconcile() {}
      handleFrame() {}
    }

    const lazy = new LazyAddProjectDialog(root as unknown as HTMLElement, host, () => {
      loadCalls++;
      return new Promise<AddProjectChunkModule>((r) => { resolveLoad = r; });
    });

    lazy.open({ mode: "folder" });
    lazy.open(target);
    expect(loadCalls).toBe(1);
    expect(lazy.isOpen()).toBe(true);
    expect(root.has("addproject-chunk-loading")).toBe(true);

    resolveLoad({ AddProjectDialog: FakeAddProjectDialog as unknown as AddProjectChunkModule["AddProjectDialog"] });
    await turn();

    expect(constructed).toBe(1);
    expect(opened).toEqual([target]);
    expect(root.has("addproject-chunk-loading")).toBe(false);
    expect(lazy.isOpen()).toBe(true);
  });

  test("failed load shows retry and a second press tries again and succeeds", async () => {
    const { LazyAddProjectDialog, resetAddProjectChunkCacheForTests } = await import("../src/addproject-lazy");
    resetAddProjectChunkCacheForTests();
    const root = new El("div");
    const { host } = makeHost("offline");

    let attempts = 0;
    const opened: unknown[] = [];

    class FakeAddProjectDialog {
      private _open = false;
      open(opts: unknown) { this._open = true; opened.push(opts); }
      isOpen() { return this._open; }
      escape() { this._open = false; }
      refreshLocale() {}
      reconcile() {}
      handleFrame() {}
    }

    const lazy = new LazyAddProjectDialog(root as unknown as HTMLElement, host, async () => {
      attempts++;
      if (attempts === 1) throw new Error("network down");
      return { AddProjectDialog: FakeAddProjectDialog as unknown as AddProjectChunkModule["AddProjectDialog"] };
    });

    lazy.open({ mode: "folder" });
    await turn();
    expect(attempts).toBe(1);
    expect(root.has("addproject-chunk-failed")).toBe(true);

    lazy.open({ mode: "folder" });
    await turn();
    expect(attempts).toBe(2);
    expect(opened).toEqual([{ mode: "folder" }]);
    expect(root.has("addproject-chunk-failed")).toBe(false);
  });
});

test("a refused move stays readable and the same button confirms the same folder", async () => {
  const { AddProjectDialog } = await import("../src/addproject");
  const root = new El("div");
  const why = "/new has a different Git history. Choose this folder again within five minutes to confirm the move.";
  const choices: unknown[] = [];
  const dialog = new AddProjectDialog(root as unknown as HTMLElement, {
    onProjectAdded: () => {}, onCloneDone: () => {},
    hub: {
      hasFeature: () => false,
      async rpc(method: string, params: unknown) {
        if (method === "dirs.list") return { path: "/new", dirs: [] };
        expect(method).toBe("project.move");
        choices.push(params);
        if (choices.length === 1) throw new Error(why);
        return {};
      },
    } as any,
  });
  dialog.open({project: "p1"});
  await Bun.sleep(0);
  const button = root.all().find(e => e.attrs["data-testid"] === "folder-act")!;
  button.listeners.click[0]();
  await Bun.sleep(0);
  expect(dialog.isOpen()).toBe(true);
  expect(root.all().find(e => e.textContent === why)!.className).not.toContain("bp-hidden");
  expect(button.disabled).toBe(false);
  button.listeners.click[0]();
  await Bun.sleep(0);
  expect(choices).toEqual(Array(2).fill({project:"p1", path:"/new"}));
  expect(dialog.isOpen()).toBe(false);
});
