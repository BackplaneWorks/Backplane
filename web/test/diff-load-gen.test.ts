import { describe, expect, mock, test } from "bun:test";
import { installFakeDom } from "./md-swarm.test";

mock.module("virtual:i18n", () => ({ CATALOGS: { en: {} } }));

const { mountDiffPane } = await import("../src/viewers/diff-pane");

function makePage(scope: string, fileName: string, opts?: { acts?: string[]; undo?: boolean }) {
  return {
    scope,
    scopes: [
      { id: "thread", label: "Thread", n: 1 },
      { id: "unstaged", label: "Unstaged", n: 1 },
      { id: "staged", label: "Staged", n: 1 },
    ],
    context: 3,
    summary: fileName,
    held: 0,
    open: 0,
    undo: opts?.undo ?? false,
    comments: [],
    files: [
      {
        name: fileName,
        status: "M",
        adds: 1,
        dels: 0,
        acts: opts?.acts ?? [],
        lines: [
          { k: 3, t: "@@ -1,1 +1,2 @@", h: "h1", a: opts?.acts ?? [] },
          { k: 1, o: 0, n: 1, t: `+${fileName}`, h: "h1" },
        ],
        comments: [],
      },
    ],
  };
}

function setupEnv() {
  installFakeDom();
  const origCreate = document.createElement.bind(document);
  (document as any).createElement = (tag: string) => {
    const el: any = origCreate(tag);
    if (!el.removeAttribute) el.removeAttribute = (k: string) => { if (el.attrs) delete el.attrs[k]; };
    if (!el.scrollIntoView) el.scrollIntoView = () => {};
    if (!el.dataset) el.dataset = {};
    return el;
  };
  Object.defineProperty(document, "visibilityState", { configurable: true, get: () => "visible" });
  const winListeners = new Map<string, Set<() => void>>();
  (window as any).addEventListener = (t: string, fn: () => void) => {
    if (!winListeners.has(t)) winListeners.set(t, new Set());
    winListeners.get(t)!.add(fn);
  };
  (window as any).removeEventListener = (t: string, fn: () => void) => {
    winListeners.get(t)?.delete(fn);
  };
  (window as any).setTimeout = setTimeout;
  (window as any).clearTimeout = clearTimeout;
  if (!(document as any).addEventListener) (document as any).addEventListener = () => {};
  if (!(document as any).removeEventListener) (document as any).removeEventListener = () => {};
  return {
    fireFocus: () => { for (const fn of [...(winListeners.get("focus") ?? [])]) fn(); },
  };
}

