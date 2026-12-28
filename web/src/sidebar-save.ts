/** When the sidebar's saved copy is written: the whole list goes into localStorage each time, so a busy account must not do it on every push.
 * At once when it was not written for `SIDEBAR_SAVE_MS`, else once at the end of that time, and when the page is left or hidden. */
export const SIDEBAR_SAVE_MS = 10_000;
/** After a refusal (the list is over the browser's quota) it is tried again once the list is a tenth smaller, not before. */
const SMALLER = 0.9;

export class SidebarSaver {
  private timer: ReturnType<typeof setTimeout> | null = null;
  private last = -Infinity;
  private refusedAt = 0;
  private stopped = false;

  /** `write` says whether the browser took it; `size` is the list's length in rows, cheap to ask. */
  constructor(private readonly write: () => boolean, private readonly size: () => number, private readonly now: () => number = Date.now) {}

  changed(): void {
    if (this.stopped || this.timer !== null) return;
    const wait = this.last + SIDEBAR_SAVE_MS - this.now();
    if (wait <= 0) this.save();
    else this.timer = setTimeout(() => this.save(), wait);
  }

  /** The page is left or hidden: what waits is written now. */
  flush(): void {
    if (this.timer !== null) this.save();
  }

  /** Signed out or revoked: nothing that waits may be written after the copy is cleared. */
  stop(): void {
    this.stopped = true;
    if (this.timer !== null) clearTimeout(this.timer);
    this.timer = null;
  }

  private save(): void {
    if (this.timer !== null) clearTimeout(this.timer);
    this.timer = null;
    const size = this.size();
    if (this.refusedAt > 0 && size > this.refusedAt * SMALLER) return;
    this.last = this.now();
    this.refusedAt = this.write() ? 0 : size;
  }
}
