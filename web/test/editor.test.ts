import { expect, test } from "bun:test";
import { editorUri } from "../src/editor";

test("local editor paths encode filename punctuation separately from coordinates", () => {
  const file = { path: "/scope/µ s?#:5.rs", line: 43, col: 7, folder: false };
  expect(editorUri("vscode", file)).toBe("vscode://file/scope/%C2%B5%20s%3F%23%3A5.rs:43:7");
  expect(editorUri("cursor", { ...file, path: "C:\\ADC test", folder: true })).toBe("cursor://file/C:/ADC%20test");
  expect(() => editorUri("javascript", file)).toThrow();
  expect(() => editorUri("zed", { ...file, line: -1 })).toThrow();
});
