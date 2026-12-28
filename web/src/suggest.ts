/** The next prompt a thread's agent predicted (data/1 `thread.suggest`, the hub's present/suggest.rs): ghost text in the empty message box.
 *  Tab, or its key at the box's right, puts it in the box and sends nothing; Escape puts it away. */
export class Suggestion {
  private thread = "";
  private hub = "";
  /** What this page no longer offers, by thread: put away with Escape, or a message was just sent (the hub drops it a moment later).
   *  Held only while the hub still says those very words, so the next one shows even when it is worded the same. */
  private away = new Map<string, string>();

  public set(thread: string, text: string | null | undefined): void {
    this.thread = thread;
    this.hub = text ?? "";
    if (this.away.get(thread) !== this.hub) this.away.delete(thread);
  }

  /** What a box holding `draft` shows; "" for nothing. */
  public offer(draft: string): string {
    return draft === "" && !this.away.has(this.thread) ? this.hub : "";
  }

  public putAway(): void {
    if (this.hub) this.away.set(this.thread, this.hub);
  }
}
