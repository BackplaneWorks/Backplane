// Durable local outbox for Backplane Web UI (parity with GPUI unsent.rs and mobile Outbox).
// Plain text messages persist in localStorage with a stable `clientId` idempotency key so a
// hub restart, socket drop, or thread switch never silently loses a message or leaves a fake-sent bubble.
import { HubRpcError } from "./ws";
import type { EntryItem } from "./chat";

export interface OutboxReply {
  id: string;
  text: string;
}

export interface OutboxItem {
  thread: string;
  text: string;
  clientId: string;
  at: number;
  replyTo?: OutboxReply | null;
  why?: string;
}

export interface StorageLike {
  getItem(key: string): string | null;
  setItem(key: string, value: string): void;
}

const STORAGE_KEY = "bp.outbox.v1";

/** Transport / disconnect / timeout failures should be queued and retried; explicit hub refusals (`HubRpcError`) should not. */
export function isTransientSendError(err: unknown): boolean {
  if (err instanceof HubRpcError) return false;
  return true;
}

function firstLine(text: string): string {
  for (const line of text.split("\n")) {
    const trimmed = line.trim();
    if (trimmed) return trimmed.slice(0, 200);
  }
  return "";
}

export class WebOutbox {
  private items: OutboxItem[] = [];
  private inFlightId: string | null = null;
  private storage: StorageLike | null;

  constructor(storage?: StorageLike | null) {
    this.storage = storage ?? null;
    this.load();
  }

  private load(): void {
    if (!this.storage) return;
    try {
      const raw = this.storage.getItem(STORAGE_KEY);
      if (!raw) return;
      const parsed = JSON.parse(raw);
      if (!Array.isArray(parsed)) return;
      this.items = parsed.filter(
        (x): x is OutboxItem =>
          Boolean(x) &&
          typeof x === "object" &&
          typeof (x as OutboxItem).thread === "string" &&
          typeof (x as OutboxItem).text === "string" &&
          typeof (x as OutboxItem).clientId === "string" &&
          (x as OutboxItem).thread.length > 0 &&
          (x as OutboxItem).clientId.length > 0,
      );
    } catch {
      this.items = [];
    }
  }

  private save(): void {
    if (!this.storage) return;
    try {
      this.storage.setItem(STORAGE_KEY, JSON.stringify(this.items));
    } catch {
      /* ignore quota/privacy errors */
    }
  }

  public all(): readonly OutboxItem[] {
    return this.items;
  }

  public forThread(thread: string): OutboxItem[] {
    if (!thread) return [];
    return this.items.filter((x) => x.thread === thread);
  }

  public push(item: Omit<OutboxItem, "why">): OutboxItem {
    const existing = this.items.find((x) => x.clientId === item.clientId);
    if (existing) return existing;
    const entry: OutboxItem = {
      thread: item.thread,
      text: item.text,
      clientId: item.clientId,
      at: item.at,
      ...(item.replyTo ? { replyTo: item.replyTo } : {}),
    };
    this.items.push(entry);
    this.save();
    return entry;
  }

  /** `held`: threads whose messages wait for one with pictures that was sent before them. */
  public next(held: (thread: string) => boolean = () => false): OutboxItem | null {
    if (this.inFlightId !== null) return null;
    return this.items.find((x) => !x.why && !held(x.thread)) ?? null;
  }

  public markInFlight(clientId: string): void {
    this.inFlightId = clientId;
  }

  public clearInFlight(clientId?: string): void {
    if (clientId === undefined || this.inFlightId === clientId) {
      this.inFlightId = null;
    }
  }

  public ack(clientId: string): boolean {
    if (this.inFlightId === clientId) this.inFlightId = null;
    const before = this.items.length;
    this.items = this.items.filter((x) => x.clientId !== clientId);
    const changed = this.items.length !== before;
    if (changed) this.save();
    return changed;
  }

  /** Drop any queued items for `thread` whose `clientId` already exists in the hub's entries. */
  public ackSeen(thread: string, entries: ReadonlyArray<{ id: string; clientId?: string }>): boolean {
    if (!thread || this.items.length === 0 || entries.length === 0) return false;
    const seen = new Set<string>();
    for (const e of entries) {
      if (e.id) seen.add(e.id);
      if (e.clientId) seen.add(e.clientId);
    }
    const before = this.items.length;
    this.items = this.items.filter((x) => {
      const hit = x.thread === thread && seen.has(x.clientId);
      if (hit && this.inFlightId === x.clientId) this.inFlightId = null;
      return !hit;
    });
    const changed = this.items.length !== before;
    if (changed) this.save();
    return changed;
  }

  public fail(clientId: string, why: string): OutboxItem | null {
    if (this.inFlightId === clientId) this.inFlightId = null;
    const item = this.items.find((x) => x.clientId === clientId);
    if (!item) return null;
    item.why = why.trim() || "Refused";
    this.save();
    return item;
  }

  public retry(clientId: string): OutboxItem | null {
    const item = this.items.find((x) => x.clientId === clientId);
    if (!item) return null;
    delete item.why;
    if (this.inFlightId === clientId) this.inFlightId = null;
    this.save();
    return item;
  }

  public remove(clientId: string): OutboxItem | null {
    const idx = this.items.findIndex((x) => x.clientId === clientId);
    if (idx < 0) return null;
    const [removed] = this.items.splice(idx, 1);
    if (this.inFlightId === clientId) this.inFlightId = null;
    this.save();
    return removed;
  }

  /** Build optimistic user bubbles for `thread` with explicit `localState` (`sending` | `queued` | `failed`). */
  public bubbleEntries(
    thread: string,
    connected: boolean,
    existing: ReadonlyArray<{ id: string; clientId?: string }>,
  ): EntryItem[] {
    if (!thread) return [];
    const seen = new Set<string>();
    for (const e of existing) {
      if (e.id && !e.id.startsWith("local-")) seen.add(e.id);
      if (e.clientId && !e.id.startsWith("local-")) seen.add(e.clientId);
    }
    const out: EntryItem[] = [];
    for (const item of this.items) {
      if (item.thread !== thread || seen.has(item.clientId)) continue;
      const localState: "sending" | "queued" | "failed" = item.why
        ? "failed"
        : (connected && this.inFlightId === item.clientId ? "sending" : "queued");
      out.push({
        id: `local-${item.clientId}`,
        kind: "user",
        text: item.text,
        at: item.at,
        clientId: item.clientId,
        localState,
        localWhy: item.why ?? "",
        ...(item.replyTo ? { replyTo: { id: item.replyTo.id, quote: firstLine(item.replyTo.text) } } : {}),
      });
    }
    return out;
  }
}
