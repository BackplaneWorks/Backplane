import { describe, expect, mock, test } from "bun:test";
import { readFileSync } from "node:fs";
import { join } from "node:path";

// the real catalogs: the hub writes the sentence in English, and what is drawn must be i18n/*.msg's words in each language
const root = join(import.meta.dir, "..", "..");
function catalog(lang: string): Record<string, string> {
  const out: Record<string, string> = {};
  for (const line of readFileSync(join(root, "i18n", `${lang}.msg`), "utf8").split("\n")) {
    const at = line.indexOf(" = ");
    if (at > 0 && !line.startsWith("#")) out[line.slice(0, at)] = line.slice(at + 3);
  }
  return out;
}
const CATALOGS = { en: catalog("en"), es: catalog("es"), ja: catalog("ja") };
mock.module("virtual:i18n", () => ({ CATALOGS }));
const { toolsSentence, machineToolsLines, machineToolsLine } = await import("../src/machines-tools");
const { setLocale } = await import("../src/i18n");
const { machinesView } = await import("../src/settings-model");

const CAN = "Bub can run builds and tools on hub-b", CANNOT = "Bub cannot run builds and tools on hub-b";

describe("Settings > Machines: whether the bot may run builds and tools on a machine (the hub's read-only mirror)", () => {
  test("the hub's two sentences are the catalog's English with the names filled in", () => {
    // (the module matches the hub's English by these two messages: a reworded catalog must reword the hub and the module together)
    const fill = (s: string) => s.replace("{bot}", "Bub").replace("{name}", "hub-b");
    expect(fill(CATALOGS.en["android.hub.tools.can.run.builds.and.tools"])).toBe(CAN);
    expect(fill(CATALOGS.en["android.hub.tools.cannot.run.builds.and.tools"])).toBe(CANNOT);
  });

  test("each sentence is said in the person's language, with the bot's and the machine's names as they are", () => {
    setLocale("en");
    expect([toolsSentence(CAN), toolsSentence(CANNOT)]).toEqual([CAN, CANNOT]);
    setLocale("ja");
    expect(toolsSentence(CAN)).toBe("Bub は hub-b でビルドやツールを実行できます");
    expect(toolsSentence(CANNOT)).toBe("Bub は hub-b でビルドやツールを実行できません");
    setLocale("es");
    expect(toolsSentence(CAN)).toBe("Bub puede ejecutar compilaciones y herramientas en hub-b");
    expect(toolsSentence(CANNOT)).toBe("Bub no puede ejecutar compilaciones y herramientas en hub-b");
    // names with spaces, and names that hold the sentence's own words or a replacement pattern, stay whole
    setLocale("ja");
    expect(toolsSentence("Build Bot cannot run builds and tools on Helmut's Mac mini")).toBe("Build Bot は Helmut's Mac mini でビルドやツールを実行できません");
    expect(toolsSentence("Bub can run builds and tools on tools on $& {bot}")).toBe("Bub は tools on $& {bot} でビルドやツールを実行できます");
    for (const s of [toolsSentence(CAN), toolsSentence(CANNOT)]) expect(/[{}]|android\.hub|[A-Za-z]/.test(s.replace("Bub", "").replace("hub-b", ""))).toBe(false);
    // a sentence this build has no words for is drawn as the hub wrote it, never dropped or half translated
    expect(toolsSentence("Bub may run builds on hub-b until Friday")).toBe("Bub may run builds on hub-b until Friday");
    expect(toolsSentence("")).toBe("");
    setLocale("en");
  });

  test("the sentence goes under its own machine: one per listed machine, in the list's order, none where the hub says none", () => {
    setLocale("ja");
    const machines = [
      { name: "cloud-vm", kind: "Cloud VM", note: "Cloud VM · Connected" },
      { name: "", tools: "Bub can run builds and tools on nowhere" },
      null,
      { name: "hub-b", kind: "Computer", note: "Computer · Connected", tools: CANNOT },
      { name: "laptop", tools: 7 },
      { name: "desk", tools: CAN },
    ];
    const lines = machineToolsLines(machines);
    expect(lines).toEqual(["", "Bub は hub-b でビルドやツールを実行できません", "", "Bub は hub-b でビルドやツールを実行できます"]);
    // the same machines, in the same order, as the page's list (settings-model.ts machinesView)
    const view = machinesView({ kind: "local", name: "hub-a", online: true, queuedCount: 0, canMoveHere: false, machines: machines as never }, "hub-a", (_k, en) => en)!;
    expect(view.machines.map((m) => m.name)).toEqual(["cloud-vm", "hub-b", "laptop", "desk"]);
    expect(lines.length).toBe(view.machines.length);
    expect(machineToolsLines(undefined)).toEqual([]);
    expect(machineToolsLines("hub-b")).toEqual([]);
    setLocale("en");
  });

  test("it is drawn as words alone, in the machine note's quiet style", () => {
    const made: Array<Record<string, unknown>> = [];
    const before = (globalThis as Record<string, unknown>).document;
    (globalThis as Record<string, unknown>).document = {
      createElement: (tag: string) => {
        const attrs: Record<string, string> = {};
        const n = { tag, className: "", textContent: "", attrs, setAttribute: (k: string, v: string) => { attrs[k] = v; } };
        made.push(n);
        return n;
      },
    };
    try {
      setLocale("ja");
      const n = machineToolsLine(machineToolsLines([{ name: "hub-b", tools: CAN }])[0]) as unknown as { tag: string; className: string; textContent: string; attrs: Record<string, string> };
      expect(made.length).toBe(1); // one element: no button, no input, no link
      expect(n.tag).toBe("div");
      expect(n.className).toBe("bp-settings-row-detail bp-machines-note");
      expect(n.attrs).toEqual({ "data-testid": "machines-machine-tools" });
      expect(n.textContent).toBe("Bub は hub-b でビルドやツールを実行できます");
    } finally {
      (globalThis as Record<string, unknown>).document = before;
      setLocale("en");
    }
  });
});
