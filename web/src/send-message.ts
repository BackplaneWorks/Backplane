import type { EntryItem } from "./chat";
import type { PendingAttachment } from "./composer";
import type { SentOnce } from "./sent-once";
import { PermissionChangeFailedError } from "./model-picker-model";
import { HubRpcError } from "./ws";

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

/** A picture as `message.send` takes it: inside the message, or by the key it went up under. */
export type WirePicture = { name: string; mime: string; data: string } | { key: string; name: string; mime: string; bytes: number };

/** A message with pictures or files that is not in the thread yet. */
export interface OutgoingMessage {
  readonly thread: string;
  readonly clientId: string;
  readonly text: string;
  readonly reply: ReplyTarget | null;
  readonly attachments: PendingAttachment[];
  readonly videos: SendVideoAttachment[];
  /** Its bubble; `localState` says how far it is: "uploading" can be taken back, "sending" is with the hub, "failed" waits for the person. */
  readonly entry: EntryItem;
  /** Bytes on their way or there, for each of `videos`. */
  went?: number[];
  /** The share its bubble shows, in percent: what has to go again does not count down. */
  shown?: number;
  stop: AbortController;
  /** Settles when it is sent, has failed or is taken back: the next message with pictures of its thread goes after it. */
  over: Promise<void>;
}

/** The messages with pictures or files on their way, over all threads. */
export class Outgoing {
  private items: OutgoingMessage[] = [];

  add(m: OutgoingMessage): void { this.items.push(m); }
  remove(clientId: string): OutgoingMessage | undefined {
    const m = this.get(clientId);
    this.items = this.items.filter((x) => x !== m);
    return m;
  }
  get(clientId: string): OutgoingMessage | undefined { return this.items.find((x) => x.clientId === clientId); }
  /** The one a new message of the thread goes after; one that failed holds nothing up. */
  last(thread: string): OutgoingMessage | undefined { return this.items.filter((x) => x.thread === thread && x.entry.localState !== "failed").at(-1); }
  bubbles(thread: string, existing: ReadonlyArray<{ id: string; clientId?: string }>): EntryItem[] {
    return this.items.filter((m) => m.thread === thread && !existing.some((e) => !e.id.startsWith("local-") && (e.id === m.clientId || e.clientId === m.clientId)))
      .map((m) => m.entry);
  }
  /** Those that stand in the thread now, with their entries there. */
  among(thread: string, entries: readonly EntryItem[]): Array<{ m: OutgoingMessage; entry: EntryItem }> {
    return this.items.filter((m) => m.thread === thread).flatMap((m) => {
      const entry = entries.find((e) => !e.id.startsWith("local-") && (e.id === m.clientId || e.clientId === m.clientId));
      return entry ? [{ m, entry }] : [];
    });
  }
  /** Whether a message with files is on its way. They are in this page only until it is sent. */
  carries(): boolean { return this.items.some((m) => m.entry.localState !== "failed" && m.attachments.length + m.videos.length > 0); }
  /** The messages these pictures belong to. */
  with(a: PendingAttachment): OutgoingMessage[] { return this.items.filter((m) => m.attachments.includes(a)); }
}

export interface SendMessageComposer {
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
  outgoing: Outgoing;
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
  /** With `signal` a broken line is tried again until that is aborted. */
  uploadAttachedFile(threadId: string, file: File, name?: string, signal?: AbortSignal, moved?: (bytes: number) => void): Promise<{ name: string; path: string }>;
  /** More of the message's files is on its way: its bubble says how far. */
  progress?(m: OutgoingMessage): void;
  /** The pictures of a message, once they are ready to be named or carried. `gone`: the hub said it does not have them. */
  pictures(m: OutgoingMessage, gone: boolean): WirePicture[] | Promise<WirePicture[]>;
  /** Waits until there is a connection to try again on. False: this hub is not asked twice, the error is the person's. */
  tryAgain(signal: AbortSignal): Promise<boolean>;
  /** The message is in the thread; `entry` when the hub answered with it. */
  delivered(m: OutgoingMessage, entry?: EntryItem): void;
  rpc<T>(method: "message.send", params: Record<string, unknown>): Promise<T>;
  refreshQueue(threadId: string): void;
  composer: SendMessageComposer;
  /** The draft of a thread that is not open, when it has none. */
  restoreElsewhere(thread: string, text: string, attachments: PendingAttachment[]): boolean;
  showSendError(err: unknown, fallback: string): void;
  revokeObjectUrl?: (url: string) => void;
  now?: () => number;
}

