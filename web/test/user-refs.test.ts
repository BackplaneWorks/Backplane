import { describe, expect, test } from "bun:test";
import { splitUserModelRefs, splitUserRefs, type MessageRef } from "../src/user-refs";

describe("splitUserModelRefs", () => {
  const models: MessageRef[] = [
    { word: "&antigravity/gemini-4-neon", kind: "model", id: "", label: "Gemini 4 Neon" },
    { word: "&claude/claude-fable-5-2[1m]", kind: "model", id: "", label: "Fable 5.2 (1M)" },
    { word: "&claude/opus", kind: "model", id: "", label: "Opus" },
    { word: "&claude/opus[1m]", kind: "model", id: "", label: "Opus (1M)" },
  ];

  test("returns plain text when no model refs exist", () => {
    expect(splitUserModelRefs("hello &provider/model", [])).toEqual([
      { kind: "text", text: "hello &provider/model" },
    ]);
    expect(splitUserModelRefs("ping @bot", [{ word: "@bot", kind: "bot", label: "Bot" }])).toEqual([
      { kind: "text", text: "ping @bot" },
    ]);
  });

  test("embeds single, multiple, repeated, and [1m] model refs inline", () => {
    const input =
      "swarm with &antigravity/gemini-4-neon and &claude/claude-fable-5-2[1m], then &antigravity/gemini-4-neon.";
    expect(splitUserModelRefs(input, models)).toEqual([
      { kind: "text", text: "swarm with " },
      { kind: "model", word: "&antigravity/gemini-4-neon", label: "Gemini 4 Neon" },
      { kind: "text", text: " and " },
      { kind: "model", word: "&claude/claude-fable-5-2[1m]", label: "Fable 5.2 (1M)" },
      { kind: "text", text: ", then " },
      { kind: "model", word: "&antigravity/gemini-4-neon", label: "Gemini 4 Neon" },
      { kind: "text", text: "." },
    ]);
  });

  test("respects word boundaries and prefers longer [1m] suffix over bare prefix", () => {
    const input = "(&claude/opus[1m]) [&claude/opus] foo&claude/opus https://x.io?a=1&claude/opus &provider/model";
    expect(splitUserModelRefs(input, models)).toEqual([
      { kind: "text", text: "(" },
      { kind: "model", word: "&claude/opus[1m]", label: "Opus (1M)" },
      { kind: "text", text: ") [" },
      { kind: "model", word: "&claude/opus", label: "Opus" },
      { kind: "text", text: "] foo&claude/opus https://x.io?a=1&claude/opus &provider/model" },
    ]);
  });

  test("preserves multiline text verbatim around chips", () => {
    const input = "line 1 &antigravity/gemini-4-neon\n\nline 2";
    const segs = splitUserModelRefs(input, models);
    expect(segs.map((s) => (s.kind === "text" ? s.text : s.word)).join("")).toBe(input);
    expect(segs.filter((s) => s.kind === "model")).toHaveLength(1);
  });

  test("splits model ref before trailing colon while keeping colon tags non-chips", () => {
    expect(splitUserModelRefs("Use &claude/opus: it's fast", models)).toEqual([
      { kind: "text", text: "Use " },
      { kind: "model", word: "&claude/opus", label: "Opus" },
      { kind: "text", text: ": it's fast" },
    ]);
    const tagModels: MessageRef[] = [{ word: "&opencode/llama3", kind: "model", id: "", label: "Llama 3" }];
    expect(splitUserModelRefs("try &opencode/llama3:8b", tagModels)).toEqual([
      { kind: "text", text: "try &opencode/llama3:8b" },
    ]);
  });
});

describe("splitUserRefs", () => {
  const ok: MessageRef = { word: "$review", kind: "skill", id: "", label: "pk:review", name: "pk:review", state: "ok", desc: "Reviews a board." };
  const gone: MessageRef = { word: "$skill-creator", kind: "skill", id: "", label: "skill-creator", name: "skill-creator", state: "missing", note: "no such skill here" };
  const model: MessageRef = { word: "&claude/opus", kind: "model", id: "", label: "Opus" };

  test("puts a pill in the place of each skill word and keeps every character", () => {
    const text = "Do we have a $skill-creator skill? Run $review, then ($review) with &claude/opus; not $review/x or a$review or $review.md";
    const segs = splitUserRefs(text, [ok, gone, model]);
    expect(segs.map((s) => (s.kind === "text" ? s.text : s.word)).join("")).toBe(text);
    expect(segs.filter((s) => s.kind === "skill").map((s) => (s.kind === "skill" ? [s.word, s.ref.state] : []))).toEqual([
      ["$skill-creator", "missing"],
      ["$review", "ok"],
      ["$review", "ok"],
    ]);
    expect(segs.filter((s) => s.kind === "model").length).toBe(1);
  });

  test("a word the hub gave no ref for stays text, and a message without skills is cut as before", () => {
    expect(splitUserRefs("cost $5 at $HOME with $review", [])).toEqual([{ kind: "text", text: "cost $5 at $HOME with $review" }]);
    expect(splitUserRefs("use &claude/opus", [model])).toEqual(splitUserModelRefs("use &claude/opus", [model]));
    expect(splitUserRefs("", [ok])).toEqual([]);
  });
});
