import { describe, expect, mock, test } from "bun:test";
import { installFakeDom } from "./md-swarm.test";
import {
  MIRROR_PENDING_TTL_MS,
  PermissionChangeFailedError,
  PermissionModeController,
  type PermissionMode,
  type PermissionPickRpcResult,
} from "../src/model-picker-model";
import { isTransientSendError, WebOutbox } from "../src/outbox";
import { Outgoing, sendMessage, type OutgoingMessage } from "../src/send-message";
import { SentOnce } from "../src/sent-once";
import { HubRpcError } from "../src/ws";

mock.module("virtual:i18n", () => ({ CATALOGS: { en: {}, es: {}, ja: {} } }));
mock.module("virtual:provider-marks", () => ({ PROVIDER_MARKS: {} }));

const { addWords, setLocale } = await import("../src/i18n");
const { ComposerView } = await import("../src/composer");

addWords({
  en: {
    "native.thread.permissions": "Permissions",
    "native.thread.permissions.approval": "Approval required",
    "native.thread.permissions.edits": "Auto-accept edits",
    "native.thread.permissions.auto": "Auto",
    "native.thread.permissions.full": "Full access",
  },
  es: {
    "native.thread.permissions": "Permisos",
    "native.thread.permissions.approval": "Requiere aprobación",
    "native.thread.permissions.edits": "Aceptar ediciones automáticamente",
    "native.thread.permissions.auto": "Auto",
    "native.thread.permissions.full": "Acceso completo",
  },
  ja: {
    "native.thread.permissions": "権限",
    "native.thread.permissions.approval": "承認が必要",
    "native.thread.permissions.edits": "編集を自動承認",
    "native.thread.permissions.auto": "自動",
    "native.thread.permissions.full": "フルアクセス",
  },
});

function clickEl(el: any) {
  el.dispatchEvent({ type: "click", preventDefault() {}, stopPropagation() {} });
}

function makeMemoryStorage() {
  const map = new Map<string, string>();
  return {
    map,
    getItem: (k: string) => map.get(k) ?? null,
    setItem: (k: string, v: string) => { map.set(k, v); },
    removeItem: (k: string) => { map.delete(k); },
  };
}

function setupDom() {
  installFakeDom();
  const docListeners = new Map<string, Set<(e: any) => void>>();
  let activeEl: any = null;
  const origCreate = document.createElement.bind(document);
  (document as any).createElement = (tag: string) => {
    const el: any = origCreate(tag);
    el.scrollTop = 0;
    if (!el.scrollIntoView) el.scrollIntoView = () => {};
    el.focus = () => { activeEl = el; };
    if (!el.contains) {
      el.contains = (target: any) => {
        let cur = target;
        while (cur) {
          if (cur === el) return true;
          cur = cur.parentNode ?? null;
        }
        return false;
      };
    }
    if (!el.getBoundingClientRect) el.getBoundingClientRect = () => ({ top: 480 });
    if (!el.removeAttribute) el.removeAttribute = (k: string) => { if (el.attrs) delete el.attrs[k]; };
    return el;
  };
  Object.defineProperty(document, "activeElement", {
    configurable: true,
    get: () => activeEl,
  });
  if (!(document as any).body) (document as any).body = (document as any).createElement("body");
  (document as any).addEventListener = (type: string, fn: (e: any) => void) => {
    let set = docListeners.get(type);
    if (!set) { set = new Set(); docListeners.set(type, set); }
    set.add(fn);
  };
  (document as any).removeEventListener = (type: string, fn: (e: any) => void) => {
    docListeners.get(type)?.delete(fn);
  };
  (document as any).dispatchEvent = (ev: any) => {
    for (const fn of [...(docListeners.get(ev.type) ?? [])]) fn(ev);
  };
  if (!(window as any).addEventListener) (window as any).addEventListener = () => {};
  if (!(window as any).removeEventListener) (window as any).removeEventListener = () => {};
  if (!(globalThis as any).HTMLTextAreaElement) (globalThis as any).HTMLTextAreaElement = class {};
  if (!(globalThis as any).HTMLElement) (globalThis as any).HTMLElement = class {};
  if (!(globalThis as any).localStorage) {
    (globalThis as any).localStorage = makeMemoryStorage();
  }
  if (!(document as any).createDocumentFragment) {
    (document as any).createDocumentFragment = () => (document as any).createElement("div");
  }
}

