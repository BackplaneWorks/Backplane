import { expect, test } from "bun:test";
import { cutOutline } from "../src/outline";

const rows = (n: number) => Array.from({ length: n }, (_, i) => `  - paragraph [ref=e${i + 10}]: Row ${i} of some length`);
const long = ["- main [ref=e2]:", ...rows(3000), "  - link \"Next page\" [ref=e9001] [cursor=pointer]:", "    - /url: /next", "  - button \"Send\" [ref=e9002]", "  - textbox \"Name\" [ref=e9003]"].join("\n");

test("an outline that fits goes out as it is", () => {
  expect(cutOutline("- button \"Go\" [ref=e1]")).toEqual({ outline: "- button \"Go\" [ref=e1]" });
});

test("a long one is cut at a line, says where and how to go on, and keeps the controls further down, links last", () => {
  const r = cutOutline(long);
  expect(r.outline.length + r.outlineControls!.length).toBeLessThanOrEqual(60_000);
  const end = r.outline.split("\n").length;
  expect(long.startsWith(r.outline + "\n")).toBe(true);
  expect(r.outlineCut).toStartWith(`outline cut at line ${end} of 3005: for the rest call the snapshot again with outlineFrom ${end + 1}.`);
  expect(r.outlineControls!.split("\n")).toEqual(["- button \"Send\" [ref=e9002]", "- textbox \"Name\" [ref=e9003]", "- link \"Next page\" [ref=e9001] [cursor=pointer]"]);
});

test("the parts asked for one after the other are the whole outline", () => {
  const parts: string[] = [];
  for (let from = 1; from; ) {
    const r = cutOutline(long, from);
    parts.push(r.outline);
    from = Number(/outlineFrom (\d+)/.exec(r.outlineCut ?? "")?.[1] ?? 0);
  }
  expect(parts.length).toBeGreaterThan(2);
  expect(parts.join("\n")).toBe(long);
});

test("a start past the end, and a single endless line, still answer", () => {
  expect(cutOutline("a\nb", 9)).toEqual({ outline: "", outlineCut: "outline lines 2 to 2 of 2, the last part" });
  const r = cutOutline("x".repeat(200_000) + "\n- button \"Go\" [ref=e5]");
  expect(r.outline.length).toBe(40_000);
  expect(r.outlineControls).toBe("- button \"Go\" [ref=e5]");
});
