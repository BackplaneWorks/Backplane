import { describe, expect, mock, test } from "bun:test";
import type { EntryItem } from "../src/chat";
import type { PendingAttachment } from "../src/composer";
import { discard, Outgoing, sendAgain, sendMessage, takeBack, withFiles, type ReplyTarget, type SendMessageContext, type WirePicture } from "../src/send-message";
import { HubRpcError } from "../src/ws";
import { claimLeft, SentOnce, withoutLeft } from "../src/sent-once";
import { BoxUndo } from "../src/box-undo";

mock.module("virtual:i18n", () => ({ CATALOGS: {} }));
mock.module("virtual:provider-marks", () => ({ PROVIDER_MARKS: {} }));
const { Suggestion } = await import("../src/suggest");
const { ComposerView } = await import("../src/composer");

test("late intent edits leave newer words and attachments alone", () => {
  const { composer } = createHarness();
  composer.setDraft("next");
  composer.applyIntentEdit("/intent old");
  expect(composer.getDraft()).toBe("next");
  composer.setDraft("");
  composer.setAttachments([{ name: "next.png" }]);
  composer.applyIntentEdit("/intent old");
  expect(composer.getDraft()).toBe("");
  expect(composer.getAttachments()).toHaveLength(1);
  composer.setAttachments([]);
  composer.applyIntentEdit("/intent old");
  expect(composer.getDraft()).toBe("/intent old");
});

