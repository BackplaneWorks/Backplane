import { describe, expect, test } from "bun:test";
import { findTriggerAtCaret } from "../src/composer-triggers";

describe("Composer mention triggers for non-Latin & full-width space (r124)", () => {
  test("triggers after Japanese full-width space U+3000", () => {
    const s = "こんにちは\u3000@bot";
    const m = findTriggerAtCaret(s, s.length);
    expect(m).toEqual({ sigil: "@", query: "bot", start: 6, end: s.length });
  });

  test("keeps popup open for accented and non-Latin letters", () => {
    expect(findTriggerAtCaret("@Müller", 7)).toEqual({ sigil: "@", query: "Müller", start: 0, end: 7 });
    expect(findTriggerAtCaret("%電源基板", 5)).toEqual({ sigil: "%", query: "電源基板", start: 0, end: 5 });
    expect(findTriggerAtCaret(">Плата", 6)).toEqual({ sigil: ">", query: "Плата", start: 0, end: 6 });
  });
});
