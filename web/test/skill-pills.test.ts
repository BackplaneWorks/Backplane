import { describe, expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import {
  backspaceRange,
  deleteRange,
  nextLive,
  pillRanges,
  pillTokens,
  machineScope,
  refTokens,
  skillTokens,
  snapCaret,
  snapNearest,
  snapSelection,
  stepOver,
  type PillRange,
} from "../src/skill-pills";

const cases = JSON.parse(readFileSync(join(import.meta.dir, "../../test/fixtures/skill_pills.json"), "utf8"));

describe("skill pills (test/fixtures/skill_pills.json)", () => {
  test("project and thread cache scope follows machine tags, even after the project", () => {
    const scope = (text: string) => machineScope(pillTokens(text));
    expect(scope("%boards")).toBe("");
    expect(scope("use %boards on ~west &model")).toBe("%boards ~west");
    expect(scope("~west >fix ~local %boards")).toBe("~west >fix ~local %boards");
  });
  test("the $name words of a text", () => {
    for (const c of cases.tokens) {
      expect({ text: c.text, got: skillTokens(c.text).map((t) => [t.start, t.end, t.word]) }).toEqual({ text: c.text, got: c.want });
    }
  });
  test("the words of the other sigils, and all of them together", () => {
    for (const c of cases.words) {
      expect({ text: c.text, got: refTokens(c.text).map((t) => [t.start, t.end, t.word]) }).toEqual({ text: c.text, got: c.want });
    }
    for (const c of cases.all) {
      expect({ text: c.text, got: pillTokens(c.text).map((t) => [t.start, t.end, t.word]) }).toEqual({ text: c.text, got: c.want });
    }
    for (const c of cases.tokens) {
      // a text with `$` words only: the same words
      if (!/[@>%#&~]/.test(c.text)) expect(pillTokens(c.text).map((t) => [t.start, t.end, t.word])).toEqual(c.want);
    }
  });
  test("the word being typed stays text", () => {
    for (const c of cases.live) {
      expect({ why: c.why, got: nextLive(c.prev, c.old, c.new, c.caret) }).toEqual({ why: c.why, got: c.want });
    }
  });
  test("which words are pills", () => {
    for (const c of cases.pills) {
      const known = new Set<string>(c.known);
      expect({ text: c.text, got: pillRanges(c.text, (w) => known.has(w), c.live) }).toEqual({ text: c.text, got: c.want });
    }
  });
  test("the caret and the selection treat a pill as one thing", () => {
    for (const c of cases.nearest) expect({ c, got: snapNearest(c.pills as PillRange[], c.at) }).toEqual({ c, got: c.want });
    for (const c of cases.caret) expect({ c, got: snapCaret(c.pills as PillRange[], c.prev, c.next) }).toEqual({ c, got: c.want });
    for (const c of cases.selection) expect({ c, got: snapSelection(c.pills as PillRange[], c.start, c.end) }).toEqual({ c, got: c.want });
    for (const c of cases.backspace) expect({ c, got: backspaceRange(c.pills as PillRange[], c.caret) }).toEqual({ c, got: c.want });
    for (const c of cases.delete) expect({ c, got: deleteRange(c.pills as PillRange[], c.caret) }).toEqual({ c, got: c.want });
    for (const c of cases.step) expect({ c, got: stepOver(c.pills as PillRange[], c.caret, c.dir) }).toEqual({ c, got: c.want });
  });
  test("offsets are UTF-16 units past text that is not ASCII", () => {
    expect(skillTokens("日本語 $pdf と").map((t) => [t.start, t.end, t.word])).toEqual([[4, 8, "$pdf"]]);
  });
});