describe("files the box does not take", () => {
  const box = (filesStay: boolean) => {
    const { composer } = createHarness(), said: string[] = [];
    Object.assign(composer, { showError: (m: string) => said.push(m) });
    Object.assign((composer as unknown as { cb: object }).cb, { filesStay: () => filesStay });
    composer.setDraft("see this");
    const add = (...files: File[]) => (composer as unknown as { addFiles: (f: File[]) => void }).addFiles(files);
    return { composer, said, add };
  };
  const pdf = (body = "x", name = "a.pdf") => new File([body], name, { type: "application/pdf" });
  const png = (body = "x") => new File([body], "a.png", { type: "image/png" });

  test("a linked machine's thread refuses them at once, and the words stay", () => {
    const b = box(true);
    b.add(png());
    b.add(pdf(), png());
    expect(b.said).toEqual(["Images go to threads on this machine only.", "Files go to threads on this machine only."]);
    expect(b.composer.getAttachments()).toEqual([]);
    expect(b.composer.getDraft()).toBe("see this");
  });

  test("an empty one is named, the others are attached", () => {
    const b = box(false);
    b.add(pdf(""), pdf("x", "b.pdf"), png(""));
    expect(b.said).toEqual(["a.pdf, a.png: this file is empty"]);
    expect(b.composer.getAttachments().map((a) => a.name)).toEqual(["b.pdf"]);
    expect(b.composer.getDraft()).toBe("see this");
  });
});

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
  const outgoing = new Outgoing();
  const elsewhere = new Map<string, { text: string; attachments: PendingAttachment[] }>();
  const line = { again: false, pictures: null as null | ((gone: boolean) => WirePicture[] | Promise<WirePicture[]>), delivered: [] as string[] };
  const box: { ctx?: SendMessageContext } = {};

  const draftChanges: string[] = [];
  const upserted: EntryItem[] = [];
  const removed: string[] = [];
  const errors: Array<{ err: unknown; fallback: string }> = [];
  const refreshedQueues: string[] = [];
  const revokedUrls: string[] = [];
  const rpcCalls: Array<{ method: string; params: Record<string, unknown>; defer: Deferred<{ entry?: EntryItem }> }> = [];
  const uploadCalls: Array<{ threadId: string; file: File; name?: string; signal?: AbortSignal; moved?: (n: number) => void; defer: Deferred<{ name: string; path: string }> }> = [];
  const pendingSends: Promise<void>[] = [];

  const textarea = {
    value: "",
    selectionStart: 0,
    selectionEnd: 0,
    style: { height: "" },
    scrollHeight: 54,
    focus() {},
  };

  const composer = Object.assign(Object.create(ComposerView.prototype), { undo: new BoxUndo(),
    enabled: true,
    suggestion: new Suggestion(),
    textarea,
    attachments: [] as PendingAttachment[],
    commands: [],
    cb: {
      onDraftChange: (text: string) => {
        draftChanges.push(text);
      },
      onSend: (
        text: string,
        attachments: PendingAttachment[],
        videos?: Array<{ name: string; mime: string; file: File; previewUrl: string }>,
      ) => {
        const p = sendMessage(
          box.ctx = {
            getSelectedThreadId: () => selectedThreadId,
            getThreadGen: () => threadGen,
            getReplying: () => replying,
            setReplying: (r) => {
              replying = r;
            },
            hasReplyFeature: () => true,
            makeClientId: () => `cid-${++clientSeq}`,
            sent,
            outgoing,
            pictures: (m, gone) => line.pictures ? line.pictures(gone) : m.attachments.map(({ name, mime, data }) => ({ name, mime, data })),
            tryAgain: async (signal) => line.again && !signal.aborted,
            delivered: (m) => line.delivered.push(m.clientId),
            restoreElsewhere: (thread, text, attachments) => {
              if (elsewhere.has(thread)) return false;
              elsewhere.set(thread, { text, attachments });
              return true;
            },
            replyLine: (s) => s.trim(),
            queuePlainText: () => {},
            upsertEntry: (entry) => upserted.push(entry),
            removeEntry: (id) => removed.push(id),
            uploadAttachedFile: (threadId, file, name, signal, moved) => {
              const d = deferred<{ name: string; path: string }>();
              uploadCalls.push({ threadId, file, name, signal, moved, defer: d });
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
    outgoing,
    elsewhere,
    line,
    get ctx() { return box.ctx!; },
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
    // and the message that failed stays in the thread, to retry or edit
    expect(h.removed).toEqual([]);
    expect(h.upserted.at(-1)).toMatchObject({ id: "local-cid-1", localState: "failed", localWhy: "RPC rejected" });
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

  test("a send that fails while another thread is open gives its draft back to its own thread", async () => {
    const h1 = createHarness();
    h1.composer.setAttachments([h1.mockImage]);
    h1.composer.setDraft("First note 0");

    h1.submit();
    h1.setThread("thread-2", 2);
    h1.composer.setDraft("Second note 0");

    h1.rpcCalls[0].defer.reject(new Error("RPC rejected"));
    await Promise.all(h1.pendingSends);

    expect(h1.textarea.value).toBe("Second note 0");
    expect(h1.composer.getAttachments()).toEqual([]);
    expect(h1.elsewhere.get("thread-1")).toEqual({ text: "First note 0", attachments: [h1.mockImage] });
    expect(h1.outgoing.bubbles("thread-1", [])).toEqual([]);
    expect(h1.errors).toHaveLength(0);

    // that thread has a newer draft: the message stays there, not sent
    const h3 = createHarness();
    h3.elsewhere.set("thread-1", { text: "newer", attachments: [] });
    h3.composer.setAttachments([h3.mockImage]);
    h3.composer.setDraft("First note 0");
    h3.submit();
    h3.setThread("thread-2", 2);
    h3.rpcCalls[0].defer.reject(new Error("RPC rejected"));
    await Promise.all(h3.pendingSends);
    expect(h3.elsewhere.get("thread-1")?.text).toBe("newer");
    expect(h3.outgoing.bubbles("thread-1", [])).toMatchObject([{ text: "First note 0", localState: "failed" }]);

    // switched away and back: the box is that thread's again
    const h2 = createHarness();
    h2.composer.setAttachments([h2.mockImage]);
    h2.composer.setDraft("First note 0");
    h2.submit();
    h2.setThread("thread-1", 3);
    h2.rpcCalls[0].defer.reject(new Error("RPC rejected"));
    await Promise.all(h2.pendingSends);
    expect(h2.textarea.value).toBe("First note 0");
    expect(h2.composer.getAttachments()).toEqual([h2.mockImage]);
    expect(h2.errors).toHaveLength(1);
  });

  test("keeps a newer draft intact when video upload rejects; dismissing the message revokes its blob URL", async () => {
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
    expect(h.revokedUrls).toEqual([]);
    discard(h.ctx, h.outgoing.get("cid-1")!);
    expect(h.revokedUrls).toEqual(["blob:http://localhost/clip-1"]);
    expect(h.removed).toEqual(["local-cid-1"]);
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

test("a message with files: how much of each is on its way, and taken back it goes nowhere", async () => {
  const h = createHarness(), two = [10, 30].map((n, i) => new File([new Uint8Array(n)], `${i}.pdf`, { type: "application/pdf" }));
  (h.composer as unknown as { addFiles: (f: File[]) => void }).addFiles(two);
  h.composer.setDraft("Both");
  h.submit();
  const m = h.outgoing.get("cid-1")!;
  h.uploadCalls[0].moved!(4);
  expect(m.went).toEqual([4, 0]);
  h.uploadCalls[0].defer.resolve({ name: "0.pdf", path: "/a/0.pdf" });
  await new Promise((r) => setTimeout(r, 0));
  h.uploadCalls[1].moved!(90); // the browser counts what goes around the file too
  expect(m.went).toEqual([10, 30]);
  expect(takeBack(h.ctx, m)).toBe(true);
  expect(h.uploadCalls[1].signal!.aborted).toBe(true);
  h.uploadCalls[1].defer.reject(new Error("upload: stopped"));
  await Promise.all(h.pendingSends);
  expect([h.rpcCalls.length, h.errors.length, h.composer.getDraft(), h.composer.getAttachments().map((x) => x.file)]).toEqual([0, 0, "Both", two]);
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
    a.failed("cid-1");
    expect(box.get("bp.sentonce.v1")).not.toContain("AAAA");
    expect(new SentOnce(storage).start({ ...m, parts: [] }, () => "cid-2")).toBe("cid-2");
    expect(new SentOnce(storage).arrived("thread-1", [{ id: "cid-1" }])).toMatchObject([{ ...m, clientId: "cid-1", parts: null }]);
    expect(new SentOnce(storage).arrived("thread-1", [{ id: "cid-1" }])).toEqual([]);
  });
});

describe("pictures that go up before their message", () => {
  const tick = () => new Promise((r) => setTimeout(r, 0));
  const up = { key: "0011223344556677", name: "mock.png", mime: "image/png", bytes: 8 };
  function sendWaiting(again = true) {
    const h = createHarness();
    const ready: Array<Deferred<WirePicture[]>> = [];
    const asked: boolean[] = [];
    h.line.again = again;
    h.line.pictures = (gone) => { asked.push(gone); ready.push(deferred()); return ready.at(-1)!.promise; };
    const picture = { ...h.mockImage, data: "", key: up.key };
    h.composer.setAttachments([picture]);
    h.composer.setDraft("Look at [Image 1]");
    h.submit();
    return { h, ready, asked, picture };
  }

  test("Enter during the upload: the message waits, seen, and goes by itself, also with another thread open", async () => {
    const { h, ready } = sendWaiting();
    await tick();
    expect(h.textarea.value).toBe("");
    expect(h.upserted.at(-1)).toMatchObject({ localState: "uploading", text: "Look at [Image 1]" });
    expect(h.rpcCalls).toHaveLength(0);
    h.setThread("thread-2", 2);
    ready[0].resolve([up]);
    await tick();
    expect(h.rpcCalls.map((c) => c.params)).toEqual([{ thread: "thread-1", text: "Look at [Image 1]", clientId: "cid-1", attachments: [up] }]);
    h.rpcCalls[0].defer.resolve({});
    await Promise.all(h.pendingSends);
    expect(h.line.delivered).toEqual(["cid-1"]);
    expect(h.outgoing.bubbles("thread-1", [])).toEqual([]);
  });

  test("taken back while it waits: a draft with its picture, and nothing is sent; not once it is with the hub", async () => {
    const { h, ready, picture } = sendWaiting();
    await tick();
    expect(takeBack(h.ctx, h.outgoing.get("cid-1")!)).toBe(true);
    ready[0].resolve([up]);
    await Promise.all(h.pendingSends);
    expect(h.rpcCalls).toHaveLength(0);
    expect(h.composer.getDraft()).toBe("Look at [Image 1]");
    expect(h.composer.getAttachments()).toEqual([picture]);
    expect(h.errors).toEqual([]);
    h.submit();
    await tick();
    ready[1].resolve([up]);
    await tick();
    expect(takeBack(h.ctx, h.outgoing.get("cid-1")!)).toBe(false);
    expect(h.rpcCalls).toHaveLength(1);
  });

  test("a box with something newer in it is not overwritten by taking one back", async () => {
    const { h } = sendWaiting();
    h.composer.setDraft("newer");
    expect(takeBack(h.ctx, h.outgoing.get("cid-1")!)).toBe(false);
    expect(h.composer.getDraft()).toBe("newer");
    expect(h.outgoing.get("cid-1")).toBeDefined();
  });

  test("a line that falls during the send: asked again under the same id, no error and no second message", async () => {
    const { h, ready } = sendWaiting();
    ready[0].resolve([up]);
    await tick();
    h.rpcCalls[0].defer.reject(new Error("Connection closed"));
    await tick();
    ready[1].resolve([up]);
    await tick();
    expect(h.rpcCalls.map((c) => c.params.clientId)).toEqual(["cid-1", "cid-1"]);
    // the first one shows up in the thread: the second answer is not waited for as a failure
    expect(h.sent.arrived("thread-1", [{ id: "cid-1" }])).toEqual([]);
    h.rpcCalls[1].defer.reject(new Error("RPC timeout: message.send"));
    await Promise.all(h.pendingSends);
    expect(h.rpcCalls).toHaveLength(2);
    expect(h.errors).toEqual([]);
    expect(h.line.delivered).toEqual(["cid-1"]);
  });

  test("a hub that no longer has the pictures gets them again; one that refuses the message is not asked twice", async () => {
    const { h, ready, asked } = sendWaiting();
    ready[0].resolve([up]);
    await tick();
    h.rpcCalls[0].defer.reject(new HubRpcError("a picture has to go up again", { code: "attachment.gone" }));
    await tick();
    expect(asked).toEqual([false, true]);
    ready[1].resolve([up]);
    await tick();
    h.rpcCalls[1].defer.reject(new HubRpcError("unknown thread"));
    await Promise.all(h.pendingSends);
    expect(h.rpcCalls).toHaveLength(2);
    expect(h.composer.getDraft()).toBe("Look at [Image 1]");
    expect(h.errors).toHaveLength(1);
  });

  test("messages with pictures of one thread keep their order", async () => {
    const { h, ready, picture } = sendWaiting();
    h.composer.setAttachments([{ ...picture, key: "ffff223344556677" }]);
    h.composer.setDraft("second [Image 1]");
    h.submit();
    await tick();
    expect(ready).toHaveLength(1);
    ready[0].resolve([up]);
    await tick();
    h.rpcCalls[0].defer.resolve({});
    await tick();
    ready[1].resolve([up]);
    await tick();
    expect(h.rpcCalls.map((c) => c.params.text)).toEqual(["Look at [Image 1]", "second [Image 1]"]);
  });

  test("Retry sends one that failed under its own id", async () => {
    const h = createHarness();
    h.composer.setAttachments([h.mockImage]);
    h.composer.setDraft("First");
    h.submit();
    h.composer.setDraft("newer");
    h.rpcCalls[0].defer.reject(new Error("RPC timeout: message.send"));
    await Promise.all(h.pendingSends);
    void sendAgain(h.ctx, h.outgoing.get("cid-1")!);
    expect(h.rpcCalls.map((c) => c.params.clientId)).toEqual(["cid-1", "cid-1"]);
  });
});

describe("a picture that travels inside the message", () => {
  test("is sent once, as ever: no answer gives the draft back, and nothing goes again by itself", async () => {
    const h = createHarness();
    h.line.again = true; // the hub has the feature and the line is back
    h.composer.setAttachments([h.mockImage]); // but the upload was refused, so the bytes are in the message
    h.composer.setDraft("Look at [Image 1]");
    h.submit();
    h.rpcCalls[0].defer.reject(new Error("RPC timeout: message.send"));
    await Promise.all(h.pendingSends);
    expect(h.rpcCalls).toHaveLength(1);
    expect(h.composer.getDraft()).toBe("Look at [Image 1]");
    expect(h.composer.getAttachments()).toEqual([h.mockImage]);
    expect(h.errors).toHaveLength(1);
  });

  test("one of two inside is enough", async () => {
    const h = createHarness();
    h.line.again = true;
    h.line.pictures = () => [{ key: "0011223344556677", name: "a.png", mime: "image/png", bytes: 8 }, { name: "b.png", mime: "image/png", data: "AAAA" }];
    h.composer.setAttachments([h.mockImage, h.mockImage]);
    h.composer.setDraft("two");
    h.submit();
    h.rpcCalls[0].defer.reject(new Error("RPC timeout: message.send"));
    await Promise.all(h.pendingSends);
    expect(h.rpcCalls).toHaveLength(1);
  });
});

describe("two tabs, one storage", () => {
  /** The browser's locks: held until the page that asked is closed. */
  function browser() {
    const box = new Map<string, string>(), held = new Map<string, Array<() => void>>();
    const storage = { getItem: (k: string) => box.get(k) ?? null, setItem: (k: string, v: string) => void box.set(k, v) };
    const locks = {
      async request(name: string, o: { signal?: AbortSignal } | (() => unknown), run?: () => unknown) {
        const fn = typeof o === "function" ? o : run!;
        if (held.has(name)) {
          await new Promise<void>((ok, no) => {
            held.get(name)!.push(ok);
            if (typeof o !== "function") o.signal?.addEventListener("abort", () => no(new Error("abort")));
          });
        }
        held.set(name, []);
        const r = await fn();
        held.delete(name);
        return r;
      },
      query: async () => ({ held: [...held.keys()].map((name) => ({ name })) }),
    } as unknown as LockManager;
    let n = 0;
    return {
      box, locks,
      tab() { const m = new Map<string, string>(); return { getItem: (k: string) => m.get(k) ?? null, setItem: (k: string, v: string) => void m.set(k, v) }; },
      async page(tab: { getItem(k: string): string | null; setItem(k: string, v: string): void }) {
        const id = `page${++n}`, sent = new SentOnce(storage, id);
        const left = await claimLeft(sent, id, locks, tab);
        return { sent, words: left.map((s) => s.text), close() { const w = held.get(`bp.page.${id}`); held.delete(`bp.page.${id}`); w?.forEach((ok) => ok()); } };
      },
    };
  }
  const m = { thread: "thread-1", text: "Look [Image 1]", reply: "", parts: ["key"] };

  test("a tab opened during the upload leaves the message to the first one, and both can write", async () => {
    const b = browser(), one = await b.page(b.tab());
    one.sent.start(m, () => "cid-1");
    const two = await b.page(b.tab());
    expect(two.words).toEqual([]);
    two.sent.start({ ...m, text: "other" }, () => "cid-2");
    two.sent.done("cid-2");
    one.close(); // closed in the middle: only now are the words a draft again, and of one tab
    const three = await b.page(b.tab());
    expect(three.words).toEqual(["Look [Image 1]"]);
    expect((await b.page(b.tab())).words).toEqual([]);
    expect(three.sent.arrived("thread-1", [{ id: "cid-1" }])).toHaveLength(1);
  });

  test("a reload brings its own words back, and waits a moment for the old page to end", async () => {
    const b = browser(), tab = b.tab(), one = await b.page(tab);
    one.sent.start(m, () => "cid-1");
    setTimeout(() => one.close(), 20);
    expect((await b.page(tab)).words).toEqual(["Look [Image 1]"]);
  });

  test("sent: nothing is left for anyone", async () => {
    const b = browser(), one = await b.page(b.tab());
    one.sent.start(m, () => "cid-1");
    one.sent.done("cid-1");
    one.close();
    expect((await b.page(b.tab())).words).toEqual([]);
  });

  test("without locks only the page this tab showed before is gone", async () => {
    const b = browser();
    const s = new SentOnce({ getItem: (k) => b.box.get(k) ?? null, setItem: (k, v) => void b.box.set(k, v) }, "pageA");
    const mine = b.tab();
    await claimLeft(s, "pageA", undefined, mine);
    s.start(m, () => "cid-1");
    const again = new SentOnce({ getItem: (k) => b.box.get(k) ?? null, setItem: (k, v) => void b.box.set(k, v) }, "pageB");
    expect(await claimLeft(again, "pageB", undefined, b.tab())).toEqual([]);
    expect((await claimLeft(again, "pageB", undefined, mine)).map((x) => x.text)).toEqual(["Look [Image 1]"]);
  });

  test("words put under a newer draft go again when their message arrives; a draft changed there stays", () => {
    const s = { ...m, clientId: "cid-1", parts: null };
    expect(withoutLeft(`newer\n\n${m.text}`, s)).toBe("newer");
    expect(withoutLeft(`newer\n\n${m.text} more`, s)).toBeNull();
    expect(withoutLeft(`newer\n\n${m.text}`, { ...s, parts: ["key"] })).toBeNull();
  });
});

test("a refusal follows newer words and files in the source thread, even after a switch", async () => {
  const { DraftStore } = await import("../src/drafts");
  for (const here of [true, false]) {
    const drafts = new DraftStore(null);
    const { composer } = createHarness();
    const picture = { name: "new.png" }, held = [{ name: "first.png" }, { name: "a.pdf", file: {} }];
    composer.setDraft(here ? "next [Image 1]" : "elsewhere");
    composer.setAttachments(here ? [picture] : []);
    if (!here) {
      drafts.set("A", "next [Image 1]");
      drafts.setAttachments("A", [picture]);
    }
    composer.restoreCommand("A", here, drafts, "/spawn missing opus [Image 1]", held);
    expect(here ? composer.getDraft() : drafts.get("A")).toBe("next [Image 1]\n\n/spawn missing opus [Image 2]");
    expect(here ? composer.getAttachments() : drafts.getAttachments("A")).toEqual([picture, ...held]);
    if (!here) expect(composer.getDraft()).toBe("elsewhere");
  }
});

test("what was typed or attached before the page's first thread is open stays, under the draft of that thread", async () => {
  const { DraftStore } = await import("../src/drafts");
  const open = (typed: string, draft: string, held: PendingAttachment[] = [], stored: PendingAttachment[] = []) => {
    const { composer, draftChanges, textarea } = createHarness(), drafts = new DraftStore<PendingAttachment>(null);
    let focused = 0;
    textarea.focus = () => { focused++; };
    drafts.setAttachments("A", stored);
    textarea.value = typed;
    composer.setAttachments(held);
    composer.openFirst("A", drafts, draft);
    return { text: composer.getDraft(), files: composer.getAttachments(), stored: draftChanges.at(-1), focused };
  };
  const [one, two] = [{ name: "one.png" }, { name: "two.png" }] as PendingAttachment[];
  expect(open("please check", "")).toEqual({ text: "please check", files: [], stored: "please check", focused: 0 });
  expect(open("please check", "older words")).toEqual({ text: "older words\n\nplease check", files: [], stored: "older words\n\nplease check", focused: 0 });
  expect(open("", "older words", [], [one])).toEqual({ text: "older words", files: [one], stored: undefined, focused: 0 });
  // a browser that fills the field again after a reload: not twice
  expect(open("older words", "older words").text).toBe("older words");
  expect(open("see [Image 1]", "older [Image 1]", [two], [one])).toMatchObject({ text: "older [Image 1]\n\nsee [Image 2]", files: [one, two] });
});

test("a message with files is carried by the page until it is sent, has failed or is taken back; words alone are not", async () => {
  const pdf = () => [new File(["x"], "a.pdf", { type: "application/pdf" })], settle = () => new Promise((r) => setTimeout(r, 0));
  const send = (h: ReturnType<typeof createHarness>, files: File[]) => {
    (h.composer as unknown as { addFiles: (f: File[]) => void }).addFiles(files);
    h.composer.setDraft("Words");
    h.submit();
  };
  const words = createHarness();
  send(words, []);
  expect(words.outgoing.carries()).toBe(false);

  const h = createHarness();
  send(h, pdf());
  expect(h.outgoing.carries()).toBe(true);
  h.uploadCalls[0].defer.resolve({ name: "a.pdf", path: "/a/a.pdf" });
  await settle();
  expect([h.outgoing.get("cid-1")!.entry.localState, h.outgoing.carries()]).toEqual(["sending", true]);
  h.rpcCalls[0].defer.resolve({});
  await Promise.all(h.pendingSends);
  expect(h.outgoing.carries()).toBe(false);

  const back = createHarness();
  send(back, pdf());
  takeBack(back.ctx, back.outgoing.get("cid-1")!);
  expect(back.outgoing.carries()).toBe(false);

  const failed = createHarness();
  send(failed, pdf());
  failed.composer.setDraft("newer");
  failed.uploadCalls[0].defer.reject(new Error("too large"));
  await Promise.all(failed.pendingSends);
  expect([failed.outgoing.get("cid-1")!.entry.localState, failed.outgoing.carries()]).toEqual(["failed", false]);
});

test("a message is the same one with other spaces around it: once at the hub, and its draft goes when it turns up", () => {
  const sent = new SentOnce();
  let n = 0;
  const start = (text: string) => sent.start({ thread: "t", text, reply: "", parts: [] }, () => `c${++n}`);
  expect(start("    go()\n")).toBe("c1");
  sent.failed("c1");
  expect(start("go()")).toBe("c1");
  sent.failed("c1");
  // the words that went out last are the ones a late arrival is compared with
  expect(sent.arrived("t", [{ id: "c1" }]).map((s) => s.text)).toEqual(["go()"]);
  expect(start("    go()\n")).toBe("c2");
  const { composer } = createHarness();
  composer.setDraft("    go()\n");
  const holds = (text: string) => ComposerView.prototype.holds.call({ textarea: { value: composer.getDraft() }, attachments: [] } as never, text, []);
  expect([holds("    go()\n"), holds("go()"), holds("go(1)")]).toEqual([true, true, false]);
});

test("a file under pasted code leaves the code as it is", () => {
  expect(withFiles("    go()\n", [{ path: "/a.pdf" }])).toBe("    go()\n\n\n[attachment: /a.pdf]");
  expect(withFiles("  \n", [{ path: "/a.pdf" }])).toBe("[attachment: /a.pdf]");
});