function partIds(pictures: PendingAttachment[], files: SendVideoAttachment[]): Array<string | File> {
  return [...pictures.map((a) => a.key ?? a.data), ...files.map((v) => v.file)];
}

/** What the box held: its pictures, then its files. */
export function parts(m: Pick<OutgoingMessage, "attachments" | "videos">): PendingAttachment[] {
  return [...m.attachments, ...m.videos.map((v) => ({ ...v, data: "" }))];
}

/** The words, then a line for each file that went up. */
export function withFiles(text: string, files: ReadonlyArray<{ path: string }>): string {
  if (!files.length) return text;
  const trimmed = text.trimEnd();
  return `${trimmed}${trimmed ? "\n\n" : ""}${files.map((u) => `[attachment: ${u.path}]`).join("\n")}`;
}

function revoke(ctx: SendMessageContext, m: OutgoingMessage): void {
  for (const v of m.videos) {
    if (v.previewUrl.startsWith("blob:")) (ctx.revokeObjectUrl ?? ((url: string) => URL.revokeObjectURL(url)))(v.previewUrl);
  }
}

export async function sendMessage(
  ctx: SendMessageContext,
  text: string,
  attachments: PendingAttachment[] = [],
  videos: SendVideoAttachment[] = [],
): Promise<void> {
  const threadId = ctx.getSelectedThreadId();
  if (!threadId) return;
  const replying = ctx.getReplying();
  const reply = replying && text.trim() && ctx.hasReplyFeature() ? replying : null;
  if (reply) ctx.setReplying(null);
  const at = (ctx.now ?? Date.now)();

  // Plain text messages (with or without reply-to) go through the durable localStorage outbox
  // so a hub restart, disconnect, or thread switch never silently drops them.
  if (attachments.length === 0 && videos.length === 0) {
    ctx.queuePlainText({
      thread: threadId,
      text,
      clientId: ctx.makeClientId(),
      at,
      replyTo: reply ? { id: reply.id, text: reply.text } : null,
    });
    return;
  }

  const clientId = ctx.sent.start({ thread: threadId, text, reply: reply?.id ?? "", parts: partIds(attachments, videos) }, ctx.makeClientId);
  const m: OutgoingMessage = {
    thread: threadId, clientId, text, reply, attachments, videos, stop: new AbortController(), over: Promise.resolve(),
    entry: {
      id: `local-${clientId}`,
      kind: "user",
      text,
      at,
      clientId,
      localState: "uploading",
      ...(reply ? { replyTo: { id: reply.id, quote: ctx.replyLine(reply.text) } } : {}),
      attachments: [...attachments, ...videos].map(({ name, mime, previewUrl }) => ({ name, mime, previewUrl })),
    },
  };
  const before = ctx.outgoing.last(threadId)?.over;
  ctx.outgoing.add(m);
  await (m.over = deliver(ctx, m, before));
}

function show(ctx: SendMessageContext, m: OutgoingMessage, state: EntryItem["localState"], why = ""): void {
  m.entry.localState = state;
  m.entry.localWhy = why;
  if (ctx.getSelectedThreadId() === m.thread) ctx.upsertEntry({ ...m.entry });
}

