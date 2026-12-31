import { afterAll, describe, expect, mock, test } from "bun:test";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import type { SwarmChunkModule } from "../src/swarm-lazy";

mock.module("virtual:i18n", () => ({ CATALOGS: {} }));

class El {
  className = "";
  type = "";
  textContent = "";
  attrs: Record<string, string> = {};
  kids: El[] = [];
  press: Array<(e?: unknown) => void> = [];
  parent: El | null = null;
  constructor(readonly tag: string) {}
  setAttribute(k: string, v: string): void { this.attrs[k] = v; }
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
  }
  addEventListener(_: string, fn: (e?: unknown) => void): void { this.press.push(fn); }
  all(): El[] { return [this, ...this.kids.flatMap((k) => k.all())]; }
  has(id: string): boolean { return this.all().some((e) => e.attrs["data-testid"] === id); }
  button(text: string): El | undefined { return this.all().find((e) => e.tag === "button" && e.textContent === text); }
  text(): string { return this.all().map((e) => e.textContent).join(" "); }
}

const own = globalThis as Record<string, unknown>;
const prevDoc = own.document, prevLoc = own.location;
let reloads = 0;
own.document = { createElement: (t: string) => new El(t) };
own.location = { reload: () => { reloads++; } };
afterAll(() => { own.document = prevDoc; own.location = prevLoc; });

const turn = async (): Promise<void> => { for (let i = 0; i < 8; i++) await Promise.resolve(); };
let copy = 0;

function makeCallbacks(hubState = "connected") {
  let state = hubState;
  const listeners: Array<(s: string) => void> = [];
  return {
    setState(s: string) { state = s; for (const fn of listeners) fn(s); },
    cb: {
      onLoadRaw: async () => ({}),
      onPost: async () => {},
      onAct: async () => {},
      onOpenThread: () => {},
      onOpenLink: () => {},
      getHubState: () => state,
      onHubState: (fn: (s: string) => void) => { listeners.push(fn); },
    },
  };
}

describe("LazySwarmView", () => {
  test("a press while loading is not lost and does not open twice", async () => {
    const { LazySwarmView } = await import(`../src/swarm-lazy.ts?${copy++}`) as typeof import("../src/swarm-lazy");
    const container = new El("div");
    const { cb } = makeCallbacks();

    let resolveLoad!: (m: SwarmChunkModule) => void;
    let loadCalls = 0;
    const opened: string[] = [];
    let constructed = 0;

    class FakeSwarmView {
      constructor() { constructed++; }
      open(id: string) { opened.push(id); }
      hide() {}
      currentRoom() { return null; }
      refresh() { return Promise.resolve(); }
      connected() {}
      removePost() {}
    }

    const lazy = new LazySwarmView(container as unknown as HTMLElement, cb, () => {
      loadCalls++;
      return new Promise<SwarmChunkModule>((r) => { resolveLoad = r; });
    });

    lazy.open("room-1");
    lazy.open("room-1");
    expect(loadCalls).toBe(1);
    expect(container.has("swarm-chunk-loading")).toBe(true);

    resolveLoad({
      SwarmView: FakeSwarmView as unknown as SwarmChunkModule["SwarmView"],
      parseSwarmBoard: ((x: unknown) => x) as unknown as SwarmChunkModule["parseSwarmBoard"],
    });
    await turn();

    expect(constructed).toBe(1);
    expect(opened).toEqual(["room-1"]);
    expect(container.has("swarm-chunk-loading")).toBe(false);
  });

  test("hide while loading cancels opening when the chunk arrives", async () => {
    const { LazySwarmView } = await import(`../src/swarm-lazy.ts?${copy++}`) as typeof import("../src/swarm-lazy");
    const container = new El("div");
    const { cb } = makeCallbacks();

    let resolveLoad!: (m: SwarmChunkModule) => void;
    const opened: string[] = [];
    class FakeSwarmView {
      open(id: string) { opened.push(id); }
      hide() {}
      currentRoom() { return null; }
      refresh() { return Promise.resolve(); }
      connected() {}
      removePost() {}
    }

    const lazy = new LazySwarmView(container as unknown as HTMLElement, cb, () => new Promise<SwarmChunkModule>((r) => { resolveLoad = r; }));
    lazy.open("room-1");
    lazy.hide();
    expect(container.has("swarm-chunk-loading")).toBe(false);

    resolveLoad({
      SwarmView: FakeSwarmView as unknown as SwarmChunkModule["SwarmView"],
      parseSwarmBoard: ((x: unknown) => x) as unknown as SwarmChunkModule["parseSwarmBoard"],
    });
    await turn();
    expect(opened).toEqual([]);
  });

  test("a failed load shows an error and a second press retries with a new attempt and succeeds", async () => {
    const { LazySwarmView } = await import(`../src/swarm-lazy.ts?${copy++}`) as typeof import("../src/swarm-lazy");
    const container = new El("div");
    const { cb } = makeCallbacks("disconnected");

    const attemptsSeen: number[] = [];
    const opened: string[] = [];
    class FakeSwarmView {
      open(id: string) { opened.push(id); }
      hide() {}
      currentRoom() { return null; }
      refresh() { return Promise.resolve(); }
      connected() {}
      removePost() {}
    }

    const lazy = new LazySwarmView(container as unknown as HTMLElement, cb, async (attempt) => {
      attemptsSeen.push(attempt);
      if (attempt === 0) throw new TypeError("Failed to fetch dynamically imported module");
      return {
        SwarmView: FakeSwarmView as unknown as SwarmChunkModule["SwarmView"],
        parseSwarmBoard: ((x: unknown) => x) as unknown as SwarmChunkModule["parseSwarmBoard"],
      };
    });

    lazy.open("room-2");
    await turn();
    expect(container.has("swarm-chunk-failed")).toBe(true);
    expect(container.button("Retry")).toBeDefined();

    lazy.open("room-2");
    await turn();
    expect(attemptsSeen).toEqual([0, 1]);
    expect(opened).toEqual(["room-2"]);
    expect(container.has("swarm-chunk-failed")).toBe(false);
  });

  test("a stale-build SyntaxError offers Reload and clicking it reloads", async () => {
    const { LazySwarmView } = await import(`../src/swarm-lazy.ts?${copy++}`) as typeof import("../src/swarm-lazy");
    const container = new El("div");
    const { cb } = makeCallbacks("connected");
    reloads = 0;

    const lazy = new LazySwarmView(container as unknown as HTMLElement, cb, async () => {
      throw new SyntaxError("Unexpected token '<'");
    });

    lazy.open("room-3");
    await turn();
    expect(container.has("swarm-chunk-failed")).toBe(true);
    const btn = container.button("Reload");
    expect(btn).toBeDefined();
    btn!.press[0]!();
    expect(reloads).toBe(1);
  });

  test("built bundles: app.js has no SwarmView implementation and swarm.js shares app.js exports", () => {
    const appJs = readFileSync(join(import.meta.dir, "../dist/assets/app.js"), "utf8");
    const swarmJs = readFileSync(join(import.meta.dir, "../dist/assets/swarm.js"), "utf8");
    expect(appJs).not.toContain("swarm-board-posts");
    expect(appJs).not.toContain("swarm-add-member");
    expect(swarmJs).toContain('from"./app.js"');
  });
});
