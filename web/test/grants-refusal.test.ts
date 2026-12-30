import { describe, expect, mock, test } from "bun:test";
import { installFakeDom } from "./md-swarm.test";

mock.module("virtual:i18n", () => ({ CATALOGS: { en: {} } }));
mock.module("virtual:provider-marks", () => ({ PROVIDER_MARKS: {} }));

const { SettingsModal } = await import("../src/settings");

function setupDom(): HTMLElement {
  installFakeDom();
  const origCreate = document.createElement.bind(document);
  document.createElement = ((tag: string) => {
    const el = origCreate(tag) as any;
    if (!el.removeAttribute) el.removeAttribute = (k: string) => { if (el.attrs) delete el.attrs[k]; };
    if (!el.dataset) el.dataset = {};
    if (!el.focus) el.focus = () => {};
    if (!el.select) el.select = () => {};
    if (!el.scrollIntoView) el.scrollIntoView = () => {};
    if (!("children" in el)) {
      Object.defineProperty(el, "children", {
        get() { return (this.childNodes ?? []).filter((n: any) => n.nodeType === 1); },
      });
    }
    if (!("querySelector" in el)) {
      el.querySelector = (sel: string) => {
        const m = sel.match(/^\[data-testid="([^"]+)"\]$/);
        if (!m) return null;
        const walk = (n: any): any => {
          for (const c of n.childNodes ?? []) {
            if (c.nodeType === 1 && c.getAttribute?.("data-testid") === m[1]) return c;
            const hit = walk(c);
            if (hit) return hit;
          }
          return null;
        };
        return walk(el);
      };
    }
    if (!("innerHTML" in el)) {
      Object.defineProperty(el, "innerHTML", {
        get() { return this._innerHTML ?? ""; },
        set(v: string) { this._innerHTML = v; if (v === "") this.childNodes = []; },
      });
    }
    return el;
  }) as any;
  if (!(document as any).createElementNS) {
    (document as any).createElementNS = (_ns: string, tag: string) => document.createElement(tag);
  }
  if (!(globalThis as any).HTMLInputElement) (globalThis as any).HTMLInputElement = class {};
  if (!(document as any).createDocumentFragment) {
    (document as any).createDocumentFragment = () => document.createElement("div");
  }
  if (!(globalThis as any).window) (globalThis as any).window = globalThis;
  if (!(window as any).addEventListener) (window as any).addEventListener = () => {};
  if (!(window as any).removeEventListener) (window as any).removeEventListener = () => {};
  return document.createElement("div");
}

function collectText(n: any): string {
  if (!n) return "";
  if (n.nodeType === 3) return n.data ?? n.textContent ?? "";
  let out = n.textContent && (!n.childNodes || n.childNodes.length === 0) ? n.textContent : "";
  for (const c of n.childNodes ?? []) out += " " + collectText(c);
  return out;
}

function findButtons(n: any, pred: (b: any) => boolean): any[] {
  const out: any[] = [];
  const walk = (x: any) => {
    if (!x) return;
    if (x.tagName === "BUTTON" && pred(x)) out.push(x);
    for (const c of x.childNodes ?? []) walk(c);
  };
  walk(n);
  return out;
}

function findByTestId(n: any, id: string): any {
  if (!n) return null;
  if (n.nodeType === 1 && n.getAttribute?.("data-testid") === id) return n;
  for (const c of n.childNodes ?? []) {
    const hit = findByTestId(c, id);
    if (hit) return hit;
  }
  return null;
}

const sampleGrant: any = {
  id: "g-1",
  tool: "bash",
  scope: "project",
  project_id: "p1",
  project_name: "Demo",
  status: "active",
  until_revoked: true,
  created_at_ms: 1700000000000,
};

