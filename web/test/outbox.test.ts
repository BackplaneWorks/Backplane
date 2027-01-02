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

  test("a message that waits for a permission change is sent only by the page that asked for it", () => {
    const store = memoryStorage(), a = new WebOutbox(store), already = new WebOutbox(store);
    a.push({ thread: "t1", text: "careful", clientId: "c1", at: 1, waits: true });
    a.push({ thread: "t2", text: "plain", clientId: "c2", at: 2 });
    expect(a.next()?.clientId).toBe("c1");
    // a tab that was open before, and one opened (or reloaded) while the change is on its way
    already.syncFromStorage();
    expect(already.next()?.clientId).toBe("c2");
    expect(already.bubbleEntries("t1", true, [])[0].localState).toBe("queued");
    const opened = new WebOutbox(store);
    expect(opened.next()?.clientId).toBe("c2");
    const shown = opened.bubbleEntries("t1", true, [])[0];
    expect([shown.localState, shown.localWhy]).toEqual(["failed", "Could not update permissions; message not sent."]);
    // what this page shows is not written back: the first page still sends it
    opened.push({ thread: "t3", text: "more", clientId: "c3", at: 3 });
    a.syncFromStorage();
    expect(a.next()?.clientId).toBe("c1");
    opened.syncFromStorage();
    expect(opened.bubbleEntries("t1", true, [])[0].localState).toBe("failed");
    // the change is in force: any page may send it
    a.confirmed("c1");
    for (const page of [already, opened]) {
      page.syncFromStorage();
      expect(page.next()?.clientId).toBe("c1");
      expect(page.bubbleEntries("t1", true, [])[0].localState).toBe("queued");
    }
    expect(new WebOutbox(store).next()?.clientId).toBe("c1");
  });

  test("a message left behind by a reload during a permission change goes only when the person sends it again", () => {
    const store = memoryStorage();
    new WebOutbox(store).push({ thread: "t1", text: "careful", clientId: "c1", at: 1, waits: true });
    const page = new WebOutbox(store);
    expect(page.next()).toBeNull();
    page.retry("c1");
    expect(page.next()?.clientId).toBe("c1");
    expect(new WebOutbox(store).next()?.clientId).toBe("c1");
    // sent again while another change is on its way: this page waits for that one, others do not send it
    page.fail("c1", "refused");
    expect(new WebOutbox(store).bubbleEntries("t1", true, [])[0].localWhy).toBe("refused");
    page.retry("c1", true);
    expect(page.next()?.clientId).toBe("c1");
    expect(new WebOutbox(store).next()).toBeNull();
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

  test("two tabs on one storage never overwrite or resurrect each other's rows, deduplicate sends, and handle full storage", () => {
    const store = memoryStorage();
    const tab1 = new WebOutbox(store);
    const tab2 = new WebOutbox(store);

    // Tab 1 queues msgA while offline; Tab 2 (opened earlier) queues msgB
    tab1.push({ thread: "t1", text: "from tab 1", clientId: "cid-A", at: 1 });
    tab2.push({ thread: "t2", text: "from tab 2", clientId: "cid-B", at: 2 });

    // Reload sees BOTH messages (Tab 2 did not overwrite Tab 1's msgA)
    const reloaded = new WebOutbox(store);
    expect(reloaded.all().map((x) => x.clientId)).toEqual(["cid-A", "cid-B"]);

    // Tab 1 sends and acks cid-A while Tab 2 (which also knows cid-A after reload) is offline
    const hubReceived = new Map<string, string>();
    const sendToHub = (item: { clientId: string; text: string }) => {
      if (!hubReceived.has(item.clientId)) hubReceived.set(item.clientId, item.text);
    };
    const tab1Next = tab1.next()!;
    expect(tab1Next.clientId).toBe("cid-A");
    sendToHub(tab1Next);
    tab1.ack("cid-A");

    // Reloaded tab (which loaded [cid-A, cid-B] before tab1 acked cid-A) now modifies cid-B and flushes:
    // cid-A must NEVER come back in storage and must NEVER be sent a second time
    reloaded.fail("cid-B", "temp");
    reloaded.retry("cid-B");
    const afterRetry = new WebOutbox(store);
    expect(afterRetry.all().map((x) => x.clientId)).toEqual(["cid-B"]);

    const sentByReloaded: string[] = [];
    let next = reloaded.next();
    while (next) {
      sentByReloaded.push(next.clientId);
      sendToHub(next);
      reloaded.ack(next.clientId);
      next = reloaded.next();
    }
    expect(sentByReloaded).toEqual(["cid-B"]);
    expect([...hubReceived.keys()]).toEqual(["cid-A", "cid-B"]);
    expect(new WebOutbox(store).all()).toHaveLength(0);

    // Full storage (QuotaExceededError): in-memory queue still delivers, and next successful write flushes unpersisted rows
    let failWrites = true;
    const quotaMap = new Map<string, string>();
    const quotaStore: StorageLike = {
      getItem: (k) => quotaMap.get(k) ?? null,
      setItem: (k, v) => { if (failWrites) throw new Error("QuotaExceededError"); quotaMap.set(k, v); },
    };
    const fullTab = new WebOutbox(quotaStore);
    fullTab.push({ thread: "t3", text: "first while full", clientId: "cid-full-1", at: 3 });
    expect(fullTab.next()?.clientId).toBe("cid-full-1");
    failWrites = false;
    fullTab.push({ thread: "t3", text: "second after space freed", clientId: "cid-full-2", at: 4 });
    expect(new WebOutbox(quotaStore).all().map((x) => x.clientId)).toEqual(["cid-full-1", "cid-full-2"]);

    // Missing storage key (browser cleared storage): keep in-memory items and re-persist them on the next write
    quotaMap.clear();
    expect(fullTab.next()?.clientId).toBe("cid-full-1");
    fullTab.push({ thread: "t3", text: "third after clear", clientId: "cid-full-3", at: 5 });
    expect(fullTab.next()?.clientId).toBe("cid-full-1");
    expect(new WebOutbox(quotaStore).all().map((x) => x.clientId)).toEqual(["cid-full-1", "cid-full-2", "cid-full-3"]);

    // ackSeen ignores local-* optimistic bubbles and handles entries with only clientId (missing id)
    const localTab = new WebOutbox(null);
    localTab.push({ thread: "t4", text: "unsent", clientId: "cid-local", at: 4 });
    expect(localTab.ackSeen("t4", localTab.bubbleEntries("t4", false, []))).toBe(false);
    expect(localTab.ackSeen("t4", [{ clientId: "cid-local" }])).toBe(true);
    expect(localTab.all()).toHaveLength(0);
  });

  test("syncFromStorage adopts rows queued in another tab and drops rows acked in another tab", () => {
    const store = memoryStorage();
    const tab1 = new WebOutbox(store);
    const tab2 = new WebOutbox(store);

    tab1.push({ thread: "t1", text: "queued offline", clientId: "cid-1", at: 100 });
    expect(tab2.syncFromStorage()).toBe(true);
    expect(tab2.forThread("t1").map((x) => x.clientId)).toEqual(["cid-1"]);

    tab1.ack("cid-1");
    expect(tab2.syncFromStorage()).toBe(true);
    expect(tab2.forThread("t1")).toEqual([]);
    expect(tab2.syncFromStorage()).toBe(false);
  });
});
