import { describe, expect, test } from "bun:test";
import { parseJsonDoc } from "../src/viewers/archive-model";

/** What the engine says of the whole text: the words differ by browser, the place does not. */
const engine = (text: string): string => { try { JSON.parse(text); return ""; } catch (e) { return (e as Error).message; } };

describe("archive-model: a JSON document", () => {
  test("a mistake in a document of several lines is reported where it is, not on line 1", () => {
    for (const text of ['{\n  "a": 1,\n  "b": 2,\n}\n', '[\n  {"x": 1},\n  {"x": 2,}\n]']) {
      expect(parseJsonDoc(text, "board.json")).toEqual({ value: null, lines: false, error: engine(text) });
    }
    const bomBroken = '\ufeff{\n  "a": 1,\n  "b": 2,\n}\n';
    expect(parseJsonDoc(bomBroken, "board.json")).toEqual({ value: null, lines: false, error: engine(bomBroken.slice(1)) });
  });
  test("a byte order mark is no mistake", () => {
    expect(parseJsonDoc('\ufeff{"a":1}', "a.json")).toEqual({ value: { a: 1 }, lines: false, error: "" });
    expect(parseJsonDoc('\ufeff{\r\n  "a": 1\r\n}', "a.json")).toEqual({ value: { a: 1 }, lines: false, error: "" });
    expect(parseJsonDoc('\ufeff{"a":1}\n{"a":2}\n', "a.jsonl")).toEqual({ value: [{ a: 1 }, { a: 2 }], lines: true, error: "" });
    expect(parseJsonDoc('\ufeff\ufeff{"a":1}', "a.json").error).not.toBe("");
  });
  test("JSON Lines are read under any name, and say which line is wrong", () => {
    expect(parseJsonDoc('{"a":1}\n{"a":2}\n', "log.json")).toEqual({ value: [{ a: 1 }, { a: 2 }], lines: true, error: "" });
    expect(parseJsonDoc("1\n2\n", "log.json")).toEqual({ value: [1, 2], lines: true, error: "" });
    expect(parseJsonDoc("\n  \n", "empty.json").error).not.toBe("");
    expect(parseJsonDoc('{"a":1}\n{"a":}\n', "log.json").error).toStartWith("Line 2: ");
    expect(parseJsonDoc('{"a":}\n{"a":1}\n', "log.jsonl").error).toStartWith("Line 1: ");
  });
});
