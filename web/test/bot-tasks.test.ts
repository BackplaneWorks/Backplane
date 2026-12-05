import { describe, expect, mock, test } from "bun:test";
import fs from "node:fs";
import path from "node:path";

function loadMsg(lang: string): Record<string, string> {
  const file = path.resolve(import.meta.dir, `../../i18n/${lang}.msg`);
  const out: Record<string, string> = {};
  for (const line of fs.readFileSync(file, "utf8").split("\n")) {
    const eq = line.indexOf(" = ");
    if (eq > 0 && !line.startsWith("#")) {
      out[line.slice(0, eq).trim()] = line.slice(eq + 3);
    }
  }
  return out;
}

const CATALOGS = { en: loadMsg("en"), es: loadMsg("es"), ja: loadMsg("ja") };
mock.module("virtual:i18n", () => ({ CATALOGS }));

const { formatKeyedLine, keyedVars } = await import("../src/bot-tasks");
const { setLocale } = await import("../src/i18n");

describe("bot-tasks keyed catalog rendering", () => {
  test("renders task rows and pre-dispatch in en and ja with zero raw keys or holes", () => {
    setLocale("en");
    const runningEn = formatKeyedLine("task.state.running", [{ k: "machine", v: "Lab Mac" }]);
    expect(runningEn).toBe("Running on Lab Mac");

    const unknownEn = formatKeyedLine("task.state.outcome.unknown", [{ k: "machine", v: "Lab Mac" }]);
    expect(unknownEn).toContain("Lab Mac");
    expect(unknownEn).toContain("Check");

    const preEn = formatKeyedLine("task.predispatch", [
      { k: "machine", v: "Lab Mac" },
      { k: "project", v: "acme/psu" },
      { k: "revision", v: "rev-b" },
    ]);
    expect(preEn).toContain("Lab Mac");
    expect(preEn).toContain("acme/psu");
    expect(preEn).toContain("rev-b");

    setLocale("ja");
    const runningJa = formatKeyedLine("task.state.running", [{ k: "machine", v: "Lab Mac" }]);
    expect(runningJa).not.toBeNull();
    expect(runningJa).toContain("Lab Mac");
    expect(runningJa).not.toBe(runningEn);
    setLocale("en");
  });

  test("returns null for unknown key or missing placeholder value", () => {
    setLocale("en");
    expect(formatKeyedLine("task.state.unknown.future.key")).toBeNull();
    expect(formatKeyedLine("task.state.running", [])).toBeNull();
    expect(formatKeyedLine("approval.bot.action", [{ k: "bot", v: "Release Bot" }])).toBeNull();
  });

  test("formats datetime and money args cleanly without rounding fractional cents", () => {
    const vars = keyedVars(
      [
        { k: "until", v: 1765500000000, as: "datetime" },
        { k: "hourly", v: 1.8, as: "money", currency: "USD" },
      ],
      "en",
    );
    expect(String(vars.until).length).toBeGreaterThan(4);
    expect(String(vars.hourly)).toContain("0.018");
  });
});