async function deliver(ctx: SendMessageContext, m: OutgoingMessage, before?: Promise<void>): Promise<void> {
  const gen = ctx.getThreadGen(), { signal } = m.stop;
  const went = m.went = m.videos.map(() => 0);
  m.shown = 0;
  const ready = !m.videos.length && !before ? ctx.pictures(m, false) : null;
  show(ctx, m, Array.isArray(ready) ? "sending" : "uploading");
  try {
    if (before) await before;
    const uploaded: Array<{ name: string; path: string }> = [];
    for (const [i, v] of m.videos.entries()) {
      if (signal.aborted) return;
      uploaded.push(await ctx.uploadAttachedFile(m.thread, v.file, v.name, signal, (n) => { went[i] = Math.min(n, v.file.size); ctx.progress?.(m); }));
      went[i] = v.file.size;
    }
    const params: Record<string, unknown> = {
      thread: m.thread,
      text: withFiles(m.text, uploaded),
      clientId: m.clientId,
    };
    if (m.reply) params.replyTo = { id: m.reply.id, text: m.reply.text };
    let wire = ready ?? ctx.pictures(m, false), gone = 0, res: { entry?: EntryItem } | null = null;
    while (!res) {
      if (wire instanceof Promise) wire = await wire;
      if (signal.aborted) return;
      if (wire.length > 0) params.attachments = wire;
      if (m.entry.localState !== "sending") show(ctx, m, "sending");
      try {
        res = await ctx.rpc<{ entry?: EntryItem }>("message.send", params);
      } catch (e) {
        if (ctx.sent.stands(m.clientId)) break;
        if (e instanceof PermissionChangeFailedError) throw e;
        // the pictures waited longer than the hub keeps them: once more, a few times at most
        if (e instanceof HubRpcError ? e.code !== "attachment.gone" || ++gone > 3 : false) throw e;
        show(ctx, m, "uploading");
        if (e instanceof HubRpcError) { wire = ctx.pictures(m, true); continue; }
        // no answer. The hub takes an id once, so a message that only names its pictures is asked again when there is a line; one that carries them would
        // hold the line up each time: once, as ever
        if (wire.some((p) => "data" in p)) throw e;
        if (!await ctx.tryAgain(signal)) throw e;
        if (ctx.sent.stands(m.clientId)) break;
        wire = ctx.pictures(m, false);
      }
    }
    ctx.sent.done(m.clientId);
    ctx.outgoing.remove(m.clientId);
    ctx.delivered(m, res?.entry);
    revoke(ctx, m);
    ctx.refreshQueue(m.thread);
    if (ctx.getSelectedThreadId() !== m.thread) return;
    // opened anew meanwhile: the thread brings the message itself
    if (gen === ctx.getThreadGen() && res?.entry) ctx.upsertEntry(res.entry);
    else ctx.removeEntry(m.entry.id);
  } catch (e) {
    if (signal.aborted) return;
    if (!ctx.sent.failed(m.clientId)) {
      // no answer came, but the message stands in the thread: it was sent
      ctx.outgoing.remove(m.clientId);
      if (ctx.getSelectedThreadId() === m.thread) ctx.removeEntry(m.entry.id);
      ctx.delivered(m);
      revoke(ctx, m);
      ctx.refreshQueue(m.thread);
      return;
    }
    const why = e instanceof Error && e.message ? e.message : "Failed to send message";
    if (!restore(ctx, m)) {
      // something newer is in the box: the message stays where it is, with Retry and Edit
      ctx.sent.keep(m.clientId);
      show(ctx, m, "failed", why);
    }
    if (ctx.getSelectedThreadId() === m.thread) ctx.showSendError(e, "Failed to send message");
  }
}

/** Back into the box it came from, when that is empty. */
function restore(ctx: SendMessageContext, m: OutgoingMessage): boolean {
  const here = ctx.getSelectedThreadId() === m.thread;
  if (here ? !ctx.composer.restoreDraftIfEmpty(m.text, parts(m)) : !ctx.restoreElsewhere(m.thread, m.text, parts(m))) return false;
  if (here && m.reply && !ctx.getReplying()) ctx.setReplying(m.reply);
  ctx.outgoing.remove(m.clientId);
  if (here) ctx.removeEntry(m.entry.id);
  return true;
}

/** Edit on a message that is not with the hub: it is a draft again, with its pictures. False when the box holds something else. */
export function takeBack(ctx: SendMessageContext, m: OutgoingMessage): boolean {
  if (ctx.sent.stands(m.clientId)) return true;
  if (m.entry.localState === "sending" || !restore(ctx, m)) return false;
  m.stop.abort();
  ctx.sent.failed(m.clientId); // it may have reached the hub before the line fell: unchanged, it is still the same message
  return true;
}

/** Dismiss: neither a message nor a draft. */
export function discard(ctx: SendMessageContext, m: OutgoingMessage): void {
  if (m.entry.localState === "sending") return;
  m.stop.abort();
  ctx.sent.done(m.clientId);
  ctx.outgoing.remove(m.clientId);
  if (ctx.getSelectedThreadId() === m.thread) ctx.removeEntry(m.entry.id);
  revoke(ctx, m);
}

/** Retry on one that failed. */
export async function sendAgain(ctx: SendMessageContext, m: OutgoingMessage): Promise<void> {
  if (m.entry.localState !== "failed") return;
  ctx.sent.start({ thread: m.thread, text: m.text, reply: m.reply?.id ?? "", parts: partIds(m.attachments, m.videos) }, () => m.clientId);
  const before = ctx.outgoing.last(m.thread)?.over;
  m.entry.localState = "uploading";
  await (m.over = deliver(ctx, m, before));
}
