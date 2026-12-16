import { afterEach, beforeEach, describe, expect, mock, test } from "bun:test";

mock.module("virtual:i18n", () => ({ CATALOGS: {} }));

type Listener = (ev: Record<string, unknown>) => void;

class StubEl {
  tagName: string;
  className = "";
  textContent = "";
  type = "";
  title = "";
  src = "";
  alt = "";
  placeholder = "";
  value = "";
  autocomplete = "";
  attrs: Record<string, string> = {};
  dataset: Record<string, string> = {};
  style: Record<string, string> = {};
  children: StubEl[] = [];
  listeners: Record<string, Listener[]> = {};
  private classes = new Set<string>();
  classList = {
    add: (...cs: string[]) => cs.forEach((c) => this.classes.add(c)),
    remove: (...cs: string[]) => cs.forEach((c) => this.classes.delete(c)),
    contains: (c: string) => this.classes.has(c),
  };
  constructor(tag: string) { this.tagName = tag.toUpperCase(); }
  set innerHTML(_v: string) { this.children = []; this.textContent = ""; }
  setAttribute(k: string, v: string): void {
    this.attrs[k] = v;
    if (k.startsWith("data-")) {
      const camel = k.slice(5).replace(/-([a-z])/g, (_, ch: string) => ch.toUpperCase());
      this.dataset[camel] = v;
    }
  }
  getAttribute(k: string): string | null { return this.attrs[k] ?? null; }
  append(...nodes: Array<StubEl | string>): void {
    for (const n of nodes) {
      if (typeof n === "string") this.textContent += n;
      else this.children.push(n);
    }
  }
  appendChild(n: StubEl): StubEl { this.children.push(n); return n; }
  addEventListener(ev: string, fn: Listener): void { (this.listeners[ev] ??= []).push(fn); }
  click(): void { (this.listeners.click ?? []).forEach((fn) => fn({ preventDefault() {} })); }
  fire(ev: string, data: Record<string, unknown> = {}): void {
    (this.listeners[ev] ?? []).forEach((fn) => fn({ preventDefault() {}, ...data }));
  }
  findAll(pred: (n: StubEl) => boolean, out: StubEl[] = []): StubEl[] {
    if (pred(this)) out.push(this);
    for (const c of this.children) c.findAll(pred, out);
    return out;
  }
  byTestId(id: string): StubEl | undefined {
    return this.findAll((n) => n.attrs["data-testid"] === id)[0];
  }
}

const winListeners: Record<string, Listener[]> = {};
let savedDoc: unknown;
let savedWin: unknown;
beforeEach(() => {
  savedDoc = (globalThis as unknown as Record<string, unknown>).document;
  savedWin = (globalThis as unknown as Record<string, unknown>).window;
  for (const k of Object.keys(winListeners)) delete winListeners[k];
  const body = new StubEl("body");
  const docEl = new StubEl("html");
  (globalThis as unknown as Record<string, unknown>).document = {
    body,
    documentElement: docEl,
    createElement: (tag: string) => new StubEl(tag),
    createElementNS: (_ns: string, tag: string) => new StubEl(tag),
  };
  (globalThis as unknown as Record<string, unknown>).window = {
    addEventListener: (ev: string, fn: Listener) => { (winListeners[ev] ??= []).push(fn); },
    open: () => null,
  };
});
afterEach(() => {
  const g = globalThis as unknown as Record<string, unknown>;
  if (savedDoc === undefined) delete g.document;
  else g.document = savedDoc;
  if (savedWin === undefined) delete g.window;
  else g.window = savedWin;
});

const { OnboardOverlay, renderOnboardTour } = await import("../src/onboard");

