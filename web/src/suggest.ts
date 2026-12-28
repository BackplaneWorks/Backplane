/** How long after a message is sent what the hub says is still about the turn before it, when no turn is seen to run (another thread on show). */
const SENT_FOR = 10_000;

/** The next prompt a thread's agent predicted (data/1 `thread.suggest`, the hub's present/suggest.rs): ghost text in the empty message box.
 *  Tab, or its key at the box's right, puts it in the box and sends nothing; Escape puts it away. */
export class Suggestion {
  private thread = "";
  private hub = "";
  private running = false;
  /** Put away with Escape or by a message sent, by thread: while the hub still says those very words, so the next one shows even when it is worded the same. */
  private away = new Map<string, string>();
  /** Threads a message was sent to from here, and when: what the hub says until its turn runs, or for `SENT_FOR`, is put away. */
  private sent = new Map<string, number>();

  public set(thread: string, text: string | null | undefined, running: boolean): void {
    this.thread = thread;
    this.hub = text ?? "";
    this.running = running;
    if (running || Date.now() - (this.sent.get(thread) ?? 0) > SENT_FOR) this.sent.delete(thread);
    if (this.sent.has(thread) && this.hub) this.putAway();
    if (this.away.get(thread) !== this.hub) this.away.delete(thread);
  }

  /** What a box holding `draft` shows; "" for nothing. */
  public offer(draft: string): string {
    return draft === "" && !this.running && !this.away.has(this.thread) ? this.hub : "";
  }

  public putAway(): void {
    this.away.set(this.thread, this.hub);
  }

  public messageSent(): void {
    if (this.hub) this.putAway();
    this.sent.set(this.thread, Date.now());
  }
}
