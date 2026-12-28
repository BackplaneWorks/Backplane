import { describe, expect, mock, test } from "bun:test";
import type { SkillPageReply } from "../src/settings";

mock.module("virtual:i18n", () => ({ CATALOGS: {} }));
mock.module("virtual:provider-marks", () => ({ PROVIDER_MARKS: {} }));
const { SettingsModal } = await import("../src/settings");

type Listener = (ev: Record<string, unknown>) => void;

class StubEl {
  tagName: string;
  className = "";
  textContent = "";
  type = "";
  value = "";
  id = "";
  attrs: Record<string, string> = {};
  style: Record<string, string> = {};
  children: StubEl[] = [];
  listeners: Record<string, Listener[]> = {};
  classList = {
    set: new Set<string>(),
    add: (...c: string[]) => c.forEach((x) => this.classList.set.add(x)),
    remove: (...c: string[]) => c.forEach((x) => this.classList.set.delete(x)),
    toggle: (c: string, f?: boolean) => (f === undefined ? (this.classList.set.has(c) ? this.classList.set.delete(c) : this.classList.set.add(c)) : f ? this.classList.set.add(c) : this.classList.set.delete(c)),
    contains: (c: string) => this.classList.set.has(c),
  };
  constructor(tag: string) { this.tagName = tag.toUpperCase(); }
  get childNodes() { return this.children; }
  set innerHTML(_v: string) { this.children = []; }
  appendChild(c: StubEl) {
    if (c.tagName === "#FRAGMENT") { this.children.push(...c.children); c.children = []; }
    else this.children.push(c);
    return c;
  }
  append(...xs: Array<StubEl | string>) { for (const x of xs) if (typeof x !== "string") this.appendChild(x); }
  replaceChildren(...xs: Array<StubEl | string>) { this.children = []; this.append(...xs); }
  setAttribute(k: string, v: string) { this.attrs[k] = v; }
  getAttribute(k: string) { return this.attrs[k] ?? null; }
  addEventListener(ev: string, fn: Listener) { (this.listeners[ev] ??= []).push(fn); }
  removeEventListener() {}
  focus() {}
  scrollIntoView() {}
  click() { for (const fn of this.listeners.click ?? []) fn({ stopPropagation() {}, preventDefault() {} }); }
  findByTestId(id: string): StubEl | null {
    if (this.attrs["data-testid"] === id) return this;
    for (const c of this.children) { const r = c.findByTestId(id); if (r) return r; }
    return null;
  }
  querySelector() { return null; }
  querySelectorAll() { return []; }
}

function setupStubDom() {
  const root = new StubEl("div");
  const opened: string[] = [];
  const doc: any = {
    createElement: (tag: string) => new StubEl(tag),
    createElementNS: (_ns: string, tag: string) => new StubEl(tag),
    createDocumentFragment: () => new StubEl("#fragment"),
    body: root,
    addEventListener() {},
    removeEventListener() {},
    querySelector: () => null,
    documentElement: new StubEl("html"),
  };
  const win: any = {
    location: { origin: "https://hub.example.ts.net" },
    open: (u: string) => { opened.push(u); return null; },
    setTimeout: globalThis.setTimeout,
    clearTimeout: globalThis.clearTimeout,
    addEventListener() {},
    removeEventListener() {},
    matchMedia: () => ({ matches: false, addEventListener() {}, removeEventListener() {} }),
  };
  (globalThis as any).window = win;
  (globalThis as any).document = doc;
  (globalThis as any).HTMLElement = StubEl;
  (globalThis as any).HTMLInputElement = StubEl;
  (globalThis as any).localStorage = { getItem: () => null, setItem() {}, removeItem() {} };
  return { root, opened };
}

