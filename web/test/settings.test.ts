import { describe, expect, test } from "bun:test";
import { bloodRefresh, bloodAction, BUDGET_PRESETS, QUOTA_PRESETS, SETTINGS_GROUPS, SETTINGS_PAGES, filterSettingsNav, canonSettingsPage, formatRemoteHubStatus, isSafeAuthUrl, parseBudgetUsd, parseLocalePref, parseQuotaStopPct, parseThemePref, resolveTheme } from "../src/settings-model";

describe("Web Settings model", () => {
  test("KiCad Blood resolves to Labs by name and experimental status", () => {
    for (const term of ["Labs", "Experimental", "KiCad Blood", "Blood"]) {
      expect(filterSettingsNav(SETTINGS_PAGES, [], term).map(m => m.page.id)).toContain("labs");
    }
  });

  test("Blood install requires the hub confirmation and rollback never downloads", () => {
    const offer = { label: "Experimental", note: "Details", buttons: [{ action: "kicad-blood-ask", value: "", label: "Install" }] };
    const confirmation = { note: "Confirm", buttons: [{ action: "kicad-blood-install", value: "18" }] };
    expect(bloodAction(offer)).toBeUndefined();
    expect(bloodAction({ ...offer, confirmation })).toEqual({ label: "Install", version: "18", note: "Confirm" });
    expect(bloodAction({ ...offer, confirmation: { ...confirmation, note: "" } })).toBeUndefined();
    expect(bloodAction({ ...offer, buttons: [] })).toBeUndefined();
    const change = (value: string) => bloodAction({ ...offer, confirmation, buttons: [{ action: "setting", label: "Switch", value }] });
    for (const engine of ["legacy", "auto"]) {
      expect(change("kicad.engine=" + engine)).toEqual({ label: "Switch", engine });
    }
    expect(change("kicad.path=test")).toBeUndefined();
  });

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

test("Blood discovery keeps a disabled row through gaps and stops on success or timeout", () => {
  const previous = { active: true, label: "Blood", note: "Active", buttons: [] };
  const back = { previous, active: false, since: 0 };
  expect(bloodRefresh(null, undefined, 0).delay).toBe(0);
  expect(bloodRefresh(null, back, 400)).toEqual({ view: previous, pending: back, delay: 400 });
  expect(bloodRefresh(previous, back, 9000).delay).toBe(1500);
  const switching = { ...previous, active: false, note: "Switching to Backplane KiCad 10.99.0-bp.17.4…" };
  expect(bloodRefresh(switching, back, 10000)).toEqual({ view: switching, pending: back, delay: 1500 });
  const use = { ...switching, note: "Installed", buttons: [{ action: "setting", label: "Use KiCad Blood", value: "kicad.engine=auto" }] };
  expect(bloodRefresh(use, back, 11000).pending).toBeUndefined();
  expect(bloodRefresh(null, back, 60000)).toEqual({ view: null, delay: 0, pending: undefined });
  const install = bloodRefresh({ ...previous, active: false, running: true }, undefined, 70000);
  expect(bloodRefresh(null, install.pending, 80000).view).toBe(install.view);
  expect(bloodRefresh(previous, install.pending, 81000).delay).toBe(0);
  const failed = { ...previous, active: false, note: "Failed", buttons: [{ action: "kicad-blood-ask", label: "Retry", value: "" }] };
  expect(bloodRefresh(failed, install.pending, 82000).pending).toBeUndefined();
});

test("opening Labs mid-switch starts one bounded wait for regular KiCad", () => {
  const row = { active: false, label: "Blood", note: "Switching…", buttons: [] };
  const first = bloodRefresh(row, undefined, 1000);
  expect(first.delay).toBe(400);
  const later = bloodRefresh(row, first.pending, 7000);
  expect(later.delay).toBe(1500);
  expect(bloodRefresh(null, later.pending, 8000).view).toBe(row);
  const ready = { ...row, buttons: [{ action: "setting", label: "Use KiCad Blood", value: "kicad.engine=auto" }] };
  expect(bloodRefresh(ready, later.pending, 9000)).toEqual({ view: ready, pending: undefined, delay: 0 });
  expect(bloodRefresh(row, later.pending, 61000).delay).toBe(0);
  expect(bloodRefresh({ ...row, active: true }, undefined, 1000).delay).toBe(0);
});
