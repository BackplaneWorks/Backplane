import { describe, expect, mock, test } from "bun:test";
import type { EntryItem } from "../src/chat";
import type { PendingAttachment } from "../src/composer";
import { sendMessage, type ReplyTarget } from "../src/send-message";
import { SentOnce } from "../src/sent-once";

mock.module("virtual:i18n", () => ({ CATALOGS: {} }));
mock.module("virtual:provider-marks", () => ({ PROVIDER_MARKS: {} }));
const { ComposerView } = await import("../src/composer");

interface Deferred<T> {
  promise: Promise<T>;
  resolve: (value: T) => void;
  reject: (err: unknown) => void;
}

function deferred<T>(): Deferred<T> {
  let resolve!: (value: T) => void;
  let reject!: (err: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

function createHarness() {
  let selectedThreadId = "thread-1";
  let threadGen = 1;
  let replying: ReplyTarget | null = null;
  let clientSeq = 0;
  const sent = new SentOnce();

  const draftChanges: string[] = [];
  const upserted: EntryItem[] = [];
  const removed: string[] = [];
  const errors: Array<{ err: unknown; fallback: string }> = [];
  const refreshedQueues: string[] = [];
  const revokedUrls: string[] = [];
  const rpcCalls: Array<{ method: string; params: Record<string, unknown>; defer: Deferred<{ entry?: EntryItem }> }> = [];
  const uploadCalls: Array<{ threadId: string; file: File; name?: string; defer: Deferred<{ name: string; path: string }> }> = [];
  const pendingSends: Promise<void>[] = [];

  const textarea = {
    value: "",
    selectionStart: 0,
    selectionEnd: 0,
    style: { height: "" },
    scrollHeight: 54,
    focus() {},
  };

  const composer = Object.assign(Object.create(ComposerView.prototype), {
    enabled: true,
    textarea,
    attachments: [] as PendingAttachment[],
    commands: [],
    cb: {
      onDraftChange: (text: string) => {
        draftChanges.push(text);
      },
      onSend: (
        text: string,
        attachments: Array<{ name: string; mime: string; data: string }>,
        videos?: Array<{ name: string; mime: string; file: File; previewUrl: string }>,
      ) => {
        const p = sendMessage(
          {
            getSelectedThreadId: () => selectedThreadId,
            getThreadGen: () => threadGen,
            getReplying: () => replying,
            setReplying: (r) => {
              replying = r;
            },
            hasReplyFeature: () => true,
            makeClientId: () => `cid-${++clientSeq}`,
            sent,
            replyLine: (s) => s.trim(),
            queuePlainText: () => {},
            upsertEntry: (entry) => upserted.push(entry),
            removeEntry: (id) => removed.push(id),
            uploadAttachedFile: (threadId, file, name) => {
              const d = deferred<{ name: string; path: string }>();
              uploadCalls.push({ threadId, file, name, defer: d });
              return d.promise;
            },
            rpc: <T>(method: string, params: Record<string, unknown>) => {
              const d = deferred<{ entry?: EntryItem }>();
              rpcCalls.push({ method, params, defer: d });
              return d.promise as Promise<T>;
            },
            refreshQueue: (threadId) => refreshedQueues.push(threadId),
            composer,
            showSendError: (err, fallback) => errors.push({ err, fallback }),
            revokeObjectUrl: (url) => revokedUrls.push(url),
            now: () => 1700000000000,
          },
          text,
          attachments,
          videos ?? [],
        );
        pendingSends.push(p);
      },
      onRunCommand: () => {},
      onInterrupt: () => {},
      onQueryMentions: async () => [],
    },
    closePopup() {},
    clearError() {},
    autoGrow() {},
    renderAttachments() {},
  });

  const mockImage: PendingAttachment = {
    name: "mock.png",
    mime: "image/png",
    data: "iVBORw0KGgo=",
    previewUrl: "data:image/png;base64,iVBORw0KGgo=",
  };

  return {
    sent,
    composer,
    textarea,
    mockImage,
    draftChanges,
    upserted,
    removed,
    errors,
    refreshedQueues,
    revokedUrls,
    rpcCalls,
    uploadCalls,
    pendingSends,
    setThread(id: string, gen: number) {
      selectedThreadId = id;
      threadGen = gen;
    },
    setReplying(r: ReplyTarget | null) {
      replying = r;
    },
    getReplying() {
      return replying;
    },
    submit() {
      (composer as unknown as { submit: () => void }).submit();
    },
  };
}

describe("sendMessage + ComposerView.submit draft preservation (issue #2566)", () => {
  test("keeps a newer draft intact when attachment message.send rejects in the same thread", async () => {
    const h = createHarness();
    h.setReplying({ id: "m0", text: "quoted", role: "assistant" });
    h.composer.setAttachments([h.mockImage]);
    h.composer.setDraft("First note 0");
    h.draftChanges.length = 0;

    h.submit();
    expect(h.textarea.value).toBe("");
    expect(h.composer.getAttachments()).toEqual([]);
    expect(h.getReplying()).toBeNull();
    expect(h.rpcCalls).toHaveLength(1);
    expect(h.rpcCalls[0].method).toBe("message.send");

    // While message.send is pending, the user writes a newer draft in the same thread.
    h.composer.setDraft("Second note 0");
    expect(h.textarea.value).toBe("Second note 0");
    expect(h.draftChanges).toEqual(["Second note 0"]);

    // Reject the in-flight attachment RPC.
    h.rpcCalls[0].defer.reject(new Error("RPC rejected"));
    await Promise.all(h.pendingSends);

    // The newer draft must remain intact in both the editor and onDraftChange.
    expect(h.textarea.value).toBe("Second note 0");
    expect(h.composer.getDraft()).toBe("Second note 0");
    expect(h.draftChanges).toEqual(["Second note 0"]);
    expect(h.composer.getAttachments()).toEqual([]);
    expect(h.getReplying()).toBeNull();
    expect(h.removed).toEqual(["local-cid-1"]);
    expect(h.errors).toHaveLength(1);
  });

  test("restores the original draft and attachment on rejection when the editor is still empty", async () => {
    const h = createHarness();
    h.setReplying({ id: "m0", text: "quoted", role: "assistant" });
    h.composer.setAttachments([h.mockImage]);
    h.composer.setDraft("First note 0");
    h.draftChanges.length = 0;

    h.submit();
    expect(h.textarea.value).toBe("");
    expect(h.getReplying()).toBeNull();

    h.rpcCalls[0].defer.reject(new Error("RPC rejected"));
    await Promise.all(h.pendingSends);

    expect(h.textarea.value).toBe("First note 0");
    expect(h.composer.getDraft()).toBe("First note 0");
    expect(h.draftChanges).toEqual(["First note 0"]);
    expect(h.composer.getAttachments()).toEqual([h.mockImage]);
    expect(h.getReplying()).toEqual({ id: "m0", text: "quoted", role: "assistant" });
    expect(h.removed).toEqual(["local-cid-1"]);
    expect(h.errors).toHaveLength(1);
  });

  test("keeps a newer draft intact when attachment message.send succeeds", async () => {
    const h = createHarness();
    h.composer.setAttachments([h.mockImage]);
    h.composer.setDraft("First note 0");
    h.draftChanges.length = 0;

    h.submit();
    h.composer.setDraft("Second note 0");

    h.rpcCalls[0].defer.resolve({
      entry: { id: "srv-1", kind: "user", text: "First note 0", at: 1700000000001, clientId: "cid-1" },
    });
    await Promise.all(h.pendingSends);

    expect(h.textarea.value).toBe("Second note 0");
    expect(h.draftChanges).toEqual(["Second note 0"]);
    expect(h.composer.getAttachments()).toEqual([]);
    expect(h.upserted.some((e) => e.id === "srv-1")).toBe(true);
    expect(h.refreshedQueues).toEqual(["thread-1"]);
    expect(h.errors).toHaveLength(0);
  });

  test("does not overwrite draft when thread ID or generation changes before rejection", async () => {
    // Thread ID and generation both change
    const h1 = createHarness();
    h1.composer.setAttachments([h1.mockImage]);
    h1.composer.setDraft("First note 0");
    h1.draftChanges.length = 0;

    h1.submit();
    h1.setThread("thread-2", 2);
    h1.composer.setDraft("Second note 0");

    h1.rpcCalls[0].defer.reject(new Error("RPC rejected"));
    await Promise.all(h1.pendingSends);

    expect(h1.textarea.value).toBe("Second note 0");
    expect(h1.draftChanges).toEqual(["Second note 0"]);
    expect(h1.composer.getAttachments()).toEqual([]);
    expect(h1.removed).toEqual([]);
    expect(h1.errors).toHaveLength(0);

    // Same thread ID, but generation changed (switched away and back) and editor is empty
    const h2 = createHarness();
    h2.composer.setAttachments([h2.mockImage]);
    h2.composer.setDraft("First note 0");
    h2.draftChanges.length = 0;

    h2.submit();
    h2.setThread("thread-1", 3);

    h2.rpcCalls[0].defer.reject(new Error("RPC rejected"));
    await Promise.all(h2.pendingSends);

    expect(h2.textarea.value).toBe("");
    expect(h2.draftChanges).toEqual([]);
    expect(h2.composer.getAttachments()).toEqual([]);
    expect(h2.removed).toEqual([]);
    expect(h2.errors).toHaveLength(0);
  });

  test("keeps a newer draft intact when video upload rejects and revokes un-restored blob URL", async () => {
    const h = createHarness();
    const videoAtt: PendingAttachment = {
      name: "clip.mp4",
      mime: "video/mp4",
      data: "",
      previewUrl: "blob:http://localhost/clip-1",
      file: new File(["video"], "clip.mp4", { type: "video/mp4" }),
    };
    h.composer.setAttachments([videoAtt]);
    h.composer.setDraft("First note 0");
    h.draftChanges.length = 0;

    h.submit();
    expect(h.uploadCalls).toHaveLength(1);

    h.composer.setDraft("Second note 0");
    h.uploadCalls[0].defer.reject(new Error("upload failed"));
    await Promise.all(h.pendingSends);

    expect(h.textarea.value).toBe("Second note 0");
    expect(h.draftChanges).toEqual(["Second note 0"]);
    expect(h.composer.getAttachments()).toEqual([]);
    expect(h.revokedUrls).toEqual(["blob:http://localhost/clip-1"]);
    expect(h.errors).toHaveLength(1);
  });

  test("does not overwrite a newer pending attachment even when draft text is empty", async () => {
    const h = createHarness();
    const newerVideo: PendingAttachment = {
      name: "new-clip.mp4",
      mime: "video/mp4",
      data: "",
      previewUrl: "blob:http://localhost/new-clip",
      file: new File(["video2"], "new-clip.mp4", { type: "video/mp4" }),
    };
    h.composer.setAttachments([h.mockImage]);
    h.composer.setDraft("First note 0");
    h.draftChanges.length = 0;

    h.submit();
    h.composer.setAttachments([newerVideo]);

    h.rpcCalls[0].defer.reject(new Error("RPC rejected"));
    await Promise.all(h.pendingSends);

    expect(h.textarea.value).toBe("");
    expect(h.draftChanges).toEqual([]);
    expect(h.composer.getAttachments()).toEqual([newerVideo]);
    expect(h.errors).toHaveLength(1);
  });

  test("preserves video blob URL when restoring a failed video send into an empty editor", async () => {
    const h = createHarness();
    const videoAtt: PendingAttachment = {
      name: "clip.mp4",
      mime: "video/mp4",
      data: "",
      previewUrl: "blob:http://localhost/clip-2",
      file: new File(["video"], "clip.mp4", { type: "video/mp4" }),
    };
    h.composer.setAttachments([videoAtt]);
    h.composer.setDraft("First note 0");
    h.draftChanges.length = 0;

    h.submit();
    h.uploadCalls[0].defer.reject(new Error("upload failed"));
    await Promise.all(h.pendingSends);

    expect(h.textarea.value).toBe("First note 0");
    expect(h.draftChanges).toEqual(["First note 0"]);
    expect(h.composer.getAttachments()).toEqual([videoAtt]);
    expect(h.revokedUrls).toEqual([]);
    expect(h.errors).toHaveLength(1);
  });

  test("ComposerView.restoreDraftIfEmpty restores only when empty", () => {
    const h = createHarness();
    h.composer.setDraft("Second note 0");
    h.draftChanges.length = 0;

    expect(h.composer.restoreDraftIfEmpty("/compact")).toBe(false);
    expect(h.textarea.value).toBe("Second note 0");
    expect(h.draftChanges).toEqual([]);

    h.composer.setDraft("   ");
    h.draftChanges.length = 0;
    expect(h.composer.restoreDraftIfEmpty("/compact")).toBe(true);
    expect(h.textarea.value).toBe("/compact");
    expect(h.draftChanges).toEqual(["/compact"]);
  });

  test("a PDF goes as the original file: chip before send, POST /attach, then its path in the message (#2556)", async () => {
    const h = createHarness();
    const pdf = new File(["%PDF-1.7"], "LM358 datasheet.pdf", { type: "application/pdf" });
    const untyped = new File(["%PDF-1.4"], "errata.pdf", { type: "" });
    const unnamed = new File(["%PDF-1.5"], "", { type: "application/pdf" });
    (h.composer as unknown as { addFiles: (f: File[]) => void }).addFiles([pdf, untyped, unnamed]);
    const pending = h.composer.getAttachments();
    expect(pending.map((a) => [a.name, a.mime, a.data, a.file])).toEqual([
      ["LM358 datasheet.pdf", "application/pdf", "", pdf],
      ["errata.pdf", "application/pdf", "", untyped],
      ["document-3.pdf", "application/pdf", "", unnamed],
    ]);
    // a file, not a picture: no [Image n] token is written into the draft
    expect(h.textarea.value).toBe("");

    h.composer.setDraft("Check U3 against this");
    h.submit();
    expect(h.composer.getAttachments()).toEqual([]);
    // the bubble shows the file names while the upload runs
    expect(h.upserted[0].attachments?.map((a) => [a.name, a.mime])).toEqual([
      ["LM358 datasheet.pdf", "application/pdf"],
      ["errata.pdf", "application/pdf"],
      ["document-3.pdf", "application/pdf"],
    ]);
    expect(h.uploadCalls.map((c) => [c.threadId, c.file, c.name])).toEqual([["thread-1", pdf, "LM358 datasheet.pdf"]]);
    h.uploadCalls[0].defer.resolve({ name: pdf.name, path: "/h/attachments/thread-1/k1-LM358 datasheet.pdf" });
    await new Promise((r) => setTimeout(r, 0));
    expect(h.uploadCalls.map((c) => c.file)).toEqual([pdf, untyped]);
    h.uploadCalls[1].defer.resolve({ name: untyped.name, path: "/h/attachments/thread-1/k2-errata.pdf" });
    await new Promise((r) => setTimeout(r, 0));
    // a PDF the clipboard gave no name uploads under its chip's name, so the hub keeps it a PDF (not the video fallback)
    expect(h.uploadCalls[2].name).toBe("document-3.pdf");
    h.uploadCalls[2].defer.resolve({ name: "document-3.pdf", path: "/h/attachments/thread-1/k3-document-3.pdf" });
    await new Promise((r) => setTimeout(r, 0));

    expect(h.rpcCalls).toHaveLength(1);
    expect(h.rpcCalls[0].method).toBe("message.send");
    expect(h.rpcCalls[0].params.text).toBe(
      "Check U3 against this\n\n[attachment: /h/attachments/thread-1/k1-LM358 datasheet.pdf]\n[attachment: /h/attachments/thread-1/k2-errata.pdf]\n[attachment: /h/attachments/thread-1/k3-document-3.pdf]",
    );
    expect(h.rpcCalls[0].params.attachments).toBeUndefined();
    h.rpcCalls[0].defer.resolve({});
    await Promise.all(h.pendingSends);
    expect(h.errors).toHaveLength(0);
  });
});

describe("a message is never posted twice", () => {
  const tick = () => new Promise((r) => setTimeout(r, 0));
  const ids = (h: ReturnType<typeof createHarness>) => h.rpcCalls.map((c) => c.params.clientId);
  function sendOne() {
    const h = createHarness();
    h.composer.setAttachments([h.mockImage]);
    h.composer.setDraft("Look at [Image 1]");
    h.submit();
    return h;
  }

  test("the draft that comes back after an error goes out under its first id", async () => {
    const h = sendOne();
    h.rpcCalls[0].defer.reject(new Error("RPC timeout: message.send"));
    await tick();
    h.submit();
    expect(ids(h)).toEqual(["cid-1", "cid-1"]);
    // and once more after a second error
    h.rpcCalls[1].defer.reject(new Error("Connection closed"));
    await tick();
    h.submit();
    expect(ids(h)).toEqual(["cid-1", "cid-1", "cid-1"]);
    // sent at last: the same words and picture again are a new message
    h.rpcCalls[2].defer.resolve({});
    await tick();
    h.composer.setAttachments([h.mockImage]);
    h.composer.setDraft("Look at [Image 1]");
    h.submit();
    expect(ids(h)[3]).toBe("cid-2");
  });

  test("other words, another picture, another reply or another thread are a new message", async () => {
    const changes: Array<(h: ReturnType<typeof createHarness>) => void> = [
      (h) => h.composer.setDraft("Look at [Image 1] please"),
      (h) => h.composer.setAttachments([{ ...h.mockImage, data: "AAAA" }]),
      (h) => h.composer.setAttachments([h.mockImage, h.mockImage]),
      (h) => h.setReplying({ id: "m9", text: "quoted", role: "assistant" }),
      (h) => h.setThread("thread-2", 2),
    ];
    for (const change of changes) {
      const h = sendOne();
      h.rpcCalls[0].defer.reject(new Error("RPC timeout: message.send"));
      await tick();
      change(h);
      h.submit();
      expect(ids(h)).toEqual(["cid-1", "cid-2"]);
    }
  });

  test("a file keeps the id too", async () => {
    const h = createHarness();
    const pdf = new File(["%PDF-1.7"], "a.pdf", { type: "application/pdf" });
    (h.composer as unknown as { addFiles: (f: File[]) => void }).addFiles([pdf]);
    h.composer.setDraft("Read it");
    h.submit();
    h.uploadCalls[0].defer.resolve({ name: "a.pdf", path: "/h/k1-a.pdf" });
    await tick();
    h.rpcCalls[0].defer.reject(new Error("RPC timeout: message.send"));
    await tick();
    h.submit();
    h.uploadCalls[1].defer.resolve({ name: "a.pdf", path: "/h/k2-a.pdf" });
    await tick();
    expect(ids(h)).toEqual(["cid-1", "cid-1"]);
  });

  test("a message that shows up before its error is no error, and no draft comes back", async () => {
    const h = sendOne();
    expect(h.sent.arrived("thread-1", [{ id: "cid-1" }])).toEqual([]);
    h.rpcCalls[0].defer.reject(new Error("RPC timeout: message.send"));
    await tick();
    expect(h.errors).toEqual([]);
    expect(h.composer.getDraft()).toBe("");
    expect(h.composer.getAttachments()).toEqual([]);
    expect(h.removed).toEqual(["local-cid-1"]);
  });

  test("a message that shows up after its error: the unchanged draft is its own, a changed one is the person's", async () => {
    const h = sendOne();
    h.rpcCalls[0].defer.reject(new Error("RPC timeout: message.send"));
    await tick();
    expect(h.sent.arrived("thread-2", [{ id: "cid-1" }])).toEqual([]);
    expect(h.sent.arrived("thread-1", [{ id: "local-cid-1", clientId: "cid-1" }])).toEqual([]);
    const [s] = h.sent.arrived("thread-1", [{ id: "other" }, { id: "cid-1" }]);
    expect(h.composer.holds(s.text, s.parts)).toBe(true);
    h.composer.setDraft("Look at [Image 1] now");
    expect(h.composer.holds(s.text, s.parts)).toBe(false);
    h.composer.setDraft("Look at [Image 1]");
    h.composer.setAttachments([]);
    expect(h.composer.holds(s.text, s.parts)).toBe(false);
    expect(h.sent.arrived("thread-1", [{ id: "cid-1" }])).toEqual([]);
  });

  test("a reload keeps the words of a failed send, so its late arrival still ends them; without the pictures it is a new message", () => {
    const box = new Map<string, string>();
    const storage = { getItem: (k: string) => box.get(k) ?? null, setItem: (k: string, v: string) => void box.set(k, v) };
    const m = { thread: "thread-1", text: "Look", reply: "", parts: ["AAAA"] };
    const a = new SentOnce(storage);
    a.start(m, () => "cid-1");
    expect(new SentOnce(storage).arrived("thread-1", [{ id: "cid-1" }])).toEqual([]); // still on its way: nothing came back
    a.failed("cid-1");
    expect(box.get("bp.sentonce.v1")).not.toContain("AAAA");
    expect(new SentOnce(storage).start({ ...m, parts: [] }, () => "cid-2")).toBe("cid-2");
    expect(new SentOnce(storage).arrived("thread-1", [{ id: "cid-1" }])).toEqual([{ ...m, clientId: "cid-1", parts: null, failed: true, arrived: true }]);
    expect(new SentOnce(storage).arrived("thread-1", [{ id: "cid-1" }])).toEqual([]);
  });
});