describe("Web Settings MCP OAuth UI", () => {
  test("renders unauthenticated -> pending -> connected live and opens auth URL on 1 click", async () => {
    const { root, opened } = setupStubDom();
    let currentReply: SkillPageReply = {
      ui: {},
      rows: [
        { kind: "head", label: "MCP servers", note: "2 servers", buttons: [] },
        {
          kind: "card",
          id: "espressif-docs",
          label: "Espressif Documentation",
          title: "Espressif Documentation",
          sub: "https://mcp.espressif.com/docs",
          meta: "HTTP",
          pill: { text: "Sign in required", tone: "warn" },
          toggle: { on: true, action: "mcp-toggle", value: "espressif-docs" },
          buttons: [{ label: "Sign in", action: "mcp-oauth-start", value: "espressif-docs", on: true }],
        },
        {
          kind: "card",
          id: "fetch",
          label: "Fetch",
          title: "Fetch",
          sub: "uvx mcp-server-fetch",
          meta: "stdio",
          pill: { text: "Ready", tone: "ok" },
          buttons: [],
        },
      ],
    };

    const actCalls: Array<{ action: string; value: string; extra?: Record<string, string> }> = [];
    const modal = new SettingsModal(root as any, {
      onLoadDevices: async () => [],
      onDevicesAct: async () => {},
      onLogout: async () => {},
      hasMcp: () => true,
      onMcpPage: async () => currentReply,
      onMcpAct: async (action, value, _ui, _fields, extra) => {
        actCalls.push({ action, value, extra });
        currentReply = {
          ui: {},
          open_url: "https://auth.espressif.example/authorize?code_challenge=abc&code_challenge_method=S256",
          rows: [
            {
              kind: "card",
              id: "espressif-docs",
              label: "Espressif Documentation",
              title: "Espressif Documentation",
              sub: "https://mcp.espressif.com/docs",
              pill: { text: "Waiting for sign-in…", tone: "busy" },
              buttons: [{ label: "Cancel", action: "mcp-oauth-cancel", value: "espressif-docs", on: false }],
            },
          ],
        };
        return currentReply;
      },
    });

    modal.open("agents");
    await new Promise((r) => setTimeout(r, 20));

    const pill = root.findByTestId("mcp-pill-espressif-docs");
    expect(pill?.textContent).toBe("Sign in required");
    expect(pill?.attrs["role"]).toBe("status");
    expect(pill?.attrs["aria-live"]).toBe("polite");
    const toggle = root.findByTestId("mcp-toggle-espressif-docs");
    expect(toggle?.attrs["role"]).toBe("switch");
    expect(toggle?.attrs["aria-label"]).toBe("Enable Espressif Documentation");
    const signInBtn = root.findByTestId("mcp-btn-mcp-oauth-start-espressif-docs");
    expect(signInBtn?.textContent).toBe("Sign in");
    expect(signInBtn?.attrs["aria-label"]).toBe("Sign in");

    signInBtn!.click();
    await new Promise((r) => setTimeout(r, 20));
    expect(actCalls.length).toBe(1);
    expect(actCalls[0].action).toBe("mcp-oauth-start");
    expect(actCalls[0].extra?.callback_mode).toBe("hub");
    expect(actCalls[0].extra?.origin).toBe("https://hub.example.ts.net");
    expect(opened[0]).toContain("code_challenge_method=S256");
    expect(root.findByTestId("mcp-pill-espressif-docs")?.textContent).toBe("Waiting for sign-in…");

    currentReply = {
      ui: {},
      rows: [
        {
          kind: "card",
          id: "espressif-docs",
          label: "Espressif Documentation",
          title: "Espressif Documentation",
          sub: "https://mcp.espressif.com/docs",
          pill: { text: "Connected · expires in 58m", tone: "ok" },
          buttons: [
            { label: "Re-authenticate", action: "mcp-oauth-reauth", value: "espressif-docs", on: false },
            { label: "Disconnect", action: "mcp-oauth-disconnect", value: "espressif-docs", on: false },
          ],
        },
      ],
    };
    modal.refreshMcpIfOpen();
    await new Promise((r) => setTimeout(r, 20));
    expect(root.findByTestId("mcp-pill-espressif-docs")?.textContent).toBe("Connected · expires in 58m");
    expect(root.findByTestId("mcp-btn-mcp-oauth-reauth-espressif-docs")?.textContent).toBe("Re-authenticate");
    expect(root.findByTestId("mcp-btn-mcp-oauth-disconnect-espressif-docs")?.textContent).toBe("Disconnect");
  });
});
