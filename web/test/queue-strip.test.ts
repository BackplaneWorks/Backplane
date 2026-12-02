import { describe, expect, test } from "bun:test";
import { draftWithEdit, parseQueue, queueActParams, queueEditText } from "../src/queue-strip";

const b = (label: string, action: string, value: string) => ({ label, action, value });
const hub = {
  rows: [
    { msg: "m7", tag: "Queued", text: "Also check J3", buttons: [b("Steer", "q-steer", "m7"), b("Edit", "q-edit", "m7\u001fAlso check J3\nand J4"), b("Remove", "q-remove", "m7")] },
    { msg: "m8", tag: "Queued", text: "Then export the Gerbers", buttons: [b("Steer", "q-steer", "m8"), b("Edit", "q-edit", "m8\u001fThen export the Gerbers"), b("Up", "q-up", "m8\u001f0"), b("Remove", "q-remove", "m8")] },
    { msg: "handoff:1", tag: "Context", text: "Notes from the last thread (goes with the next message)", buttons: [b("Remove", "q-remove", "handoff:1")] },
  ],
  more: "2 more",
};

describe("the queue strip (hub feature `queue`, session/composer.rs queue_json)", () => {
  test("the hub's rows and their buttons, in its order", () => {
    const q = parseQueue(hub)!;
    expect(q.rows.map((r) => [r.tag, r.text])).toEqual([["Queued", "Also check J3"], ["Queued", "Then export the Gerbers"], ["Context", "Notes from the last thread (goes with the next message)"]]);
    expect(q.rows[1].buttons.map((x) => x.label)).toEqual(["Steer", "Edit", "Up", "Remove"]);
    expect(q.more).toBe("2 more");
  });

  test("nothing waiting: no strip", () => {
    expect(parseQueue({ rows: [], more: "" })).toBeNull();
    expect(parseQueue(null)).toBeNull();
    expect(parseQueue(undefined)).toBeNull();
    expect(parseQueue({ more: "x" })).toBeNull();
  });

  test("a button with no label or action is not drawn", () => {
    const q = parseQueue({ rows: [{ msg: "m1", tag: "Held", text: "x", buttons: [b("", "q-steer", "m1"), b("Send", "", "m1"), b("Resume", "q-resume", ""), "junk"] }] })!;
    expect(q.rows[0].buttons).toEqual([b("Resume", "q-resume", "")]);
  });

  test("a press sends the row's own action and value", () => {
    const q = parseQueue(hub)!;
    expect(queueActParams("t1", q.rows[1].buttons[2])).toEqual({ thread: "t1", action: "q-up", value: "m8\u001f0" });
    expect(queueActParams("t1", q.rows[0].buttons[0])).toEqual({ thread: "t1", action: "q-steer", value: "m7" });
  });

  test("Edit gives the message's text back for the composer; no other button does", () => {
    const q = parseQueue(hub)!;
    expect(queueEditText(q.rows[0].buttons[1], { text: "Also check J3\nand J4" })).toBe("Also check J3\nand J4");
    expect(queueEditText(q.rows[0].buttons[0], { text: "x" })).toBe("");
    expect(queueEditText(q.rows[0].buttons[1], {})).toBe("");
    expect(queueEditText(b("Edit", "o-edit", "o1"), { text: "unsent" })).toBe("unsent");
  });

  test("an edited message goes after what was being typed, as on the desktop", () => {
    expect(draftWithEdit("", "Also check J3")).toBe("Also check J3");
    expect(draftWithEdit("  ", "Also check J3")).toBe("Also check J3");
    expect(draftWithEdit("and the mounting holes", "Also check J3")).toBe("and the mounting holes\n\nAlso check J3");
  });
});