describe("Web onboarding 3-step parity", () => {
  test("Step 1 Welcome combines equal-weight Enterprise/Local cards, usage toggle, and 0.14 import rows", () => {
    const host = new StubEl("div");
    const actions: Array<[string, string]> = [];
    renderOnboardTour(
      host as unknown as HTMLElement,
      {
        id: "welcome",
        step: 0,
        count: 3,
        counter: "1 of 3",
        title: "Welcome to Backplane",
        body: "Agents that design boards, schematics, and mechanical parts with you.",
        focal: true,
        next: "",
        back: "Back",
        skip: "",
        end: "",
        first: true,
        choice_cards: [
          { id: "enterprise", icon: "cloud", title: "Backplane Enterprise", desc: "Org managed.", cta: "Sign in", action: "ob-cloud-mode", value: "enterprise" },
          { id: "local", icon: "computer", title: "Local", desc: "No account needed.", cta: "Continue", action: "ob-cloud-local", value: "" },
        ],
        rows: [
          { label: "Data folder", note: "/h/.backplane/hub" },
          { label: "Share anonymous usage", buttons: [{ label: "On", action: "ob-usage", value: "on", on: true }, { label: "Off", action: "ob-usage", value: "off", on: false }] },
          { label: "Backplane 0.14", note: "0.14 data found.", buttons: [{ label: "Count", action: "ob-import", value: "scan", on: true }] },
        ],
        steps: [
          { id: "welcome", title: "Welcome", state: "todo" },
          { id: "setup", title: "Agents and tools", state: "todo" },
          { id: "start", title: "Start building", state: "todo" },
        ],
      },
      {
        onAction: (a, v) => actions.push([a, v]),
        onFieldChange: () => {},
      },
    );

    expect(host.byTestId("ob-card-enterprise")).toBeDefined();
    expect(host.byTestId("ob-card-local")).toBeDefined();
    host.byTestId("ob-card-btn-local")!.click();
    expect(actions).toContainEqual(["ob-cloud-local", ""]);

    host.byTestId("ob-usage-toggle")!.click();
    expect(actions).toContainEqual(["ob-usage", "off"]);

    // 0.14 import row rendered below cards
    const importBtn = host.findAll((n) => n.attrs["data-action"] === "ob-import")[0];
    expect(importBtn).toBeDefined();
    importBtn.click();
    expect(actions).toContainEqual(["ob-import", "scan"]);
  });

  test("Step 2 Agents & tools mounts inline Connect panel and triggers Refresh", () => {
    const host = new StubEl("div");
    const actions: Array<[string, string]> = [];
    let mountedProvider = "";
    renderOnboardTour(
      host as unknown as HTMLElement,
      {
        id: "setup",
        step: 1,
        count: 3,
        counter: "2 of 3",
        title: "Agents and tools",
        body: "Connect one coding agent and check your CAD tools.",
        refresh_action: "ob-check",
        panel: "claude",
        next: "Skip step",
        back: "Back",
        skip: "",
        end: "",
        first: false,
        rows: [
          { label: "Claude Code", note: "Not connected.", buttons: [{ label: "Connect", action: "ob-connect", value: "claude", on: true }] },
          { label: "KiCad", note: "KiCad 10.99 · installed" },
        ],
        steps: [
          { id: "welcome", title: "Welcome", state: "done" },
          { id: "setup", title: "Agents and tools", state: "todo" },
          { id: "start", title: "Start building", state: "todo" },
        ],
      },
      {
        onAction: (a, v) => actions.push([a, v]),
        onFieldChange: () => {},
        mountConnectPanel: (_h, prov) => { mountedProvider = prov; },
      },
    );

    expect(mountedProvider).toBe("claude");
    expect(host.byTestId("ob-connect-panel")?.attrs["data-provider"]).toBe("claude");
    host.byTestId("ob-refresh")!.click();
    expect(actions).toContainEqual(["ob-check", ""]);
  });

  test("Step 3 Start building renders starters, cat picker with real ob-uber actions, QR code, guide, and Skip project", () => {
    const host = new StubEl("div");
    const actions: Array<[string, string]> = [];
    const fields: Array<[string, string]> = [];
    renderOnboardTour(
      host as unknown as HTMLElement,
      {
        id: "start",
        step: 2,
        count: 3,
        counter: "3 of 3",
        title: "Start building",
        body: "Open a project folder and launch your workspace.",
        next: "Create project and open",
        back: "Back",
        skip: "Skip project",
        skip_action: "ob-skip-project",
        end: "",
        first: false,
        starters: ["Create a 2-layer USB-C blinky board", "Review this project and list next steps"],
        guide: [
          { title: "Projects", desc: "Each folder holds your boards, schematics, and code." },
          { title: "Threads", desc: "Each thread runs an agent in its own branch." },
        ],
        rows: [
          { label: "Project folder", fields: [{ name: "obproject", hint: "Folder", value: "~/Backplane/first-board" }] },
          { label: "First task", fields: [{ name: "obfirst", hint: "Describe a board", value: "" }] },
          {
            kind: "cat",
            label: "Name",
            act: "ob-uber",
            color: "#6b9bd2",
            picked: true,
            presets: [{ name: "Copper", color: "#d97757" }, { name: "Sky", color: "#6b9bd2" }],
            fields: [
              { name: "obubername", hint: "Name", value: "Bub" },
              { name: "obubercustom", hint: "#rrggbb", value: "" },
            ],
            go: { label: "Save" },
          },
          { label: "Pair a phone", qr: ["██ ██", " ██  "], qrnote: "Short code ABCD" },
        ],
        steps: [
          { id: "welcome", title: "Welcome", state: "done" },
          { id: "setup", title: "Agents and tools", state: "done" },
          { id: "start", title: "Start building", state: "todo" },
        ],
      },
      {
        onAction: (a, v) => actions.push([a, v]),
        onFieldChange: (n, v) => fields.push([n, v]),
      },
    );

    // Starter chip fills prompt via ob-starter
    host.byTestId("ob-starter-0")!.click();
    expect(actions).toContainEqual(["ob-starter", "Create a 2-layer USB-C blinky board"]);

    // Cat picker sends real ob-uber actions (never broken obubercolor field)
    host.byTestId("ob-cat-swatch-#d97757")!.click();
    expect(actions).toContainEqual(["ob-uber", "color\u001f#d97757"]);
    host.byTestId("ob-cat-shuffle")!.click();
    expect(actions).toContainEqual(["ob-uber", "shuffle"]);
    host.byTestId("ob-cat-auto")!.click();
    expect(actions).toContainEqual(["ob-uber", "auto"]);
    host.byTestId("ob-cat-save")!.click();
    expect(actions).toContainEqual(["ob-uber", "go"]);

    // Enter inside obfirst submits ob-finish
    const firstInput = host.findAll((n) => n.attrs["data-field"] === "obfirst")[0];
    expect(firstInput).toBeDefined();
    firstInput.value = "build a buck converter";
    firstInput.fire("input");
    expect(fields).toContainEqual(["obfirst", "build a buck converter"]);
    firstInput.fire("keydown", { key: "Enter" });
    expect(actions).toContainEqual(["ob-finish", ""]);

    // QR code & Quick Guide rendered
    expect(host.byTestId("ob-qr")?.textContent).toContain("██ ██");
    expect(host.byTestId("ob-guide")?.children.length).toBe(2);

    // Skip project sends skip_action ("ob-skip-project")
    host.byTestId("ob-skip")!.click();
    expect(actions).toContainEqual(["ob-skip-project", ""]);
  });

  test("OnboardOverlay surfaces resume banner and delivers smart landing target on finish", async () => {
    let landed: unknown = null;
    let resumeSeen: unknown = null;
    const calls: Array<{ m: string; p: Record<string, unknown> }> = [];
    const overlay = new OnboardOverlay({
      rpc: async (m, p) => {
        calls.push({ m, p });
        if (m === "onboard.view") {
          return {
            tour: {
              id: "start", step: 2, count: 3, counter: "3 of 3", title: "Start building", body: "",
              next: "Create project and open", back: "Back", skip: "Skip project", skip_action: "ob-skip-project",
              end: "", first: false, steps: [],
            },
            resume: null,
          };
        }
        return {
          tour: null,
          resume: null,
          ended: true,
          land: { kind: "thread", id: "t-first-1" },
          drafts: {},
        };
      },
      onClose: (land) => { landed = land; },
      onOpenAccounts: () => {},
      onResumeChange: (r) => { resumeSeen = r; },
    });

    await overlay.refresh();
    expect(overlay.isOpen()).toBe(true);
    expect(resumeSeen).toBeNull();

    // Pressing Enter outside an input fires ob-next and closes with smart landing target
    for (const fn of winListeners.keydown ?? []) {
      fn({ key: "Enter", target: { tagName: "DIV" }, preventDefault() {} });
    }
    await new Promise((r) => setTimeout(r, 10));
    expect(calls.some((c) => c.m === "onboard.act" && c.p.action === "ob-next")).toBe(true);
    expect(overlay.isOpen()).toBe(false);
    expect(landed).toEqual({ kind: "thread", id: "t-first-1" });
  });
});
