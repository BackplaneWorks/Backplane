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
  private readonly storage: DraftStorage | null;

  constructor(storage: DraftStorage | null = defaultStorage()) {
    this.storage = storage;
    this.load();
  }

  private load(): void {
    if (!this.storage) return;
    try {
      const raw = this.storage.getItem(STORAGE_KEY);
      if (!raw || raw.length > MAX_BYTES * 2) return;
      const parsed = JSON.parse(raw) as unknown;
      if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) return;
      for (const [k, v] of Object.entries(parsed as Record<string, unknown>)) {
        if (k && typeof v === "string" && v.trim() && v.length <= MAX_ONE) {
          this.drafts.set(k, v);
        }
      }
    } catch {
      /* ignore corrupt or unavailable storage */
    }
  }

  private persist(): void {
    if (!this.storage) return;
    try {
      const entries = [...this.drafts.entries()]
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
    } catch {
      /* ignore quota / private-mode storage errors */
    }
  }

  keys(): IterableIterator<string> { return this.drafts.keys(); }

  /** Change a draft's key in a single storage write, without replacing another draft. */
  move(from: string, to: string): boolean {
    const text = this.drafts.get(from);
    if (!text || this.drafts.has(to)) return false;
    this.drafts.delete(from);
    this.drafts.set(to, text);
    this.persist();
    return true;
  }

  get(threadId: string): string {
    return threadId ? (this.drafts.get(threadId) ?? "") : "";
  }

  set(threadId: string, text: string): void {
    if (!threadId) return;
    if (!text.trim() || text.length > MAX_ONE) {
      if (this.drafts.delete(threadId)) this.persist();
      return;
    }
    if (this.drafts.get(threadId) === text) return;
    this.drafts.set(threadId, text);
    this.persist();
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
    if (removed) this.persist();
  }
}