function pickerPayload(runtime: string, opts?: { disableFull?: boolean }) {
  const effective = runtime || "full-access";
  return {
    picker: {
      chip: "claude / opus / high",
      sections: [
        {
          title: "Provider",
          action: "provider",
          choices: [{ label: "claude", value: "claude", on: true, ok: true, why: "" }],
        },
        {
          title: "Model",
          action: "model",
          choices: [{ label: "opus", value: "opus", on: true, ok: true, why: "" }],
        },
        {
          title: "Effort",
          action: "effort",
          choices: [
            { label: "auto", value: "", on: false, ok: true, why: "" },
            { label: "high", value: "high", on: true, ok: true, why: "" },
          ],
        },
        {
          title: "Permissions",
          action: "runtime",
          choices: [
            { label: "Approval required", value: "approval-required", on: effective === "approval-required", ok: true, why: "" },
            { label: "Auto-accept edits", value: "auto-accept-edits", on: effective === "auto-accept-edits", ok: true, why: "" },
            { label: "Auto", value: "auto", on: effective === "auto", ok: true, why: "" },
            {
              label: "Full access",
              value: "full-access",
              on: effective === "full-access",
              ok: !opts?.disableFull,
              why: opts?.disableFull ? "Disabled by policy" : "",
            },
          ],
        },
      ],
    },
  };
}

async function flushMicrotasks() {
  for (let i = 0; i < 8; i++) await Promise.resolve();
}

