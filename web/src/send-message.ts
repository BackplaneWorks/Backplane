import type { EntryItem } from "./chat";
import type { PendingAttachment } from "./composer";
import type { SentOnce } from "./sent-once";

export interface SendImageAttachment {
  name: string;
  mime: string;
  data: string;
}

export interface SendVideoAttachment {
  name: string;
  mime: string;
  file: File;
  previewUrl: string;
}

export interface ReplyTarget {
  id: string;
  text: string;
  role: "user" | "assistant";
}

export interface SendMessageComposer {
  getDraft(): string;
  getAttachments(): PendingAttachment[];
  setAttachments(list: PendingAttachment[]): void;
  setDraft(text: string, focus?: boolean, notify?: boolean): void;
  restoreDraftIfEmpty(text: string, attachments?: PendingAttachment[]): boolean;
}

export interface SendMessageContext {
  getSelectedThreadId(): string;
  getThreadGen(): number;
  getReplying(): ReplyTarget | null;
  setReplying(reply: ReplyTarget | null): void;
  hasReplyFeature(): boolean;
  makeClientId(): string;
  /** What went out and is not certain yet: a draft that came back keeps its id. */
  sent: SentOnce;
  replyLine(text: string): string;
  queuePlainText(item: {
    thread: string;
    text: string;
    clientId: string;
    at: number;
    replyTo: { id: string; text: string } | null;
  }): void;
  upsertEntry(entry: EntryItem): void;
  removeEntry(id: string): void;
  uploadAttachedFile(threadId: string, file: File, name?: string): Promise<{ name: string; path: string }>;
  rpc<T>(method: string, params: Record<string, unknown>): Promise<T>;
  refreshQueue(threadId: string): void;
  composer: SendMessageComposer;
  showSendError(err: unknown, fallback: string): void;
  revokeObjectUrl?: (url: string) => void;
  now?: () => number;
}

export async function sendMessage(
  ctx: SendMessageContext,
  text: string,
  attachments: SendImageAttachment[] = [],
  videos: SendVideoAttachment[] = [],
): Promise<void> {
  const selectedThreadId = ctx.getSelectedThreadId();
  if (!selectedThreadId) return;
  const gen = ctx.getThreadGen();
  const threadId = selectedThreadId;
  const replying = ctx.getReplying();
  const reply = replying && text.trim() && ctx.hasReplyFeature() ? replying : null;
  if (reply) ctx.setReplying(null);
  const now = ctx.now ?? Date.now;
  const revokeUrl = ctx.revokeObjectUrl ?? ((url: string) => URL.revokeObjectURL(url));

  // Plain text messages (with or without reply-to) go through the durable localStorage outbox
  // so a hub restart, disconnect, or thread switch never silently drops them.
  if (attachments.length === 0 && videos.length === 0) {
    ctx.queuePlainText({
      thread: threadId,
      text,
      clientId: ctx.makeClientId(),
      at: now(),
      replyTo: reply ? { id: reply.id, text: reply.text } : null,
    });
    return;
  }

  const parts = [...attachments.map((a) => a.data), ...videos.map((v) => v.file)];
  const clientId = ctx.sent.start({ thread: threadId, text, reply: reply?.id ?? "", parts }, ctx.makeClientId);
  const localId = `local-${clientId}`;
  ctx.upsertEntry({
    id: localId,
    kind: "user",
    text,
    at: now(),
    clientId,
    localState: "sending",
    ...(reply ? { replyTo: { id: reply.id, quote: ctx.replyLine(reply.text) } } : {}),
    attachments: [
      ...attachments.map((a) => ({
        name: a.name,
        mime: a.mime,
        previewUrl: `data:${a.mime};base64,${a.data}`,
      })),
      ...videos.map((v) => ({
        name: v.name,
        mime: v.mime,
        previewUrl: v.previewUrl,
      })),
    ],
  });
  try {
    const uploaded: Array<{ name: string; path: string }> = [];
    for (const v of videos) {
      uploaded.push(await ctx.uploadAttachedFile(threadId, v.file, v.name));
    }
    const trimmed = text.trimEnd();
    const fullText = uploaded.length > 0
      ? `${trimmed}${trimmed ? "\n\n" : ""}${uploaded.map((u) => `[attachment: ${u.path}]`).join("\n")}`
      : text;
    const params: Record<string, unknown> = {
      thread: threadId,
      text: fullText,
      clientId,
    };
    if (attachments.length > 0) params.attachments = attachments;
    if (reply) params.replyTo = { id: reply.id, text: reply.text };
    const res = await ctx.rpc<{ entry?: EntryItem }>("message.send", params);
    ctx.sent.done(clientId);
    for (const v of videos) {
      if (v.previewUrl.startsWith("blob:")) revokeUrl(v.previewUrl);
    }
    ctx.refreshQueue(threadId);
    if (gen !== ctx.getThreadGen() || ctx.getSelectedThreadId() !== threadId) return;
    if (res.entry) ctx.upsertEntry(res.entry);
  } catch (e) {
    let restored = false;
    if (!ctx.sent.failed(clientId)) {
      // no answer came, but the message stands in the thread: it was sent
      if (gen === ctx.getThreadGen() && ctx.getSelectedThreadId() === threadId) ctx.removeEntry(localId);
      ctx.refreshQueue(threadId);
    } else if (gen === ctx.getThreadGen() && ctx.getSelectedThreadId() === threadId) {
      ctx.removeEntry(localId);
      restored = ctx.composer.restoreDraftIfEmpty(text, [
        ...attachments.map((a) => ({ ...a, previewUrl: `data:${a.mime};base64,${a.data}` })),
        ...videos.map((v) => ({ ...v, data: "" })),
      ]);
      if (restored && reply && !ctx.getReplying()) ctx.setReplying(reply);
      ctx.showSendError(e, "Failed to send message");
    }
    if (!restored) {
      ctx.sent.done(clientId);
      for (const v of videos) {
        if (v.previewUrl.startsWith("blob:")) revokeUrl(v.previewUrl);
      }
    }
  }
}
