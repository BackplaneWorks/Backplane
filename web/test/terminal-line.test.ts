import { afterEach, beforeEach, expect, mock, test } from "bun:test";
import { NO_LINE, SHELL_ENDED } from "../src/viewers/terminal-line";

/** The page, xterm and the hub in plain objects: as much of each as the two terminals use. */
class El {
  textContent = ""; className = ""; value = ""; hidden = false; disabled = false; title = ""; type = ""; selected = false; href = ""; rel = ""; id = "";
  clientHeight = 200; offsetHeight = 20; offsetTop = 30; style: Record<string, string> = {}; children: El[] = []; parent: El | null = null;
  private on = new Map<string, Array<() => void>>();
  classList = { add() {}, remove() {}, toggle() {} };
  constructor(readonly tag: string) {}
  setAttribute() {}
  addEventListener(e: string, f: () => void) { this.on.set(e, [...(this.on.get(e) ?? []), f]); }
  removeEventListener() {}
  appendChild(c: El) { c.parent = this; this.children.push(c); return c; }
  append(...cs: El[]) { for (const c of cs) this.appendChild(c); }
  after(c: El) { this.parent!.appendChild(c); }
  replaceChildren(...cs: El[]) { this.children = []; this.append(...cs); }
  contains(c: El) { return this.all().includes(c); }
  get tagName() { return this.tag.toUpperCase(); }
  querySelector(): El { return this; }
  all(): El[] { return [this, ...this.children.flatMap((c) => c.all())]; }
  click() { for (const f of this.on.get("click") ?? []) f(); }
}
let terms: FakeTerm[] = [];
class FakeTerm {
  rows = 24; cols = 80; options = {}; modes = {}; screen = ""; focused = 0; type: (s: string) => void = () => {};
  buffer = { active: { type: "normal", cursorX: 0, cursorY: 0, baseY: 0, viewportY: 0, getLine: () => undefined } };
  constructor() { terms.push(this); }
  loadAddon() {} open() {} dispose() {}
  reset() { this.screen = ""; }
  write(b: Uint8Array) { this.screen += new TextDecoder().decode(b); }
  focus() { this.focused++; }
  paste(s: string) { this.type(s); }
  onData(f: (s: string) => void) { this.type = f; return { dispose() {} }; }
}
mock.module("../vendor/xterm/xterm.js", () => ({ Terminal: FakeTerm }));
mock.module("../vendor/xterm/addon-fit.js", () => ({ FitAddon: class { fit() {} } }));
const { mountTerminalPane } = await import("../src/viewers/terminal");
const { mountInlineTerminalCard } = await import("../src/viewers/inline-terminal");

const g = globalThis as Record<string, unknown>, NAMES = ["document", "window", "ResizeObserver", "requestAnimationFrame", "cancelAnimationFrame"];
const had: Record<string, unknown> = {};
let later: Array<() => void> = [];
beforeEach(() => {
  terms = []; later = [];
  for (const n of NAMES) had[n] = g[n];
  const on: Array<[string, (e: object) => void]> = [];
  g.document = { activeElement: null, addEventListener: (k: string, f: (e: object) => void) => on.push([k, f]), removeEventListener: (_: string, f: unknown) => { for (let i = on.length; i--;) if (on[i][1] === f) on.splice(i, 1); }, dispatch: (k: string, target: object) => { for (const [kind, f] of on) if (kind === k) f({ target }); }, listeners: () => on.length, createElement: (t: string) => new El(t), createElementNS: (_: string, t: string) => new El(t), getElementById: () => new El("link"), head: new El("head") };
  g.window = Object.assign(new EventTarget(), { setTimeout: (f: () => void) => later.push(f), clearTimeout() {} });
  g.ResizeObserver = class { observe() {} disconnect() {} };
  g.requestAnimationFrame = () => 1; g.cancelAnimationFrame = () => {};
});
afterEach(() => { for (const n of NAMES) g[n] = had[n]; });
const settle = async () => { for (let i = 0; i < 30; i++) await Promise.resolve(); };
const b64 = (s: string) => btoa(s);

