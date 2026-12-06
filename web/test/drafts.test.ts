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
});
