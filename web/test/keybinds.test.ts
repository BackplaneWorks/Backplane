import { expect, test } from "bun:test";
import { matchesKey } from "../src/keybinds";
import { syncSolidCraft } from "../src/keybinds";
test("SolidCraft Web merges and resets shortcuts without touching other preferences", () => {
  const map = new Map([
    [
      "solidcraft.prefs",
      JSON.stringify({ dark: true, shortcuts: { "user.action": "Y" } }),
    ],
  ]);
  const storage = {
    getItem: (k: string) => map.get(k) ?? null,
    setItem: (k: string, v: string) => {
      map.set(k, v);
    },
  };
  syncSolidCraft(storage, [
    {
      scope: "SolidCraft",
      category: "SolidCraft",
      title: "Measure",
      detail: "",
      key: "ctrl-alt-g",
      id: "inspect.measure",
      modified: true,
    },
  ]);
  expect(
    JSON.parse(map.get("solidcraft.prefs")!).shortcuts["inspect.measure"],
  ).toBe("Ctrl+Alt+G");
  syncSolidCraft(storage, []);
  expect(JSON.parse(map.get("solidcraft.prefs")!)).toEqual({
    dark: true,
    shortcuts: { "user.action": "Y" },
  });
});
import { editorChord } from "../src/keybinds";
test("literal minus and Mac editor shortcuts stay in editor syntax", () => {
  expect(editorChord("secondary--", true)).toBe("Cmd+-");
  expect(editorChord("secondary--", false)).toBe("Ctrl+-");
  expect(editorChord("super-alt-f2")).toBe("Cmd+Alt+F2");
  expect(editorChord("-")).toBe("-");
  expect(
    matchesKey(
      { ctrlKey: true, key: "-" } as KeyboardEvent,
      "zoom-out",
      "secondary--",
    ),
  ).toBe(true);
});
