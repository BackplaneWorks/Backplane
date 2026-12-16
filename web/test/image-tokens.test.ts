import { expect, test } from "bun:test";
import { imageTokens, insertImage, lostImages, discardImages } from "../src/image-tokens";
import { backspaceRange, snapCaret } from "../src/skill-pills";

test("insert in the middle after Unicode and leave the caret after the token", () => {
  const draft = insertImage("📸 compare with", "📸 compare ".length, 1);
  expect(draft).toEqual({ text: "📸 compare [Image 1] with", caret: "📸 compare [Image 1] ".length });
  const { start, end } = imageTokens(draft.text, 1)[0];
  expect(snapCaret([[start, end]], start, start + 1)).toBe(end);
  expect(backspaceRange([[start, end]], end)).toEqual([start, end]);
  expect(insertImage("[Image 1] ", 10, 2).text).toBe("[Image 1] [Image 2] ");
});

test("delete only on last mention, remove all copies via thumbnail, renumber survivors", () => {
  const draft = "Compare [Image 1] with [Image 2] — fix [Image 1]";
  expect(lostImages(draft, "[Image 1] [Image 2]", 2).size).toBe(0);
  expect([...lostImages(draft, "[Image 2]", 2)]).toEqual([1]);
  expect(discardImages(draft, draft.length, 2, new Set([1]))).toEqual({
    text: "Compare with [Image 1] — fix ", caret: "Compare with [Image 1] — fix ".length,
  });
  expect(imageTokens("[Image 01] [Image 0] [Image 3]", 2)).toEqual([]);
});
