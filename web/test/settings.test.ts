import { describe, expect, test } from "bun:test";
import { BUDGET_PRESETS, QUOTA_PRESETS, SETTINGS_GROUPS, SETTINGS_PAGES, canonSettingsPage, formatRemoteHubStatus, isSafeAuthUrl, parseBudgetUsd, parseLocalePref, parseQuotaStopPct, parseThemePref, resolveTheme } from "../src/settings-model";

describe("Web Settings model", () => {
  test("defines clean grouped pages with valid group references and canonical IA order", () => {
    const groupIds = new Set(SETTINGS_GROUPS.map((g) => g.id));
    expect(SETTINGS_GROUPS.map((g) => g.label)).toEqual(["App", "Workspace", "System"]);
    expect(SETTINGS_PAGES.map((p) => p.id)).toEqual(["general", "keybinds", "accounts", "enterprise", "notifications", "agents", "voice", "machines", "editors", "labs", "about"]);
    expect(SETTINGS_PAGES.map((p) => p.title)).toEqual(["General", "Keybinds", "Accounts", "Enterprise", "Notifications", "Agents", "Voice", "Machines", "Editors", "Labs", "About"]);
    const groupById = new Map(SETTINGS_GROUPS.map((g) => [g.id, g.label]));
    const seenIds = new Set<string>();
    const seenTitles = new Set<string>();
    for (const p of SETTINGS_PAGES) {
      expect(groupIds.has(p.group)).toBe(true);
      expect(seenIds.has(p.id)).toBe(false);
      seenIds.add(p.id);
      expect(seenTitles.has(p.title.toLowerCase())).toBe(false);
      seenTitles.add(p.title.toLowerCase());
      expect(groupById.get(p.group)?.toLowerCase()).not.toBe(p.title.toLowerCase());
    }
    expect(canonSettingsPage("appearance")).toBe("general");
    expect(canonSettingsPage("limits")).toBe("accounts");
    expect(canonSettingsPage("providers")).toBe("accounts");
    expect(canonSettingsPage("permissions")).toBe("agents");
    expect(canonSettingsPage("skills")).toBe("agents");
    expect(canonSettingsPage("ring")).toBe("voice");
    expect(canonSettingsPage("devices")).toBe("machines");
    expect(canonSettingsPage("home")).toBe("machines");
  });

  test("resolveTheme and preference parsers handle auto, explicit overrides, and invalid inputs", () => {
    expect(parseThemePref(null)).toBe("auto");
    expect(parseThemePref("bogus")).toBe("auto");
    expect(parseThemePref("light")).toBe("light");
    expect(parseThemePref("dark")).toBe("dark");

    expect(parseLocalePref(undefined)).toBe("auto");
    expect(parseLocalePref("fr")).toBe("auto");
    expect(parseLocalePref("ja")).toBe("ja");
    expect(parseLocalePref("es")).toBe("es");

    expect(resolveTheme("auto", "light")).toBe("light");
    expect(resolveTheme("auto", "dark")).toBe("dark");
    expect(resolveTheme("auto", undefined)).toBe("dark");
    expect(resolveTheme("light", "dark")).toBe("light");
    expect(resolveTheme("dark", "light")).toBe("dark");
  });

  test("parseBudgetUsd and parseQuotaStopPct validate presets, custom values, and off", () => {
    expect(BUDGET_PRESETS).toEqual(["5", "10", "25", "50"]);
    expect(QUOTA_PRESETS).toEqual(["50", "75", "80", "90"]);

    expect(parseBudgetUsd("")).toEqual({ ok: true, canonical: "" });
    expect(parseBudgetUsd("off")).toEqual({ ok: true, canonical: "" });
    expect(parseBudgetUsd("$10")).toEqual({ ok: true, canonical: "10" });
    expect(parseBudgetUsd("12.50")).toEqual({ ok: true, canonical: "12.5" });
    expect(parseBudgetUsd("-5").ok).toBe(false);
    expect(parseBudgetUsd("abc").ok).toBe(false);

    expect(parseQuotaStopPct("")).toEqual({ ok: true, canonical: "" });
    expect(parseQuotaStopPct("Off")).toEqual({ ok: true, canonical: "" });
    expect(parseQuotaStopPct("80%")).toEqual({ ok: true, canonical: "80" });
    expect(parseQuotaStopPct("100").ok).toBe(false);
    expect(parseQuotaStopPct("75.5").ok).toBe(false);
    expect(parseQuotaStopPct("-10").ok).toBe(false);
  });

  test("formatRemoteHubStatus surfaces sleeping wake-on-open, waking, and strips internal branding", () => {
    expect(formatRemoteHubStatus(null)).toBeNull();
    expect(formatRemoteHubStatus({ configured: false })).toBeNull();

    const sleeping = formatRemoteHubStatus({ configured: true, label: "Cloud Hub", status: "sleeping" })!;
    expect(sleeping.isSleeping).toBe(true);
    expect(sleeping.canWake).toBe(true);
    expect(sleeping.text).toContain("Sleeping");

    const waking = formatRemoteHubStatus({ configured: true, label: "Cloud Hub", status: "waking" })!;
    expect(waking.canWake).toBe(false);
    expect(waking.text).toContain("Waking");

    const boat = formatRemoteHubStatus({ configured: true, label: "boat-vm", status: "stopped" })!;
    expect(/boat/i.test(boat.text)).toBe(false);
  });

  test("isSafeAuthUrl enforces HTTPS or loopback HTTP and blocks userinfo and control characters", () => {
    expect(isSafeAuthUrl("https://enterprise.backplaneworks.com/oauth/authorize?client_id=bp")).toBe(true);
    expect(isSafeAuthUrl("http://127.0.0.1:8787/oauth/authorize?state=1")).toBe(true);
    expect(isSafeAuthUrl("http://localhost:8787/oauth/authorize")).toBe(true);
    expect(isSafeAuthUrl("http://[::1]:8787/oauth/authorize")).toBe(true);

    expect(isSafeAuthUrl("")).toBe(false);
    expect(isSafeAuthUrl("http://enterprise.backplaneworks.com/oauth")).toBe(false);
    expect(isSafeAuthUrl("https://enterprise.backplaneworks.com@evil.example/oauth")).toBe(false);
    expect(isSafeAuthUrl("http://[::1]@evil.example/oauth")).toBe(false);
    expect(isSafeAuthUrl("javascript:alert(1)")).toBe(false);
    expect(isSafeAuthUrl("file:///etc/passwd")).toBe(false);
    expect(isSafeAuthUrl("https://enterprise.backplaneworks.com/a\nb")).toBe(false);
  });
});
