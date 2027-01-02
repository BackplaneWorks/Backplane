import { describe, expect, mock, test } from "bun:test";
import { installFakeDom } from "./md-swarm.test";

mock.module("virtual:i18n", () => ({ CATALOGS: { en: {} } }));
mock.module("virtual:provider-marks", () => ({ PROVIDER_MARKS: {} }));

const { AccountsPanel } = await import("../src/accounts");

function makePage(includeA = true) {
  const accounts = [
    ...(includeA ? [{ id: "claude:a", label: "Work", email: "a@example.com", state: "signing_in", line: "Signing in", open: true, bars: [] }] : []),
    { id: "claude:b", label: "Home", email: "b@example.com", state: "connected", line: "Connected", open: true, bars: [] },
  ];
  return {
    own: [],
    providers: [{ provider: "claude", title: "Claude", accounts }],
  };
}

function makeAccount(id: string, polling: boolean, actions: Array<{ label: string; action: string }> = []) {
  return {
    account: {
      id,
      provider: "claude",
      title: id,
      signin: polling ? { busy: true, text: "Waiting for browser", url: "https://example.com" } : null,
      actions,
      limits: [],
    },
  };
}

function setupEnv() {
  installFakeDom();
  let hidden = false;
  Object.defineProperty(document, "hidden", { configurable: true, get: () => hidden });
  const visListeners = new Set<() => void>();
  const origAddDoc = document.addEventListener?.bind(document);
  const origRemDoc = document.removeEventListener?.bind(document);
  (document as any).addEventListener = (t: string, fn: any) => {
    if (t === "visibilitychange") visListeners.add(fn);
    else origAddDoc?.(t, fn);
  };
  (document as any).removeEventListener = (t: string, fn: any) => {
    if (t === "visibilitychange") visListeners.delete(fn);
    else origRemDoc?.(t, fn);
  };

  const timers = new Map<number, () => void>();
  let nextId = 1;
  const origSetTimeout = globalThis.setTimeout;
  const origClearTimeout = globalThis.clearTimeout;
  (globalThis as any).setTimeout = (fn: () => void, ms?: number) => {
    if (ms && ms >= 500) {
      const id = nextId++;
      timers.set(id, fn);
      return id as any;
    }
    return origSetTimeout(fn, ms);
  };
  (globalThis as any).clearTimeout = (id: any) => {
    if (timers.delete(id)) return;
    origClearTimeout(id);
  };

  return {
    timers,
    visListeners,
    origSetTimeout,
    setHidden: (v: boolean) => { hidden = v; },
    restore: () => {
      (globalThis as any).setTimeout = origSetTimeout;
      (globalThis as any).clearTimeout = origClearTimeout;
    },
  };
}

describe("setup's Sign in", () => {
  const panelOf = (page: unknown, view: () => unknown, act: (p: any) => unknown) => {
    const acts: any[] = [];
    const panel = new AccountsPanel({ page: async () => page as any, view: async () => view() as any, act: async (p) => { acts.push(p); return act(p) as any; } });
    Object.defineProperty(panel.root, "isConnected", { configurable: true, get: () => true });
    let seen = 0;
    // the test page's elements take no keyboard
    (Object.getPrototypeOf(panel.root) as any).focus ??= () => {};
    (panel.root as any).scrollIntoView = () => { seen++; };
    return { panel, acts, seen: () => seen };
  };

  test("adds an account where there is none, shows its step, and a second press starts no second one", async () => {
    const env = setupEnv();
    try {
      const page = { own: [], providers: [{ provider: "codex", title: "Codex", add: "Add Codex account", accounts: [] }, { provider: "claude", title: "Claude", add: "Add Claude account", accounts: [] }] };
      const r = panelOf(page, () => makeAccount("claude:n", true), () => makeAccount("claude:n", true));
      await r.panel.begin("claude");
      expect(r.acts).toEqual([{ provider: "claude", action: "add" }]);
      expect(r.seen()).toBe(1);
      expect(r.panel.root.querySelector('[data-testid="account-open-link"]')).toBeTruthy();
      await r.panel.begin("claude");
      expect(r.acts.length).toBe(1);
      expect(r.seen()).toBe(2);
      r.panel.dispose();
    } finally { env.restore(); }
  });

  test("signs in the account that is waiting for it instead of making another", async () => {
    const env = setupEnv();
    try {
      const page = { own: [], providers: [{ provider: "claude", title: "Claude", add: "Add Claude account", accounts: [{ id: "claude:d", label: "Default", email: "", state: "expired", line: "Signed out", open: true, bars: [] }] }] };
      const r = panelOf(page, () => makeAccount("claude:d", false, [{ label: "Sign in", action: "signin" }]), () => makeAccount("claude:d", true));
      await r.panel.begin("claude");
      expect(r.acts).toEqual([{ profile: "claude:d", provider: "claude", action: "signin" }]);
      r.panel.dispose();
    } finally { env.restore(); }
  });
});

