import { describe, expect, mock, test } from "bun:test";
import { readFileSync } from "node:fs";
import { join } from "node:path";

// the real catalogs: the hub names a key, and what is drawn must come from i18n/*.msg in each language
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
const { presenceBannerState, presenceVars, botMoodWord, fleetLineText, fleetMachineLines } = await import("../src/sidebar");
const { setLocale } = await import("../src/i18n");

describe("presence banner", () => {
  test("the fleet line (Settings, Machines) says the hub's key in the page's language, and nothing for one machine or a line with a hole", () => {
    setLocale("en");
    expect(fleetLineText(null)).toBeNull();
    const rolling = { label_key: "fleet.rolling", tone: "neutral", calm: false, args: [{ k: "current", v: 2 }, { k: "total", v: 3 }, { k: "version", v: "0.18.2" }, { k: "next", v: "Laptop" }] };
    expect(fleetLineText(rolling)).toBe("2 of 3 machines on 0.18.2 · Laptop is on an older version");
    setLocale("ja");
    expect(fleetLineText(rolling)).toBe("3 台中 2 台が 0.18.2 · Laptop は古いバージョンです");
    setLocale("en");
    expect(fleetLineText({ label_key: "fleet.away.behind", tone: "neutral", args: [{ k: "machine", v: "Laptop" }] })).toBeNull();
  });

  test("Settings, Machines says every machine's version, the ones behind marked", () => {
    setLocale("en");
    const m = (name: string, version: string, state: string) => ({ mid: name, name, version, state, label_key: `fleet.machine.${state}` });
    const machines = [m("alex-mac", "0.16.3", "older"), m("desk", "0.16.4", "current"), m("win01", "0.16.4", "away")];
    expect(fleetMachineLines({ label_key: "fleet.rolling", tone: "neutral", args: [], machines })).toEqual([
      { text: "alex-mac · 0.16.3 · update waiting", behind: true },
      { text: "desk · 0.16.4", behind: false },
      { text: "win01 · 0.16.4 · off", behind: false },
    ]);
    expect(fleetMachineLines(null)).toEqual([]);
  });

  test("every presence key has words in en, es and ja, and no line is left with a hole", () => {
    const keys = Object.keys(CATALOGS.en).filter((k) => k.startsWith("presence."));
    expect(keys.length).toBeGreaterThan(15);
    for (const lang of ["en", "es", "ja"] as const) {
      for (const k of keys) {
        expect(CATALOGS[lang][k], `${lang} ${k}`).toBeTruthy();
        const holes = (s: string) => (s.match(/\{[a-z]+\}/g) || []).sort().join();
        expect(holes(CATALOGS[lang][k]), `${lang} ${k} takes the same values as en`).toBe(holes(CATALOGS.en[k]));
      }
    }
  });
});
