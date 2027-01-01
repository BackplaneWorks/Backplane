// Durable local outbox for Backplane Web UI (parity with GPUI unsent.rs and mobile Outbox).
// Plain text messages persist in localStorage with a stable `clientId` idempotency key so a
// hub restart, socket drop, or thread switch never silently loses a message or leaves a fake-sent bubble.
import { HubRpcError } from "./ws";
import { PermissionChangeFailedError } from "./model-picker-model";
import { safeSlice } from "./dom";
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

/** Transport / disconnect / timeout failures should be queued and retried; explicit hub refusals (`HubRpcError`) and failed permission changes should not. */
export function isTransientSendError(err: unknown): boolean {
  if (err instanceof HubRpcError || err instanceof PermissionChangeFailedError) return false;
  return true;
}

function firstLine(text: string): string {
  for (const line of text.split("\n")) {
    const trimmed = line.trim();
    if (trimmed) return safeSlice(trimmed, 200);
  }
  return "";
}

export class WebOutbox {
  private items: OutboxItem[] = [];
  private inFlightId: string | null = null;
  private storage: StorageLike | null;
  /** IDs known to have been loaded from or written to `storage` (distinguishes "acked by another tab" from "storage full"). */
  private persistedIds = new Set<string>();

  constructor(storage?: StorageLike | null) {
    this.storage = storage ?? null;
    this.load();
  }

  private readStored(): OutboxItem[] | null {
    if (!this.storage) return null;
    try {
      const raw = this.storage.getItem(STORAGE_KEY);
      if (raw === null) return null;
      const parsed = JSON.parse(raw);
      if (!Array.isArray(parsed)) return null;
      return parsed.filter(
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
      return null;
    }
  }

  private load(): void {
    const stored = this.readStored();
    if (!stored) { this.items = []; return; }
    this.items = stored;
    for (const x of stored) this.persistedIds.add(x.clientId);
  }

  /** Read-modify-write only the touched row(s) in shared storage so concurrent tabs never overwrite or resurrect each other's items. */
  private persistRow(op: (stored: OutboxItem[]) => OutboxItem[], excluding?: ReadonlySet<string>): boolean {
    if (!this.storage) return false;
    try {
      const read = this.readStored();
      if (read === null) this.persistedIds.clear();
      const base = read ?? [];
      const present = new Set(base.map((x) => x.clientId));
      const newlyStored: string[] = [];
      for (const x of this.items) {
        if (!this.persistedIds.has(x.clientId) && !present.has(x.clientId) && !excluding?.has(x.clientId)) {
          base.push(x);
          present.add(x.clientId);
          newlyStored.push(x.clientId);
        }
      }
      const next = op(base);
      this.storage.setItem(STORAGE_KEY, JSON.stringify(next));
      for (const id of newlyStored) this.persistedIds.add(id);
      return true;
    } catch {
      /* ignore quota/privacy errors */
      return false;
    }
  }

  /** Drop any locally cached item that was persisted to shared storage and since acked/removed by another tab. */
  private pruneAckedElsewhere(): void {
    if (!this.storage || this.persistedIds.size === 0) return;
    const stored = this.readStored();
    if (!stored) return;
    const present = new Set(stored.map((x) => x.clientId));
    this.items = this.items.filter((x) => {
      if (this.persistedIds.has(x.clientId) && !present.has(x.clientId)) {
        this.persistedIds.delete(x.clientId);
        if (this.inFlightId === x.clientId) this.inFlightId = null;
        return false;
      }
      return true;
    });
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
    if (this.persistRow((stored) => (stored.some((x) => x.clientId === entry.clientId) ? stored : [...stored, entry]))) {
      this.persistedIds.add(entry.clientId);
    }
    return entry;
  }

  /** `held`: threads whose messages wait for one with pictures that was sent before them. */
  public next(held: (thread: string) => boolean = () => false): OutboxItem | null {
    if (this.inFlightId !== null) return null;
    this.pruneAckedElsewhere();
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

  /** Reconcile in-memory outbox rows with shared storage after another tab writes `bp.outbox.v1`. */
  public syncFromStorage(): boolean {
    const stored = this.readStored();
    if (!stored) return false;
    const before = JSON.stringify(this.items);
    const localOnly = this.items.filter((x) => !this.persistedIds.has(x.clientId));
    const storedIds = new Set(stored.map((x) => x.clientId));
    const next: OutboxItem[] = [...stored];
    for (const x of localOnly) {
      if (!storedIds.has(x.clientId)) next.push(x);
    }
    if (this.inFlightId && !next.some((x) => x.clientId === this.inFlightId)) {
      this.inFlightId = null;
    }
    this.items = next;
    this.persistedIds = new Set(storedIds);
    return JSON.stringify(this.items) !== before;
  }

  public ack(clientId: string): boolean {
    if (this.inFlightId === clientId) this.inFlightId = null;
    this.persistedIds.delete(clientId);
    const before = this.items.length;
    this.items = this.items.filter((x) => x.clientId !== clientId);
    const changed = this.items.length !== before;
    if (changed) this.persistRow((stored) => stored.filter((x) => x.clientId !== clientId), new Set([clientId]));
    return changed;
  }

  /** Drop any queued items for `thread` whose `clientId` already exists in the hub's entries. */
  public ackSeen(thread: string, entries: ReadonlyArray<{ id?: string; clientId?: string }>): boolean {
    if (!thread || this.items.length === 0 || entries.length === 0) return false;
    const seen = new Set<string>();
    for (const e of entries) {
      const isLocal = Boolean(e.id?.startsWith("local-"));
      if (e.id && !isLocal) seen.add(e.id);
      if (e.clientId && !isLocal) seen.add(e.clientId);
    }
    const removed = new Set<string>();
    this.items = this.items.filter((x) => {
      const hit = x.thread === thread && seen.has(x.clientId);
      if (hit) {
        removed.add(x.clientId);
        this.persistedIds.delete(x.clientId);
        if (this.inFlightId === x.clientId) this.inFlightId = null;
      }
      return !hit;
    });
    if (removed.size > 0) this.persistRow((stored) => stored.filter((x) => !removed.has(x.clientId)), removed);
    return removed.size > 0;
  }

  public fail(clientId: string, why: string): OutboxItem | null {
    if (this.inFlightId === clientId) this.inFlightId = null;
    const item = this.items.find((x) => x.clientId === clientId);
    if (!item) return null;
    item.why = why.trim() || "Refused";
    this.persistRow((stored) => stored.map((x) => (x.clientId === clientId ? { ...x, why: item.why } : x)));
    return item;
  }

  public retry(clientId: string): OutboxItem | null {
    const item = this.items.find((x) => x.clientId === clientId);
    if (!item) return null;
    delete item.why;
    if (this.inFlightId === clientId) this.inFlightId = null;
    this.persistRow((stored) => stored.map((x) => {
      if (x.clientId !== clientId) return x;
      const { why: _w, ...rest } = x;
      return rest;
    }));
    return item;
  }

  public remove(clientId: string): OutboxItem | null {
    const idx = this.items.findIndex((x) => x.clientId === clientId);
    if (idx < 0) return null;
    const [removed] = this.items.splice(idx, 1);
    this.persistedIds.delete(clientId);
    if (this.inFlightId === clientId) this.inFlightId = null;
    this.persistRow((stored) => stored.filter((x) => x.clientId !== clientId), new Set([clientId]));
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
