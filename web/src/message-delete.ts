// Delete message (hub feature "delete", native/host/src/session/msgdel.rs): the trash under a message of a thread or a bot chat,
// and on a room's post. It shows while the pointer is on the row, in a slot that is always laid out (hidden, not absent), so nothing
// moves on hover. One press asks in place (Delete, Cancel: one message at a time); the second sends `message.delete` /
// `room.post.delete`. The hub decides: what it deletes leaves with its `entry.removed` / `room.post.removed` push, what it refuses
// comes back as its sentence. These are the decisions, pure (GPUI: native/gpui/src/screens/msgdel.rs), with their tests.

export interface DeletableEntry {
  id: string;
  kind: string;
  live?: boolean;
  queued?: boolean;
}

/** A logged message of the person's or an agent's: not the reply being streamed, not one still sending or queued, no tool row, ask or note. */
export function entryDeletable(entry: DeletableEntry): boolean {
  if (entry.kind !== "user" && entry.kind !== "assistant") return false;
  if (!entry.id || entry.live || entry.queued) return false;
  return !entry.id.startsWith("local-") && !entry.id.startsWith("live:") && !entry.id.startsWith("@");
}

/** A room's post of the person's or a bot's, in a room of this hub (a guard's own note, `hub`, stays). */
export function postDeletable(room: string, post: { id: string; from?: string; guard?: boolean }): boolean {
  return Boolean(room) && !room.includes("~") && Boolean(post.id) && post.from !== "hub" && !post.guard;
}

export type DeleteSlot = "trash" | "confirm";

/** The one message or post whose Delete was pressed once. */
export class DeleteAsk {
  private key = "";
  slot(id: string): DeleteSlot { return this.key !== "" && this.key === id ? "confirm" : "trash"; }
  /** The trash was pressed: this one is asked about, and no other. */
  press(id: string): void { this.key = id; }
  /** Cancel, Delete sent, or the hub's answer: nothing is asked about. */
  clear(): void { this.key = ""; }
  get asking(): string { return this.key; }
}

/** The entries without the one the hub removed; the same array when it was not there (no redraw). */
export function withoutEntry<T extends { id: string }>(entries: T[], id: string): T[] {
  const next = entries.filter((e) => e.id !== id);
  return next.length === entries.length ? entries : next;
}

/** What `message.delete` takes for a thread's message, and `room.post.delete` for a room's post. */
export function deleteParams(thread: string, id: string): { thread: string; id: string } { return { thread, id }; }
export function postDeleteParams(room: string, id: string): { room: string; id: string } { return { room, id }; }

/** The sentence of a refused delete, from whatever the socket rejected with. */
export function deleteError(e: unknown, fallback: string): string {
  if (typeof e === "string" && e) return e;
  if (e && typeof e === "object") {
    const m = (e as { message?: unknown; error?: unknown }).message ?? (e as { error?: unknown }).error;
    if (typeof m === "string" && m) return m;
  }
  return fallback;
}
