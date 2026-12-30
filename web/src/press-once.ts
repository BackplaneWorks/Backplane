/** What a press starts is started once: the same press again while it runs, or right behind its end (the second one of a double press), does nothing. */
export class PressOnce {
  private readonly busy = new Set<string>();
  constructor(private readonly restMs = 400) {}

  async run(key: string, work: () => Promise<void>): Promise<void> {
    if (this.busy.has(key)) return;
    this.busy.add(key);
    try { await work(); } finally { setTimeout(() => this.busy.delete(key), this.restMs); }
  }
}