describe("diff-pane load generation guard and hunk reply handling", () => {
  test("ignores a stale viewer.review reply that arrives after switching scope", async () => {
    setupEnv();
    const pending: Array<{ scope: string; resolve: (v: any) => void }> = [];
    const hub = {
      rpc: (m: string, p: any) => {
        if (m === "viewer.review") {
          return new Promise((resolve) => { pending.push({ scope: p.scope, resolve }); });
        }
        return Promise.resolve({});
      },
    };

    const host = document.createElement("div");
    const mounted = mountDiffPane(host, {
      hub: hub as any,
      pane: { id: "p1", kind: "diff", title: "Diff", threadId: "peer~t1" } as any,
    });

    expect(pending.length).toBe(1);
    pending[0].resolve({ review: makePage("thread", "old.ts") });
    await new Promise((r) => setTimeout(r, 10));
    expect(host.textContent).toContain("old.ts");

    const refreshBtn = [...host.querySelectorAll("button")].find((b) => b.textContent === "Refresh") as HTMLElement;
    refreshBtn.dispatchEvent(new Event("click"));
    expect(pending.length).toBe(2);

    const stagedBtn = [...host.querySelectorAll("button")].find((b) => b.textContent?.includes("Staged")) as HTMLElement;
    stagedBtn.dispatchEvent(new Event("click"));
    expect(pending.length).toBe(3);

    // Newer "staged" resolves first, stale "thread" resolves late
    pending[2].resolve({ review: makePage("staged", "staged.ts") });
    await new Promise((r) => setTimeout(r, 10));
    expect(host.textContent).toContain("staged.ts");

    pending[1].resolve({ review: makePage("thread", "old.ts") });
    await new Promise((r) => setTimeout(r, 10));
    expect(host.textContent).toContain("staged.ts");
    expect(host.textContent).not.toContain("old.ts");

    mounted.destroy();
  });

  test("quiet load starting after discard and answering BEFORE or AFTER still shows Undo and keeps newer page", async () => {
    for (const order of ["load-first", "hunk-first"] as const) {
      const env = setupEnv();
      const reviewPending: Array<{ resolve: (v: any) => void }> = [];
      const hunkPending: Array<{ resolve: (v: any) => void; reject: (e: Error) => void }> = [];
      const hub = {
        rpc: (m: string) => {
          if (m === "viewer.review") return new Promise((resolve) => { reviewPending.push({ resolve }); });
          if (m === "viewer.hunk") return new Promise((resolve, reject) => { hunkPending.push({ resolve, reject }); });
          return Promise.resolve({});
        },
      };

      const host = document.createElement("div");
      const mounted = mountDiffPane(host, {
        hub: hub as any,
        pane: { id: "p1", kind: "diff", title: "Diff", threadId: "t1" } as any,
      });

      reviewPending[0].resolve({ review: makePage("thread", "before.ts", { acts: ["discard"] }) });
      await new Promise((r) => setTimeout(r, 10));

      // Click Discard on file, then confirm Discard
      const discBtn = [...host.querySelectorAll("button")].find((b) => b.textContent?.includes("Discard")) as HTMLElement;
      discBtn.dispatchEvent(new Event("click"));
      const confirmBtn = [...host.querySelectorAll("button")].find((b) => b.textContent?.includes("Discard")) as HTMLElement;
      confirmBtn.dispatchEvent(new Event("click"));
      expect(hunkPending.length).toBe(1);

      // Focus triggers a quiet load(true) while discard is in flight
      env.fireFocus();
      expect(reviewPending.length).toBe(2);

      const postDiscard = { review: makePage("thread", "after-discard.ts", { undo: true }), text: "Discarded" };
      const staleLoad = { review: makePage("thread", "before.ts", { acts: ["discard"] }) };

      if (order === "load-first") {
        reviewPending[1].resolve(staleLoad);
        await new Promise((r) => setTimeout(r, 10));
        hunkPending[0].resolve(postDiscard);
        await new Promise((r) => setTimeout(r, 10));
      } else {
        hunkPending[0].resolve(postDiscard);
        await new Promise((r) => setTimeout(r, 10));
        reviewPending[1].resolve(staleLoad);
        await new Promise((r) => setTimeout(r, 10));
      }

      const toast = host.querySelector(".bp-diff-toast") as HTMLElement;
      expect(toast.hidden).toBe(false);
      expect(toast.textContent).toContain("Discarded");
      expect(toast.textContent).toContain("Undo");
      expect(host.textContent).toContain("after-discard.ts");
      expect(host.textContent).not.toContain("before.ts");

      mounted.destroy();
    }
  });

  test("hunk refusal during an in-flight load is still shown to the person", async () => {
    const env = setupEnv();
    const reviewPending: Array<{ resolve: (v: any) => void }> = [];
    const hunkPending: Array<{ reject: (e: Error) => void }> = [];
    const hub = {
      rpc: (m: string) => {
        if (m === "viewer.review") return new Promise((resolve) => { reviewPending.push({ resolve }); });
        if (m === "viewer.hunk") return new Promise((_res, reject) => { hunkPending.push({ reject }); });
        return Promise.resolve({});
      },
    };

    const host = document.createElement("div");
    const mounted = mountDiffPane(host, {
      hub: hub as any,
      pane: { id: "p1", kind: "diff", title: "Diff", threadId: "t1" } as any,
    });

    reviewPending[0].resolve({ review: makePage("unstaged", "a.ts", { acts: ["stage"] }) });
    await new Promise((r) => setTimeout(r, 10));

    const bodyEl = host.querySelector('[data-testid="diff-body"]') as HTMLElement;
    const stageBtn = [...bodyEl.querySelectorAll("button")].find((b) => b.textContent?.includes("Stage")) as HTMLElement;
    stageBtn.dispatchEvent(new Event("click"));
    expect(hunkPending.length).toBe(1);

    // Quiet load starts while hunk is in flight
    env.fireFocus();
    expect(reviewPending.length).toBe(2);

    // Hunk is refused -> error must still be displayed
    hunkPending[0].reject(new Error("index locked"));
    await new Promise((r) => setTimeout(r, 10));

    const toast = host.querySelector(".bp-diff-toast") as HTMLElement;
    expect(toast.hidden).toBe(false);
    expect(toast.textContent).toContain("index locked");
    mounted.destroy();
  });

  test("scope switched while hunk is under way keeps the new scope and still shows the hunk message", async () => {
    setupEnv();
    const reviewPending: Array<{ scope: string; resolve: (v: any) => void }> = [];
    const hunkPending: Array<{ resolve: (v: any) => void }> = [];
    const hub = {
      rpc: (m: string, p: any) => {
        if (m === "viewer.review") return new Promise((resolve) => { reviewPending.push({ scope: p.scope, resolve }); });
        if (m === "viewer.hunk") return new Promise((resolve) => { hunkPending.push({ resolve }); });
        return Promise.resolve({});
      },
    };

    const host = document.createElement("div");
    const mounted = mountDiffPane(host, {
      hub: hub as any,
      pane: { id: "p1", kind: "diff", title: "Diff", threadId: "t1" } as any,
    });

    reviewPending[0].resolve({ review: makePage("unstaged", "unstaged.ts", { acts: ["stage"] }) });
    await new Promise((r) => setTimeout(r, 10));

    // Start stage hunk on unstaged
    const bodyEl = host.querySelector('[data-testid="diff-body"]') as HTMLElement;
    const stageBtn = [...bodyEl.querySelectorAll("button")].find((b) => b.textContent?.includes("Stage")) as HTMLElement;
    stageBtn.dispatchEvent(new Event("click"));
    expect(hunkPending.length).toBe(1);

    // Switch scope to staged while hunk is in flight
    const stagedBtn = [...host.querySelectorAll("button")].find((b) => b.textContent?.includes("Staged")) as HTMLElement;
    stagedBtn.dispatchEvent(new Event("click"));
    expect(reviewPending.length).toBe(2);
    expect(reviewPending[1].scope).toBe("staged");
    reviewPending[1].resolve({ review: makePage("staged", "staged-view.ts") });
    await new Promise((r) => setTimeout(r, 10));
    expect(host.textContent).toContain("staged-view.ts");

    // Now the old unstaged hunk finishes -> must NOT revert to unstaged.ts, MUST still show "Staged", and trigger quiet reload of staged
    hunkPending[0].resolve({ review: makePage("unstaged", "unstaged.ts"), text: "Staged" });
    await new Promise((r) => setTimeout(r, 10));

    const toast = host.querySelector(".bp-diff-toast") as HTMLElement;
    expect(toast.hidden).toBe(false);
    expect(toast.textContent).toContain("Staged");
    expect(host.textContent).toContain("staged-view.ts");
    expect(host.textContent).not.toContain("unstaged.ts");
    expect(reviewPending.length).toBe(3);
    expect(reviewPending[2].scope).toBe("staged");

    mounted.destroy();
  });
});
