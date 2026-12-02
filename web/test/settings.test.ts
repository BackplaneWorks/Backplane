import { describe, expect, test } from "bun:test";
import {
  BUDGET_PRESETS,
  QUOTA_PRESETS,
  SETTINGS_GROUPS,
  SETTINGS_PAGES,
  filterSearchItems,
  filterSettingsNav,
  formatEnterpriseAutolink,
  parseBudgetUsd,
  parseLocalePref,
  parseQuotaStopPct,
  parseThemePref,
  rankSearchItems,
  resolveTheme,
  settingRowSlug,
  type SettingsSearchItem,
} from "../src/settings-model";

const SAMPLE_ITEMS: SettingsSearchItem[] = [
  {
    pageId: "appearance",
    pageTitle: "Appearance",
    groupLabel: "General",
    rowTitle: "Theme",
    rowDetail: "Auto (follow hub), Dark, or Light in this browser.",
    keywords: ["dark", "light", "auto"],
  },
  {
    pageId: "appearance",
    pageTitle: "Appearance",
    groupLabel: "General",
    rowTitle: "Language",
    rowDetail: "Interface language for this browser.",
    keywords: ["locale", "english", "espanol", "japanese"],
  },
  {
    pageId: "providers",
    pageTitle: "AI providers",
    groupLabel: "Agents and tools",
    rowTitle: "Provider connections",
    rowDetail: "Connect Claude, Codex, Antigravity, or other AI providers.",
    keywords: ["accounts", "claude", "codex"],
  },
  {
    pageId: "skills",
    pageTitle: "Skills",
    groupLabel: "Agents and tools",
    rowTitle: "Custom skills",
    rowDetail: "Manage custom SKILL.md and built-in skills across providers.",
    keywords: ["skill", "custom", "bundled"],
  },
  {
    pageId: "devices",
    pageTitle: "Devices & browser",
    groupLabel: "Connect",
    rowTitle: "This browser",
    rowDetail: "Sign out and revoke this browser's session cookie.",
    keywords: ["logout", "sign out"],
  },
  {
    pageId: "devices",
    pageTitle: "Devices & browser",
    groupLabel: "Connect",
    rowTitle: "Pixel 9",
    rowDetail: "Paired device",
    keywords: ["paired", "device"],
  },
  {
    pageId: "home",
    pageTitle: "Home machine",
    groupLabel: "Connect",
    rowTitle: "Workstation",
    rowDetail: "Which machine hosts your always-on hub and bots.",
    keywords: ["boat", "move", "online"],
  },
];

