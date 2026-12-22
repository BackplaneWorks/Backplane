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
import type { PresenceInfo } from "../src/ws";

function presence(over: Partial<PresenceInfo>): PresenceInfo {
  return {
    bid: "b1", name: "Bub", home: { mid: "m1", name: "Desktop", kind: "desktop", here: false, online: true },
    state: "awake", reason_code: "", label_key: "presence.awake", args: [{ k: "bot", v: "Bub" }, { k: "home", v: "Desktop" }],
    tone: "", attention: false, worksOn: [], standby: [], queued: 0, allowed_actions: [], revision: "r1", ...over,
  };
}
const asleep = presence({
  state: "asleep", attention: true, label_key: "presence.asleep.since.queued",
  args: [{ k: "bot", v: "Bub" }, { k: "home", v: "Desktop" }, { k: "time", v: new Date(2026, 11, 5, 14, 2).getTime(), as: "time" }, { k: "n", v: 2 }],
});

describe("presence banner", () => {
  test("nothing is drawn while the bot is simply awake, or for a key this build has no words for", () => {
    setLocale("en");
    expect(presenceBannerState(null)).toBeNull();
    expect(presenceBannerState(presence({}))).toBeNull();
    expect(presenceBannerState(presence({ attention: true, label_key: "presence.some.later.state" }))).toBeNull();
  });

  test("the hub's key is said from this client's catalog, in each language, with the clock time written here", () => {
    setLocale("en");
    expect(presenceVars(asleep).time).toBe("14:02");
    expect(presenceBannerState(asleep)).toEqual({ text: "Bub is asleep · Desktop has not answered since 14:02 · 2 waiting to be sent", isError: false, dismissible: false });
    setLocale("es");
    expect(presenceBannerState(asleep)?.text).toBe("Bub duerme · Desktop no responde desde las 14:02 · 2 por enviar");
    setLocale("ja");
    expect(presenceBannerState(asleep)?.text).toBe("Bub は休止中 · Desktop が 14:02 から応答していません · 未送信 2 件");
    setLocale("en");
  });

  test("a failed move is an error the hub lets the person dismiss", () => {
    const failed = presence({
      state: "move_failed", attention: true, tone: "bad", label_key: "presence.move.failed.disk.full", reason_code: "presence.move.failed.disk_full",
      args: [{ k: "bot", v: "Bub" }, { k: "home", v: "Desktop" }, { k: "to", v: "Mac mini" }],
      allowed_actions: [{ id: "dismiss", label_key: "presence.act.dismiss" }],
    });
    expect(presenceBannerState(failed)).toEqual({ text: "Bub did not move: Mac mini is short of disk space. Free some space there, then try again. Bub still lives on Desktop.", isError: true, dismissible: true });
  });

  test("a bot row's mood word from the hub is said in the page's language", () => {
    setLocale("ja");
    expect(botMoodWord("error", "failed").word).toBe(CATALOGS.ja["bots.mood.error"]);
    expect(botMoodWord("away", "away").word).toBe(CATALOGS.ja["bots.mood.away"]);
    expect(botMoodWord("idle", "Reviewing the BOM").word).toBe("Reviewing the BOM");
    setLocale("en");
    expect(botMoodWord("error", "failed").word).toBe("failed");
  });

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

  test("every fleet key is said whole in each language", () => {
    const args = [{ k: "current", v: "2" }, { k: "total", v: "3" }, { k: "version", v: "0.18.2" }, { k: "next", v: "Laptop" }, { k: "machine", v: "Laptop" }, { k: "until", v: "14:02" }, { k: "this", v: "0.18.1" }, { k: "min", v: "0.18.3" }];
    const keys = Object.keys(CATALOGS.en).filter((k) => k.startsWith("fleet."));
    expect(keys.length).toBe(37);
    for (const lang of ["en", "es", "ja"]) {
      setLocale(lang);
      for (const k of keys) {
        const text = fleetLineText({ label_key: k, tone: "neutral", args });
        expect(text, `${lang} ${k}`).not.toBeNull();
        expect(text!.includes("{") || text!.includes("fleet."), `${lang} ${k}: ${text}`).toBe(false);
      }
    }
    setLocale("en");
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
