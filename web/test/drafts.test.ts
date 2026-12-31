import { describe, expect, test } from "bun:test";
import { DraftStore, type DraftStorage } from "../src/drafts";

function memoryStorage(): DraftStorage & { data: Record<string, string> } {
  const data: Record<string, string> = {};
  return {
    data,
    getItem(key: string): string | null {
      return Object.prototype.hasOwnProperty.call(data, key) ? data[key] : null;
    },
    setItem(key: string, value: string): void {
      data[key] = value;
    },
  };
}

describe("DraftStore bot/thread draft isolation", () => {
  test("switching Bot A -> Bot B -> Bot C -> Bot A -> Bot B isolates text and attachments", () => {
    const storage = memoryStorage();
    const store = new DraftStore<{ name: string }>(storage);

    // Type in Bub, then switch to Investor-Buddy
    const toInvestor = store.switchThread("bot-bub", "bot-investor", "hello bub", [{ name: "a.png" }]);
    expect(toInvestor.text).toBe("");
    expect(toInvestor.attachments).toEqual([]);

    // Type in Investor-Buddy, then switch to Email-Whipper
    const toEmail = store.switchThread("bot-investor", "bot-email", "review deck", []);
    expect(toEmail.text).toBe("");
    expect(toEmail.attachments).toEqual([]);

    // Leave Email-Whipper blank, switch back to Bub
    const backToBub = store.switchThread("bot-email", "bot-bub", "   ", []);
    expect(backToBub.text).toBe("hello bub");
    expect(backToBub.attachments).toEqual([{ name: "a.png" }]);

    // Switch back to Investor-Buddy
    const backToInvestor = store.switchThread("bot-bub", "bot-investor", "hello bub edited", [{ name: "a.png" }]);
    expect(backToInvestor.text).toBe("review deck");
    expect(backToInvestor.attachments).toEqual([]);

    // Reloading from storage restores persisted text drafts and ignores blank ones
    const reloaded = new DraftStore<{ name: string }>(storage);
    expect(reloaded.get("bot-bub")).toBe("hello bub edited");
    expect(reloaded.get("bot-investor")).toBe("review deck");
    expect(reloaded.get("bot-email")).toBe("");
  });

  test("a draft too long for the store is there again after another thread; what the store had of it is gone", () => {
    const storage = memoryStorage(), store = new DraftStore(storage), long = "line of a log\n".repeat(10_000);
    store.set("t1", "short");
    store.set("t2", "other");
    store.set("t1", long);
    expect(store.switchThread("t1", "t2", long).text).toBe("other");
    expect(store.switchThread("t2", "t1", "other").text).toBe(long);
    expect(JSON.parse(storage.data["bp.drafts"])).toEqual({ t2: "other" });
    store.set("t1", "short again");
    expect(new DraftStore(storage).get("t1")).toBe("short again");
    store.set("t1", long);
    store.clear("t1");
    expect([store.get("t1"), new DraftStore(storage).get("t1")]).toEqual(["", ""]);
  });

  test("without room for all, the oldest give way, the page knows it, and they are stored once there is room", () => {
    const storage = memoryStorage(), store = new DraftStore(storage), page = "x".repeat(60 * 1024);
    for (const id of ["z1", "z2", "z3", "z4"]) store.set(id, page);
    expect(store.onlyHere()).toBe(false);
    store.set("z1", page + "!"); // typed again: now z2 is the oldest
    store.set("z5", page);
    const kept = () => ["z1", "z2", "z3", "z4", "z5"].filter((id) => new DraftStore(storage).get(id));
    expect([kept(), store.onlyHere(), store.get("z2")]).toEqual([["z1", "z3", "z4", "z5"], true, page]);
    store.set("z4", "short"); // another write does not forget it
    expect([kept(), store.onlyHere()]).toEqual([["z1", "z2", "z3", "z4", "z5"], false]);
  });

  test("a draft too long for the store is in this page only, until it is sent", () => {
    const store = new DraftStore(memoryStorage());
    store.set("t1", "a line\n".repeat(20_000));
    store.set("t2", "short");
    expect(store.onlyHere()).toBe(true);
    store.clear("t1");
    expect(store.onlyHere()).toBe(false);
  });

  test("clear removes draft and attachments on send or delete", () => {
    const storage = memoryStorage();
    const store = new DraftStore<{ name: string }>(storage);

    store.set("bot-bub", "unsent message");
    store.setAttachments("bot-bub", [{ name: "shot.png" }]);
    store.clear("bot-bub");

    expect(store.get("bot-bub")).toBe("");
    expect(store.getAttachments("bot-bub")).toEqual([]);

    const reloaded = new DraftStore<{ name: string }>(storage);
    expect(reloaded.get("bot-bub")).toBe("");
  });

  test("a tab follows the text another tab writes, while its own is the same", () => {
    let raw: string | null = null;
    const heard: Array<(e: { key: string; oldValue: string | null; newValue: string | null }) => void> = [];
    const storage = { getItem: () => raw, setItem: (key: string, v: string) => { const e = { key, oldValue: raw, newValue: v }; raw = v; for (const f of heard) f(e); } };
    const one = new DraftStore(storage), two = new DraftStore(storage), told: string[][] = [];
    let busy = "";
    heard.push((e) => { told.push(two.follow(e, busy)); });
    one.set("a", "aaa");
    one.set("a", "aaa bbb");
    expect(two.get("a")).toBe("aaa bbb");
    one.clear("a"); // sent there
    expect(two.get("a")).toBe("");
    expect(told).toEqual([["a"], ["a"], ["a"]]);
    // not a thread that is being written in a word at a time here, or that has a picture
    busy = "a";
    one.set("a", "x");
    expect(two.get("a")).toBe("");
    busy = "";
    one.set("a", "xy"); // no longer the same text as there
    expect(two.get("a")).toBe("");
    two.setAttachments("b", [{ name: "a.png" }]);
    one.set("b", "words");
    expect(two.get("b")).toBe("");
    // pushed out by a full store, not sent
    one.set("old", "o".repeat(60 * 1024));
    for (let i = 0; i < 5; i++) one.set(`t${i}`, String(i).repeat(60 * 1024));
    expect(JSON.parse(raw!).old).toBeUndefined();
    expect(two.get("old").length).toBe(60 * 1024);
    expect(two.follow({ key: "bp.other", oldValue: null, newValue: "{}" }, "")).toEqual([]);
  });

  test("two tabs on one storage preserve each other's thread drafts, last-typed wins for same thread, and MAX_BYTES holds", () => {
    const storage = memoryStorage();
    const tab1 = new DraftStore(storage);
    const tab2 = new DraftStore(storage);

    // Tab 1 types in thread-A; Tab 2 (opened earlier) types in thread-B and clears thread-C
    tab1.set("thread-A", "draft from tab 1");
    tab2.set("thread-B", "draft from tab 2");
    tab2.set("thread-C", "temp");
    tab2.clear("thread-C");

    const reloaded = new DraftStore(storage);
    expect(reloaded.get("thread-A")).toBe("draft from tab 1");
    expect(reloaded.get("thread-B")).toBe("draft from tab 2");
    expect(reloaded.get("thread-C")).toBe("");

    // Same thread in two tabs: last one typed wins
    tab1.set("thread-shared", "first version");
    tab2.set("thread-shared", "second version");
    expect(new DraftStore(storage).get("thread-shared")).toBe("second version");

    // Size cap (MAX_BYTES = 256 KB) still enforced across merged drafts
    const bigStore = memoryStorage();
    const bigTab1 = new DraftStore(bigStore);
    const bigTab2 = new DraftStore(bigStore);
    const chunk = "x".repeat(60 * 1024);
    for (let i = 0; i < 3; i++) bigTab1.set(`t1-${i}`, chunk);
    for (let i = 0; i < 3; i++) bigTab2.set(`t2-${i}`, chunk);
    const raw = bigStore.getItem("bp.drafts") ?? "";
    expect(raw.length).toBeLessThanOrEqual(256 * 1024 + 512);

    // Missing or corrupt storage: next write re-persists all in-memory drafts instead of keeping only the touched one
    delete storage.data["bp.drafts"];
    tab1.set("thread-D", "after clear");
    const afterClear = new DraftStore(storage);
    expect(afterClear.get("thread-A")).toBe("draft from tab 1");
    expect(afterClear.get("thread-D")).toBe("after clear");

    // Full storage (setItem throws): unpersisted draft is written on the next successful save
    let failWrites = true;
    const quotaData: Record<string, string> = {};
    const quotaStorage: DraftStorage = {
      getItem: (k) => (Object.prototype.hasOwnProperty.call(quotaData, k) ? quotaData[k] : null),
      setItem: (k, v) => { if (failWrites) throw new Error("QuotaExceededError"); quotaData[k] = v; },
    };
    const qTab = new DraftStore(quotaStorage);
    qTab.set("q-1", "saved while full");
    failWrites = false;
    qTab.set("q-2", "saved after space freed");
    const afterFree = new DraftStore(quotaStorage);
    expect(afterFree.get("q-1")).toBe("saved while full");
    expect(afterFree.get("q-2")).toBe("saved after space freed");
  });
});
