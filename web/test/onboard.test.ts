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

const { OnboardOverlay, renderOnboardTour, recheckOnReturn } = await import("../src/onboard");

describe("Web onboarding 3-step parity", () => {

  test("Step 3 names the assistant in an empty box of its own, and Enter there launches", () => {
    const host = new StubEl("div");
    const actions: Array<[string, string]> = [];
    const fields: Array<[string, string]> = [];
    const role = "Often the main way to use Backplane. Talk to it directly to create and coordinate threads across your projects. Its persistent memory keeps your projects, preferences, and context over time.";
    renderOnboardTour(
      host as unknown as HTMLElement,
      {
        id: "start", step: 2, count: 3, counter: "3 of 3", title: "Start building", body: "",
        next: "Create project and open", back: "Back", skip: "Skip project", skip_action: "ob-skip-project", end: "", first: false, steps: [],
        rows: [
          { label: "Project folder", fields: [{ name: "obproject", hint: "Folder", value: "~/Backplane/first-board" }] },
          { label: "Your assistant", note: role, buttons: [{ label: "Customize", action: "ob-extra", value: "uber", on: false }] },
          { label: "Name", note: "Left blank, it is named Assistant.", fields: [{ name: "obubername", hint: "Name your assistant", value: "" }] },
        ],
      },
      { onAction: (a, v) => actions.push([a, v]), onFieldChange: (n, v) => fields.push([n, v]) },
    );
    const notes = host.findAll((n) => n.className === "bp-ob-row-note").map((n) => n.textContent);
    expect(notes).toContain(role);
    expect(notes).toContain("Left blank, it is named Assistant.");
    const name = host.findAll((n) => n.attrs["data-field"] === "obubername")[0];
    expect([name.value, name.placeholder, name.type]).toEqual(["", "Name your assistant", "text"]);
    name.value = "Mochi";
    name.fire("input");
    expect(fields).toContainEqual(["obubername", "Mochi"]);
    name.fire("keydown", { key: "Enter" });
    expect(actions).toEqual([["ob-finish", ""]]);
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

  test("Cloud Hub onboarding renders live 5-step progress stepper, retry recovery, and One Bub / Create Cloud Hub actions", () => {
    const host = new StubEl("div");
    const actions: Array<[string, string]> = [];
    const opened: string[] = [];

    // Signed-in with failed pairing: shows 5-step stepper, elapsed timer, and Retry action
    renderOnboardTour(
      host as unknown as HTMLElement,
      {
        id: "welcome", step: 0, count: 3, counter: "1 of 3", title: "Backplane Enterprise", body: "",
        focal: true, next: "", back: "Back", skip: "", end: "", first: false, steps: [],
        enterprise_form: {
          mode: "signed_in",
          who: "alex@example.com · Acme",
          cloud_progress: {
            phase: "failed",
            failedStep: 3,
            elapsedMs: 35000,
            error: "Cloud Hub did not respond in time.",
            action: "enterprise-vm-connect",
            actionValue: "vm-99",
          },
        },
      },
      { onAction: (a, v) => actions.push([a, v]), onFieldChange: () => {}, onOpenUrl: (u) => opened.push(u) },
    );

    const stepper = host.findAll((n) => n.attrs["data-testid"] === "ob-cloud-stepper")[0];
    expect(stepper).toBeTruthy();
    expect(host.findAll((n) => n.attrs["data-testid"] === "ob-cloud-elapsed")[0]?.textContent).toBe("35s");
    expect(host.findAll((n) => n.attrs["data-testid"] === "ob-cloud-step-booting")[0]?.attrs["data-state"]).toBe("done");
    expect(host.findAll((n) => n.attrs["data-testid"] === "ob-cloud-step-pairing")[0]?.attrs["data-state"]).toBe("failed");

    host.findAll((n) => n.attrs["data-testid"] === "ob-ef-retry")[0].fire("click");
    expect(actions).toEqual([["enterprise-vm-connect", "vm-99"]]);

    // Signed-in with Create Cloud Hub + One Bub CTA
    actions.length = 0;
    renderOnboardTour(
      host as unknown as HTMLElement,
      {
        id: "welcome", step: 0, count: 3, counter: "1 of 3", title: "Backplane Enterprise", body: "",
        focal: true, next: "Next", back: "Back", skip: "", end: "", first: false, steps: [],
        enterprise_form: {
          mode: "signed_in",
          who: "alex@example.com · Acme",
          can_create_hub: true,
          one_bub_action: "alwayson-move",
          one_bub_value: "vm-99",
          cloud_progress: { phase: "ready", step: 4, elapsedMs: 48000 },
        },
      },
      { onAction: (a, v) => actions.push([a, v]), onFieldChange: () => {}, onOpenUrl: (u) => opened.push(u) },
    );
    expect(host.findAll((n) => n.attrs["data-testid"] === "ob-cloud-step-ready")[0]?.attrs["data-state"]).toBe("done");
    host.findAll((n) => n.attrs["data-testid"] === "ob-ef-create-hub")[0].fire("click");
    host.findAll((n) => n.attrs["data-testid"] === "ob-ef-one-bub")[0].fire("click");
    expect(actions).toEqual([["enterprise-vm-create", ""], ["alwayson-move", "vm-99"]]);

    // Waiting mode blocks unsafe non-HTTPS / userinfo URLs
    renderOnboardTour(
      host as unknown as HTMLElement,
      {
        id: "welcome", step: 0, count: 3, counter: "1 of 3", title: "Finish in your browser", body: "",
        focal: true, next: "", back: "Back", skip: "", end: "", first: false, steps: [],
        enterprise_form: {
          mode: "waiting",
          open_url: "https://enterprise.backplaneworks.com@evil.example/oauth",
          cloud_progress: { phase: "signing_in", step: 0 },
        },
      },
      { onAction: () => {}, onFieldChange: () => {}, onOpenUrl: (u) => opened.push(u) },
    );
    expect(host.findAll((n) => n.attrs["data-testid"] === "ob-cloud-step-signing_in")[0]?.attrs["data-state"]).toBe("active");
    host.findAll((n) => n.tagName === "BUTTON" && n.textContent === "Open sign-in page")[0].fire("click");
    expect(opened).toEqual([]);
  });
});
