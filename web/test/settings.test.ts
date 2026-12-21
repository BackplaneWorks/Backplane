import { describe, expect, test } from "bun:test";
import {
  BUDGET_PRESETS,
  QUOTA_PRESETS,
  SETTINGS_GROUPS,
  SETTINGS_PAGES,
  canonSettingsPage,
  filterSearchItems,
  filterSettingsNav,
  formatCloudProgress,
  formatEnterpriseAutolink,
  formatRemoteHubStatus,
  isSafeAuthUrl,
  machinesView,
  type MachinesHome,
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
    pageId: "general",
    pageTitle: "General",
    groupLabel: "General",
    rowTitle: "Theme",
    rowDetail: "Auto, Dark, or Light for this browser.",
    keywords: ["dark", "light", "auto"],
  },
  {
    pageId: "general",
    pageTitle: "General",
    groupLabel: "General",
    rowTitle: "Language",
    rowDetail: "Interface language for this browser.",
    keywords: ["locale", "english", "espanol", "japanese"],
  },
  {
    pageId: "accounts",
    pageTitle: "Accounts",
    groupLabel: "General",
    rowTitle: "Provider connections",
    rowDetail: "Connect Claude, Codex, Antigravity, or other AI providers.",
    keywords: ["accounts", "claude", "codex"],
  },
  {
    pageId: "agents",
    pageTitle: "Agents",
    groupLabel: "Workspace",
    rowTitle: "Custom skills",
    rowDetail: "Manage custom SKILL.md and built-in skills across providers.",
    keywords: ["skill", "custom", "bundled"],
  },
  {
    pageId: "machines",
    pageTitle: "Machines",
    groupLabel: "Workspace",
    rowTitle: "This browser",
    rowDetail: "Sign out and revoke this browser's session cookie.",
    keywords: ["logout", "sign out"],
  },
  {
    pageId: "machines",
    pageTitle: "Machines",
    groupLabel: "Workspace",
    rowTitle: "Pixel 9",
    rowDetail: "Paired device",
    keywords: ["paired", "device"],
  },
  {
    pageId: "machines",
    pageTitle: "Machines",
    groupLabel: "Workspace",
    rowTitle: "Workstation",
    rowDetail: "Where your assistant runs, and what stays local.",
    keywords: ["cloud", "move", "online"],
  },
];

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
      expect(p.headerTitle.length).toBeGreaterThan(0);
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

  test("filterSettingsNav returns all pages with no hits when query is empty", () => {
    const res = filterSettingsNav(SETTINGS_PAGES, SAMPLE_ITEMS, "   ");
    expect(res.map((m) => m.page.id)).toEqual(["general", "keybinds", "accounts", "enterprise", "notifications", "agents", "voice", "machines", "editors", "labs", "about"]);
    expect(res.every((m) => m.hits.length === 0)).toBe(true);
  });

  test("filterSettingsNav finds pages by row title, detail, group, or keyword and surfaces matching hits", () => {
    const themeMatch = filterSettingsNav(SETTINGS_PAGES, SAMPLE_ITEMS, "light");
    expect(themeMatch.map((m) => m.page.id)).toEqual(["general"]);
    expect(themeMatch[0].hits).toEqual(["Theme"]);

    const signOutMatch = filterSettingsNav(SETTINGS_PAGES, SAMPLE_ITEMS, "sign out");
    expect(signOutMatch.map((m) => m.page.id)).toEqual(["machines"]);
    expect(signOutMatch[0].hits).toEqual(["This browser"]);

    const deviceMatch = filterSettingsNav(SETTINGS_PAGES, SAMPLE_ITEMS, "pixel");
    expect(deviceMatch.map((m) => m.page.id)).toEqual(["machines"]);
    expect(deviceMatch[0].hits).toEqual(["Pixel 9"]);

    const providerMatch = filterSettingsNav(SETTINGS_PAGES, SAMPLE_ITEMS, "claude");
    expect(providerMatch.map((m) => m.page.id)).toEqual(["accounts"]);

    const skillMatch = filterSettingsNav(SETTINGS_PAGES, SAMPLE_ITEMS, "skill");
    expect(skillMatch.map((m) => m.page.id)).toEqual(["agents"]);
    expect(skillMatch[0].hits).toEqual(["Custom skills"]);

    const workspaceGroupMatch = filterSettingsNav(SETTINGS_PAGES, SAMPLE_ITEMS, "workspace");
    expect(workspaceGroupMatch.some((m) => m.page.id === "agents")).toBe(true);
    expect(workspaceGroupMatch.some((m) => m.page.id === "machines")).toBe(true);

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
        rowId: "notifications-timezone",
      },
      {
        pageId: "general",
        pageTitle: "General",
        groupLabel: "General",
        rowTitle: "Streamer mode",
        rowDetail: "Mask emails and paths while screen sharing.",
        rowId: "general-streamer",
      },
      {
        pageId: "accounts",
        pageTitle: "Accounts",
        groupLabel: "General",
        rowTitle: "Default per-task budget (USD)",
        rowDetail: "Pause autonomous turns at this spend cap.",
        rowId: "accounts-budget",
      },
      {
        pageId: "accounts",
        pageTitle: "Accounts",
        groupLabel: "General",
        rowTitle: "Unattended 5-hour usage stop (%)",
        rowDetail: "Pause unattended agents.",
        rowId: "accounts-quota-5h",
      },
      {
        pageId: "accounts",
        pageTitle: "Accounts",
        groupLabel: "General",
        rowTitle: "Unattended weekly usage stop (%)",
        rowDetail: "Pause unattended agents.",
        rowId: "accounts-quota-weekly",
      },
    ];

    expect(rankSearchItems(rows, "clock")[0]?.item.rowId).toBe("notifications-timezone");
    expect(rankSearchItems(rows, "obs")[0]?.item.rowId).toBe("general-streamer");
    expect(rankSearchItems(rows, "max cost")[0]?.item.rowId).toBe("accounts-budget");
    expect(rankSearchItems(rows, "five hour reserve")[0]?.item.rowId).toBe("accounts-quota-5h");
    expect(rankSearchItems(rows, "7-day allowance")[0]?.item.rowId).toBe("accounts-quota-weekly");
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

  test("machinesView: where the uberbot runs in plain words, the hub's checklist as it comes, and no internal names", () => {
    const tr = (_k: string, en: string, a: Record<string, string> = {}) => en.replace(/\{(\w+)\}/g, (_m, n) => a[n] ?? "");
    const base: MachinesHome = { kind: "local", name: "desk", online: true, queuedCount: 0, canMoveHere: false };
    expect(machinesView(null, "desk", tr)).toBeNull();

    // here, nothing to finish: says what runs here and what a Cloud VM is for
    const local = machinesView(base, "desk", tr)!;
    expect([local.where, local.kind, local.state.text, local.moveBack]).toEqual(["desk", "This computer", "Online", ""]);
    expect(local.detail).toContain("run on desk while it is on");
    expect(local.hint?.title).toBe("Keep assistant running while desk sleeps");
    expect(local.hint?.steps.map((h) => h.label)).toEqual(["1. Pair a Cloud VM", "2. Sign in your agents on it", "3. Move assistant there"]);
    expect(local.hint?.steps[2].note).toContain("Projects, KiCad, and hardware stay on desk.");

    // on the Cloud VM: what moved, what stayed, and the way back
    const cloud = machinesView({ ...base, kind: "boat", name: "cloud-vm", canMoveHere: true }, "desk", tr)!;
    expect([cloud.where, cloud.kind, cloud.moveBack]).toEqual(["cloud-vm", "Cloud VM", "Move Uberbot back to desk"]);
    expect(cloud.detail).toBe("Projects stay on desk; assistant runs always-on on your Cloud VM.");
    expect(cloud.hint).toBeNull();
    // an unnamed Cloud VM is still a Cloud VM
    expect(machinesView({ ...base, kind: "boat", name: "" }, "desk", tr)!.where).toBe("Cloud VM");
    expect(machinesView({ ...base, kind: "peer", name: "laptop" }, "desk", tr)!.kind).toBe("Your other computer");

    // away, moving, failed: the state and the reason replace the description
    const away = machinesView({ ...base, kind: "boat", name: "cloud-vm", online: false, queuedCount: 2 }, "desk", tr)!;
    expect([away.state.text, away.state.tone, away.detailTone]).toEqual(["Away", "warn", "warn"]);
    expect(away.detail).toContain("2 of your messages wait for it");
    const moving = machinesView({ ...base, moving: { to: "cloud-vm", state: "moving", step: "copying" } }, "desk", tr)!;
    expect([moving.state.text, moving.detail, moving.hint]).toEqual(["Moving", "Moving Uberbot to cloud-vm: copying", null]);
    const failed = machinesView({ ...base, moving: { to: "cloud-vm", state: "failed", note: "Claude Code is not signed in on cloud-vm" } }, "desk", tr)!;
    expect([failed.state.tone, failed.detail]).toEqual(["bad", "Uberbot did not move: Claude Code is not signed in on cloud-vm"]);

    // the hub's checklist and list are drawn as sent; junk is dropped; with steps the generic hint goes
    const withSteps = machinesView({
      ...base,
      steps: [{ label: "Set up cloud-vm", note: "cloud-vm is a Cloud VM of yours.", intro: true }, { label: "Paired with cloud-vm", step: "done" }, { label: "Sign in your agents on cloud-vm", note: "Codex is not signed in", step: "todo", tone: "warn" }, { label: "" }, null as never, { label: "Later", step: "wobble" }],
      machines: [{ name: "cloud-vm", kind: "Cloud VM", note: "Connected" }, { name: "" }],
    }, "desk", tr)!;
    expect(withSteps.steps).toEqual([
      { label: "Set up cloud-vm", note: "cloud-vm is a Cloud VM of yours.", mark: "", tone: "", intro: true },
      { label: "Paired with cloud-vm", note: "", mark: "done", tone: "", intro: false },
      { label: "Sign in your agents on cloud-vm", note: "Codex is not signed in", mark: "todo", tone: "warn", intro: false },
      { label: "Later", note: "", mark: "", tone: "", intro: false },
    ]);
    expect(withSteps.machines).toEqual([{ name: "cloud-vm", kind: "Cloud VM", note: "Connected", tone: "" }]);
    expect(withSteps.hint).toBeNull();

    // never the internal name, never "home" as a noun the person has to decode
    for (const v of [local, cloud, away, moving, failed, withSteps]) {
      const words = JSON.stringify(v);
      expect(/boat/i.test(words)).toBe(false);
      expect(/\bhome\b/i.test(words)).toBe(false);
    }
  });

  test("formatCloudProgress tracks all 5 onboarding phases, elapsed time, and actionable retry recovery", () => {
    expect(formatCloudProgress(null)).toBeNull();
    expect(formatCloudProgress({})).toBeNull();

    const booting = formatCloudProgress({
      phase: "booting",
      startedMs: 1_000_000,
      phaseMs: 1_018_500,
    })!;
    expect(booting.steps.map((s) => [s.id, s.state])).toEqual([
      ["signing_in", "done"],
      ["creating", "done"],
      ["booting", "active"],
      ["pairing", "todo"],
      ["ready", "todo"],
    ]);
    expect(booting.elapsedLabel).toBe("18s");
    expect(booting.canRetry).toBe(false);

    const failed = formatCloudProgress({
      phase: "failed",
      failed_phase: "pairing",
      startedMs: 1_000_000,
      phaseMs: 1_065_000,
      error: "Pairing timed out",
      retry: true,
      retry_action: "enterprise-vm-connect",
      retry_value: "vm-7",
    })!;
    expect(failed.isFailed).toBe(true);
    expect(failed.canRetry).toBe(true);
    expect(failed.steps[2].state).toBe("done");
    expect(failed.steps[3].state).toBe("failed");
    expect(failed.elapsedLabel).toBe("1m 05s");
    expect(failed.retryAction).toBe("enterprise-vm-connect");
    expect(failed.retryValue).toBe("vm-7");

    const ready = formatCloudProgress({ phase: "ready", startedMs: 1000, phaseMs: 42000 })!;
    expect(ready.isReady).toBe(true);
    expect(ready.steps.every((s) => s.state === "done")).toBe(true);
    expect(ready.elapsedLabel).toBe("41s");

    // Exact host cloudProgress contract: failedStep + elapsedMs + explicit action (empty action disables retry)
    const noPerm = formatCloudProgress({
      phase: "failed",
      failedStep: 1,
      elapsedMs: 4200,
      error: "Ask an admin to create a Cloud Hub.",
      action: "",
      actionValue: "",
    })!;
    expect(noPerm.isFailed).toBe(true);
    expect(noPerm.canRetry).toBe(false);
    expect(noPerm.steps[1].state).toBe("failed");
    expect(noPerm.elapsedLabel).toBe("4s");

    const wakeAct = formatCloudProgress({
      phase: "failed",
      failedStep: 2,
      elapsedMs: 22000,
      error: "Wake timed out.",
      action: "enterprise-vm-connect",
      actionValue: "vm-99",
    })!;
    expect(wakeAct.canRetry).toBe(true);
    expect(wakeAct.retryAction).toBe("enterprise-vm-connect");
    expect(wakeAct.retryValue).toBe("vm-99");
  });

  test("formatRemoteHubStatus surfaces sleeping wake-on-open, waking, and strips internal branding", () => {
    expect(formatRemoteHubStatus(null)).toBeNull();
    expect(formatRemoteHubStatus({ configured: false })).toBeNull();

    const sleeping = formatRemoteHubStatus({ configured: true, id: "vm-1", label: "Cloud Hub", status: "sleeping" })!;
    expect(sleeping.isSleeping).toBe(true);
    expect(sleeping.canWake).toBe(true);
    expect(sleeping.statusText).toContain("Sleeping");
    expect(sleeping.vmId).toBe("vm-1");

    const waking = formatRemoteHubStatus({ configured: true, label: "Cloud Hub", status: "waking" })!;
    expect(waking.isBusy).toBe(true);
    expect(waking.canWake).toBe(false);
    expect(waking.tone).toBe("accent");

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
