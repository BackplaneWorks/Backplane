import { describe, expect, test } from "bun:test";
import { isTransientSendError, WebOutbox, type StorageLike } from "../src/outbox";
import { HubRpcError } from "../src/ws";

function memoryStorage(): StorageLike {
  const map = new Map<string, string>();
  return {
    getItem: (k) => map.get(k) ?? null,
    setItem: (k, v) => { map.set(k, v); },
  };
}

describe("WebOutbox", () => {
  test("persists across reloads, flips sending -> queued on disconnect, and deduplicates on hub ack", () => {
    const store = memoryStorage();
    const outbox = new WebOutbox(store);
    const it = outbox.push({ thread: "t1", text: "fix it now", clientId: "cid-1", at: 1000 });

    // In-flight while connected
    expect(outbox.next()?.clientId).toBe("cid-1");
    outbox.markInFlight(it.clientId);
    expect(outbox.next()).toBeNull();
    let bubbles = outbox.bubbleEntries("t1", true, []);
    expect(bubbles).toHaveLength(1);
    expect(bubbles[0].localState).toBe("sending");

    // Socket closes / hub restarts mid-send -> queued, stays persisted on disk
    outbox.clearInFlight();
    bubbles = outbox.bubbleEntries("t1", false, []);
    expect(bubbles[0].localState).toBe("queued");

    // Reload page / reconnect: still queued with exact same clientId
    const reopened = new WebOutbox(store);
    expect(reopened.next()?.clientId).toBe("cid-1");
    expect(reopened.next()?.text).toBe("fix it now");

    // Hub already committed before restart -> ackSeen clears it without duplicate bubble
    const changed = reopened.ackSeen("t1", [{ id: "cid-1", clientId: "cid-1" }]);
    expect(changed).toBe(true);
    expect(reopened.all()).toHaveLength(0);
    expect(reopened.bubbleEntries("t1", true, [])).toHaveLength(0);
  });

  test("distinguishes transient transport errors from permanent hub refusals with Retry / Edit / Dismiss", () => {
    expect(isTransientSendError(new Error("Connection closed"))).toBe(true);
    expect(isTransientSendError(new Error("RPC timeout: message.send"))).toBe(true);
    expect(isTransientSendError(new HubRpcError("unknown thread"))).toBe(false);

    const store = memoryStorage();
    const outbox = new WebOutbox(store);
    outbox.push({ thread: "t1", text: "hello", clientId: "cid-2", at: 2000, replyTo: { id: "m0", text: "prior line" } });
    outbox.markInFlight("cid-2");
    outbox.fail("cid-2", "unknown thread");

    // Failed item is NOT auto-retried, shows unmistakable failed state
    expect(outbox.next()).toBeNull();
    const failedBubbles = outbox.bubbleEntries("t1", true, []);
    expect(failedBubbles[0].localState).toBe("failed");
    expect(failedBubbles[0].localWhy).toBe("unknown thread");
    expect(failedBubbles[0].replyTo?.quote).toBe("prior line");

    // Explicit Retry re-enables delivery with the exact same clientId
    expect(outbox.retry("cid-2")?.clientId).toBe("cid-2");
    expect(outbox.next()?.clientId).toBe("cid-2");

    // Dismiss / Edit removes it cleanly
    const removed = outbox.remove("cid-2");
    expect(removed?.text).toBe("hello");
    expect(outbox.all()).toHaveLength(0);
  });
});
