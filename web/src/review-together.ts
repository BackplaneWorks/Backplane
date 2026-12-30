/**
 * Coordinates a `thread.review` request fired in parallel with `thread.open` / `thread.entries`:
 * - If `thread.review` answers first, holds its result so `chat.setThread` applies it in one step (never overwritten).
 * - If `thread.open` answers first, applies `thread.review` when it arrives (guarded by `isCurrent`).
 * - If the thread switches before `thread.review` answers, drops the late answer.
 * - If `thread.review` fails, leaves the loaded messages intact.
 * - If `thread.open` fails, never paints a review bar over the error state.
 */
export class ParallelReview<R> {
  private arrived = false;
  private value: R | null = null;
  private threadApplied = false;

  constructor(
    req: Promise<{ review?: R | null }>,
    private isCurrent: () => boolean,
    private onApply: (review: R | null) => void,
  ) {
    void req.then(
      (r) => {
        if (!this.isCurrent()) return;
        this.arrived = true;
        this.value = r?.review ?? null;
        if (this.threadApplied) {
          this.onApply(this.value);
        }
      },
      () => {
        /* a failed review read must not wipe the thread's messages */
      },
    );
  }

  /** Call once the thread's messages are ready to draw. Returns the arrived review bar or `fallback`. */
  resolveForThread(fallback: R | null): R | null {
    this.threadApplied = true;
    return this.arrived ? this.value : fallback;
  }
}