describe("Web Settings model", () => {
  test("defines clean grouped pages with valid group references", () => {
    const groupIds = new Set(SETTINGS_GROUPS.map((g) => g.id));
    expect(SETTINGS_GROUPS.map((g) => g.label)).toEqual(["General", "Agents and tools", "Connect"]);
    expect(SETTINGS_PAGES.map((p) => p.id)).toEqual(["appearance", "limits", "providers", "skills", "ring", "devices", "home"]);
    for (const p of SETTINGS_PAGES) {
      expect(groupIds.has(p.group)).toBe(true);
    }
  });

  test("filterSettingsNav returns all pages with no hits when query is empty", () => {
    const res = filterSettingsNav(SETTINGS_PAGES, SAMPLE_ITEMS, "   ");
    expect(res.map((m) => m.page.id)).toEqual(["appearance", "limits", "providers", "skills", "ring", "devices", "home"]);
    expect(res.every((m) => m.hits.length === 0)).toBe(true);
  });

  test("filterSettingsNav finds pages by row title, detail, group, or keyword and surfaces matching hits", () => {
    const themeMatch = filterSettingsNav(SETTINGS_PAGES, SAMPLE_ITEMS, "light");
    expect(themeMatch.map((m) => m.page.id)).toEqual(["appearance"]);
    expect(themeMatch[0].hits).toEqual(["Theme"]);

    const signOutMatch = filterSettingsNav(SETTINGS_PAGES, SAMPLE_ITEMS, "sign out");
    expect(signOutMatch.map((m) => m.page.id)).toEqual(["devices"]);
    expect(signOutMatch[0].hits).toEqual(["This browser"]);

    const deviceMatch = filterSettingsNav(SETTINGS_PAGES, SAMPLE_ITEMS, "pixel");
    expect(deviceMatch.map((m) => m.page.id)).toEqual(["devices"]);
    expect(deviceMatch[0].hits).toEqual(["Pixel 9"]);

    const providerMatch = filterSettingsNav(SETTINGS_PAGES, SAMPLE_ITEMS, "claude");
    expect(providerMatch.map((m) => m.page.id)).toEqual(["providers"]);

    const skillMatch = filterSettingsNav(SETTINGS_PAGES, SAMPLE_ITEMS, "skill");
    expect(skillMatch.map((m) => m.page.id)).toEqual(["skills"]);
    expect(skillMatch[0].hits).toEqual(["Custom skills"]);

    const connectGroupMatch = filterSettingsNav(SETTINGS_PAGES, SAMPLE_ITEMS, "connect");
    expect(connectGroupMatch.some((m) => m.page.id === "devices")).toBe(true);
    expect(connectGroupMatch.some((m) => m.page.id === "home")).toBe(true);

    expect(filterSettingsNav(SETTINGS_PAGES, SAMPLE_ITEMS, "nonexistent-xyz")).toEqual([]);
  });

  test("filterSearchItems requires all space-separated terms", () => {
    const hits = filterSearchItems(SAMPLE_ITEMS, "browser cookie");
    expect(hits.map((h) => h.rowTitle)).toEqual(["This browser"]);
    expect(filterSearchItems(SAMPLE_ITEMS, "")).toEqual([]);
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

  test("rankSearchItems orders title prefix > contains > synonym (with why) > detail", () => {
    const items: SettingsSearchItem[] = [
      {
        pageId: "devices",
        pageTitle: "Devices & browser",
        groupLabel: "Connect",
        rowTitle: "Paired devices",
        rowDetail: "Manage theme sync and devices.",
        keywords: ["phone"],
      },
      {
        pageId: "appearance",
        pageTitle: "Appearance",
        groupLabel: "General",
        rowTitle: "My theme option",
        rowDetail: "Custom option.",
        keywords: [],
      },
      {
        pageId: "appearance",
        pageTitle: "Appearance",
        groupLabel: "General",
        rowTitle: "Appearance colours",
        rowDetail: "Window colours.",
        keywords: ["theme", "dark mode"],
      },
      {
        pageId: "appearance",
        pageTitle: "Appearance",
        groupLabel: "General",
        rowTitle: "Theme",
        rowDetail: "Dark or light.",
        keywords: ["dark mode"],
      },
    ];
    const ranked = rankSearchItems(items, "theme");
    expect(ranked.map((r) => [r.item.rowTitle, r.rank, r.why])).toEqual([
      ["Theme", 0, ""],
      ["My theme option", 1, ""],
      ["Appearance colours", 2, "theme"],
      ["Paired devices", 3, ""],
    ]);

    const darkMode = rankSearchItems(items, "dark mode");
    expect(darkMode.map((r) => [r.item.rowTitle, r.rank, r.why])).toEqual([
      ["Appearance colours", 2, "dark mode"],
      ["Theme", 2, "dark mode"],
    ]);
  });

  test("settingRowSlug produces stable lowercase slugs", () => {
    expect(settingRowSlug("This browser")).toBe("this-browser");
    expect(settingRowSlug("Devices & browser")).toBe("devices-browser");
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

  test("semantic search finds Time zone, Streamer mode, Budget, and Quota rows via plain-English synonyms", () => {
    const rows: SettingsSearchItem[] = [
      {
        pageId: "appearance",
        pageTitle: "Appearance",
        groupLabel: "General",
        rowTitle: "Time zone",
        rowDetail: "Searchable IANA time zone.",
        rowId: "appearance-timezone",
      },
      {
        pageId: "appearance",
        pageTitle: "Appearance",
        groupLabel: "General",
        rowTitle: "Streamer mode",
        rowDetail: "Hide personal info while sharing screen.",
        rowId: "appearance-streamer",
      },
      {
        pageId: "limits",
        pageTitle: "Limits & budgets",
        groupLabel: "General",
        rowTitle: "Default per-task budget (USD)",
        rowDetail: "Optional spend cap per thread.",
        rowId: "limits-budget",
      },
      {
        pageId: "limits",
        pageTitle: "Limits & budgets",
        groupLabel: "General",
        rowTitle: "Unattended 5-hour usage stop (%)",
        rowDetail: "Pause unattended agents.",
        rowId: "limits-quota-5h",
      },
      {
        pageId: "limits",
        pageTitle: "Limits & budgets",
        groupLabel: "General",
        rowTitle: "Unattended weekly usage stop (%)",
        rowDetail: "Pause unattended agents.",
        rowId: "limits-quota-weekly",
      },
    ];

    expect(rankSearchItems(rows, "clock")[0]?.item.rowId).toBe("appearance-timezone");
    expect(rankSearchItems(rows, "obs")[0]?.item.rowId).toBe("appearance-streamer");
    expect(rankSearchItems(rows, "max cost")[0]?.item.rowId).toBe("limits-budget");
    expect(rankSearchItems(rows, "five hour reserve")[0]?.item.rowId).toBe("limits-quota-5h");
    expect(rankSearchItems(rows, "7-day allowance")[0]?.item.rowId).toBe("limits-quota-weekly");
  });

  test("formatEnterpriseAutolink: nothing where the hub or server does not link, the buttons each state offers, no internal branding", () => {
    expect(formatEnterpriseAutolink(undefined)).toBeNull();
    expect(formatEnterpriseAutolink(null)).toBeNull();
    expect(formatEnterpriseAutolink({ enabled: false, state: "connected" })).toBeNull();
    expect(formatEnterpriseAutolink({ enabled: true, state: "disabled_on_server", reason: "This server does not link desktops." })).toBeNull();

    const connected = formatEnterpriseAutolink({
      enabled: true,
      state: "connected",
      machineName: "workstation",
    });
    expect(connected).toEqual({
      text: "Desktop hub: workstation · Connected",
      tone: "ok",
      canReconnect: false,
      isUnlinked: false,
      canUnlink: true,
    });

    const reconn = formatEnterpriseAutolink({
      enabled: true,
      state: "reconnecting",
      machineName: "desk",
      reason: "tunnel dropped",
    });
    expect(reconn).toEqual({
      text: "Desktop hub: desk · Reconnecting… — tunnel dropped",
      tone: "warn",
      canReconnect: true,
      isUnlinked: false,
      canUnlink: true,
    });

    const expired = formatEnterpriseAutolink({
      enabled: true,
      state: "auth_expired",
      machineName: "desk",
    });
    expect(expired).toEqual({
      text: "Desktop hub: Sign-in expired",
      tone: "bad",
      canReconnect: false,
      isUnlinked: false,
      canUnlink: false,
    });

    expect(
      formatEnterpriseAutolink({
        enabled: true,
        state: "unlinked",
        machineName: "desk",
        reason: "Unlinked from web",
      }),
    ).toEqual({
      text: "Desktop hub: desk · Unlinked",
      tone: "dim",
      canReconnect: true,
      isUnlinked: true,
      canUnlink: false,
    });

    expect(
      formatEnterpriseAutolink({
        enabled: true,
        state: "unlinked_by_admin",
        machineName: "desk",
        reason: "Unlinked by admin",
      }),
    ).toEqual({
      text: "Desktop hub: desk · Unlinked — Unlinked by admin",
      tone: "bad",
      canReconnect: false,
      isUnlinked: true,
      canUnlink: false,
    });

    const sanitized = formatEnterpriseAutolink({
      enabled: true,
      state: "error",
      machineName: "boat-desk",
      reason: "boat error",
    });
    expect(sanitized?.tone).toBe("bad");
    expect(sanitized?.text.toLowerCase()).not.toContain("boat");
  });
});