/** Shells by key with their screens; `state` as ws.ts says it, a request without a connection is refused at once as there. */
function hub(state = "connected") {
  const on = new Set<(s: string) => void>();
  const h = {
    state, shells: new Map<string, string>(), asked: [] as string[], written: [] as string[], fail: "",
    getState: () => h.state, frame: (_: object) => {}, onFrame: (f: (x: object) => void) => { h.frame = f; return () => {}; }, onState: (f: (s: string) => void) => { on.add(f); return () => on.delete(f); },
    go: async (s: string) => { h.state = s; for (const f of on) f(s); await settle(); },
    rpc: async (m: string, p: Record<string, string>) => {
      if (h.state !== "connected") throw new Error("Not connected to hub");
      h.asked.push(m);
      if (h.fail) throw new Error(h.fail);
      if (m === "term.new") { const key = p.chat ?? "s:p:1"; if (!h.shells.has(key)) h.shells.set(key, "$ "); return { key }; }
      if (m === "term.watch") { if (!h.shells.has(p.key)) throw new Error("no such terminal"); const b = h.shells.get(p.key)!; return { b: b64(b), g: 7, o: b.length, state: "running" }; }
      if (m === "term.write") h.written.push(`${p.key}:${atob(p.b)}`);
      return {};
    },
  };
  return h;
}
type Hub = ReturnType<typeof hub>;
async function look(mount: (stage: El) => void) {
  const stage = new El("div");
  mount(stage);
  await settle();
  const notice = () => stage.all().find((e) => e.className === "bp-term-line")!;
  return { term: terms.at(-1)!, said: () => notice().hidden ? "" : notice().all().map((e) => e.textContent).join(""), press: async () => { notice().all().find((e) => e.tag === "button")!.click(); await settle(); },
    state: () => stage.all().find((e) => e.className.startsWith("bp-inline-term-state") || e.className === "bp-term-status")!.textContent };
}
const pane = (h: Hub, thread = "t1") => look((s) => { mountTerminalPane(s as never, { hub: h } as never, thread, false); });
const card = (h: Hub, state = "running") => look((s) => { mountInlineTerminalCard(s as never, { id: "x1", key: "x:t1:x1", title: "Login", state, hub: h as never, initialLight: false }); });

test("the pane: no keys and no paste without a connection, then the same shell and the focus left alone", async () => {
  const h = hub(), p = await pane(h);
  p.term.type("a");
  await h.go("reconnecting");
  expect(p.said()).toBe(NO_LINE);
  const focused = p.term.focused;
  p.term.type("b"); p.term.paste("c");
  h.shells.set("t1", "$ a\nmore");
  await h.go("connected");
  expect([p.said(), p.term.screen, p.term.focused]).toEqual(["", "$ a\nmore", focused]);
  p.term.type("d");
  expect(h.written).toEqual(["t1:a", "t1:d"]);
});

test("the pane: the shell ended meanwhile is said, none is started until the button is pressed", async () => {
  const h = hub(), p = await pane(h);
  await h.go("reconnecting");
  h.shells.clear(); h.asked = [];
  await h.go("connected");
  expect([p.said(), h.asked]).toEqual([SHELL_ENDED + "Start a new shell", ["term.watch"]]);
  p.term.type("x");
  expect(h.written).toEqual([]);
  await p.press();
  expect([p.said(), p.term.screen]).toEqual(["", "$ "]);
});

test("the pane opened without a connection says so and starts its shell when there is one", async () => {
  const h = hub("reconnecting"), p = await pane(h);
  expect(p.said()).toBe(NO_LINE);
  await h.go("connecting");
  await h.go("connected");
  expect([p.said(), p.term.screen, h.asked]).toEqual(["", "$ ", ["term.new", "term.watch"]]);
  p.term.type("a");
  expect(h.written).toEqual(["t1:a"]);
});

test("the pane opened for a certain shell without a connection gets that one", async () => {
  const h = hub("reconnecting");
  h.shells.set("x:t1:x1", "login: ");
  Object.assign(g.window as object, { bpTermFocusKey: { key: "x:t1:x1", title: "Login" } });
  const p = await pane(h);
  expect(p.said()).toBe(NO_LINE);
  await h.go("connected");
  expect([p.said(), p.term.screen, h.asked]).toEqual(["", "login: ", ["term.watch"]]);
});

test("the pane whose first request failed while connected is healed by the next reconnect", async () => {
  for (const at of ["term.new", "term.watch"]) {
    const h = hub(), rpc = h.rpc;
    h.rpc = async (m, p) => { if (m === at) throw new Error(`RPC timeout: ${m}`); return rpc(m, p); };
    const p = await pane(h);
    expect(p.state()).toBe(`RPC timeout: ${at}`);
    h.rpc = rpc;
    await h.go("reconnecting"); await h.go("connected");
    expect([p.said(), p.term.screen]).toEqual(["", "$ "]);
    p.term.type("a");
    expect(h.written).toEqual(["t1:a"]);
  }
});

test("a hub that has just started and has no terminals yet is asked again", async () => {
  const h = hub(), p = await pane(h);
  await h.go("reconnecting");
  h.fail = "terminals are not available";
  await h.go("connected");
  expect(p.said()).toBe(NO_LINE);
  h.fail = "";
  for (const f of later.splice(0)) f();
  await settle();
  expect([p.said(), p.term.screen]).toEqual(["", "$ "]);
});