describe("Web composer permission mode picker", () => {
  test("renders choices, handles existing thread pick, empty-runtime Full access push, focus restoration, disabled choices, and locales", async () => {
    setupDom();
    setLocale("en");
    const host = document.createElement("div");
    document.body.appendChild(host);

    const storage = makeMemoryStorage();
    const controller = new PermissionModeController(storage);
    let currentRuntime = "approval-required";
    const rpcCalls: Array<{ method: string; params: Record<string, unknown> }> = [];

    const composer = new ComposerView(host, {
      onSend: () => {},
      onRunCommand: () => {},
      onInterrupt: () => {},
      onQueryMentions: async () => [],
      onLoadModelPicker: async () => pickerPayload(currentRuntime, { disableFull: true }),
      reconcilePickerSnapshot: (snap) => controller.reconcilePickerSnapshot("t-existing", snap),
      onSelectPermission: async (runtime) => {
        await controller.select({
          threadId: "t-existing",
          runtime,
          previousRuntime: currentRuntime,
          rpc: async (params) => {
            rpcCalls.push({ method: "thread.pick", params });
            currentRuntime = params.value === "full-access" ? "" : params.value;
            return { thread: { id: "t-existing", runtime: currentRuntime } };
          },
          isCurrent: () => true,
          onApplied: (_thread, applied) => composer.syncPickerRuntime(applied),
          onError: (e) => composer.showError(String(e)),
        });
      },
    });
    try {
      composer.setState(true, false);
      composer.setPickerContext("t-existing");
      composer.openModelPicker();
      await flushMicrotasks();

      const section = host.querySelector('[data-testid="model-picker-permissions"]') as any;
      expect(section).not.toBeNull();
      expect(section.classList.contains("bp-hidden")).toBe(false);
      expect(section.getAttribute("role")).toBe("group");
      expect(section.getAttribute("aria-label")).toBe("Permissions");
      expect(section.querySelector(".bp-mp-permissions-lbl")?.textContent).toBe("Permissions");

      const approvalBtn = host.querySelector('[data-testid="model-perm-approval-required"]') as any;
      const editsBtn = host.querySelector('[data-testid="model-perm-auto-accept-edits"]') as any;
      const autoBtn = host.querySelector('[data-testid="model-perm-auto"]') as any;
      const fullBtn = host.querySelector('[data-testid="model-perm-full-access"]') as any;

      expect(approvalBtn.textContent).toBe("Approval required");
      expect(approvalBtn.classList.contains("active")).toBe(true);
      expect(approvalBtn.getAttribute("aria-pressed")).toBe("true");
      expect(editsBtn.textContent).toBe("Auto-accept edits");
      expect(autoBtn.textContent).toBe("Auto");
      expect(autoBtn.classList.contains("active")).toBe(false);
      expect(fullBtn.textContent).toBe("Full access");
      expect(fullBtn.disabled).toBe(true);
      expect(fullBtn.title).toBe("Disabled by policy");

      // Disabled choice refuses click even if an event reaches it
      clickEl(fullBtn);
      await flushMicrotasks();
      expect(rpcCalls).toEqual([]);

      // Focus Auto button before clicking -> focus is restored onto the re-rendered Auto button
      autoBtn.focus();
      clickEl(autoBtn);
      await flushMicrotasks();
      expect(rpcCalls).toEqual([
        { method: "thread.pick", params: { thread: "t-existing", action: "runtime", value: "auto" } },
      ]);
      expect(composer.isModelPickerOpen()).toBe(true);
      const activeAuto = host.querySelector('[data-testid="model-perm-auto"]') as any;
      expect(activeAuto.classList.contains("active")).toBe(true);
      expect(activeAuto.getAttribute("aria-pressed")).toBe("true");
      expect(document.activeElement).toBe(activeAuto);
      expect((host.querySelector('[data-testid="model-perm-approval-required"]') as any).classList.contains("active")).toBe(false);

      // Push update from another device switching to Full access sends wire `runtime: ""`
      composer.syncPickerRuntime(controller.reconcileRuntime("t-existing", ""));
      expect((host.querySelector('[data-testid="model-perm-full-access"]') as any).classList.contains("active")).toBe(true);
      expect((host.querySelector('[data-testid="model-perm-auto"]') as any).classList.contains("active")).toBe(false);

      // Partial push without `runtime` field is ignored (does not flip active mode)
      composer.syncPickerRuntime(controller.reconcileRuntime("t-existing", undefined));
      expect((host.querySelector('[data-testid="model-perm-full-access"]') as any).classList.contains("active")).toBe(true);

      // Locale switching re-renders localized permission labels and group aria-label
      setLocale("es");
      composer.refreshLocale();
      expect(section.getAttribute("aria-label")).toBe("Permisos");
      expect(section.querySelector(".bp-mp-permissions-lbl")?.textContent).toBe("Permisos");
      expect((host.querySelector('[data-testid="model-perm-approval-required"]') as any).textContent).toBe("Requiere aprobación");
      expect((host.querySelector('[data-testid="model-perm-full-access"]') as any).textContent).toBe("Acceso completo");

      // Escape on document closes the open model picker even after focus moved off search input
      (document as any).dispatchEvent({ type: "keydown", key: "Escape", preventDefault() {}, stopPropagation() {} });
      expect(composer.isModelPickerOpen()).toBe(false);
    } finally {
      setLocale("en");
      composer.destroy();
    }
  });

  test("new thread creation awaits pending picks, remembers acknowledged choice, and allows changes before first message", async () => {
    setupDom();
    setLocale("en");
    const host = document.createElement("div");
    document.body.appendChild(host);

    const storage = makeMemoryStorage();
    const controller = new PermissionModeController(storage);
    const threadRuntimes = new Map<string, string>();
    const createCalls: Array<Record<string, unknown>> = [];
    const pickCalls: Array<Record<string, unknown>> = [];
    let activeThread = "";
    let seq = 0;
    let holdNextPick: (() => void) | null = null;

    const createThread = async (projectId: string) => {
      const params = await controller.newThreadParams(projectId);
      createCalls.push(params);
      const id = `t-new-${++seq}`;
      // Hub data/mod.rs defaults to "approval-required" when runtime is omitted
      threadRuntimes.set(id, params.runtime === "full-access" ? "" : (params.runtime ?? "approval-required"));
      activeThread = id;
      composer.setPickerContext(id);
      return id;
    };

    const composer = new ComposerView(host, {
      onSend: () => {},
      onRunCommand: () => {},
      onInterrupt: () => {},
      onQueryMentions: async () => [],
      onLoadModelPicker: async () => pickerPayload(threadRuntimes.get(activeThread) ?? "approval-required"),
      reconcilePickerSnapshot: (snap) => controller.reconcilePickerSnapshot(activeThread, snap),
      onSelectPermission: async (runtime) => {
        const tid = activeThread;
        await controller.select({
          threadId: tid,
          runtime,
          previousRuntime: threadRuntimes.get(tid),
          rpc: async (params) => {
            pickCalls.push(params);
            if (holdNextPick) {
              await new Promise<void>((resolve) => { holdNextPick = resolve; });
            }
            const wireRuntime = params.value === "full-access" ? "" : params.value;
            threadRuntimes.set(tid, wireRuntime);
            return { thread: { id: tid, runtime: wireRuntime } };
          },
          isCurrent: () => activeThread === tid,
          onApplied: (_thread, applied) => composer.syncPickerRuntime(applied),
          onError: (e) => composer.showError(String(e)),
        });
      },
    });
    try {
      composer.setState(true, false);

      // 1. First new thread: nothing remembered -> omits runtime (hub defaults to approval-required)
      const firstId = await createThread("proj-1");
      expect(createCalls[0]).toEqual({ project: "proj-1" });
      expect(threadRuntimes.get(firstId)).toBe("approval-required");

      // User opens picker BEFORE first message and switches to Auto while RPC is held in flight
      composer.openModelPicker();
      await flushMicrotasks();
      expect((host.querySelector('[data-testid="model-perm-approval-required"]') as any).classList.contains("active")).toBe(true);
      holdNextPick = () => {};
      clickEl(host.querySelector('[data-testid="model-perm-auto"]'));
      await flushMicrotasks();

      // Starting a second thread while Auto is still pending waits for it so it receives runtime: "auto"
      const secondPromise = createThread("proj-1");
      await flushMicrotasks();
      expect(createCalls).toHaveLength(1);
      const release = holdNextPick!;
      holdNextPick = null;
      release();
      const secondId = await secondPromise;

      expect(pickCalls).toEqual([{ thread: firstId, action: "runtime", value: "auto" }]);
      expect(createCalls[1]).toEqual({ project: "proj-1", runtime: "auto" });
      expect(threadRuntimes.get(secondId)).toBe("auto");

      // Clearing on logout/revocation resets new threads back to omitting runtime
      controller.clearRemembered();
      const thirdId = await createThread("proj-1");
      expect(createCalls[2]).toEqual({ project: "proj-1" });
      expect(threadRuntimes.get(thirdId)).toBe("approval-required");
    } finally {
      composer.destroy();
    }
  });

  test("out-of-order replies, failed selections, thread switches, and logout never overwrite newer permission choices", async () => {
    const storage = makeMemoryStorage();
    const controller = new PermissionModeController(storage);

    const pending: Array<{
      value: PermissionMode;
      resolve: (r: PermissionPickRpcResult) => void;
      reject: (e: Error) => void;
    }> = [];
    const appliedLog: Array<{ tid: string; mode: PermissionMode }> = [];
    const errors: string[] = [];
    let currentThread = "t1";

    const trigger = (tid: string, mode: PermissionMode) =>
      controller.select({
        threadId: tid,
        runtime: mode,
        rpc: (params) =>
          new Promise<PermissionPickRpcResult>((resolve, reject) => {
            pending.push({ value: params.value, resolve, reject });
          }),
        isCurrent: () => currentThread === tid,
        onApplied: (_thread, applied) => appliedLog.push({ tid, mode: applied }),
        onError: (e) => errors.push(e instanceof Error ? e.message : String(e)),
      });

    // Pick 1: Full access (slow), Pick 2: Approval required (serialized after Pick 1 on the same thread)
    const p1 = trigger("t1", "full-access");
    const p2 = trigger("t1", "approval-required");
    await flushMicrotasks();

    // Pick 1 runs on the wire first; Pick 2 waits behind it on the same thread
    expect(pending.map((p) => p.value)).toEqual(["full-access"]);
    pending[0].resolve({ thread: { id: "t1", runtime: "" } });
    await p1;
    await flushMicrotasks();
    // Because Pick 2 is already newer (seq=2), Pick 1 must NOT write localStorage or UI
    expect(controller.remembered()).toBe("");
    expect(appliedLog).toEqual([]);

    // Pick 2 now runs on the wire and commits Approval required last
    expect(pending.map((p) => p.value)).toEqual(["full-access", "approval-required"]);
    pending[1].resolve({ thread: { id: "t1", runtime: "approval-required" } });
    await p2;
    expect(controller.remembered()).toBe("approval-required");
    expect(appliedLog).toEqual([{ tid: "t1", mode: "approval-required" }]);

    // Cross-thread out-of-order replies: Pick 3 on t1 (slow Full access) vs Pick 4 on t2 (fast Approval required)
    const p3 = trigger("t1", "full-access");
    currentThread = "t2";
    const p4 = trigger("t2", "approval-required");
    await flushMicrotasks();
    pending[3].resolve({ thread: { id: "t2", runtime: "approval-required" } });
    await p4;
    expect(controller.remembered()).toBe("approval-required");
    pending[2].resolve({ thread: { id: "t1", runtime: "" } });
    await p3;
    // Delayed cross-thread reply from Pick 3 must NOT overwrite Pick 4's remembered Approval required
    expect(controller.remembered()).toBe("approval-required");
    expect(appliedLog).toEqual([
      { tid: "t1", mode: "approval-required" },
      { tid: "t2", mode: "approval-required" },
    ]);

    // Failed pick must NOT overwrite remembered mode and surfaces error on current thread
    currentThread = "t1";
    const p5 = trigger("t1", "auto");
    await flushMicrotasks();
    pending[4].reject(new Error("permission denied"));
    await p5;
    expect(controller.remembered()).toBe("approval-required");
    expect(errors).toEqual(["permission denied"]);

    // Thread switch while pick is in flight: does not touch new thread UI
    const p6 = trigger("t1", "auto");
    await flushMicrotasks();
    currentThread = "t2";
    pending[5].resolve({ thread: { id: "t1", runtime: "auto" } });
    await p6;
    expect(controller.remembered()).toBe("auto");
    expect(appliedLog).toEqual([
      { tid: "t1", mode: "approval-required" },
      { tid: "t2", mode: "approval-required" },
    ]);

    // Logout while pick is in flight: delayed reply must NOT repopulate localStorage
    const p7 = trigger("t2", "full-access");
    await flushMicrotasks();
    controller.clearRemembered();
    pending[6].resolve({ thread: { id: "t2", runtime: "" } });
    await p7;
    expect(controller.remembered()).toBe("");
  });

  test("message send waits for pending per-thread permission change before dispatching message.send", async () => {
    const storage = makeMemoryStorage();
    const controller = new PermissionModeController(storage);
    const events: string[] = [];
    let finishPick!: () => void;

    const pickPromise = controller.select({
      threadId: "peer1~t9",
      runtime: "approval-required",
      rpc: async () => {
        events.push("pick:start");
        await new Promise<void>((resolve) => { finishPick = resolve; });
        events.push("pick:done");
        return { thread: { id: "peer1~t9", runtime: "approval-required" } };
      },
      isCurrent: () => true,
      onApplied: () => {},
      onError: () => {},
    });

    // Another thread's send is NOT blocked by peer1~t9's pending pick
    const otherSend = (async () => {
      await controller.awaitPendingForThread("t-other");
      events.push("send:t-other");
    })();
    await otherSend;
    expect(events).toEqual(["pick:start", "send:t-other"]);

    // Same thread's send waits until pick completes
    const sameSend = (async () => {
      await controller.awaitPendingForThread("peer1~t9");
      events.push("send:peer1~t9");
    })();
    await flushMicrotasks();
    expect(events).toEqual(["pick:start", "send:t-other"]);

    finishPick();
    await Promise.all([pickPromise, sameSend]);
    expect(events).toEqual(["pick:start", "send:t-other", "pick:done", "send:peer1~t9"]);
  });

  test("failed permission change blocks waiting sends and preserves messages for explicit retry", async () => {
    const storage = makeMemoryStorage();
    const controller = new PermissionModeController(storage);
    const outbox = new WebOutbox(null);
    let rejectPick!: (err: Error) => void;

    const pickPromise = controller.select({
      threadId: "peer1~t10",
      runtime: "approval-required",
      rpc: () => new Promise<PermissionPickRpcResult>((_resolve, reject) => { rejectPick = reject; }),
      isCurrent: () => true,
      onApplied: () => {},
      onError: () => {},
    });
    await flushMicrotasks();

    // Plain-text outbox messages queued before pick rejection vs submitted AFTER pick rejection
    const outboxGuards = new Map<string, number>();
    outboxGuards.set("c1", controller.captureSendGuard("peer1~t10"));
    outbox.push({ thread: "peer1~t10", text: "first msg", clientId: "c1", at: 1, replyTo: null });
    outboxGuards.set("c2", controller.captureSendGuard("peer1~t10"));
    outbox.push({ thread: "peer1~t10", text: "second msg", clientId: "c2", at: 2, replyTo: null });

    let holdAfterFail!: () => void;
    let firstCatchReached = false;
    const sentOutboxIds: string[] = [];
    const flushLoop = async () => {
      while (true) {
        const it = outbox.next();
        if (!it) break;
        outbox.markInFlight(it.clientId);
        try {
          await controller.awaitPendingForThread(it.thread, outboxGuards.get(it.clientId) ?? 0);
          outboxGuards.delete(it.clientId);
          outbox.ack(it.clientId);
          sentOutboxIds.push(it.clientId);
        } catch (e) {
          expect(e).toBeInstanceOf(PermissionChangeFailedError);
          expect(isTransientSendError(e)).toBe(false);
          const why = e instanceof Error ? e.message : "Failed";
          outboxGuards.delete(it.clientId);
          outbox.fail(it.clientId, why);
          if (!firstCatchReached) {
            firstCatchReached = true;
            await new Promise<void>((resolve) => { holdAfterFail = resolve; });
          }
        }
      }
    };

    const firstFlush = flushLoop();
    rejectPick(new Error("hub offline"));
    await pickPromise;
    await flushMicrotasks();

    // Queue c3 AFTER the rejection settled while firstFlush is still active on the same thread -> fresh guard!
    outboxGuards.set("c3", controller.captureSendGuard("peer1~t10"));
    outbox.push({ thread: "peer1~t10", text: "after rejection", clientId: "c3", at: 3, replyTo: null });
    holdAfterFail();
    await firstFlush;

    // c1 and c2 (queued before rejection) failed under their own guards, while c3 (fresh guard) succeeded
    expect(sentOutboxIds).toEqual(["c3"]);
    const failedItems = outbox.forThread("peer1~t10");
    expect(failedItems).toHaveLength(2);
    expect(failedItems[0].why).toContain("Could not update permissions");
    expect(failedItems[1].why).toContain("Could not update permissions");

    // Explicit user retry of c1 captures a fresh guard and succeeds
    outbox.retry("c1");
    outboxGuards.set("c1", controller.captureSendGuard("peer1~t10"));
    await flushLoop();
    expect(sentOutboxIds).toEqual(["c3", "c1"]);

    // Attachment upload race: permission pick fails BEFORE upload finishes -> blocked, restored, then explicit resend
    // reusing the same SentOnce clientId captures a fresh guard on the new OutgoingMessage and SUCCEEDS!
    const outgoing = new Outgoing();
    const sentOnce = new SentOnce(null, "p1");
    const outgoingGuards = new WeakMap<OutgoingMessage, number>();
    let finishUpload!: () => void;
    let attachRpcCalls = 0;
    let tryAgainCalls = 0;
    let restoredText = "";
    let shownErr: unknown = null;
    let uploadPending = true;
    const seenClientIds: string[] = [];

    const attCtx = {
      getSelectedThreadId: () => "t-att",
      getThreadGen: () => 1,
      getReplying: () => null,
      setReplying: () => {},
      hasReplyFeature: () => false,
      makeClientId: () => "att-1",
      sent: sentOnce,
      outgoing,
      replyLine: (s: string) => s,
      queuePlainText: () => {},
      upsertEntry: (entry: any) => {
        const m = entry.clientId ? outgoing.get(entry.clientId) : undefined;
        if (m && !outgoingGuards.has(m)) {
          outgoingGuards.set(m, controller.captureSendGuard(m.thread));
        }
      },
      removeEntry: () => {},
      uploadAttachedFile: async () => ({ name: "a.png", path: "a.png" }),
      pictures: () =>
        uploadPending
          ? new Promise<any>((resolve) => {
              finishUpload = () => resolve([{ key: "k1", name: "a.png", mime: "image/png", bytes: 4 }]);
            })
          : [{ key: "k1", name: "a.png", mime: "image/png", bytes: 4 }],
      tryAgain: async () => { tryAgainCalls++; return true; },
      delivered: () => {},
      rpc: async (_method: "message.send", params: Record<string, unknown>) => {
        const cid = String(params.clientId ?? "");
        const m = cid ? outgoing.get(cid) : undefined;
        await controller.awaitPendingForThread(String(params.thread), m ? (outgoingGuards.get(m) ?? 0) : undefined);
        seenClientIds.push(cid);
        attachRpcCalls++;
        return {} as any;
      },
      refreshQueue: () => {},
      composer: {
        restoreDraftIfEmpty: (text: string) => { restoredText = text; return true; },
      },
      restoreElsewhere: () => false,
      showSendError: (err: unknown) => { shownErr = err; },
    };

    const sendPromise = sendMessage(
      attCtx,
      "run tool",
      [{ name: "a.png", mime: "image/png", data: "", previewUrl: "", key: "k1" }],
    );
    await flushMicrotasks();

    // While attachment upload is still in flight, user switches to Approval required and it REJECTS before upload ends
    await controller.select({
      threadId: "t-att",
      runtime: "approval-required",
      rpc: async () => { throw new Error("permission refused"); },
      isCurrent: () => true,
      onApplied: () => {},
      onError: () => {},
    });
    // Now upload finishes AFTER the permission rejection already settled and deleted threadTail
    finishUpload();
    await sendPromise;

    expect(attachRpcCalls).toBe(0);
    expect(tryAgainCalls).toBe(0);
    expect(restoredText).toBe("run tool");
    expect(shownErr).toBeInstanceOf(PermissionChangeFailedError);

    // Explicit resend of the unchanged restored draft + attachment reuses the SentOnce clientId ("att-1")
    // but gets a brand-new OutgoingMessage and fresh guard -> succeeds!
    uploadPending = false;
    await sendMessage(
      attCtx,
      "run tool",
      [{ name: "a.png", mime: "image/png", data: "", previewUrl: "", key: "k1" }],
    );
    expect(attachRpcCalls).toBe(1);
    expect(seenClientIds).toEqual(["att-1"]);

    // Queued outbox send whose permission pick failed BEFORE flushOutbox even started is ALSO blocked
    const queuedGuard = controller.captureSendGuard("t-queued");
    await controller.select({
      threadId: "t-queued",
      runtime: "approval-required",
      rpc: async () => { throw new Error("network down"); },
      isCurrent: () => true,
      onApplied: () => {},
      onError: () => {},
    });
    await expect(controller.awaitPendingForThread("t-queued", queuedGuard)).rejects.toBeInstanceOf(
      PermissionChangeFailedError,
    );

    // Subsequent successful permission pick clears the failure for sends underway
    await controller.select({
      threadId: "t-queued",
      runtime: "approval-required",
      rpc: async () => ({ thread: { id: "t-queued", runtime: "approval-required" } }),
      isCurrent: () => true,
      onApplied: () => {},
      onError: () => {},
    });
    await controller.awaitPendingForThread("t-queued", queuedGuard);

    // Retry path of `composer.run` after attachment.gone: permission pick fails BEFORE re-upload finishes -> retry is blocked!
    const order: string[] = [];
    let callNum = 0;
    const cmdGuard = controller.captureSendGuard("t-cmd");
    let retryErr: unknown = null;
    try {
      try {
        await controller.awaitPendingForThread("t-cmd", cmdGuard);
        order.push("cmd:1");
        callNum++;
        throw new HubRpcError("attachments expired", { code: "attachment.gone" });
      } catch (e) {
        if (!(e instanceof HubRpcError) || e.code !== "attachment.gone") throw e;
        order.push("reupload:start");
        // Permission change rejects during re-upload BEFORE re-upload finishes
        await controller.select({
          threadId: "t-cmd",
          runtime: "approval-required",
          rpc: async () => {
            order.push("pick:fail");
            throw new Error("denied");
          },
          isCurrent: () => true,
          onApplied: () => {},
          onError: () => {},
        });
        order.push("reupload:done");
        await controller.awaitPendingForThread("t-cmd", cmdGuard);
        order.push("cmd:2");
        callNum++;
      }
    } catch (e) {
      retryErr = e;
    }
    expect(retryErr).toBeInstanceOf(PermissionChangeFailedError);
    expect(callNum).toBe(1);
    expect(order).toEqual(["cmd:1", "reupload:start", "pick:fail", "reupload:done"]);
  });

  test("linked-machine replies persist acknowledged selection, reconcile lagging mirrors, and expire after TTL", async () => {
    setupDom();
    setLocale("en");
    const host = document.createElement("div");
    document.body.appendChild(host);

    const storage = makeMemoryStorage();
    let clock = 10_000;
    const controller = new PermissionModeController(storage, { now: () => clock });
    const farThread = "peer1~t42";
    let mirrorRuntime = ""; // Full access on wire
    let displayedThread: { id: string; runtime?: string } | undefined;

    const composer = new ComposerView(host, {
      onSend: () => {},
      onRunCommand: () => {},
      onInterrupt: () => {},
      onQueryMentions: async () => [],
      onLoadModelPicker: async () => pickerPayload(mirrorRuntime),
      reconcilePickerSnapshot: (snap) => controller.reconcilePickerSnapshot(farThread, snap),
      onSelectPermission: async (runtime) => {
        await controller.select({
          threadId: farThread,
          runtime,
          previousRuntime: mirrorRuntime,
          rpc: async () => {
            // Remote peer accepted the change, but local mirror still lags with Full access ("")
            return { thread: { id: farThread, runtime: mirrorRuntime } };
          },
          isCurrent: () => true,
          onApplied: (thread, applied) => {
            displayedThread = thread;
            composer.syncPickerRuntime(applied);
          },
          onError: (e) => composer.showError(String(e)),
        });
      },
    });
    try {
      composer.setState(true, false);
      composer.setPickerContext(farThread);
      composer.openModelPicker();
      await flushMicrotasks();
      expect((host.querySelector('[data-testid="model-perm-full-access"]') as any).classList.contains("active")).toBe(true);

      // Switch linked thread from Full access to Approval required while mirror still reports ""
      clickEl(host.querySelector('[data-testid="model-perm-approval-required"]'));
      await flushMicrotasks();

      // Remembered mode MUST be acknowledged "approval-required", NOT lagging mirror's Full access
      expect(controller.remembered()).toBe("approval-required");
      expect(displayedThread?.runtime).toBe("approval-required");
      expect(controller.hasPendingMirror(farThread)).toBe(true);
      // Immediately after ACK, lagging mirror read is reconciled to Approval required
      expect((host.querySelector('[data-testid="model-perm-approval-required"]') as any).classList.contains("active")).toBe(true);

      // Suppose remote caught up and switched BACK to Full access ("") without us seeing the intermediate state.
      // Once MIRROR_PENDING_TTL_MS elapses, reconciliation expires and authoritative Full access wins!
      clock += MIRROR_PENDING_TTL_MS;
      expect(controller.hasPendingMirror(farThread)).toBe(false);
      composer.refreshModelPicker();
      await flushMicrotasks();
      expect((host.querySelector('[data-testid="model-perm-full-access"]') as any).classList.contains("active")).toBe(true);
      expect((host.querySelector('[data-testid="model-perm-approval-required"]') as any).classList.contains("active")).toBe(false);

      // Normal catch-up before TTL also clears reconciliation immediately
      clickEl(host.querySelector('[data-testid="model-perm-auto"]'));
      await flushMicrotasks();
      expect(controller.hasPendingMirror(farThread)).toBe(true);
      mirrorRuntime = "auto";
      composer.syncPickerRuntime(controller.reconcileRuntime(farThread, "auto"));
      expect(controller.hasPendingMirror(farThread)).toBe(false);
      expect((host.querySelector('[data-testid="model-perm-auto"]') as any).classList.contains("active")).toBe(true);
    } finally {
      composer.destroy();
    }
  });
});
