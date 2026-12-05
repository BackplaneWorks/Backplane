import { describe, expect, test } from "bun:test";
import { splitUserRefs, type MessageRef } from "../src/user-refs";

describe("splitUserRefs", () => {
  const ok: MessageRef = { word: "$review", kind: "skill", id: "", label: "pk:review", name: "pk:review", state: "ok", desc: "Reviews a board." };
  const gone: MessageRef = { word: "$skill-creator", kind: "skill", id: "", label: "skill-creator", name: "skill-creator", state: "missing", note: "no such skill here" };
  const model: MessageRef = { word: "&claude/opus[1m]", kind: "model", id: "", label: "Opus (1M)" };
  const bot: MessageRef = { word: "@bible-bot", kind: "bot", id: "b1", label: "Bible Bot", desc: "Reads the good book." };
  const thread: MessageRef = { word: ">fix-perf-lag", kind: "thread", id: "t1", label: "Fix perf lag", desc: "Rocket Lab" };
  const project: MessageRef = { word: "%rocket-lab", kind: "project", id: "p1", label: "Rocket Lab" };
  const room: MessageRef = { word: "#lab", kind: "room", id: "r1", label: "Lab" };
  const all = [ok, gone, model, bot, thread, project, room];

  test("puts a pill in the place of each reference word, of every sigil, and keeps every character", () => {
    const text =
      "Ask @bible-bot about >fix-perf-lag in (%rocket-lab), post to #lab with [&claude/opus[1m]]. Do we have a $skill-creator skill? Run $review; not $review/x, a@bible-bot or @ghost";
    const segs = splitUserRefs(text, all);
    expect(segs.map((s) => (s.kind === "text" ? s.text : s.word)).join("")).toBe(text);
    expect(segs.filter((s) => s.kind === "pill").map((s) => (s.kind === "pill" ? [s.word, s.ref.kind] : []))).toEqual([
      ["@bible-bot", "bot"],
      [">fix-perf-lag", "thread"],
      ["%rocket-lab", "project"],
      ["#lab", "room"],
      ["&claude/opus[1m]", "model"],
      ["$skill-creator", "skill"],
      ["$review", "skill"],
    ]);
  });

  test("every occurrence of a word is a pill", () => {
    const segs = splitUserRefs("@bible-bot, then @bible-bot again.", [bot]);
    expect(segs.filter((s) => s.kind === "pill").length).toBe(2);
  });

  test("a word the hub gave no ref for stays text", () => {
    expect(splitUserRefs("cost $5 at $HOME with $review and @ghost", [])).toEqual([{ kind: "text", text: "cost $5 at $HOME with $review and @ghost" }]);
    expect(splitUserRefs("hello &provider/model", [{ word: "@x", kind: "odd", label: "X" }])).toEqual([{ kind: "text", text: "hello &provider/model" }]);
    expect(splitUserRefs("", all)).toEqual([]);
  });
});
