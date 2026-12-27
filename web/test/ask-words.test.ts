import { expect, test } from "bun:test";
import { AskWords } from "../src/ask-words";
import { DraftStore } from "../src/drafts";

function rig() {
  const data: Record<string, string> = {};
  const storage = { getItem: (k: string) => data[k] ?? null, setItem: (k: string, v: string) => { data[k] = v; } };
  return () => { const store = new DraftStore(storage); return { store, words: new AskWords(store) }; };
}
const shut = (answered: string) => ({ id: "q", state: "answered", answered });

test("words stay over a reload, per thread and question, and go when the hub has them", async () => {
  const open = rig();
  open().words.set("t", "q", "the 3V3 rail");
  const { store, words } = open();
  expect([words.get("t", "q"), words.get("t", "q2"), words.get("t2", "q"), store.get("t")]).toEqual(["the 3V3 rail", "", "", ""]);
  await expect(words.press("t", "q", () => Promise.reject(new Error("no line")))).rejects.toThrow("no line");
  expect(words.get("t", "q")).toBe("the 3V3 rail");
  let sent = 0;
  let done = (): void => {};
  const first = words.press("t", "q", () => { sent += 1; return new Promise<void>((r) => { done = r; }); });
  await words.press("t", "q", async () => { sent += 1; });
  expect([sent, words.closed("t", shut(""), "")]).toEqual([1, ""]); // the question's new state can come before the reply
  done();
  await first;
  expect(open().words.get("t", "q")).toBe("");
});

test("a question closed without them gives them back once, and only to an empty field", () => {
  const { words } = rig()();
  words.set("t", "q", "half a thought");
  expect(words.closed("t", { id: "q", state: "open" }, "")).toBe("");
  expect(words.closed("t", shut(""), "a message")).toBe("");
  expect(words.closed("t", shut("another answer"), " ")).toBe("half a thought");
  expect(words.closed("t", shut(""), "")).toBe("");
});

test("the hub had them although its reply never came", () => {
  for (const answered of ["3V3", "revise:3V3", "USB-C, 3V3"]) {
    const { words } = rig()();
    words.set("t", "q", " 3V3 ");
    expect([words.closed("t", shut(answered), ""), words.get("t", "q")]).toEqual(["", ""]);
  }
});

test("a closed answer waits through reloads until its own thread opens with an empty field", () => {
  const reload = rig();
  const { store, words } = reload();
  store.set("t", "my message");
  words.set("t", "q", "words of full");
  words.set("t", "open", "still typing");
  expect(words.closed("t", shut(""), store.get("t"))).toBe("");
  expect(reload().words.recover("t")).toBe("");
  expect(reload().store.get("t")).toBe("my message");
  reload().store.clear("t");
  expect(reload().words.recover("other")).toBe("");
  expect(reload().words.recover("t")).toBe("words of full");
  expect(reload().store.get("t")).toBe("words of full");
  reload().store.clear("t");
  expect(reload().words.recover("t")).toBe("");
  expect(reload().words.get("t", "open")).toBe("still typing");
});