describe("AccountsPanel poll lifecycle, return-to-page resume, and account-switch guards", () => {
  test("does not restart polling after dispose(), resumes polling on return via load(), pauses while hidden, and ignores late view replies", async () => {
    const env = setupEnv();
    try {
      const viewPending: Array<{ id: string; resolve: (v: any) => void }> = [];
      const panel = new AccountsPanel({
        page: async () => makePage(true),
        view: (id) => new Promise((resolve) => { viewPending.push({ id, resolve }); }),
        act: async () => makeAccount("claude:a", true),
      });
      Object.defineProperty(panel.root, "isConnected", { configurable: true, get: () => true });

      await panel.load();

      // Open account A (polling sign-in)
      (panel.root.querySelector('[data-testid="account-open-claude:a"]') as HTMLElement).dispatchEvent(new Event("click"));
      expect(viewPending.length).toBe(1);
      viewPending[0].resolve(makeAccount("claude:a", true));
      await new Promise((r) => env.origSetTimeout(r, 10));
      expect(env.timers.size).toBe(1);

      // Fire one poll tick -> view("claude:a") is in flight, then dispose() (Settings closed, root stays connected)
      const tick = [...env.timers.values()][0];
      env.timers.clear();
      tick();
      expect(viewPending.length).toBe(2);
      panel.dispose();
      viewPending[1].resolve(makeAccount("claude:a", true));
      await new Promise((r) => env.origSetTimeout(r, 10));
      expect(env.timers.size).toBe(0);
      expect(env.visListeners.size).toBe(0);

      // Return to Accounts page during an active sign-in -> load() resumes polling by itself!
      const returnP = panel.load();
      await new Promise((r) => env.origSetTimeout(r, 10));
      viewPending[viewPending.length - 1].resolve(makeAccount("claude:a", true));
      await returnP;
      expect(env.timers.size).toBe(1);

      // Hide tab -> timer pauses; show tab -> refreshes & resumes
      env.setHidden(true);
      for (const fn of [...env.visListeners]) fn();
      expect(env.timers.size).toBe(0);
      env.setHidden(false);
      const beforeShow = viewPending.length;
      for (const fn of [...env.visListeners]) fn();
      expect(viewPending.length).toBe(beforeShow + 1);

      // Switch to B before A's view resolves -> A must NOT overwrite B
      (panel.root.querySelector('[data-testid="account-open-claude:b"]') as HTMLElement).dispatchEvent(new Event("click"));
      const idxA = beforeShow;
      const idxB = viewPending.length - 1;
      expect(viewPending[idxB].id).toBe("claude:b");
      viewPending[idxB].resolve(makeAccount("claude:b", false));
      await new Promise((r) => env.origSetTimeout(r, 10));
      viewPending[idxA].resolve(makeAccount("claude:a", true));
      await new Promise((r) => env.origSetTimeout(r, 10));
      expect((panel as any).openId).toBe("claude:b");
      expect(env.timers.size).toBe(0);
      panel.dispose();
    } finally {
      env.restore();
    }
  });

  test("press() refusal or removal on A after B is opened still shows error / refreshes list while keeping B open", async () => {
    const env = setupEnv();
    try {
      let includeA = true;
      const actPending: Array<{ resolve: (v: any) => void; reject: (e: Error) => void }> = [];
      const panel = new AccountsPanel({
        page: async () => makePage(includeA),
        view: async (id) => makeAccount(id, false, id === "claude:a" ? [{ label: "Remove", action: "remove" }] : []),
        act: () => new Promise((resolve, reject) => { actPending.push({ resolve, reject }); }),
      });
      Object.defineProperty(panel.root, "isConnected", { configurable: true, get: () => true });

      await panel.load();

      // 1) Open A, click Remove, then open B before Remove resolves -> Remove is REFUSED
      (panel.root.querySelector('[data-testid="account-open-claude:a"]') as HTMLElement).dispatchEvent(new Event("click"));
      await new Promise((r) => env.origSetTimeout(r, 10));
      (panel.root.querySelector('[data-testid="account-act-remove"]') as HTMLElement).dispatchEvent(new Event("click"));
      expect(actPending.length).toBe(1);

      (panel.root.querySelector('[data-testid="account-open-claude:b"]') as HTMLElement).dispatchEvent(new Event("click"));
      await new Promise((r) => env.origSetTimeout(r, 10));
      expect((panel as any).openId).toBe("claude:b");

      actPending[0].reject(new Error("account in use"));
      await new Promise((r) => env.origSetTimeout(r, 10));
      expect(panel.root.querySelector('[data-testid="accounts-error"]')?.textContent).toContain("account in use");
      expect((panel as any).openId).toBe("claude:b");

      // 2) Open A again, click Remove, then open B -> Remove SUCCEEDS (empty reply, A gone from page)
      (panel.root.querySelector('[data-testid="account-open-claude:a"]') as HTMLElement).dispatchEvent(new Event("click"));
      await new Promise((r) => env.origSetTimeout(r, 10));
      (panel.root.querySelector('[data-testid="account-act-remove"]') as HTMLElement).dispatchEvent(new Event("click"));
      expect(actPending.length).toBe(2);

      (panel.root.querySelector('[data-testid="account-open-claude:b"]') as HTMLElement).dispatchEvent(new Event("click"));
      await new Promise((r) => env.origSetTimeout(r, 10));
      expect((panel as any).openId).toBe("claude:b");

      includeA = false;
      actPending[1].resolve({});
      await new Promise((r) => env.origSetTimeout(r, 10));
      // List is updated without A, and B stays open
      expect(panel.root.querySelector('[data-testid="account-claude:a"]')).toBeNull();
      expect(panel.root.querySelector('[data-testid="account-claude:b"]')).toBeDefined();
      expect((panel as any).openId).toBe("claude:b");

      // 3) Start an act, close Settings (dispose) before refusal arrives, then re-open -> refusal is still shown
      includeA = true;
      await panel.load();
      (panel.root.querySelector('[data-testid="account-open-claude:a"]') as HTMLElement).dispatchEvent(new Event("click"));
      await new Promise((r) => env.origSetTimeout(r, 10));
      (panel.root.querySelector('[data-testid="account-act-remove"]') as HTMLElement).dispatchEvent(new Event("click"));
      expect(actPending.length).toBe(3);
      panel.dispose();
      actPending[2].reject(new Error("remove refused while closed"));
      await new Promise((r) => env.origSetTimeout(r, 10));
      await panel.load();
      expect(panel.root.querySelector('[data-testid="accounts-error"]')?.textContent).toContain("remove refused while closed");
      panel.dispose();
    } finally {
      env.restore();
    }
  });
});
