import { describe, expect, test } from "bun:test";
import {
  DESK_INTERACT_THROTTLE_MS,
  DESK_LOOK_BEAT_MS,
  DeskPresenceTracker,
} from "../src/desk-presence";

describe("DeskPresenceTracker", () => {
  test("sends immediately on initial focus and thread switch, setting interacted_at_ms", () => {
    const t = new DeskPresenceTracker();
    const p1 = t.poll("t1", true, 1_000);
    expect(p1).toEqual({ thread: "t1", focused: true, interacted_at_ms: 1_000, kind: "web" });

    // Same thread within beat window: suppressed
    expect(t.poll("t1", true, 10_000)).toBeNull();

    // Thread switch counts as interaction and sends immediately
    const p2 = t.poll("t2", true, 12_000);
    expect(p2).toEqual({ thread: "t2", focused: true, interacted_at_ms: 12_000, kind: "web" });
  });

  test("periodic heartbeat while idle preserves interacted_at_ms so hub timeout expires", () => {
    const t = new DeskPresenceTracker();
    expect(t.poll("t1", true, 1_000)?.interacted_at_ms).toBe(1_000);

    // 30s later with no user interaction: beat fires, but interacted_at_ms stays 1_000!
    const beat = t.poll("t1", true, 1_000 + DESK_LOOK_BEAT_MS);
    expect(beat).toEqual({ thread: "t1", focused: true, interacted_at_ms: 1_000, kind: "web" });
  });

  test("throttles rapid user interactions to DESK_INTERACT_THROTTLE_MS", () => {
    const t = new DeskPresenceTracker();
    t.poll("t1", true, 1_000);

    // Interaction 5s later: recorded internally, not flushed yet
    expect(t.noteInteraction("t1", true, 6_000)).toBeNull();
    // Interaction 15s after last send: flushes with latest timestamp
    const flushed = t.noteInteraction("t1", true, 1_000 + DESK_INTERACT_THROTTLE_MS);
    expect(flushed).toEqual({
      thread: "t1",
      focused: true,
      interacted_at_ms: 1_000 + DESK_INTERACT_THROTTLE_MS,
      kind: "web",
    });

    // Unfocused interaction never sends
    expect(t.noteInteraction("t1", false, 50_000)).toBeNull();
  });

  test("blur sends immediately and does not emit periodic beats while unfocused", () => {
    const t = new DeskPresenceTracker();
    t.poll("t1", true, 1_000);
    const blur = t.poll("t1", false, 5_000);
    expect(blur).toEqual({ thread: "t1", focused: false, interacted_at_ms: 1_000, kind: "web" });
    expect(t.poll("t1", false, 120_000)).toBeNull();
  });

  test("reconnect (force=true or reset()) re-sends immediately while preserving stale interacted_at_ms", () => {
    const t = new DeskPresenceTracker();
    expect(t.poll("t1", true, 1_000)?.interacted_at_ms).toBe(1_000);

    // 2 hours later, hub reconnects while user is still away from a focused tab
    const forced = t.poll("t1", true, 7_201_000, true);
    expect(forced).toEqual({ thread: "t1", focused: true, interacted_at_ms: 1_000, kind: "web" });

    // Even after reset(), re-polling the same focused thread preserves stale interacted_at_ms
    t.reset();
    const afterReset = t.poll("t1", true, 7_205_000);
    expect(afterReset).toEqual({ thread: "t1", focused: true, interacted_at_ms: 1_000, kind: "web" });
  });
});
