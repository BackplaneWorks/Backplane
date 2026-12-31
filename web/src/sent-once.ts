// A message with pictures or files that ended in an error may still have reached the hub: the answer was late or the line fell.
// The draft that comes back keeps the id it was sent with, so sending it again unchanged is the same message to the hub, and when
// the first one turns up in the thread after all, the draft is known to be done.
import type { StorageLike } from "./outbox";

export interface Sent {
  thread: string;
  text: string;
  /** The message's id: the hub takes one once per thread. */
  clientId: string;
  /** The message it answers, "" for none. */
  reply: string;
  /** The pictures (each one's own key) and the files, in order; null after a reload, which keeps the words only. */
  parts: ReadonlyArray<string | File> | null;
}
interface Send extends Sent { failed: boolean; arrived: boolean; loose?: boolean; page: string }
/** `open`: still a message on its way (or one that failed and stands in its thread); without it, a draft that came back. */
interface Row { thread: string; text: string; clientId: string; reply: string; page: string; open?: boolean }

const KEY = "bp.sentonce.v1";
const KEEP = 20;
const MAX_TEXT = 64 * 1024;

/** Whether two texts are one message: the spaces and line breaks around it are kept, and do not make it another one. */
export function sameWords(a: string, b: string): boolean { return a.trim() === b.trim(); }

export function sameParts(a: ReadonlyArray<string | File>, b: ReadonlyArray<string | File>): boolean {
  return a.length === b.length && a.every((x, i) => x === b[i]);
}

export class SentOnce {
  private sends: Send[] = [];

  /** `page` names this page load: the storage is shared by every tab, and each writes its own rows only. */
  constructor(private readonly storage: StorageLike | null = null, private readonly page = "") {
    // drafts are shared too: one that came back in another tab is known here, so that its late arrival ends it here as well
    for (const r of this.rows()) if (!r.open) this.sends.push(known(r, r.page));
  }

  private rows(): Row[] {
    try {
      return (JSON.parse(this.storage?.getItem(KEY) ?? "[]") as Array<Partial<Row>>)
        .filter((r) => r.thread && r.clientId && typeof r.text === "string").slice(-KEEP)
        .map((r) => ({ thread: r.thread!, text: r.text!, clientId: r.clientId!, reply: r.reply ?? "", page: r.page ?? "", ...(r.open ? { open: true } : {}) }));
    } catch { return []; /* storage that cannot be read holds nothing */ }
  }

  private save(over = ""): void {
    const mine = this.sends.filter((s) => s.page === this.page && !s.arrived && s.text.length <= MAX_TEXT);
    const others = this.rows().filter((r) => r.page !== this.page && r.clientId !== over);
    try {
      this.storage?.setItem(KEY, JSON.stringify([...others, ...mine.map(({ thread, text, clientId, reply, page, failed, loose }): Row =>
        ({ thread, text, clientId, reply, page, ...(failed && !loose ? {} : { open: true }) }))]));
    } catch { /* full or private: a reload forgets, as before */ }
  }

  /** What pages that are gone left behind is this page's now. Answers the messages they had not finished sending: their words are drafts again.
   *  They may still have arrived, as after an error. */
  claim(gone: (page: string) => boolean): Sent[] {
    const left = this.rows().filter((r) => r.page !== this.page && gone(r.page));
    const ids = new Set(left.map((r) => r.clientId));
    if (!ids.size) return [];
    this.sends = [...this.sends.filter((s) => !ids.has(s.clientId)), ...left.map((r) => known(r, this.page))];
    try { this.storage?.setItem(KEY, JSON.stringify(this.rows().filter((r) => !ids.has(r.clientId)))); } catch { /* as above */ }
    this.save();
    return this.sends.filter((s) => left.some((r) => r.open && r.clientId === s.clientId && r.text.trim()));
  }

  /** The id for this message: the one it already went out with, when it failed and nothing in it has changed since. */
  start(m: Omit<Sent, "clientId" | "parts"> & { parts: ReadonlyArray<string | File> }, newId: () => string): string {
    const again = this.sends.find((s) => s.failed && s.thread === m.thread && sameWords(s.text, m.text) && s.reply === m.reply
      && s.parts !== null && sameParts(s.parts, m.parts));
    if (again) {
      again.failed = again.loose = false;
      again.page = this.page;
      again.text = m.text;
      this.save();
      return again.clientId;
    }
    const clientId = newId();
    this.sends.push({ ...m, clientId, failed: false, arrived: false, page: this.page });
    this.save();
    return clientId;
  }

  /** The send ended in an error and its draft came back. False: the hub has the message after all, there is nothing to send again. */
  failed(clientId: string): boolean {
    const s = this.sends.find((x) => x.clientId === clientId);
    if (!s || s.arrived) { this.done(clientId); return false; }
    s.failed = true;
    const old = this.sends.filter((x) => x.failed);
    if (old.length > KEEP) this.sends.splice(this.sends.indexOf(old[0]), 1);
    this.save();
    return true;
  }

  /** It failed and stays a message in its thread, not a draft: a reload finds its words as unfinished. */
  keep(clientId: string): void {
    const s = this.sends.find((x) => x.clientId === clientId);
    if (s) { s.loose = true; this.save(); }
  }

  /** The thread shows it, though its send has had no answer yet. */
  stands(clientId: string): boolean {
    return this.sends.some((x) => x.clientId === clientId && x.arrived);
  }

  done(clientId: string): void {
    const n = this.sends.length;
    this.sends = this.sends.filter((x) => x.clientId !== clientId);
    if (this.sends.length !== n) this.save(clientId);
  }

  /** The hub shows these entries in `thread`: the failed sends found among them, which are over now. */
  arrived(thread: string, entries: ReadonlyArray<{ id: string; clientId?: string }>): Sent[] {
    const mine = this.sends.filter((s) => s.thread === thread && !s.arrived
      && entries.some((e) => !e.id.startsWith("local-") && (e.id === s.clientId || e.clientId === s.clientId)));
    const over = mine.filter((s) => s.failed);
    for (const s of mine) s.arrived = true;
    for (const s of over) this.done(s.clientId);
    return over;
  }
}

/** A draft that words brought back were put under, without them; null when they are not there as they were. */
export function withoutLeft(draft: string, s: Sent): string | null {
  const tail = `\n\n${s.text}`;
  return s.parts === null && draft.endsWith(tail) ? draft.slice(0, -tail.length) : null;
}

function known(r: Row, page: string): Send {
  return { thread: r.thread, text: r.text, clientId: r.clientId, reply: r.reply, parts: null, failed: true, arrived: false, page };
}

const LIVES = "bp.page.";
export function newPage(): string { return Math.random().toString(36).slice(2, 14); }

/** Claims what pages that are gone left. A page holds a lock while it lives, however it ends; a reload gives it up too, now and then a moment after
 *  the new page has started. Without locks (a plain http address) only the page this tab showed before is known to be gone. */
export async function claimLeft(sent: SentOnce, page: string, locks: LockManager | undefined, tab: StorageLike | null): Promise<Sent[]> {
  const before = tab?.getItem(LIVES) ?? "";
  tab?.setItem(LIVES, page);
  if (!locks) return sent.claim((p) => !p || p === before);
  void locks.request(LIVES + page, () => new Promise(() => {}));
  if (before) await locks.request(LIVES + before, { signal: AbortSignal.timeout(1_000) }, () => {}).catch(() => { /* a copy of a tab that lives */ });
  return locks.request("bp.sentonce", async () => {
    const live = new Set((await locks.query()).held?.map((l) => l.name));
    return sent.claim((p) => !live.has(LIVES + p));
  });
}
