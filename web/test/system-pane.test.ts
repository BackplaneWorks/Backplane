import { expect, mock, test } from "bun:test";
mock.module("virtual:i18n", () => ({ CATALOGS: { en: {} } }));
const { blockHeight, boardState, linkEnds, linkPath, systemTroubles } = await import("../src/viewers/system-pane");

test("a board that is missing or outside the folder is named so and does not open", () => {
  const b = { title: "Main", path: "m/m.kicad_pcb", rel: "m/m.kicad_pcb" };
  expect(boardState(b)).toEqual({ text: "", opens: true });
  expect(boardState({ ...b, rel: "", missing: true })).toEqual({ text: "Missing", opens: false });
  expect(boardState({ ...b, rel: "", outside: true }).opens).toBe(false);
});

test("a file that cannot be read says why, and a missing assembly its path", () => {
  const s = { title: "x", sch: "x.kicad_mbsch", asm: "a/x.kicad_mbasm", asm_missing: true, unread: [{ file: "x.kicad_mbsch", why: "cut" }] };
  const [read, asm] = systemTroubles(s);
  expect(read).toContain("x.kicad_mbsch");
  expect(read).toContain("not complete");
  expect(asm).toContain("a/x.kicad_mbasm");
});

test("connectors and connections lie where the editor draws them", () => {
  // multiboard_view/layout.rs: rows start 22 mm below the block's top, 15 mm apart; a connection leaves towards the other board
  const block = (id: string, at: [number, number], size: [number, number], refs: string[]) => ({ id, title: id, at, size, entries: refs.map((ref) => ({ ref, value: "", pins: 0 })) });
  const link = (to: string, ref = "J1") => ({ id: "C", label: "", kind: "direct", from: ["carrier", "J1"] as [string, string], to: [to, ref] as [string, string], pins: [] });
  const s = { title: "", sch: "", asm: "", blocks: [block("carrier", [15, 20], [60, 40], ["J1"]), block("daughter", [110, 20], [50, 35], ["J0", "J1"]), block("below", [20, 80], [60, 40], ["J1"])],
    links: [link("daughter"), link("below"), link("gone"), link("daughter", "J9"), link("daughter", "J0")] };
  expect(linkPath(s, 0)).toEqual([[75, 42], [89.3, 42], [89.3, 57], [110, 57]]);
  expect(linkPath(s, 4)![1][0], "two connections between the same boards keep apart").toBe(92.5);
  expect(linkEnds(s, s.links[1])).toEqual({ from: { block: 0, entry: 0, right: true }, to: { block: 2, entry: 0, right: true }, column: true });
  expect(linkPath(s, 1)![1][0]).toBeGreaterThan(80);
  expect([linkPath(s, 2), linkPath(s, 3)]).toEqual([null, null]);
  expect([blockHeight(s.blocks[0]), blockHeight(s.blocks[1])]).toEqual([40, 54]);
});

test("a column of connectors keeps its last wire in the drawing and resolves each connection once", async () => {
  const { drawSystem } = await import("../src/viewers/system-pane");
  const prior = Object.getOwnPropertyDescriptor(globalThis, "document");
  const xs: number[] = [];
  Object.defineProperty(globalThis, "document", { configurable: true, value: {
    createElementNS: () => ({
      attrs: {} as Record<string, string>,
      setAttribute(k: string, v: string) {
        if (k === "points") xs.push(Number(v.split(" ")[1].split(",")[0]));
        this.attrs[k] = v;
      },
      getAttribute(k: string) { return this.attrs[k]; },
      append() {},
    }),
  } });
  try {
    for (const count of [2, 15, 200]) {
      const entries = Array.from({ length: count }, (_, i) => ({ ref: "J" + i, value: "", pins: 1 }));
      const blocks = ["a", "b"].map((id, i) => ({ id, title: id, at: [0, i * (30 + 15 * count)] as [number, number], size: [60, 40] as [number, number], entries }));
      let reads = 0;
      const links = entries.map(({ ref }) => ({ id: ref, label: ref, kind: "direct", get from(): [string, string] { reads++; return ["a", ref]; }, to: ["b", ref] as [string, string], pins: [] }));
      const svg = drawSystem({ title: "", sch: "", asm: "", links, blocks })!;
      const [x, , width] = svg.getAttribute("viewBox")!.split(" ").map(Number);
      if (count === 2) expect(x + width).toBe(114);
      expect(xs.at(-1)!).toBeLessThan(x + width);
      expect(reads).toBe(count);
    }
  } finally {
    if (prior) Object.defineProperty(globalThis, "document", prior);
    else Reflect.deleteProperty(globalThis, "document");
  }
});