test("the card: the same shell goes on, one that ended is said to have", async () => {
  const h = hub();
  h.shells.set("x:t1:x1", "login: ");
  const c = await card(h);
  await h.go("reconnecting");
  expect(c.said()).toBe(NO_LINE);
  c.term.type("lost");
  await h.go("connected");
  c.term.type("kept");
  expect([c.said(), c.term.screen, h.written]).toEqual(["", "login: ", ["x:t1:x1:kept"]]);
  await h.go("reconnecting");
  h.shells.clear();
  await h.go("connected");
  expect(c.said()).toBe(SHELL_ENDED);
  c.term.type("x");
  expect(h.written).toHaveLength(1);
});

test("the card made without a connection gets its shell when there is one", async () => {
  const h = hub("connecting");
  h.shells.set("x:t1:x1", "login: ");
  const c = await card(h);
  expect(c.said()).toBe(NO_LINE);
  await h.go("connected");
  expect([c.said(), c.term.screen, c.state()]).toEqual(["", "login: ", "Running"]);
});

test("the card of a shell the hub no longer knew at first says that, not that it ended just now", async () => {
  for (const at of ["connected", "connecting"]) {
    const h = hub(at), c = await card(h);
    await h.go("connected");
    expect([c.said(), c.state()]).toEqual(["", "no such terminal"]);
    await h.go("reconnecting");
    expect(c.said()).toBe("");
  }
});

test("the card whose first request failed while connected is healed by the next reconnect", async () => {
  const h = hub();
  h.shells.set("x:t1:x1", "login: ");
  h.fail = "RPC timeout: term.watch";
  const c = await card(h);
  expect(c.state()).toBe("RPC timeout: term.watch");
  h.fail = "";
  await h.go("reconnecting"); await h.go("connected");
  c.term.type("a");
  expect([c.said(), c.term.screen, c.state(), h.written]).toEqual(["", "login: ", "Running", ["x:t1:x1:a"]]);
});

test("the pane of a thread on another machine: its screen, sent when the size changes, is shown", async () => {
  const h = hub(), rpc = h.rpc, key = "p1~t9", p = await pane(h, key);
  let watched = false, rows = "24";
  h.rpc = async (m, q) => {
    if (m === "term.watch") { watched = true; return { b: "", state: "running" }; }
    if (m === "term.resize" && watched && q.rows !== rows) h.frame({ t: "d", k: "term", key, reset: [80, 24], b: b64("$ far") });
    if (m === "term.new" || m === "term.resize") rows = q.rows;
    return rpc(m, q);
  };
  await h.go("reconnecting"); await h.go("connected");
  expect([p.said(), p.term.screen]).toEqual(["", "$ far"]);
  p.term.type("a");
  expect(h.written).toEqual([`${key}:a`]);
});

test("output that is in the snapshot and comes once more as a push is shown once, in the pane and in the card", async () => {
  for (const open of [(h: Hub) => pane(h, "x:t1:x1"), (h: Hub) => card(h)]) {
    const h = hub(), key = "x:t1:x1", push = (o: number, b: string, g = 7, more = {}) => h.frame({ t: "d", k: "term", key, g, o, b: b64(b), ...more });
    h.shells.set(key, "one two ");
    const p = await open(h);
    push(4, "two ");
    push(4, "two three ");
    push(18, "four ");
    expect(p.term.screen).toBe("one two three four ");
    push(23, "", 7, { state: "running" });
    push(9, "new screen ", 7, { reset: [80, 24] });
    push(20, "goes on ");
    push(0, "another run", 8);
    expect(p.term.screen).toBe("new screen goes on another run");
  }
});

test("the pane whose shell answers late leaves the focus with the field the person types in, and takes it otherwise", async () => {
  const doc = g.document as { activeElement: unknown; dispatch(kind: string, target: object): void; listeners(): number };
  const box = new El("textarea"), row = new El("button");
  // [what the person did while the shell was on its way, whether the terminal has the focus then]
  for (const [did, takes] of [[() => {}, true], [() => { doc.activeElement = box; doc.dispatch("pointerdown", box); doc.dispatch("keydown", box); }, false],
    [() => { doc.activeElement = box; doc.dispatch("pointerdown", box); doc.activeElement = row; doc.dispatch("pointerdown", row); }, true]] as Array<[() => void, boolean]>) {
    doc.activeElement = box; // the box had it before, as after a press of the shortcut
    const h = hub(), rpc = h.rpc;
    let answer = (): void => {};
    const late = new Promise<void>((ok) => { answer = ok; });
    h.rpc = async (m, p) => { if (m === "term.watch") await late; return rpc(m, p); };
    let shut = (): void => {};
    const p = await look((s) => { shut = mountTerminalPane(s as never, { hub: h } as never, "t1", false).destroy; });
    did();
    answer();
    await settle();
    expect([p.term.screen, p.term.focused > 0]).toEqual(["$ ", takes]);
    const n = doc.listeners();
    shut();
    expect(n - doc.listeners()).toBe(2);
  }
});
