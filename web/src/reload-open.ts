/**
 * Early `thread.open(bp.lastThread)` beside `shell.sync` on reload:
 * eliminates 1 serial RTT while buffering thread pushes that arrive between the
 * early `thread.open` reply and `shell.sync`, and keeping exact fallback +
 * unsubscribe rules when the early answer is not used.
 */

export interface EarlyOpenGuard {
  hasOpen: boolean;
  selectedThreadId: string;
  homeProjectId: string;
  selectedSwarmId: string;
  urlHash: string;
  urlSearch: string;
  savedLastThread: string;
}

export interface EarlyThreadOpen<T extends { sub?: unknown }> {
  thread: string;
  promise: Promise<T>;
}

export const EARLY_PUSH_EVENTS = new Set([
  "entry",
  "entry.removed",
  "turn",
  "paras",
  "work",
  "unanswered",
  "queue",
]);

export interface BufferedPush {
  event: string;
  payload: Record<string, unknown>;
}

/**
 * Buffers thread-scoped push frames that arrive while an early `thread.open` is
 * in flight / resolved before `shell.sync` finishes and `selectedThreadId` is set.
 */
export class EarlyPushBuffer {
  private thread = "";
  private items: BufferedPush[] = [];

  start(threadId: string): void {
    this.thread = threadId;
    this.items = [];
  }

  capture(event: string, payload: Record<string, unknown>): boolean {
    if (!this.thread || !EARLY_PUSH_EVENTS.has(event)) return false;
    if (payload.thread !== this.thread) return false;
    this.items.push({ event, payload });
    return true;
  }

  take(threadId: string): BufferedPush[] {
    if (this.thread !== threadId) {
      this.clear();
      return [];
    }
    const out = this.items;
    this.thread = "";
    this.items = [];
    return out;
  }

  clear(): void {
    this.thread = "";
    this.items = [];
  }
}

/** Return the saved thread id to speculate on alongside `shell.sync`, or "" if anything else is asked for. */
export function pickEarlyOpenThread(g: EarlyOpenGuard): string {
  if (!g.hasOpen) return "";
  if (g.selectedThreadId || g.homeProjectId || g.selectedSwarmId) return "";
  const hash = (g.urlHash || "").trim();
  if (hash && hash !== "#") return "";
  const search = (g.urlSearch || "").trim();
  if (search && search !== "?") {
    const params = new URLSearchParams(search);
    if (params.has("thread") || params.has("swarm") || params.has("project") || params.has("viewer") || params.has("mode")) {
      return "";
    }
  }
  return (g.savedLastThread || "").trim();
}

/**
 * Create a speculative `EarlyThreadOpen` and attach an immediate `.catch(() => {})`
 * so a rejection (e.g. older hub answering "unknown thread") before `shell.sync`
 * finishes never fires `unhandledrejection`.
 */
export function beginEarlyOpen<T extends { sub?: unknown }>(
  thread: string,
  promise: Promise<T>,
  pushes?: EarlyPushBuffer,
): EarlyThreadOpen<T> {
  promise.catch(() => { /* handled via settleEarlyOpen or openThread */ });
  pushes?.start(thread);
  return { thread, promise };
}

/**
 * Consume or discard a speculative `thread.open` result once `shell.sync` finishes.
 * - If `wantThread === early.thread` and `active` is true: returns `early.promise` so `openThread` reuses it (never sends a second `thread.open`).
 * - Otherwise: clears any buffered pushes, swallows errors, and unsubscribes `res.sub` if it resolved with one.
 */
export function settleEarlyOpen<T extends { sub?: unknown }>(
  early: EarlyThreadOpen<T> | null,
  wantThread: string,
  active: boolean,
  unsubscribe: (sub: NonNullable<T["sub"]>) => void,
  pushes?: EarlyPushBuffer,
): Promise<T> | null {
  if (!early) {
    pushes?.clear();
    return null;
  }
  if (active && wantThread && wantThread === early.thread) {
    return early.promise;
  }
  pushes?.clear();
  void early.promise.then(
    (res) => {
      if (res && res.sub !== undefined && res.sub !== null) {
        unsubscribe(res.sub as NonNullable<T["sub"]>);
      }
    },
    () => {
      /* discarded speculative open: swallow errors (e.g. older hub "unknown thread") */
    },
  );
  return null;
}
