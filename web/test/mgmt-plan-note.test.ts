import { describe, expect, mock, test } from "bun:test";
import { installFakeDom } from "./md-swarm.test";

mock.module("virtual:i18n", () => ({ CATALOGS: { en: {} } }));

const { MgmtStrip } = await import("../src/mgmt");

function setupDom() {
  installFakeDom();
  let activeEl: any = null;
  Object.defineProperty(document, "activeElement", {
    configurable: true,
    get: () => activeEl,
    set: (v) => { activeEl = v; },
  });
  const origCreate = document.createElement.bind(document);
  (document as any).createElement = (tag: string) => {
    const el: any = origCreate(tag);
    if (!el.removeAttribute) el.removeAttribute = (k: string) => { if (el.attrs) delete el.attrs[k]; };
    el.selectionStart = null;
    el.selectionEnd = null;
    el.focus = () => { activeEl = el; };
    el.setSelectionRange = (s: number, e: number) => { el.selectionStart = s; el.selectionEnd = e; };
    if (!el.contains) {
      el.contains = (target: any): boolean => {
        if (target === el) return true;
        for (const c of el.childNodes ?? []) {
          if (c === target || c.contains?.(target)) return true;
        }
        return false;
      };
    }
    if (el.style && !el.style.setProperty) el.style.setProperty = (k: string, v: string) => { el.style[k] = v; };
    return el;
  };
  return {
    getActive: () => activeEl,
    setActive: (v: any) => { activeEl = v; },
  };
}

