// Pure presence-heartbeat state machine for Web `desk.look` reporting.
// Tracks window focus, currently viewed thread, and last real user interaction
// (`interacted_at_ms`), throttling interaction flushes and NEVER faking
// interaction on idle heartbeats so the hub's active-session timeout expires
// cleanly when the user walks away.

export const DESK_LOOK_BEAT_MS = 30_000;
export const DESK_INTERACT_THROTTLE_MS = 15_000;

export interface DeskLookPayload {
  thread: string;
  focused: boolean;
  interacted_at_ms: number;
  kind: "web";
}

export class DeskPresenceTracker {
  private lastKey = "";
  private lastSentAt = 0;
  private lastInteractedAt = 0;
  private needsSend = false;

  /** Mark state for immediate re-send (e.g. on reconnect) without faking fresh user interaction. */
  reset(): void {
    this.needsSend = true;
    this.lastSentAt = 0;
  }

  /** Record a real user interaction (key/pointer/wheel/touch/send) and return a payload if a throttled flush is due. */
  noteInteraction(thread: string, focused: boolean, nowMs: number): DeskLookPayload | null {
    this.lastInteractedAt = Math.max(this.lastInteractedAt, nowMs);
    const key = `${focused ? "1" : "0"} ${thread}`;
    if (!focused) return null;
    if (!this.needsSend && this.lastKey === key && nowMs < this.lastSentAt + DESK_INTERACT_THROTTLE_MS) {
      return null;
    }
    this.lastKey = key;
    this.lastSentAt = nowMs;
    this.needsSend = false;
    return {
      thread,
      focused: true,
      interacted_at_ms: this.lastInteractedAt,
      kind: "web",
    };
  }

  /**
   * Evaluate whether `desk.look` should be sent on focus/visibility/thread change or periodic beat.
   * Gaining focus or switching threads while focused counts as interaction; periodic beats and
   * reconnect re-sends while staying on the same focused thread preserve `lastInteractedAt`.
   */
  poll(thread: string, focused: boolean, nowMs: number, force = false): DeskLookPayload | null {
    const key = `${focused ? "1" : "0"} ${thread}`;
    const changed = this.lastKey !== key;
    if (!force && !this.needsSend && !changed && (!focused || nowMs < this.lastSentAt + DESK_LOOK_BEAT_MS)) {
      return null;
    }
    if (focused && (changed || this.lastInteractedAt === 0)) {
      this.lastInteractedAt = Math.max(this.lastInteractedAt, nowMs);
    }
    this.lastKey = key;
    this.lastSentAt = nowMs;
    this.needsSend = false;
    return {
      thread,
      focused,
      interacted_at_ms: this.lastInteractedAt,
      kind: "web",
    };
  }
}
