import { describe, expect, mock, test } from "bun:test";
import { installFakeDom } from "./md-swarm.test";

mock.module("virtual:i18n", () => ({ CATALOGS: { en: {} } }));
mock.module("virtual:provider-marks", () => ({ PROVIDER_MARKS: {} }));

const { ComposerView } = await import("../src/composer");

/** Where the composer begins, in px from the top of the window. */
let composerTop = 0;

function setupDom() {
  installFakeDom();
  const origCreate = document.createElement.bind(document);
  (document as any).createElement = (tag: string) => {
    const el: any = origCreate(tag);
    el.scrollTop = 0;
    if (!el.scrollIntoView) el.scrollIntoView = () => {};
    if (!el.focus) el.focus = () => {};
    if (!el.getBoundingClientRect) el.getBoundingClientRect = () => ({ top: composerTop });
    if (!el.removeAttribute) el.removeAttribute = (k: string) => { if (el.attrs) delete el.attrs[k]; };
    const origClosest = el.closest?.bind(el);
    el.closest = (sel: string) => {
      if (sel === "[data-testid]") {
        let cur: any = el;
        while (cur) {
          if (cur.getAttribute?.("data-testid")) return cur;
          cur = cur.parentNode ?? null;
        }
        return null;
      }
      return origClosest ? origClosest(sel) : null;
    };
    const origQsa = el.querySelectorAll?.bind(el);
    if (origQsa) {
      el.querySelectorAll = (sel: string) => {
        if (sel === ".bp-mp-row-main:not(:disabled)") {
          return origQsa(".bp-mp-row-main").filter((b: any) => !b.disabled);
        }
        return origQsa(sel);
      };
    }
    return el;
  };
  if (!(document as any).body) (document as any).body = (document as any).createElement("body");
  if (!(document as any).addEventListener) (document as any).addEventListener = () => {};
  if (!(document as any).removeEventListener) (document as any).removeEventListener = () => {};
  if (!(window as any).addEventListener) (window as any).addEventListener = () => {};
  if (!(window as any).removeEventListener) (window as any).removeEventListener = () => {};
  if (!(globalThis as any).HTMLTextAreaElement) (globalThis as any).HTMLTextAreaElement = class {};
  if (!(globalThis as any).HTMLElement) (globalThis as any).HTMLElement = class {};
  if (!(globalThis as any).localStorage) {
    (globalThis as any).localStorage = { getItem: () => null, setItem: () => {}, removeItem: () => {} };
  }
  if (!(document as any).createDocumentFragment) {
    (document as any).createDocumentFragment = () => (document as any).createElement("div");
  }
  if (!(globalThis as any).KeyboardEvent) {
    (globalThis as any).KeyboardEvent = class {
      type: string; key: string; bubbles: boolean;
      constructor(type: string, init: { key?: string; bubbles?: boolean } = {}) {
        this.type = type; this.key = init.key ?? ""; this.bubbles = Boolean(init.bubbles);
      }
      preventDefault() {}
      stopPropagation() {}
    };
  }
  if (!(globalThis as any).Event) {
    (globalThis as any).Event = class {
      type: string; bubbles: boolean;
      constructor(type: string, init: { bubbles?: boolean } = {}) {
        this.type = type; this.bubbles = Boolean(init.bubbles);
      }
      preventDefault() {}
      stopPropagation() {}
    };
  }
}

function snap(models: Array<{ value: string; label: string; ok?: boolean; why?: string }>) {
  return {
    picker: {
      chip: "claude/sonnet",
      sections: [
        {
          action: "provider",
          choices: [{ value: "claude", label: "Claude Code", ok: true, on: true }],
        },
        {
          action: "model",
          choices: models.map((m) => ({
            provider: "claude",
            value: m.value,
            label: m.label,
            ok: m.ok ?? true,
            why: m.why ?? "",
            on: m.value === "sonnet",
          })),
        },
      ],
    },
  };
}