describe("Settings Permissions grants refusals", () => {
  test("failed initial load shows error instead of 'No saved permissions.'", async () => {
    const root = setupDom();
    const modal = new SettingsModal(root, {
      onGetApprovalGrants: async () => { throw new Error("Hub refused grants list"); },
    });
    await modal.open("permissions");
    await new Promise((r) => setTimeout(r, 0));

    const sec = findByTestId(root, "settings-permissions-grants");
    expect(sec).not.toBeNull();
    const txt = collectText(sec);
    expect(txt).toContain("Hub refused grants list");
    expect(txt).not.toContain("No saved permissions.");
  });

  test("refused Revoke shows error, keeps grant, disables while in flight, and does not throw unhandled", async () => {
    const root = setupDom();
    let rejectRevoke!: (e: Error) => void;
    let revokeCalls = 0;
    const modal = new SettingsModal(root, {
      onGetApprovalGrants: async () => [sampleGrant],
      onRevokeApprovalGrant: async () => {
        revokeCalls++;
        return await new Promise((_, rej) => { rejectRevoke = rej; });
      },
    });
    await modal.open("permissions");
    await new Promise((r) => setTimeout(r, 0));

    const sec = () => findByTestId(root, "settings-permissions-grants");
    // First click: enter confirmation state
    const revBtn = findButtons(sec(), (b) => b.textContent === "Revoke")[0];
    expect(revBtn).toBeDefined();
    revBtn.dispatchEvent({ type: "click" });

    // Confirm click: starts revoke
    const confirmBtn = findButtons(sec(), (b) => b.textContent === "Revoke: press again")[0];
    expect(confirmBtn).toBeDefined();
    confirmBtn.dispatchEvent({ type: "click" });
    expect(revokeCalls).toBe(1);

    // While in flight, the Revoke button for this grant is disabled
    const whileBusy = findButtons(sec(), (b) => b.textContent === "Revoke")[0];
    expect(whileBusy?.disabled).toBe(true);

    // Refusal arrives
    rejectRevoke(new Error("Cannot revoke: hub offline"));
    await new Promise((r) => setTimeout(r, 0));

    const txt = collectText(sec());
    expect(txt).toContain("Cannot revoke: hub offline");
    expect(txt).toContain("bash");
    const afterFail = findButtons(sec(), (b) => b.textContent === "Revoke")[0];
    expect(afterFail?.disabled).toBe(false);
  });

  test("revoke answer still applies after page reopened and blocks a stale reload from undoing it", async () => {
    const root = setupDom();
    const pendingLoads: Array<(g: any[]) => void> = [];
    let resolveRevoke!: (g: any[]) => void;

    const modal = new SettingsModal(root, {
      onGetApprovalGrants: () => new Promise<any[]>((r) => { pendingLoads.push(r); }),
      onRevokeApprovalGrant: () => new Promise<any[]>((r) => { resolveRevoke = r; }),
    });

    await modal.open("permissions");
    pendingLoads.shift()!([sampleGrant]);
    await new Promise((r) => setTimeout(r, 0));

    const sec = () => findByTestId(root, "settings-permissions-grants");
    // Start revoke
    findButtons(sec(), (b) => b.textContent === "Revoke")[0].dispatchEvent({ type: "click" });
    findButtons(sec(), (b) => b.textContent === "Revoke: press again")[0].dispatchEvent({ type: "click" });

    // User closes and reopens Permissions while Revoke is in flight -> triggers a new load
    modal.close();
    await modal.open("permissions");
    expect(pendingLoads.length).toBe(1);
    const staleLoad = pendingLoads.shift()!;

    // Revoke succeeds (returns empty list) -> must take effect even though a load started after the press
    resolveRevoke([]);
    await new Promise((r) => setTimeout(r, 0));
    expect(collectText(sec())).toContain("No saved permissions.");

    // The in-flight load (read before Revoke took effect) resolves late -> must NOT resurrect the revoked grant
    staleLoad([sampleGrant]);
    await new Promise((r) => setTimeout(r, 0));
    expect(collectText(sec())).toContain("No saved permissions.");
    expect(collectText(sec())).not.toContain("bash");
  });
});
