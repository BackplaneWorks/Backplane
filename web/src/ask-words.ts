// The words typed as an answer to an agent's question, or as what to change in a plan. They are kept among the drafts from the first letter,
// under their thread and question, and go when the hub has them. Nothing here sends anything.
import type { DraftStore } from "./drafts";

const key = (thread: string, ask: string): string => `@ask:${thread}:${ask}`;

const deferred = (thread: string): string => `@closed-ask:${thread}:`;

export class AskWords {
  /** Questions with an answer on its way: what becomes of their words is decided by the hub's reply. */
  private readonly going = new Set<string>();
  constructor(private readonly store: Pick<DraftStore, "get" | "set" | "clear" | "keys" | "move">) {}

  get(thread: string, ask: string): string { return this.store.get(key(thread, ask)); }
  set(thread: string, ask: string, text: string): void { this.store.set(key(thread, ask), text); }

  /** Any answer (the words, a choice, Dismiss), pressed here. When the hub has it, the words it was pressed with go. */
  async press(thread: string, ask: string, send: () => Promise<unknown>): Promise<void> {
    const k = key(thread, ask);
    if (this.going.has(k)) return;
    this.going.add(k);
    const words = this.store.get(k);
    try {
      await send();
      if (this.store.get(k) === words) this.store.clear(k);
    } finally {
      this.going.delete(k);
    }
  }

  /** A fresh history page can omit answered questions. Only recover drafts we saw close. */
  recover(thread: string): string {
    const prefix = deferred(thread);
    for (const k of this.store.keys()) {
      if (k.startsWith(prefix) && this.store.move(k, thread)) return this.store.get(thread);
    }
    return "";
  }

  /** The words of a question that was closed without them, for the message field when that is empty; else "" (they stay kept). */
  closed(thread: string, ask: { id: string; state: string; answered?: string }, field: string): string {
    const pending = deferred(thread) + ask.id;
    const k = this.store.get(pending) ? pending : key(thread, ask.id);
    const words = ask.state === "open" || this.going.has(key(thread, ask.id)) ? "" : this.store.get(k).trim();
    if (!words) return "";
    const answer = (ask.answered ?? "").trim();
    // the line went after the hub had them; with ticks they are the last of several
    if (answer === words || answer === `revise:${words}` || answer.endsWith(`, ${words}`)) { this.store.clear(k); return ""; }
    if (field.trim()) {
      if (k !== pending) this.store.move(k, pending);
      return "";
    }
    this.store.clear(k);
    return words;
  }
}
