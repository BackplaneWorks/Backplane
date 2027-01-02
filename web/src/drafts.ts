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
  /** In this page only: the store refused them, or had no room. Each write tries them again. */
  private readonly unpersisted = new Set<string>();
  private readonly storage: DraftStorage | null;

  constructor(storage: DraftStorage | null = defaultStorage()) {
    this.storage = storage;
    this.load();
  }

  private readStored(): Map<string, string> | null {
    if (!this.storage) return null;
    try {
      return this.parse(this.storage.getItem(STORAGE_KEY));
    } catch {
      return null;
    }
  }

  private parse(raw: string | null): Map<string, string> | null {
    try {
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
      let stored = read ?? new Map(this.drafts);
      if (read !== null) {
        for (const id of this.unpersisted) read.delete(id);
        stored = new Map([...this.drafts].filter(([id]) => this.unpersisted.has(id)));
        for (const [id, v] of read) stored.set(id, v);
      }
      mutate(stored);
      // the one typed last is the last here: without room for all, the oldest give way
      const kept: Array<[string, string]> = [], left: string[] = [];
      let total = 0;
      for (const [k, v] of [...stored].reverse()) {
        if (!k || !v.trim()) continue;
        if (v.length > MAX_ONE || total + v.length > MAX_BYTES) { left.push(k); continue; }
        kept.unshift([k, v]);
        total += v.length;
      }
      this.storage.setItem(STORAGE_KEY, JSON.stringify(Object.fromEntries(kept)));
      this.unpersisted.clear();
      for (const id of left) if (this.drafts.has(id)) this.unpersisted.add(id);
    } catch {
      for (const id of touched) this.unpersisted.add(id);
    }
  }

  /** Another tab wrote its drafts (a `storage` event): a text this page holds as that tab had it goes on with it. Not those with pictures here, nor `busy`.
   *  One gone while the store is full was not sent, it had no room: it stays. */
  follow(e: { key: string | null; oldValue: string | null; newValue: string | null }, busy: string): string[] {
    if (e.key !== STORAGE_KEY) return [];
    const was = this.parse(e.oldValue) ?? new Map<string, string>(), now = this.parse(e.newValue) ?? new Map<string, string>();
    const room = MAX_BYTES - [...now.values()].reduce((n, v) => n + v.length, 0);
    return [...new Set([...was.keys(), ...now.keys()])].filter((id) => {
      const old = was.get(id) ?? "", text = now.get(id) ?? "";
      if (old === text || this.get(id) !== old || id === busy || this.attachments.has(id) || (!text && old.length > room)) return false;
      if (text) this.drafts.set(id, text);
      else this.drafts.delete(id);
      return true;
    });
  }

  /** Whether a text is in this page only, and gone when it is closed or loaded again. */
  onlyHere(): boolean { return [...this.unpersisted].some((id) => this.drafts.has(id)); }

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
    this.drafts.delete(threadId); // the last typed is the last in the map
    this.drafts.set(threadId, text);
    this.persistChange((stored) => { stored.delete(threadId); stored.set(threadId, text); }, [threadId]);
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
