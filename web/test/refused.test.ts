import { expect, test } from "bun:test";
import { needAfter } from "../src/swarm-need";
import { buildPaletteItems, type PaletteState } from "../src/palette-model";

test("the palette offers no word the hub marks as refused to a browser", () => {
  const thread = { id: "t1", title: "One", project: "p1" } as unknown as PaletteState["threads"][number];
  const state = {
    selectedThreadId: "t1", threads: [thread], projects: [], bots: [], railItems: [],
    commands: [{ word: "/settle", label: "Settle", desc: "" }, { word: "/secret", label: "Send", desc: "", refused: true }],
  } as unknown as PaletteState;
  const words = buildPaletteItems(state).filter((i) => i.kind === "command").map((i) => (i.action as { word: string }).word);
  expect(words).toEqual(["/settle"]);
});

test("a swarm member's sign-in leads to its account", () => {
  expect(needAfter({ open: "account:a1" })).toEqual({ kind: "account", id: "a1" });
});
