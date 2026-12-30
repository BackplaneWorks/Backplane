import { afterAll, beforeEach, describe, expect, mock, test } from "bun:test";
import { readFileSync } from "node:fs";
import { join } from "node:path";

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
async function rig() {
  const { LazySettingsModal } = await import(`../src/settings-lazy.ts?${copy++}`) as typeof import("../src/settings-lazy");
  const did: string[] = [];
  const tries: Array<{ n: number; ok: () => void; fail: (e?: Error) => void }> = [];
  let onState: (s: string) => void = () => {};
  let now = "reconnecting";
  let realOpen = false;
  const hub = {
    getState: () => now,
    onState: (f: (s: string) => void) => { onState = f; return () => {}; },
  };
  const FakeSettingsModal = class {
    constructor(_root: unknown, _cb: unknown) { did.push("construct"); }
    async open(page?: string, target?: string) { realOpen = true; did.push(`open ${page ?? "-"} ${target ?? "-"}`); }
    async openAccount(p: string) { realOpen = true; did.push(`account ${p}`); }
    async openToAccounts() { realOpen = true; did.push("accounts"); }
    close() { realOpen = false; did.push("close"); }
    isOpen() { return realOpen; }
    handleEscape() { realOpen = false; did.push("esc"); }
    async refresh() { did.push("refresh"); }
    refreshLocale() { did.push("locale"); }
    resetMachineSetup() { did.push("reset-ms"); }
    refreshMcpIfOpen() { did.push("mcp"); }
    setFleetUpdate(st: unknown) { did.push(`fleet ${JSON.stringify(st)}`); }
  };
  const FakeAccountsPanel = class {
    root = new El("accounts-root");
    constructor() { did.push("acct-construct"); }
    async load() { did.push("acct-load"); }
    dispose() { did.push("acct-dispose"); }
  };
  const mod = { SettingsModal: FakeSettingsModal, AccountsPanel: FakeAccountsPanel };
  const load = (n: number) => new Promise((ok, no) => {
    tries.push({ n, ok: () => ok(mod), fail: (e = new TypeError("offline")) => no(e) });
  });
  const root = new El("div");
  const modal = new LazySettingsModal(root as never, {} as never, hub, load as never);
  return { root, modal, did, tries, state: (s: string) => { now = s; onState(s); } };
}

describe("LazySettingsModal chunk", () => {
  let r: Awaited<ReturnType<typeof rig>>;
  beforeEach(async () => { reloads = 0; r = await rig(); });

  test("prefetch loads quietly without opening, then first press opens with no extra fetch", async () => {
    r.modal.setFleetUpdate({ state: "idle" } as never);
    r.modal.prefetch();
    expect(r.tries.length).toBe(1);
    expect(r.modal.isOpen()).toBe(false);
    r.tries[0].ok();
    await turn();
    expect(r.modal.isOpen()).toBe(false);
    expect(r.did).toEqual(["construct", 'fleet {"state":"idle"}']);

    await r.modal.open("accounts");
    expect(r.tries.length).toBe(1);
    expect(r.modal.isOpen()).toBe(true);
    expect(r.did.at(-1)).toBe("open accounts -");
  });

  test("pressed before chunk arrives: second press coalesces, opens once on arrival", async () => {
    void r.modal.open("general");
    void r.modal.open("machines", "machines-linked");
    expect(r.tries.length).toBe(1);
    expect(r.modal.isOpen()).toBe(true);
    expect(r.root.has("settings-chunk-loading")).toBe(true);
    r.tries[0].ok();
    await turn();
    expect(r.root.has("settings-chunk-loading")).toBe(false);
    expect(r.did).toEqual(["construct", "open machines machines-linked"]);
  });

  test("Esc while loading cancels pending open so modal does not open against user's will", async () => {
    void r.modal.open("agents");
    expect(r.modal.isOpen()).toBe(true);
    r.modal.handleEscape();
    expect(r.modal.isOpen()).toBe(false);
    r.tries[0].ok();
    await turn();
    expect(r.did).toEqual(["construct"]);
    expect(r.modal.isOpen()).toBe(false);
  });

  test("failed fetch while offline shows Retry and retries on press or reconnect under new attempt", async () => {
    void r.modal.open("agents");
    r.tries[0].fail();
    await turn();
    expect(r.root.has("settings-chunk-failed")).toBe(true);
    expect(r.root.text()).toContain("The hub is not reachable. Try again.");
    expect(r.root.button("Retry")).toBeDefined();

    // Reconnect retries automatically while failed modal is still open
    r.state("connected");
    expect(r.tries.map((t) => t.n)).toEqual([0, 1]);
    r.tries[1].ok();
    await turn();
    expect(r.did).toEqual(["construct", "open agents -"]);
  });

  test("version mismatch (SyntaxError) offers Reload instead of endless retries", async () => {
    void r.modal.open("general");
    r.tries[0].fail(new SyntaxError("missing export"));
    await turn();
    expect(r.root.has("settings-chunk-failed")).toBe(true);
    expect(r.root.text()).toContain("Reload the page");
    const reloadBtn = r.root.button("Reload");
    expect(reloadBtn).toBeDefined();
    reloadBtn!.press[0]();
    expect(reloads).toBe(1);
    // Reconnect does not loop on a version mismatch
    r.state("connected");
    expect(r.tries.length).toBe(1);
  });

  test("onboarding connect step shows loading, then Retry on failure, and mounts AccountsPanel on retry", async () => {
    const host = new El("div");
    let mounted = false;
    r.modal.mountAccountsPanel(host as never, {} as never, () => true, () => { mounted = true; });
    expect(host.has("ob-accounts-loading")).toBe(true);
    r.tries[0].fail();
    await turn();
    expect(host.has("ob-accounts-failed")).toBe(true);
    expect(host.text()).toContain("The hub is not reachable. Try again.");
    const retryBtn = host.button("Retry");
    expect(retryBtn).toBeDefined();

    retryBtn!.press[0]();
    expect(host.has("ob-accounts-loading")).toBe(true);
    expect(r.tries.map((t) => t.n)).toEqual([0, 1]);
    r.tries[1].ok();
    await turn();
    expect(mounted).toBe(true);
    expect(r.did).toEqual(["acct-construct", "acct-load"]);
  });

  test("built bundles: app.js has no settings modal code and settings.js shares app.js exports", () => {
    const appJs = readFileSync(join(import.meta.dir, "../dist/assets/app.js"), "utf8");
    const settingsJs = readFileSync(join(import.meta.dir, "../dist/assets/settings.js"), "utf8");
    expect(appJs).not.toContain("settings-permissions-grants");
    expect(settingsJs).toContain("settings-permissions-grants");
    expect(settingsJs).toMatch(/from\s*"\.\/app\.js"/);
  });
});
