import { describe, expect, mock, test } from "bun:test";
import { readFileSync } from "node:fs";

const cat = (l: string) => Object.fromEntries(readFileSync(new URL(`../../i18n/${l}.msg`, import.meta.url), "utf8").split("\n").filter((x) => x.includes(" = ") && !x.startsWith("#")).map((x) => { const i = x.indexOf(" = "); return [x.slice(0, i), x.slice(i + 3)]; }));
const real = { en: cat("en"), es: cat("es"), ja: cat("ja") };
mock.module("virtual:i18n", () => ({ CATALOGS: real }));
const { hubUpdateButtons, hubUpdateLine, hubUpdatePoll } = await import("../src/hub-update");
const { setLocale } = await import("../src/i18n");

describe("the hub's own update", () => {
  const down = {
    current: "0.17.3", state: "downloading", line: "0.17.3 → 0.17.4 · Downloading 36% · 148 of 412 MB · 8.2 MB/s", key: "update.line.downloading.speed",
    args: { from: "0.17.3", to: "0.17.4", percent: 36, done: 148, total: 412, speed: "8.2 MB/s" }, progress: 0.36,
    buttons: [{ label: "Cancel download", action: "update-cancel", on: false }, { label: "Later one", action: "update-something-new" }],
  };
  test("says the hub's line in the page's language", () => {
    setLocale("en");
    expect(hubUpdateLine(down)).toBe(down.line);
    setLocale("es");
    expect(hubUpdateLine(down)).toBe("0.17.3 → 0.17.4 · Descargando 36% · 148 de 412 MB · 8.2 MB/s");
    setLocale("en");
    expect(hubUpdateLine({ current: "1", state: "failed", line: "the disk is full", key: "" })).toBe("the disk is full");
  });
  test("offers the hub's buttons, but for one it cannot press", () => {
    expect(hubUpdateButtons(down)).toEqual([{ label: "Cancel download", act: "cancel", primary: false }]);
  });
  test("asks again only while the hub's state changes by itself", () => {
    expect(["checking", "downloading", "verifying"].map(hubUpdatePoll)).toEqual([1000, 1000, 1000]);
    expect(["idle", "failed", "available", "ready", "package", "off", ""].map(hubUpdatePoll)).toEqual([0, 0, 0, 0, 0, 0, 0]);
  });
  test("a pill in the message box is drawn inside its own characters", () => {
    const css = readFileSync(new URL("../src/shell.css", import.meta.url), "utf8");
    const rule = /\n\.bp-pill \{([^}]*)\}/.exec(css)![1];
    expect(rule).toContain("outline-offset: -1px");
    expect(rule).not.toMatch(/box-shadow|margin|padding(-inline)?:|border(-left|-right)?:/);
    expect(/\n\.bp-pill\.is-missing \{([^}]*)\}/.exec(css)![1]).not.toContain("outline-offset");
  });
});
