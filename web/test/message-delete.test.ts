import { describe, expect, test } from "bun:test";
import { DeleteAsk, deleteError, deleteParams, entryDeletable, postDeletable, postDeleteParams, withoutEntry } from "../src/message-delete";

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

  test("a room's post: the person's and the bots', never a guard's note or another machine's room", () => {
    expect(postDeletable("r1", { id: "p1", from: "" })).toBe(true);
    expect(postDeletable("r1", { id: "p1", from: "Ada" })).toBe(true);
    expect(postDeletable("r1", { id: "p1", from: "hub" })).toBe(false);
    expect(postDeletable("r1", { id: "p1", from: "", guard: true })).toBe(false);
    expect(postDeletable("L~r1", { id: "p1" })).toBe(false);
    expect(postDeletable("r1", { id: "" })).toBe(false);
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

  test("what is sent, and the sentence of a refusal", () => {
    expect(deleteParams("t1", "m1")).toEqual({ thread: "t1", id: "m1" });
    expect(postDeleteParams("r1", "p1")).toEqual({ room: "r1", id: "p1" });
    expect(deleteError(new Error("This message is part of the turn that is running."), "x")).toBe("This message is part of the turn that is running.");
    expect(deleteError("no", "x")).toBe("no");
    expect(deleteError({ error: "gone" }, "x")).toBe("gone");
    expect(deleteError(null, "Could not delete the message.")).toBe("Could not delete the message.");
  });
});