describe("Composer kept model picker", () => {
  test("in a low window the picker is no higher than the room between the top bar and the composer", () => {
    setupDom();
    composerTop = 225;
    const composer = new ComposerView(document.createElement("div"), { onSend: () => {}, onStop: () => {} } as any);
    composer.setState(true, false);
    composer.openModelPicker();
    expect((composer as any).modelPickerEl.style.maxHeight).toBe("min(440px, 68vh, 177px)");
    composerTop = 0;
  });

  test("shows kept list immediately on reopen, preserves typed filter, marked row, and scroll across background refresh, and updates refused/gone models", async () => {
    setupDom();
    const host = document.createElement("div");
    document.body.appendChild(host);

    let resolveReq!: (v: unknown) => void;
    let calls = 0;
    const composer = new ComposerView(host, {
      onSend: () => {},
      onLoadModelPicker: () => {
        calls++;
        return new Promise((r) => { resolveReq = r; });
      },
    });
    composer.setState(true, false);
    composer.setPickerContext("t1");

    // 1st open: no cached list yet -> shows loading until first reply
    composer.openModelPicker();
    expect(calls).toBe(1);
    expect(host.querySelector('[data-testid="model-row-claude-opus"]')).toBeNull();
    resolveReq(snap([
      { value: "sonnet", label: "Claude Sonnet" },
      { value: "opus", label: "Claude Opus" },
      { value: "haiku", label: "Claude Haiku" },
    ]));
    await Promise.resolve();
    await Promise.resolve();
    expect(host.querySelector('[data-testid="model-row-claude-opus"]')).not.toBeNull();

    // Close and reopen on the SAME thread: kept list renders immediately (0 RTT) while refresh is in flight
    composer.closeModelPicker();
    composer.openModelPicker();
    expect(calls).toBe(2);
    expect(host.querySelector('[data-testid="model-row-claude-opus"]')).not.toBeNull();

    // User types filter, arrows down to mark Claude Opus, and scrolls body while background refresh is still pending
    const search = host.querySelector('[data-testid="model-picker-search"]') as any;
    const body = host.querySelector(".bp-mp-body") as any;
    search.value = "Claude";
    search.dispatchEvent(new (globalThis as any).Event("input", { bubbles: true }));
    search.dispatchEvent(new (globalThis as any).KeyboardEvent("keydown", { key: "ArrowDown", bubbles: true }));
    search.dispatchEvent(new (globalThis as any).KeyboardEvent("keydown", { key: "ArrowDown", bubbles: true }));
    body.scrollTop = 48;

    const markedBefore = (host.querySelector(".is-kbd") as any)?.closest("[data-testid]")?.getAttribute("data-testid");
    expect(markedBefore).toBe("model-row-claude-opus");

    // Background refresh arrives with Haiku now refused ("Not enabled") and Opus still available
    resolveReq(snap([
      { value: "sonnet", label: "Claude Sonnet" },
      { value: "opus", label: "Claude Opus" },
      { value: "haiku", label: "Claude Haiku", ok: false, why: "Not enabled" },
    ]));
    await Promise.resolve();
    await Promise.resolve();

    // Filter, marked row, and scroll position did NOT jump
    expect(search.value).toBe("Claude");
    expect(body.scrollTop).toBe(48);
    const markedAfter = (host.querySelector(".is-kbd") as any)?.closest("[data-testid]")?.getAttribute("data-testid");
    expect(markedAfter).toBe("model-row-claude-opus");

    // Refused model says so as today
    const haikuRow = host.querySelector('[data-testid="model-row-claude-haiku"]') as any;
    expect(haikuRow?.classList.contains("is-disabled")).toBe(true);
    const haikuBtn = haikuRow?.querySelector(".bp-mp-row-main") as any;
    expect(haikuBtn?.disabled).toBe(true);
    expect(haikuBtn?.title).toBe("Not enabled");
  });

  test("never shows another thread, account, or machine's kept list and drops late replies from the old context", async () => {
    setupDom();
    const host = document.createElement("div");
    document.body.appendChild(host);

    const resolvers: Array<(v: unknown) => void> = [];
    const composer = new ComposerView(host, {
      onSend: () => {},
      onLoadModelPicker: () => new Promise((r) => { resolvers.push(r); }),
    });
    composer.setState(true, false);
    composer.setPickerContext("t1");

    // Load t1's list
    composer.openModelPicker();
    resolvers.shift()!(snap([{ value: "opus", label: "Thread-1 Opus" }]));
    await Promise.resolve();
    await Promise.resolve();
    expect(host.textContent).toContain("Thread-1 Opus");
    composer.closeModelPicker();

    // Switch to another thread (or machine): kept list must be cleared immediately
    composer.setPickerContext("m2~t2");
    composer.openModelPicker();
    expect(host.textContent).not.toContain("Thread-1 Opus");
    expect(host.querySelector(".bp-mp-empty")?.textContent).toBe("…");

    // In-flight reply from m2~t2 arrives AFTER account/machine invalidation -> must be dropped and asked again automatically
    const staleResolve = resolvers.shift()!;
    composer.invalidateModelPicker();
    expect(resolvers.length).toBe(1);
    staleResolve(snap([{ value: "stale", label: "Stale Machine Model" }]));
    await Promise.resolve();
    await Promise.resolve();
    expect(host.textContent).not.toContain("Stale Machine Model");

    // The re-asked reply arrives and shows its rows (picker does not stay stuck at "…")
    resolvers.shift()!(snap([{ value: "fresh", label: "Fresh Machine Model" }]));
    await Promise.resolve();
    await Promise.resolve();
    expect(host.textContent).toContain("Fresh Machine Model");
  });

  test("unchanged sections reply while picker is loading keeps in-flight reply; changed machine invalidates, re-asks, and shows new rows", async () => {
    setupDom();
    const host = document.createElement("div");
    document.body.appendChild(host);

    const resolvers: Array<(v: unknown) => void> = [];
    const composer = new ComposerView(host, {
      onSend: () => {},
      onLoadModelPicker: () => new Promise((r) => { resolvers.push(r); }),
    });
    composer.setState(true, false);
    composer.setPickerContext("t1");

    // Simulate setMachineList's signature check
    let prevSig = JSON.stringify([["m1", true, false]]);
    const onSectionsMachines = (chips: Array<[string, boolean, boolean]>) => {
      const sig = JSON.stringify(chips);
      if (prevSig && sig !== prevSig) composer.invalidateModelPicker();
      prevSig = sig;
    };

    // 1. Open list, same machines arrive from sections before thread.picker answers -> answer still shows
    composer.openModelPicker();
    expect(resolvers.length).toBe(1);
    onSectionsMachines([["m1", true, false]]);
    expect(resolvers.length).toBe(1);
    resolvers.shift()!(snap([{ value: "sonnet", label: "Same-Machine Sonnet" }]));
    await Promise.resolve();
    await Promise.resolve();
    expect(host.textContent).toContain("Same-Machine Sonnet");
    composer.closeModelPicker();

    // 2. Open list again, a machine changes while refresh is in flight -> old reply dropped, re-asked, new rows show
    composer.openModelPicker();
    expect(resolvers.length).toBe(1);
    const oldReply = resolvers.shift()!;
    onSectionsMachines([["m1", false, true]]);
    expect(resolvers.length).toBe(1);
    oldReply(snap([{ value: "old", label: "Old-Machine Model" }]));
    await Promise.resolve();
    await Promise.resolve();
    expect(host.textContent).not.toContain("Old-Machine Model");
    resolvers.shift()!(snap([{ value: "new", label: "New-Machine Model" }]));
    await Promise.resolve();
    await Promise.resolve();
    expect(host.textContent).toContain("New-Machine Model");
  });
});
