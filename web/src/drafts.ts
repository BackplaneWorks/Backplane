// Per-thread/bot composer drafts: switching between bots or threads saves the outgoing
// draft and restores the target's own draft (empty if untouched), persisted across reloads.

const STORAGE_KEY = "bp.drafts";
const MAX_ONE = 64 * 1024;
const MAX_BYTES = 256 * 1024;

export interface DraftStorage {
  getItem(key: string): string | null;
  setItem(key: string, value: string): void;
}

function defaultStorage(): DraftStorage | null {
  try {
    return typeof localStorage !== "undefined" ? localStorage : null;
  } catch {
    return null;
  }
}

export class DraftStore<A = unknown> {
  private readonly drafts = new Map<string, string>();
  private readonly attachments = new Map<string, A[]>();
  private readonly unpersisted = new Set<string>();
  private readonly storage: DraftStorage | null;

  constructor(storage: DraftStorage | null = defaultStorage()) {
    this.storage = storage;
    this.load();
  }

  private readStored(): Map<string, string> | null {
    if (!this.storage) return null;
    try {
      const raw = this.storage.getItem(STORAGE_KEY);
      if (raw === null || !raw || raw.length > MAX_BYTES * 2) return null;
      const parsed = JSON.parse(raw) as unknown;
      if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) return null;
      const out = new Map<string, string>();
      for (const [k, v] of Object.entries(parsed as Record<string, unknown>)) {
        if (k && typeof v === "string" && v.trim() && v.length <= MAX_ONE) {
          out.set(k, v);
        }
      }
      return out;
    } catch {
      return null;
    }
  }

  private load(): void {
    const stored = this.readStored();
    if (!stored) return;
    for (const [k, v] of stored) this.drafts.set(k, v);
  }

  /** Read-modify-write only the changed thread key(s) in shared storage so concurrent tabs never erase each other's drafts. */
  private persistChange(mutate: (stored: Map<string, string>) => void, touched: string[]): void {
    if (!this.storage) return;
    try {
      const read = this.readStored();
      const stored = read ?? new Map(this.drafts);
      if (read !== null) {
        for (const id of this.unpersisted) {
          const v = this.drafts.get(id);
          if (v !== undefined) stored.set(id, v);
          else stored.delete(id);
        }
      }
      mutate(stored);
      const entries = [...stored.entries()]
        .filter(([k, v]) => Boolean(k) && Boolean(v.trim()) && v.length <= MAX_ONE)
        .sort(([a], [b]) => a.localeCompare(b));
      const out: Record<string, string> = {};
      let total = 0;
      for (const [k, v] of entries) {
        if (total + v.length > MAX_BYTES) continue;
        out[k] = v;
        total += v.length;
      }
      this.storage.setItem(STORAGE_KEY, JSON.stringify(out));
      this.unpersisted.clear();
    } catch {
      for (const id of touched) this.unpersisted.add(id);
    }
  }

  keys(): IterableIterator<string> { return this.drafts.keys(); }

  /** Change a draft's key in a single storage write, without replacing another draft. */
  move(from: string, to: string): boolean {
    const text = this.drafts.get(from);
    if (!text || this.drafts.has(to)) return false;
    this.drafts.delete(from);
    this.drafts.set(to, text);
    this.persistChange((stored) => {
      if (!stored.has(to)) {
        stored.delete(from);
        stored.set(to, text);
      }
    }, [from, to]);
    return true;
  }

  get(threadId: string): string {
    return threadId ? (this.drafts.get(threadId) ?? "") : "";
  }

  /** One too long for the browser's store stays in this page. */
  set(threadId: string, text: string): void {
    if (!threadId) return;
    if (!text.trim()) {
      if (this.drafts.delete(threadId)) this.persistChange((stored) => { stored.delete(threadId); }, [threadId]);
      return;
    }
    if (this.drafts.get(threadId) === text) return;
    this.drafts.set(threadId, text);
    this.persistChange((stored) => { stored.set(threadId, text); }, [threadId]);
  }

  getAttachments(threadId: string): A[] {
    if (!threadId) return [];
    const list = this.attachments.get(threadId);
    return list ? [...list] : [];
  }

  setAttachments(threadId: string, list: A[]): void {
    if (!threadId) return;
    if (list.length === 0) {
      this.attachments.delete(threadId);
    } else {
      this.attachments.set(threadId, [...list]);
    }
  }

  /** Save the outgoing thread/bot's draft & attachments and return the incoming one's. */
  switchThread(
    prevId: string,
    nextId: string,
    currentText: string,
    currentAttachments: A[] = [],
  ): { text: string; attachments: A[] } {
    if (prevId && prevId !== nextId) {
      this.set(prevId, currentText);
      this.setAttachments(prevId, currentAttachments);
    }
    return {
      text: this.get(nextId),
      attachments: this.getAttachments(nextId),
    };
  }

  clear(threadId: string): void {
    if (!threadId) return;
    const removed = this.drafts.delete(threadId);
    this.attachments.delete(threadId);
    if (removed) this.persistChange((stored) => { stored.delete(threadId); }, [threadId]);
  }
}