describe("MgmtStrip Plan steering note preserves typed words on push and failure", () => {
  test("keeps typed steering note across live push and failed plan.update, clears only after hub confirms", async () => {
    setupDom();
    const panelSlot = document.createElement("div");
    const stripSlot = document.createElement("div");
    let failNext = true;
    const calls: any[] = [];
    const planData = {
      on: true,
      status: "ready",
      revision: 1,
      layers: [
        {
          layer: "F.Cu",
          items: [
            { id: "cor-1", kind: "corridor", name: "SPI", state: "proposed", layer: "F.Cu" },
            { id: "cor-2", kind: "corridor", name: "I2C", state: "proposed", layer: "F.Cu" },
          ],
        },
      ],
    };
    const hub = {
      hasFeature: () => true,
      rpc: async (m: string, p: any) => {
        if (m === "mgmt.watch") {
          return {
            digest: "d1",
            project: "p1",
            state: {
              project: "p1",
              panels: [{ id: "plan", label: "Plan" }],
            },
            data: { plan: planData },
          };
        }
        if (m === "plan.get") return { panel: planData };
        if (m === "plan.update") {
          calls.push(p);
          if (failNext) throw new Error("revision conflict");
          return { ok: true };
        }
        return {};
      },
    };

    const strip = new MgmtStrip(panelSlot, stripSlot, {
      hub: hub as any,
      getThreadId: () => "t1",
      getThreadGen: () => 1,
      onSendText: () => {},
    });

    await strip.watchProject("p1");
    (strip as any).planViewMode = "list";
    (strip as any).planSelectedId = "cor-1";
    strip.openTab("plan");

    // Open Add note form
    const addNoteBtn = panelSlot.querySelector('[data-testid="mgmt-plan-note-toggle"]') as HTMLElement;
    expect(addNoteBtn).toBeDefined();
    addNoteBtn.dispatchEvent(new Event("click"));

    // Type a steering note
    const inp = panelSlot.querySelector('[data-testid="mgmt-plan-note-input"]') as HTMLInputElement;
    expect(inp).toBeDefined();
    inp.value = "keep 0.3mm away from crystal";
    inp.dispatchEvent(new Event("input"));

    // Live push re-renders Plan tab while typing -> typed note must survive
    strip.handleInfo({
      "mgmt.plan.d1": { ...planData, revision: 2 },
    });
    const inpAfterPush = panelSlot.querySelector('[data-testid="mgmt-plan-note-input"]') as HTMLInputElement;
    expect(inpAfterPush).toBeDefined();
    expect(inpAfterPush.value).toBe("keep 0.3mm away from crystal");

    // Submit when plan.update FAILS -> form stays open with the person's text preserved
    const form = panelSlot.querySelector(".bp-plan-note-form") as HTMLFormElement;
    form.dispatchEvent(new Event("submit"));
    await new Promise((r) => setTimeout(r, 10));
    expect(calls.length).toBe(1);
    const inpAfterFail = panelSlot.querySelector('[data-testid="mgmt-plan-note-input"]') as HTMLInputElement;
    expect(inpAfterFail).toBeDefined();
    expect(inpAfterFail.value).toBe("keep 0.3mm away from crystal");
    expect(inpAfterFail.disabled).toBe(false);

    // Retry when plan.update SUCCEEDS -> form closes and draft clears
    failNext = false;
    (panelSlot.querySelector(".bp-plan-note-form") as HTMLFormElement).dispatchEvent(new Event("submit"));
    await new Promise((r) => setTimeout(r, 10));
    expect(calls.length).toBe(2);
    expect(panelSlot.querySelector('[data-testid="mgmt-plan-note-input"]')).toBeNull();
    strip.clear();
  });

  test("binds draft and busy state per item id and preserves focus + caret across same-item pushes without stealing focus", async () => {
    const dom = setupDom();
    const panelSlot = document.createElement("div");
    const stripSlot = document.createElement("div");
    const pending: Array<{ target: string; resolve: () => void }> = [];
    const planData = {
      on: true,
      status: "ready",
      revision: 1,
      layers: [
        {
          layer: "F.Cu",
          items: [
            { id: "cor-A", kind: "corridor", name: "SPI", state: "proposed", layer: "F.Cu" },
            { id: "cor-B", kind: "corridor", name: "I2C", state: "proposed", layer: "F.Cu" },
          ],
        },
      ],
    };
    const hub = {
      hasFeature: () => true,
      rpc: (m: string, p: any) => {
        if (m === "mgmt.watch") {
          return Promise.resolve({
            digest: "d1",
            project: "p1",
            state: { project: "p1", panels: [{ id: "plan", label: "Plan" }] },
            data: { plan: planData },
          });
        }
        if (m === "plan.get") return Promise.resolve({ panel: planData });
        if (m === "plan.update") {
          return new Promise((resolve) => {
            pending.push({ target: p.ops[0].target, resolve: () => resolve({ ok: true }) });
          });
        }
        return Promise.resolve({});
      },
    };

    const strip = new MgmtStrip(panelSlot, stripSlot, {
      hub: hub as any,
      getThreadId: () => "t1",
      getThreadGen: () => 1,
      onSendText: () => {},
    });

    await strip.watchProject("p1");
    (strip as any).planViewMode = "list";
    (strip as any).planSelectedId = "cor-A";
    strip.openTab("plan");

    // Open note on A, type text, focus with caret at 4..7
    (panelSlot.querySelector('[data-testid="mgmt-plan-note-toggle"]') as HTMLElement).dispatchEvent(new Event("click"));
    const inpA = panelSlot.querySelector('[data-testid="mgmt-plan-note-input"]') as HTMLInputElement;
    inpA.value = "note for A";
    inpA.dispatchEvent(new Event("input"));
    inpA.focus();
    inpA.setSelectionRange(4, 7);

    // Live push on same item A -> focus and selectionStart/End must be restored
    strip.handleInfo({ "mgmt.plan.d1": { ...planData, revision: 2 } });
    const inpA2 = panelSlot.querySelector('[data-testid="mgmt-plan-note-input"]') as HTMLInputElement;
    expect(dom.getActive()).toBe(inpA2);
    expect(inpA2.selectionStart).toBe(4);
    expect(inpA2.selectionEnd).toBe(7);

    // Blur the note box, push again -> must NOT steal focus
    dom.setActive(null);
    strip.handleInfo({ "mgmt.plan.d1": { ...planData, revision: 3 } });
    expect(dom.getActive()).toBeNull();

    // Switch to item B -> B must show an empty box, NOT A's words
    (strip as any).planSelectedId = "cor-B";
    strip.render();
    const inpB = panelSlot.querySelector('[data-testid="mgmt-plan-note-input"]') as HTMLInputElement;
    expect(inpB.value).toBe("");

    // Switch back to A -> A's words are still there
    (strip as any).planSelectedId = "cor-A";
    strip.render();
    expect((panelSlot.querySelector('[data-testid="mgmt-plan-note-input"]') as HTMLInputElement).value).toBe("note for A");

    // Submit A (in flight), switch to B and type B's note
    (panelSlot.querySelector(".bp-plan-note-form") as HTMLFormElement).dispatchEvent(new Event("submit"));
    expect(pending.length).toBe(1);
    expect(pending[0].target).toBe("cor-A");

    (strip as any).planSelectedId = "cor-B";
    strip.render();
    const inpB2 = panelSlot.querySelector('[data-testid="mgmt-plan-note-input"]') as HTMLInputElement;
    expect(inpB2.disabled).toBe(false);
    inpB2.value = "note for B";
    inpB2.dispatchEvent(new Event("input"));

    // A's reply finishes -> must NOT close or empty B's form
    pending[0].resolve();
    await new Promise((r) => setTimeout(r, 10));
    const inpB3 = panelSlot.querySelector('[data-testid="mgmt-plan-note-input"]') as HTMLInputElement;
    expect(inpB3).toBeDefined();
    expect(inpB3.value).toBe("note for B");

    // Back to A -> A's draft was cleared
    (strip as any).planSelectedId = "cor-A";
    strip.render();
    expect((panelSlot.querySelector('[data-testid="mgmt-plan-note-input"]') as HTMLInputElement).value).toBe("");
    strip.clear();
  });
});
