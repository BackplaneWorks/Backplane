import { describe, expect, test } from "bun:test";
import { DeleteAsk, entryDeletable, withoutEntry } from "../src/message-delete";

describe("delete message (hub feature `delete`, GPUI screens/msgdel.rs parity)", () => {
  test("only logged messages of the person or an agent offer Delete", () => {
    expect(entryDeletable({ id: "m1", kind: "user" })).toBe(true);
    expect(entryDeletable({ id: "a1", kind: "assistant" })).toBe(true);
    expect(entryDeletable({ id: "live:t1", kind: "assistant", live: true })).toBe(false);
    expect(entryDeletable({ id: "live:t1", kind: "assistant" })).toBe(false);
    expect(entryDeletable({ id: "local-7", kind: "user" })).toBe(false);
    expect(entryDeletable({ id: "m2", kind: "user", queued: true })).toBe(false);
    expect(entryDeletable({ id: "", kind: "user" })).toBe(false);
    for (const kind of ["tool", "step", "note", "ask", "handoff", "term"]) expect(entryDeletable({ id: "x1", kind })).toBe(false);
  });

  test("one press asks, one at a time; Cancel or the answer closes it", () => {
    const ask = new DeleteAsk();
    expect(ask.slot("m1")).toBe("trash");
    expect(ask.slot("")).toBe("trash");
    ask.press("m1");
    expect([ask.slot("m1"), ask.slot("m2")]).toEqual(["confirm", "trash"]);
    ask.press("m2");
    expect([ask.slot("m1"), ask.slot("m2")]).toEqual(["trash", "confirm"]);
    ask.clear();
    expect(ask.slot("m2")).toBe("trash");
    expect(ask.asking).toBe("");
  });

  test("the hub's entry.removed drops that entry and nothing else", () => {
    const es = [{ id: "m1" }, { id: "a1" }, { id: "m2" }];
    expect(withoutEntry(es, "a1")).toEqual([{ id: "m1" }, { id: "m2" }]);
    expect(withoutEntry(es, "zz")).toBe(es);
    expect(withoutEntry([{ id: "m1" }], "m1")).toEqual([]);
  });
});
