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
  /** The pictures' bytes (base64) and the files, in order; null after a reload, which keeps the words only. */
  parts: ReadonlyArray<string | File> | null;
}
interface Send extends Sent { failed: boolean; arrived: boolean }

const KEY = "bp.sentonce.v1";
const KEEP = 20;
const MAX_TEXT = 64 * 1024;

export function sameParts(a: ReadonlyArray<string | File>, b: ReadonlyArray<string | File>): boolean {
  return a.length === b.length && a.every((x, i) => x === b[i]);
}

export class SentOnce {
  private sends: Send[] = [];

  constructor(private readonly storage: StorageLike | null = null) {
    try {
      const rows = JSON.parse(storage?.getItem(KEY) ?? "[]") as Array<Partial<Sent>>;
      for (const r of rows.slice(-KEEP)) {
        if (r.thread && r.clientId && typeof r.text === "string") {
          this.sends.push({ thread: r.thread, text: r.text, clientId: r.clientId, reply: r.reply ?? "", parts: null, failed: true, arrived: false });
        }
      }
    } catch { /* storage that cannot be read holds nothing */ }
  }

  private save(): void {
    try {
      this.storage?.setItem(KEY, JSON.stringify(this.sends.filter((s) => s.failed && s.text.length <= MAX_TEXT)
        .map(({ thread, text, clientId, reply }) => ({ thread, text, clientId, reply }))));
    } catch { /* full or private: a reload forgets, as before */ }
  }

  /** The id for this message: the one it already went out with, when it failed and nothing in it has changed since. */
  start(m: Omit<Sent, "clientId" | "parts"> & { parts: ReadonlyArray<string | File> }, newId: () => string): string {
    const again = this.sends.find((s) => s.failed && s.thread === m.thread && s.text === m.text && s.reply === m.reply
      && s.parts !== null && sameParts(s.parts, m.parts));
    if (again) {
      again.failed = false;
      this.save();
      return again.clientId;
    }
    const clientId = newId();
    this.sends.push({ ...m, clientId, failed: false, arrived: false });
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

  done(clientId: string): void {
    const n = this.sends.length;
    this.sends = this.sends.filter((x) => x.clientId !== clientId);
    if (this.sends.length !== n) this.save();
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
