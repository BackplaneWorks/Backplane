import { describe, expect, test } from "bun:test";
import { applyTriggerChoice, findTriggerAtCaret } from "../src/composer-triggers";

describe("composer triggers", () => {
  test("machine words accept a hostname, preserve project/model and leave paths and IDs alone", () => {
    const draft = "~mac.lo %project &claude/opus";
    expect(findTriggerAtCaret(draft, 7)?.query).toBe("mac.lo");
    expect(applyTriggerChoice(draft, 7, "~studio")).toEqual({ text: "~studio %project &claude/opus", caret: 8 });
    for (const text of ["~/src", "~user/src", "link~id", "~~strike~~"]) {
      expect(findTriggerAtCaret(text, text.length)).toBeNull();
    }
  });

  test("recognizes all sigils including bare sigils and multiple triggers in one draft", () => {
    for (const sigil of ["@", ">", "%", "#", "&", "~", "$"]) {
      expect(findTriggerAtCaret(sigil, sigil.length)).toEqual({
        sigil,
        query: "",
        start: 0,
        end: 1,
      });
    }

    const draft = "@bub %rocket-lab $pcb-review >fix-perf #lab &claude/op ~desk";
    expect(findTriggerAtCaret(draft, draft.length)).toEqual({
      sigil: "~",
      query: "desk",
      start: draft.lastIndexOf("~"),
      end: draft.length,
    });
    expect(findTriggerAtCaret("@bub %ro", 8)).toEqual({
      sigil: "%",
      query: "ro",
      start: 5,
      end: 8,
    });
    expect(findTriggerAtCaret("@bub %rocket-lab $ki", 20)).toEqual({
      sigil: "$",
      query: "ki",
      start: 17,
      end: 20,
    });
    expect(findTriggerAtCaret("@bub &claude/opus[1m]", 21)).toEqual({
      sigil: "&",
      query: "claude/opus[1m]",
      start: 5,
      end: 21,
    });
  });

  test("triggers after opening/list punctuation without triggering mid-word", () => {
    expect(findTriggerAtCaret("(@bub", 5)).toEqual({ sigil: "@", query: "bub", start: 1, end: 5 });
    expect(findTriggerAtCaret("@bub,%ro", 8)).toEqual({ sigil: "%", query: "ro", start: 5, end: 8 });
    expect(findTriggerAtCaret("$a,$b", 5)).toEqual({ sigil: "$", query: "b", start: 3, end: 5 });
    expect(findTriggerAtCaret("user@example.com", 16)).toBeNull();
    expect(findTriggerAtCaret("100%off", 7)).toBeNull();
    expect(findTriggerAtCaret("foo$bar", 7)).toBeNull();
  });

  test("completes 2nd and 3rd triggers mid-draft and at end cleanly", () => {
    const s1 = applyTriggerChoice("@b", 2, "@bub");
    expect(s1).toEqual({ text: "@bub ", caret: 5 });

    const d2 = `${s1.text}%ro`;
    const s2 = applyTriggerChoice(d2, d2.length, "%rocket-lab");
    expect(s2).toEqual({ text: "@bub %rocket-lab ", caret: 17 });

    const d3 = `${s2.text}$ki`;
    const s3 = applyTriggerChoice(d3, d3.length, "$kicad-pcb");
    expect(s3).toEqual({ text: "@bub %rocket-lab $kicad-pcb ", caret: 28 });

    const mid = applyTriggerChoice("ask @bu and %ro about >fi", 7, "@bub");
    expect(mid).toEqual({ text: "ask @bub and %ro about >fi", caret: 9 });

    const midWord = applyTriggerChoice("@bo|b and", 3, "@bob");
    expect(midWord).toEqual({ text: "@bob and", caret: 5 });
  });
});


test("each bare sigil reopens after a pick, prose, or a newline at the UTF-16 caret", () => {
  const picked = applyTriggerChoice("$", 1, "$first");
  for (const prefix of [picked.text, "%proj ", "@bot ", "🧭 later ", "🧭 later\n"]) {
    for (const sigil of "$%@>#&~") {
      const caret = prefix.length + 1;
      expect(findTriggerAtCaret(prefix + sigil + " tail", caret)).toEqual({
        sigil, query: "", start: prefix.length, end: caret,
      });
    }
  }
});
