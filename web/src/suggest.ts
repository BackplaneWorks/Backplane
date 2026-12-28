/** The next prompt a thread's agent predicted (data/1 `thread.suggest`, the hub's present/suggest.rs): ghost text in the empty message box.
 *  Tab, or its key at the box's right, puts it in the box and sends nothing; Escape puts it away. */
const SENT_FOR = 10_000;

export class Suggestion {
  private thread = "";
  private hub = "";
  private running = false;
  /** Put away with Escape, by thread: while the hub still says those very words, so the next one shows even when it is worded the same. */
  private away = new Map<string, string>();
  /** Threads a message was sent to from here, and when: what comes before its turn runs is about the turn before it.
   *  Over by itself after `SENT_FOR`: the turn may run unseen (another thread on show). */
  private sent = new Map<string, number>();

  public set(thread: string, text: string | null | undefined, running: boolean): void {
    this.thread = thread;
    this.hub = text ?? "";
    this.running = running;
    if (this.away.get(thread) !== this.hub) this.away.delete(thread);
    if (running) this.sent.delete(thread);
  }

  /** What a box holding `draft` shows; "" for nothing. */
  public offer(draft: string): string {
    const waits = Date.now() - (this.sent.get(this.thread) ?? -Infinity) < SENT_FOR;
    return draft === "" && !this.running && !waits && !this.away.has(this.thread) ? this.hub : "";
  }

  public putAway(): void {
    this.away.set(this.thread, this.hub);
  }

  public messageSent(): void {
    this.sent.set(this.thread, Date.now());
  }
}
