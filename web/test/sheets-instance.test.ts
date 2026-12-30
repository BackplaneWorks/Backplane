import { expect, test } from "bun:test";
import { activeSheetIndex, ancestorIndices, parseSheetRows, type SheetRow } from "../src/viewers/sheets-model";

const top = "0\t0\tRoot\t/p/root.kicad_sch";
const row = (name: string) => "1\t0\t" + name + "\t/p/shared.kicad_sch";
const leaf = "2\t0\tRegulator\t/p/reg.kicad_sch";

function refresh(before: SheetRow[], i: number, after: SheetRow[]) {
  const selected = before[i];
  const names = ancestorIndices(before, i).map(j => before[j].name);
  return activeSheetIndex(after, selected.file, selected.id, "/p", selected.name, names);
}

for (const n of [2, 200]) {
  const children = Array.from({ length: n }, (_, i) => row("Unit" + i));
  const rotated = [children[n - 1], ...children.slice(0, -1)];
  const tree = (rows: string[]) => parseSheetRows([top, ...rows].join("\n"));

  test(n + " siblings keep their names after reordering", () => {
    expect(refresh(tree(children), n, tree(rotated))).toBe(1);
  });

  test(n + " reused ancestors with identically named children", () => {
    const nested = (rows: string[]) => tree(rows.flatMap(parent => [parent, leaf]));
    expect(refresh(nested(children), 2 * n, nested(rotated))).toBe(2);
  });

  test(n + " instances clear an ambiguous rename instead of picking another row", () => {
    const renamed = [...children.slice(0, -1), row("New")];
    expect(refresh(tree(children), n, tree(renamed))).toBe(-1);
    expect(refresh(tree(children), n, tree([row("New"), row("Cycle").replace("\t0\t", "\t1\t")]))).toBe(1);
  });
}

test("renamed parent keeps a child with the same name at its id", () => {
  const tree = (name: string) => parseSheetRows([top, row("A"), leaf, row(name), leaf].join("\n"));
  expect(refresh(tree("B"), 4, tree("C"))).toBe(4);
});

test("a name chain pointing to a different file cannot take over", () => {
  const before = parseSheetRows([top, row("A"), row("B")].join("\n"));
  const after = parseSheetRows([top, row("B").replace("shared", "other"), row("A"), row("C")].join("\n"));
  expect(refresh(before, 2, after)).toBe(-1);
});
