import { afterEach, beforeEach, describe, expect, mock, test } from "bun:test";

mock.module("virtual:i18n", () => ({ CATALOGS: {} }));
mock.module("virtual:provider-marks", () => ({ PROVIDER_MARKS: { claude: { viewBox: "0 0 24 24", d: "M0 0h1" } } }));

type Listener = (ev: Record<string, unknown>) => void;

class StubEl {
  tagName: string;
  className = "";
  textContent = "";
  type = "";
  id = "";
  disabled = false;
  open = false;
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
  replaceChildren(...nodes: Array<StubEl | string>): void { this.children = []; this.append(...nodes); }
  append(...nodes: Array<StubEl | string>): void {
    for (const n of nodes) {
      if (typeof n === "string") this.textContent += n;
      else this.children.push(n);
    }
  }
  appendChild(n: StubEl): StubEl { this.children.push(n); return n; }
  addEventListener(ev: string, fn: Listener): void { (this.listeners[ev] ??= []).push(fn); }
  contains(): boolean { return false; }
  querySelector(): null { return null; }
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

const { OnboardOverlay, gateOpen, renderOnboardTour, recheckOnReturn } = await import("../src/onboard");
const pages = await import("./onboard-fixtures");

function draw(tour: unknown): { host: StubEl; actions: Array<[string, string]>; fields: Array<[string, string]> } {
  const host = new StubEl("div");
  const actions: Array<[string, string]> = [];
  const fields: Array<[string, string]> = [];
  renderOnboardTour(host as unknown as HTMLElement, tour as never, { onAction: (a, v) => actions.push([a, v]), onFieldChange: (n, v) => fields.push([n, v]) });
  return { host, actions, fields };
}
const words = (n: StubEl | undefined): string => (n ? n.textContent + n.children.map(words).join(" ") : "");

describe("Web onboarding 3-step parity", () => {
  test("Step 1 lists the tools in order, and one that is missing has a press that gets it", () => {
    const { host, actions } = draw(pages.gated);
    const ids = (g: string) => host.byTestId(`ob-tools-${g}`)!.findAll((n) => (n.attrs["data-testid"] ?? "").startsWith("ob-tool-")).map((n) => n.attrs["data-testid"]);
    expect(ids("electronics")).toEqual(["ob-tool-kicad", "ob-tool-tscircuit", "ob-tool-kicad-blood"]);
    expect(ids("mechanical")).toEqual(["ob-tool-solidcraft", "ob-tool-freecad"]);
    for (const id of ["kicad", "tscircuit", "kicad-blood", "solidcraft", "freecad"]) host.byTestId(`ob-tool-${id}`)!.findAll((n) => n.tagName === "BUTTON")[0].click();
    expect(actions).toEqual(["kicad", "tscircuit", "kicad-blood", "solidcraft", "freecad"].map((v) => ["ob-install", v]));
    const found = draw(pages.configured).host.byTestId("ob-tool-kicad")!;
    expect(found.attrs["data-state"]).toBe("ready");
    expect(words(found)).toContain("10.0.1");
    expect(words(found)).toContain("/usr/bin/kicad");
    expect(found.findAll((n) => n.tagName === "BUTTON")).toEqual([]);
    expect(found.findAll((n) => n.tagName === "IMG").map((n) => [n.attrs["data-logo"], n.src])).toEqual([["kicad", "/assets/tool-kicad.svg"]]);
  });

  test("every agent that is missing installs with one press, and Step 1 has no line under its title", () => {
    const { host, actions } = draw(pages.gated);
    const gone = host.byTestId("ob-agents-missing")!;
    gone.findAll((n) => n.tagName === "BUTTON").forEach((n) => n.click());
    expect(actions).toEqual(["codex", "antigravity", "grok", "muse", "opencode", "pi", "deepseek", "omp"].map((v) => ["ob-install", v]));
    expect(gone.findAll((n) => n.tagName === "A")).toEqual([]);
    expect(host.findAll((n) => n.className === "bp-ob-subhead")).toEqual([]);
  });

  test("no agent set up: Continue is off, says why, and no later step can be reached; one set up turns it on", () => {
    const shut = draw(pages.gated);
    const next = shut.host.byTestId("ob-next")!;
    expect(next.disabled).toBe(true);
    next.click();
    expect(shut.actions).toEqual([]);
    expect(shut.host.byTestId("ob-gate")!.textContent).toBe("Set up at least one agent to continue.");
    expect(["project", "bots"].map((s) => shut.host.byTestId(`ob-rail-${s}`)!.disabled)).toEqual([true, true]);

    const open = draw(pages.configured);
    expect(open.host.byTestId("ob-next")!.disabled).toBe(false);
    expect(open.host.byTestId("ob-gate")).toBeUndefined();
    open.host.byTestId("ob-next")!.click();
    expect(open.actions).toEqual([["ob-next", ""]]);
    // a hub without the gate shuts nothing
    expect([gateOpen({}), gateOpen({ gate: { ok: false } }), gateOpen({ gate: { ok: true } })]).toEqual([true, false, true]);
  });

  test("Enter never leaves a shut step, nor from a button that has the keyboard", async () => {
    let tour: unknown = pages.gated;
    const acts: unknown[] = [];
    const overlay = new OnboardOverlay({
      rpc: async (m, p) => { if (m === "onboard.act") acts.push(p.action); return { tour, resume: null }; },
      onClose: () => {}, onOpenAccounts: () => {},
    });
    await overlay.refresh();
    const enter = (tagName: string) => winListeners.keydown[0]({ key: "Enter", target: { tagName }, preventDefault() {} });
    enter("BODY");
    expect(acts).toEqual([]);
    overlay.close();
    tour = pages.configured;
    await overlay.refresh();
    enter("BUTTON");
    expect(acts).toEqual([]);
    enter("BODY");
    expect(acts).toEqual(["ob-next"]);
  });

  test("an open setup asks the hub again, so a sign-in elsewhere opens the gate; an answer older than a press is dropped", async () => {
    let tour: { id: string } = pages.gated;
    let late: ((v: Record<string, unknown>) => void) | null = null;
    let hold = false;
    const overlay = new OnboardOverlay({
      rpc: (m) => (m === "onboard.view" && hold ? new Promise((r) => { late = r; }) : Promise.resolve({ tour, resume: null })),
      onClose: () => {}, onOpenAccounts: () => {},
    });
    const host = (globalThis as unknown as { document: { body: StubEl } }).document.body.children[0];
    await overlay.refresh();
    expect(host.byTestId("ob-next")!.disabled).toBe(true);
    tour = pages.configured;
    await new Promise((r) => setTimeout(r, 1700));
    expect(host.byTestId("ob-next")!.disabled).toBe(false);
    hold = true;
    const old = overlay.refresh();
    tour = pages.project;
    host.byTestId("ob-next")!.click();
    await new Promise((r) => setTimeout(r, 10));
    late!({ tour: pages.configured, resume: null });
    await old;
    expect(host.byTestId("ob-project")).toBeDefined();
    overlay.close();
  });

  test("back in the tab on the agents' step asks for a check by a request the hub answers, and keeps what was typed", async () => {
    let tour: unknown = pages.configured;
    const sent: unknown[] = [];
    const overlay = new OnboardOverlay({
      rpc: async (m, p) => { if (m !== "onboard.view") sent.push([m, p.web, p.action]); return { tour, resume: null, drafts: { "@f.x": "old" } }; },
      onClose: () => {}, onOpenAccounts: () => {},
    });
    const back = () => winListeners.focus.forEach((f) => f({} as never));
    back();
    expect(sent).toEqual([]);
    await overlay.refresh();
    const own = overlay as unknown as { drafts: Record<string, string> };
    own.drafts = { "@f.x": "typed" };
    back();
    await new Promise((r) => setTimeout(r, 5));
    expect(sent).toEqual([["onboard.act", true, "ob-check"]]);
    expect(own.drafts).toEqual({ "@f.x": "typed" });
    tour = pages.project;
    await overlay.refresh();
    back();
    expect(sent.length).toBe(1);
    overlay.close();
  });

  test("each agent shows installed, working and set up, its models and every account; the star picks the default", () => {
    const { host, actions } = draw(pages.configured);
    const facts = (id: string) => host.byTestId(`ob-agent-${id}`)!.findAll((n) => "data-fact" in n.attrs).map((n) => n.attrs["data-ok"]).join("");
    expect([facts("claude"), facts("antigravity")]).toEqual(["111", "110"]);
    const claude = words(host.byTestId("ob-agent-claude"));
    for (const w of ["Opus 5.6", "Sonnet 5.6", "Haiku 5.5", "ann@example.com", "Claude 2"]) expect(claude).toContain(w);
    const stars = host.findAll((n) => (n.attrs["data-testid"] ?? "").startsWith("ob-star-"));
    expect(stars.map((n) => n.attrs["aria-pressed"])).toEqual(["true", "false", "false"]);
    stars.forEach((n) => n.click());
    expect(actions).toEqual([["ob-star", "claude|2|1"], ["ob-star", "codex|1|1"]]);
  });

  test("Enterprise sign-in on step 1 opens its page once, and Esc goes back from the form", async () => {
    const opened: string[] = [];
    (globalThis as unknown as { window: { open: unknown } }).window.open = (u: string) => { opened.push(u); return null; };
    const acts: unknown[] = [];
    let form: Record<string, unknown> = { mode: "idle" };
    let url = "";
    const overlay = new OnboardOverlay({
      rpc: async (m, p) => { if (m === "onboard.act") acts.push(p.action); return { tour: { ...pages.gated, enterprise_form: form, open_url: url }, resume: null }; },
      onClose: () => {}, onOpenAccounts: () => {},
    });
    const host = (globalThis as unknown as { document: { body: StubEl } }).document.body.children[0];
    await overlay.refresh();
    host.byTestId("ob-ef-google")!.click();
    await new Promise((r) => setTimeout(r, 5));
    expect(opened).toEqual([]);
    form = { mode: "waiting", open_url: "https://cloud.example.com/start" };
    url = "https://cloud.example.com/start";
    await overlay.refresh();
    await overlay.refresh();
    expect(opened).toEqual(["https://cloud.example.com/start"]);
    form = { mode: "idle" };
    url = "";
    await overlay.refresh();
    winListeners.keydown[0]({ key: "Escape", target: { tagName: "BODY" }, preventDefault() {} });
    expect(acts).toEqual(["ob-cloud-signin", "ob-back"]);
    overlay.close();
  });

  test("Step 2 takes what to build, a name and a folder, and shows why a project was not made", () => {
    const { host, actions, fields } = draw(pages.project);
    const name = host.findAll((n) => n.attrs["data-field"] === "obname")[0];
    name.value = "Motor driver";
    name.fire("input");
    expect(fields).toEqual([["obname", "Motor driver"]]);
    const prompt = host.findAll((n) => n.attrs["data-field"] === "obprompt")[0];
    expect([prompt.tagName, prompt.value]).toEqual(["TEXTAREA", ""]);
    prompt.value = "A lamp";
    prompt.fire("input");
    expect(fields[1]).toEqual(["obprompt", "A lamp"]);
    prompt.fire("keydown", { key: "Enter" });
    expect(actions).toEqual([]);
    const cards = ["air", "motor", "tracker"].map((id) => host.byTestId(`ob-example-${id}`)!);
    for (const c of cards) for (const w of ["Electronics", "Simulation", "Mechanical"]) expect(words(c)).toContain(w);
    cards[1].click();
    name.fire("keydown", { key: "Enter" });
    expect(actions).toEqual([["ob-example", "motor"], ["ob-next", ""]]);
    const failed = draw({ ...pages.project, project: { ...pages.project.project, error: "That folder cannot be written." } });
    expect(words(failed.host.byTestId("ob-error-banner"))).toContain("That folder cannot be written.");
  });

  test("Step 3 says what bots do, and makes the first one or goes on without", () => {
    const { host, actions } = draw(pages.bots);
    expect(host.byTestId("ob-bots")!.children.map((n) => n.attrs["data-testid"])).toEqual(["ob-bot-orders", "ob-bot-email", "ob-bot-followup", "ob-bot-coordinate"]);
    expect([host.byTestId("ob-manage"), host.findAll((n) => n.className === "bp-ob-subhead").length]).toEqual([undefined, 0]);
    host.byTestId("ob-skip")!.click();
    host.byTestId("ob-next")!.click();
    expect(actions).toEqual([["ob-skip-bot", ""], ["ob-next", ""]]);
    const have = draw({ ...pages.bots, manage: { label: "Open my bot", action: "ob-uber-open", value: "", on: false } });
    have.host.byTestId("ob-manage")!.click();
    expect(have.actions).toEqual([["ob-uber-open", ""]]);
  });

  test("Step 3 shows the cat, and a colour pressed is on it at once", () => {
    const { host, actions } = draw(pages.bots);
    const stage = host.byTestId("ob-cat-preview")!;
    const fills = () => stage.findAll((n) => n.tagName.toLowerCase() === "path").map((n) => n.attrs.fill);
    expect(fills().length).toBeGreaterThan(12);
    expect(fills()).not.toContain("#7fc8a9");
    host.byTestId("ob-cat-color-7fc8a9")!.click();
    expect(fills()).toContain("#7fc8a9");
    expect(["7fc8a9", "own"].map((c) => host.byTestId(`ob-cat-color-${c}`)!.attrs["aria-pressed"])).toEqual(["true", "false"]);
    const custom = host.byTestId("ob-cat-custom")!;
    custom.value = "#123456";
    custom.fire("change");
    expect(fills()).toContain("#123456");
    host.byTestId("ob-cat-color-own")!.click();
    expect(actions).toEqual([["ob-uber", "color\u001f#7fc8a9"], ["ob-uber", "color\u001f#123456"], ["ob-uber", "color\u001f"]]);
    host.findAll((n) => n.attrs["data-field"] === "obubername")[0].fire("keydown", { key: "Enter" });
    expect(actions.at(-1)).toEqual(["ob-next", ""]);
  });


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

  test("running KiCad download exposes Cancel + Use existing and inline KiCad picker submits path", () => {
    const tour = {
      ...pages.gated,
      tools: [
        {
          id: "electronics",
          title: "Electronics",
          items: [
            {
              id: "kicad",
              name: "KiCad",
              desc: "Schematics and PCB layout",
              state: "installing",
              note: "Downloading Backplane KiCad: 120 of 837 MB",
              progress: 0.14,
              buttons: [
                { label: "Cancel", action: "ob-kicad-cancel", value: "", on: false },
                { label: "Use a KiCad I already have", action: "ob-kicad-locate", value: "", on: false },
              ],
            },
          ],
        },
      ],
      kicad_locate: {
        label: "Use a KiCad I already have",
        note: "Enter your KiCad installation folder (for example C:\\Program Files\\KiCad\\10.0) or the path to kicad-cli.exe.",
        fields: [{ name: "obkicad", hint: "KiCad folder or kicad-cli.exe", value: "C:\\Program Files\\KiCad\\10.0" }],
        buttons: [
          { label: "Use this path", action: "ob-kicad", value: "", on: true },
          { label: "Close", action: "ob-kicad-locate-close", value: "", on: false },
        ],
      },
    };
    const { host, actions, fields } = draw(tour);
    const kicadBtns = host.byTestId("ob-tool-kicad")!.findAll((n) => n.tagName === "BUTTON");
    expect(kicadBtns.map((b) => b.textContent)).toEqual(["Cancel", "Use a KiCad I already have"]);
    kicadBtns[0].click();
    kicadBtns[1].click();
    const locate = host.byTestId("ob-kicad-locate")!;
    const inp = locate.findAll((n) => n.tagName === "INPUT")[0];
    inp.value = "C:\\Program Files\\KiCad\\10.0";
    inp.fire("input");
    const locateBtns = locate.findAll((n) => n.tagName === "BUTTON");
    locateBtns[0].click();
    locateBtns[1].click();
    expect(fields).toEqual([["obkicad", "C:\\Program Files\\KiCad\\10.0"]]);
    expect(actions).toEqual([
      ["ob-kicad-cancel", ""],
      ["ob-kicad-locate", ""],
      ["ob-kicad", ""],
      ["ob-kicad-locate-close", ""],
    ]);
  });
});
