import { editorTarget } from "./editor";
import { SandboxSettings, type SandboxAct, type SandboxPage } from "./sandbox";
import {keybindPage} from "./keybinds";
// Grouped, searchable Web Settings modal:
// General (Appearance: Theme & Language), Agents and tools (AI providers),
// Connect (Devices & browser, Machines).
import { getLocale, t, trs } from "./i18n";
import { machineToolsLine, machineToolsLines } from "./machines-tools";
import { renderCloudCostCard, type CloudVmCostCardView } from "./cloud-cost-card";
import type { NoProviderNotice } from "./provider-notice";
import {
  BUDGET_PRESETS,
  QUOTA_PRESETS,
  SETTINGS_GROUPS,
  SETTINGS_PAGES,
  canonSettingsPage,
  filterSettingsNav,
  formatCloudProgress,
  formatEnterpriseAutolink,
  formatRemoteHubStatus,
  machinesView,
  parseBudgetUsd,
  parseQuotaStopPct,
  rankSearchItems,
  resolveTheme,
  settingRowSlug,
  type CloudProgressInput,
  type EnterpriseAutolinkStatus,
  type RemoteHubStatus,
  type SettingsGroupId,
  type SettingsPageId,
  type SettingsPageMeta,
  type SettingsSearchItem,
  type WebLocalePref,
  type WebThemePref,
} from "./settings-model";
import { buildTzOptions, createTzDropdown, detectBrowserZone } from "./tz-dropdown";
import { CHANGE_EVENT as STREAMER_EVENT, isStreamerOn, setStreamer as setStreamerPref } from "./streamer";
import {
  ringAudioPath,
  ringCountText,
  ringHeardText,
  ringStateText,
  type RingList,
  type RingNote,
  type RingText,
} from "./ring-model";
import { MachineSetup, type MachineSetupApi } from "./machine-setup";
import {
  renderFleetUpdateCard,
  renderSilentAutoUpdateSection,
  type FleetUpdateSnapshot,
} from "./fleet-update";
import type { HomeInfo } from "./ws";
import { AccountsPanel } from "./accounts";
import type { ActParams } from "./accounts-model";
import { renderPermissionsGrants, type PersonalApprovalGrantView } from "./permissions-grants";
import {
  areAllCategoriesOff,
  envKeyFor,
  errorKeyForRawCode,
  formatCountdown,
  displayDeviceName,
  formatRelativeTime,
  isCategoryOn,
  normalizeTimeoutValue,
  parsePushStatus,
  parsePushTest,
  PUSH_CATEGORIES,
  statusKeyFor,
  TIMEOUT_PRESETS,
  transportKeyFor,
  type PushStatusSnapshot,
  type PushTestResponse,
} from "./notify-model";

export interface SettingsRowButton {
  label: string;
  action: string;
  value: string;
  primary?: boolean;
  danger?: boolean;
}

export interface SettingsRow {
  title?: string;
  head?: string;
  text?: string;
  detail?: string;
  costCard?: CloudVmCostCardView;
  buttons?: SettingsRowButton[];
}

export interface SkillPageButton {
  label: string;
  action: string;
  value: string;
  on?: boolean;
}

export interface SkillPageField {
  name: string;
  hint: string;
  secret?: boolean;
  value: string;
  lines?: number;
}

export interface SkillPageRow {
  kind?: string;
  id?: string;
  label: string;
  note?: string;
  title?: string;
  sub?: string;
  meta?: string;
  badge?: string;
  tone?: string;
  text?: string;
  open?: boolean;
  compact?: boolean;
  in?: boolean;
  primary?: number;
  icon?: { text?: string; bg?: string } | string;
  pill?: { text: string; tone: string };
  press?: { action: string; value: string };
  toggle?: { on: boolean; action: string; value: string };
  buttons?: SkillPageButton[];
  fields?: SkillPageField[];
}

export interface SkillPageReply {
  rows: SkillPageRow[];
  ui: Record<string, string>;
  open_url?: string;
}

export type HubLimitKey =
  | "labs.kicad_code"
  | "eda.backend"
  | "person.tz"
  | "task.budget.default_usd"
  | "quota.stop.five_hour_pct"
  | "quota.stop.weekly_pct";

export interface HubLimitsSnapshot {
  budgetDefault?: string;
  quotaFiveHour?: string;
  quotaWeekly?: string;
  timeZone?: string;
  timeZoneAuto?: string;
  edaBackend?: string;
  kicadCodeSupported?: boolean;
  kicadCode?: boolean;
  tscircuitCli?: string;
}

export interface EnterpriseStatus {
  connected: boolean;
  url?: string;
  org_slug?: string;
  email?: string;
  org_name?: string;
  display_name?: string;
  connection_status?: string;
  error?: string;
  backup?: { at?: number; sent?: number; restored?: number; error?: string | null } | null;
  remote_hub?: RemoteHubStatus | null;
  cloudProgress?: CloudProgressInput | null;
  cloud_progress?: CloudProgressInput | null;
  autolink?: EnterpriseAutolinkStatus | null;
  sync_result?: { sent?: number; restored?: number } | null;
}

export interface SettingsCallbacks {
  onLoadDevices: () => Promise<SettingsRow[]>;
  onDevicesAct: (action: string, value: string) => Promise<void>;
  onOpenChange?: (open: boolean) => void;
  onLogout: () => Promise<void>;
  onMachineTerminal?: (link: string, name: string) => void;
  machineSetup?: MachineSetupApi;
  onGetHome?: () => HomeInfo | null;
  /** The name of the machine this browser talks to (the hub's own). */
  onGetHubName?: () => string;
  onGetNoProvider?: () => NoProviderNotice | null;
  onGetHostEditor?: () => Promise<string | null>;
  onGetThemePref?: () => WebThemePref;
  onSetThemePref?: (pref: WebThemePref) => void;
  onGetNotifySound?: () => boolean;
  onSetNotifySound?: (on: boolean) => void | Promise<void>;
  onTestNotifySound?: () => void;
  onGetHubTheme?: () => "dark" | "light";
  onGetLocalePref?: () => WebLocalePref;
  onSetLocalePref?: (pref: WebLocalePref) => void;
  /** Hub-synced limits & time zone (via `limits.get` / `limits.set` when supported by the hub). */
  onLoadLimits?: (editors?: boolean) => Promise<HubLimitsSnapshot>;
  onSetLimit?: (key: HubLimitKey, value: string) => Promise<HubLimitsSnapshot | void>;
  /** Time zone (empty = Automatic / hub-detected time zone). Only interactive when hub-backed. */
  onGetTimezone?: () => string;
  onSetTimezone?: (zone: string) => void | Promise<void>;
  /** Streamer mode toggle (browser-local, synced with bp.streamer / bp-streamer event). */
  onGetStreamer?: () => boolean;
  onSetStreamer?: (on: boolean) => void;
  /** Optional per-task USD budget & unattended 5h/weekly usage stop % thresholds (hub-backed). */
  onGetDefaultBudget?: () => string;
  onSetDefaultBudget?: (canonicalUsd: string) => void | Promise<void>;
  onGetQuotaStop5h?: () => string;
  onSetQuotaStop5h?: (canonicalPct: string) => void | Promise<void>;
  onGetQuotaStopWeekly?: () => string;
  onSetQuotaStopWeekly?: (canonicalPct: string) => void | Promise<void>;
  /** Settings › Ring: whether this hub lets a browser read the ring's recordings (feature `ringnotes`). */
  hasRing?: () => boolean;
  /** The recordings, newest first; `q` narrows them to what was said. */
  onRingList?: (q: string) => Promise<RingList>;
  /** Hear a recording again with the local engine or OpenAI. */
  onRingHear?: (note: string, engine: "local" | "openai") => Promise<void>;
  /** Settings › Skills: whether this hub exposes custom skills management (feature `skillsettings`). */
  hasSkills?: () => boolean;
  onSkillsPage?: (ui: Record<string, string>, fields: Record<string, string>) => Promise<SkillPageReply>;
  /** The hub wraps agent CLIs in an OS sandbox (data/1 feature "sandbox"). */
  hasSandbox?: () => boolean;
  onSandboxPage?: () => Promise<SandboxPage>;
  onSandboxAct?: SandboxAct;
  /** A sandbox setting changed here: what else shows it (a thread's shield) asks again. */
  onSandboxChanged?: () => void;
  onSkillsAct?: (action: string, value: string, ui: Record<string, string>, fields: Record<string, string>) => Promise<SkillPageReply>;
  /** Settings › MCP servers: hub-driven MCP server & OAuth 2.0 management (`mcp.page` / `mcp.page.act`). */
  hasMcp?: () => boolean;
  onMcpPage?: (ui: Record<string, string>, fields: Record<string, string>) => Promise<SkillPageReply>;
  onMcpAct?: (action: string, value: string, ui: Record<string, string>, fields: Record<string, string>, extra?: Record<string, string>) => Promise<SkillPageReply>;
  /** Backplane Cloud / Enterprise connection status & settings sync (never returns raw tokens). */
  onLoadEnterprise?: () => Promise<EnterpriseStatus>;
  /** Live approval grants list (`approval.grants.get` / `approval.grants.revoke`) shown under Settings › Permissions. */
  onGetApprovalGrants?: () => Promise<PersonalApprovalGrantView[]>;
  onRevokeApprovalGrant?: (id: string) => Promise<PersonalApprovalGrantView[]>;
  /** Opt-in Executive Focus / Chief-of-Staff settings (off by default). */
  onGetFocusSettings?: () => Promise<{ enabled: boolean; soloCalendar: boolean; rhythm: string }>;
  onSetFocusSetting?: (key: string, value: string) => Promise<{ enabled: boolean; soloCalendar: boolean; rhythm: string }>;
  /** Accounts on the connected hub (data/1 `accounts.page`, `account.view`, `account.act`): all three, or the page says they are managed in the apps. */
  onAccountsPage?: () => Promise<unknown>;
  onAccountView?: (profile: string) => Promise<unknown>;
  onAccountAct?: (params: ActParams) => Promise<unknown>;
  onSyncEnterprise?: () => Promise<EnterpriseStatus>;
  /** Fleet-wide update status, start, cancel, and silent background auto-update settings. */
  onFleetUpdateStatus?: () => Promise<FleetUpdateSnapshot>;
  onFleetUpdateStart?: (machines?: string[], providers?: string[], retryFailed?: boolean) => Promise<{ state?: FleetUpdateSnapshot; deduped?: boolean }>;
  onFleetUpdateCancel?: () => Promise<FleetUpdateSnapshot>;
  onFleetUpdateSettings?: (patch: { app?: boolean; providers?: boolean; peers?: boolean }) => Promise<FleetUpdateSnapshot>;
  /** This desktop hub's own link to the account: true links it again (Link, Reconnect), false unlinks it. */
  onEnterpriseLink?: (link: boolean) => Promise<EnterpriseStatus>;
  /** Where a note went: its thread. */
  onOpenThread?: (threadId: string) => void;
  /** Settings › Notifications: hub push status, actions, and test notification. */
  onLoadPushStatus?: () => Promise<unknown>;
  onNotifyAct?: (action: string, value: string, fields?: Record<string, string>) => Promise<void>;
  onPushTest?: (force: boolean) => Promise<unknown>;
}

/** A model text in the page's language. */
function ringT(x: RingText): string {
  return x.key ? t(x.key, x.fallback, x.vars) : x.fallback;
}

function makeNavIcon(kind: SettingsPageMeta["icon"]): SVGSVGElement {
  const ns = "http://www.w3.org/2000/svg";
  const svg = document.createElementNS(ns, "svg");
  svg.setAttribute("viewBox", "0 0 24 24");
  svg.setAttribute("width", "15");
  svg.setAttribute("height", "15");
  svg.setAttribute("fill", "none");
  svg.setAttribute("stroke", "currentColor");
  svg.setAttribute("stroke-width", "1.75");
  svg.setAttribute("stroke-linecap", "square");
  svg.setAttribute("stroke-linejoin", "miter");
  svg.setAttribute("aria-hidden", "true");

  const add = (tag: string, attrs: Record<string, string>) => {
    const el = document.createElementNS(ns, tag);
    for (const [k, v] of Object.entries(attrs)) el.setAttribute(k, v);
    svg.appendChild(el);
  };

  switch (kind) {
    case "sun":
      add("circle", { cx: "12", cy: "12", r: "4" });
      add("path", { d: "M12 2v2m0 16v2M4.93 4.93l1.41 1.41m11.32 11.32 1.41 1.41M2 12h2m16 0h2M4.93 19.07l1.41-1.41m11.32-11.32 1.41-1.41" });
      break;
    case "bell":
      add("path", { d: "M18 8A6 6 0 0 0 6 8c0 7-3 9-3 9h18s-3-2-3-9" });
      add("path", { d: "M13.73 21a2 2 0 0 1-3.46 0" });
      break;
    case "flask-conical":
      add("path", { d: "M8 2h8M10 2v8L4.7 20.5a1 1 0 0 0 .9 1.5h12.8a1 1 0 0 0 .9-1.5L14 10V2M7 16h10" });
      break;
    case "sliders":
      add("path", { d: "M4 21v-7M4 10V3M12 21v-9M12 8V3M20 21v-5M20 12V3M1 14h6M9 8h6M17 16h6" });
      break;
    case "cpu":
      add("rect", { x: "5", y: "5", width: "14", height: "14" });
      add("rect", { x: "9", y: "9", width: "6", height: "6" });
      add("path", { d: "M9 2v3m6-3v3M9 19v3m6-3v3M2 9h3m-3 6h3M19 9h3m-3 6h3" });
      break;
    case "zap":
      add("polygon", { points: "13 2 3 14 12 14 11 22 21 10 12 10 13 2" });
      break;
    case "link":
      add("path", { d: "M10 13a5 5 0 0 0 7.54.54l3-3a5 5 0 0 0-7.07-7.07l-1.72 1.71" });
      add("path", { d: "M14 11a5 5 0 0 0-7.54-.54l-3 3a5 5 0 0 0 7.07 7.07l1.71-1.71" });
      break;
    case "mic":
      add("rect", { x: "9", y: "2", width: "6", height: "12" });
      add("path", { d: "M5 11a7 7 0 0 0 14 0M12 18v4M8 22h8" });
      break;
    case "globe":
      add("circle", { cx: "12", cy: "12", r: "10" });
      add("path", { d: "M2 12h20M12 2a15.3 15.3 0 0 1 4 10 15.3 15.3 0 0 1-4 10 15.3 15.3 0 0 1-4-10 15.3 15.3 0 0 1 4-10z" });
      break;
    case "user":
      add("circle", { cx: "12", cy: "8", r: "4" });
      add("path", { d: "M4 21v-1a6 6 0 0 1 6-6h4a6 6 0 0 1 6 6v1" });
      break;
    case "bell":
      add("path", { d: "M18 8a6 6 0 0 0-12 0c0 7-3 9-3 9h18s-3-2-3-9M13.73 21a2 2 0 0 1-3.46 0" });
      break;
    case "info":
      add("circle", { cx: "12", cy: "12", r: "10" });
      add("path", { d: "M12 16v-4M12 8h.01" });
      break;
  }
  return svg;
}

function makeSearchIcon(): SVGSVGElement {
  const ns = "http://www.w3.org/2000/svg";
  const svg = document.createElementNS(ns, "svg");
  svg.setAttribute("viewBox", "0 0 24 24");
  svg.setAttribute("width", "13");
  svg.setAttribute("height", "13");
  svg.setAttribute("fill", "none");
  svg.setAttribute("stroke", "currentColor");
  svg.setAttribute("stroke-width", "1.75");
  svg.setAttribute("aria-hidden", "true");
  const c = document.createElementNS(ns, "circle");
  c.setAttribute("cx", "11");
  c.setAttribute("cy", "11");
  c.setAttribute("r", "7");
  const p = document.createElementNS(ns, "path");
  p.setAttribute("d", "m20 20-3.5-3.5");
  svg.append(c, p);
  return svg;
}

function groupLabel(id: SettingsGroupId, fallback: string): string {
  switch (id) {
    case "general":
      return t("gpui.settings.group.app", fallback);
    case "workspace":
      return t("gpui.settings.group.workspace", fallback);
    case "system":
      return t("gpui.settings.group.system", fallback);
  }
}

function pageTitle(id: SettingsPageId, fallback: string): string {
  switch (id) {
    case "general":
      return t("gpui.settings.group.general", fallback);
    case "accounts":
      return t("settings.accounts", fallback);
    case "enterprise":
      return fallback;
    case "notifications":
      return t("settings.notifications", fallback);
    case "agents":
      return t("gpui.settings.group.agents", fallback);
    case "voice":
      return t("settings.voice", fallback);
    case "labs":
    case "keybinds": return fallback;
    case "editors":
      return t("eda.editors", fallback);
    case "machines":
      return t("bots.machines", fallback);
    case "about":
      return t("settings.about", fallback);
  }
}

function pageHeaderTitle(meta: SettingsPageMeta): string {
  return t(`web.settings.${meta.id}.header`, meta.headerTitle || pageTitle(meta.id, meta.title));
}

function pageSubtitle(meta: SettingsPageMeta): string {
  if (meta.id === "notifications") return t("push.ui.page.subtitle", meta.subtitle);
  return t(`web.settings.${meta.id}.sub`, meta.subtitle);
}

export class SettingsModal {
  private enterpriseStatus: EnterpriseStatus | null = null;
  private accountsPanel: AccountsPanel | null = null;
  private approvalGrants: PersonalApprovalGrantView[] = [];
  private focusSettings: { enabled: boolean; soloCalendar: boolean; rhythm: string } = {
    enabled: false,
    soloCalendar: false,
    rhythm: "adaptive",
  };
  private fleetUpdate: FleetUpdateSnapshot | null = null;
  private fleetOptimistic = false;
  private enterpriseBusy = false;
  private enterpriseMsg: { text: string; bad: boolean } | null = null;
  private backdrop: HTMLElement;
  private titleEl: HTMLElement;
  private badgeEl: HTMLElement;
  private closeBtn: HTMLButtonElement;
  private navListEl: HTMLElement;
  private searchInput: HTMLInputElement;
  private searchClearBtn: HTMLButtonElement;
  private paneEl: HTMLElement;
  private cb: SettingsCallbacks;

  private ownerSetup?: MachineSetup;
  public resetMachineSetup(): void {
    this.ownerSetup?.dispose(); this.ownerSetup = undefined;
    if (this.openState && this.activePage === "machines") this.renderPane();
  }
  private openState = false;
  private activePage: SettingsPageId = "general";
  private advOpenPages = new Set<SettingsPageId>();
  private forceProviders = false;
  private query = "";
  private searchBrowseAll = false;
  private activeHitIdx = 0;
  private pendingScrollRow: string | null = null;
  private litRowId: string | null = null;
  private litTimer: number | null = null;

  private devicesLoaded = false;
  private devicesLoading = false;
  private devicesRows: SettingsRow[] = [];
  private devicesError = "";
  private loadGen = 0;

  private ringLoaded = false;
  private ringLoading = false;
  private ringList: RingList = { total: 0, notes: [], busy: "" };
  /** The page's own parts while it is on show, so a new answer changes their words in place (a recording that plays keeps playing). */
  private ringCountEl: HTMLElement | null = null;
  private ringErrorEl: HTMLElement | null = null;

  private pushStatus: PushStatusSnapshot | null = null;
  private pushLoading = false;
  private pushError = "";
  private pushGen = 0;
  private pushTestBusy = false;
  private pushTestResult: PushTestResponse | null = null;
  private pushTestError = "";
  private ringRows = new Map<string, { state: HTMLElement; words: HTMLElement; meta: HTMLElement; hear: HTMLButtonElement[] }>();
  /** The search the rows on show were drawn for. */
  private ringShownQuery = "";
  private ringError = "";
  /** The search as it was last sent, and as it is being typed. */
  private ringQuery = "";
  private ringDraft = "";
  private ringGen = 0;
  /** Notes this page asked to be heard again, until the hub says it is hearing one (or has had the time to). */
  private ringBusy = new Set<string>();
  private ringPolls = 0;
  private ringTimers: number[] = [];

  private skillsLoaded = false;
  private skillsLoading = false;
  private sandbox: SandboxSettings | null = null;
  private skillsRows: SkillPageRow[] = [];
  private skillsUi: Record<string, string> = {};
  private skillsFields: Record<string, string> = {};
  private skillsError = "";
  /** The hub refuses skill management to browsers (webpolicy: skill.page is Denied); said plainly instead of as an error. */
  private skillsDenied = false;
  private skillsGen = 0;

  private mcpLoaded = false;
  private mcpLoading = false;
  private mcpRows: SkillPageRow[] = [];
  private mcpUi: Record<string, string> = {};
  private mcpFields: Record<string, string> = {};
  private mcpError = "";
  private mcpGen = 0;
  private mcpPollTimer: number | null = null;

  private limitsLoaded = false;
  private limitsLoading = false;
  private limitsError = "";
  private limitsGen = 0;
  private hubLimits: HubLimitsSnapshot = {};

  private budgetDraft: string | null = null;
  private budgetError = "";
  private q5hDraft: string | null = null;
  private q5hError = "";
  private qwkDraft: string | null = null;
  private qwkError = "";

  constructor(root: HTMLElement, cb: SettingsCallbacks) {
    this.cb = cb;

    this.backdrop = document.createElement("div");
    this.backdrop.className = "bp-modal-backdrop bp-hidden";
    this.backdrop.setAttribute("data-testid", "settings-modal");

    const panel = document.createElement("div");
    panel.className = "bp-modal bp-settings-modal";
    panel.setAttribute("role", "dialog");
    panel.setAttribute("aria-modal", "true");
    panel.setAttribute("aria-labelledby", "bp-settings-title");

    const head = document.createElement("div");
    head.className = "bp-modal-head";
    const headTitle = document.createElement("div");
    headTitle.className = "bp-settings-head-title";
    this.titleEl = document.createElement("h2");
    this.titleEl.id = "bp-settings-title";
    this.titleEl.textContent = t("palette.settings", "Settings");
    this.badgeEl = document.createElement("span");
    this.badgeEl.className = "bp-settings-badge";
    this.badgeEl.textContent = "Browser";
    headTitle.append(this.titleEl, this.badgeEl);

    this.closeBtn = document.createElement("button");
    this.closeBtn.type = "button";
    this.closeBtn.className = "icon";
    this.closeBtn.textContent = "×";
    this.closeBtn.setAttribute("aria-label", t("common.close", "Close"));
    this.closeBtn.addEventListener("click", () => this.close());
    head.append(headTitle, this.closeBtn);

    const body = document.createElement("div");
    body.className = "bp-settings-body";

    const nav = document.createElement("aside");
    nav.className = "bp-settings-nav";

    const searchWrap = document.createElement("div");
    searchWrap.className = "bp-settings-search";
    const searchIcon = document.createElement("span");
    searchIcon.className = "bp-settings-search-icon";
    searchIcon.appendChild(makeSearchIcon());

    this.searchInput = document.createElement("input");
    this.searchInput.type = "text";
    this.searchInput.className = "bp-settings-search-input";
    this.searchInput.placeholder = "Search";
    this.searchInput.setAttribute("aria-label", "Search");
    this.searchInput.setAttribute("data-testid", "settings-search");

    this.searchClearBtn = document.createElement("button");
    this.searchClearBtn.type = "button";
    this.searchClearBtn.className = "bp-settings-search-clear bp-hidden";
    this.searchClearBtn.textContent = "×";
    this.searchClearBtn.title = "Clear search";
    this.searchClearBtn.setAttribute("aria-label", "Clear search");

    searchWrap.append(searchIcon, this.searchInput, this.searchClearBtn);

    this.navListEl = document.createElement("nav");
    this.navListEl.className = "bp-settings-nav-list";
    this.navListEl.setAttribute("aria-label", "Settings sections");

    nav.append(searchWrap, this.navListEl);

    this.paneEl = document.createElement("div");
    this.paneEl.className = "bp-settings-pane";

    body.append(nav, this.paneEl);
    panel.append(head, body);
    this.backdrop.appendChild(panel);

    this.backdrop.addEventListener("click", (e) => {
      if (e.target === this.backdrop) this.close();
    });

    this.searchInput.addEventListener("input", () => {
      this.query = this.searchInput.value;
      this.searchBrowseAll = this.query.trim().length > 0;
      this.activeHitIdx = 0;
      this.syncSearchClear();
      this.render();
    });

    this.searchInput.addEventListener("keydown", (e) => {
      const hits = this.query.trim() ? rankSearchItems(this.buildSearchItems(), this.query) : [];
      if (e.key === "ArrowDown" && hits.length > 0 && this.searchBrowseAll) {
        e.preventDefault();
        this.activeHitIdx = Math.min(this.activeHitIdx + 1, hits.length - 1);
        this.renderPane();
      } else if (e.key === "ArrowUp" && hits.length > 0 && this.searchBrowseAll) {
        e.preventDefault();
        this.activeHitIdx = Math.max(this.activeHitIdx - 1, 0);
        this.renderPane();
      } else if (e.key === "Enter") {
        if (hits.length > 0) {
          e.preventDefault();
          const chosen = hits[Math.min(this.activeHitIdx, hits.length - 1)]?.item;
          if (chosen) this.openSearchHit(chosen);
          return;
        }
        const matches = filterSettingsNav(SETTINGS_PAGES, this.buildSearchItems(), this.query);
        if (matches.length > 0) {
          e.preventDefault();
          this.activePage = matches[0].page.id;
          this.searchBrowseAll = false;
          this.render();
        }
      } else if (e.key === "Escape" && this.query.trim().length > 0) {
        e.preventDefault();
        e.stopPropagation();
        this.clearSearch();
      }
    });

    window.addEventListener("keydown", (e) => {
      if (!this.openState) return;
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "f") {
        e.preventDefault();
        e.stopPropagation();
        this.searchInput.focus();
        this.searchInput.select();
      }
    });

    this.searchClearBtn.addEventListener("click", () => {
      this.clearSearch();
      this.searchInput.focus();
    });

    root.appendChild(this.backdrop);
    window.addEventListener(STREAMER_EVENT, () => {
      if (this.openState && this.activePage === "general" && !(this.query.trim() && this.searchBrowseAll)) {
        this.renderPane();
      }
    });
  }

  public isOpen(): boolean {
    return this.openState;
  }

  public handleEscape(): void {
    if (!this.openState) return;
    if (this.query.trim().length > 0) {
      this.clearSearch();
      this.searchInput.focus();
    } else {
      this.close();
    }
  }

  public async open(page?: SettingsPageId | string): Promise<void> {
    this.openState = true;
    this.cb.onOpenChange?.(true);
    if (page) this.activePage = canonSettingsPage(page);
    this.backdrop.classList.remove("bp-hidden");
    this.render();
    void this.loadDevices();
    if (this.activePage === "voice") void this.loadRing();
    if (this.activePage === "agents") { void this.loadMcp(); void this.loadSkills(); void this.sandboxUi()?.refresh(); void this.loadApprovalGrants(); void this.loadFocusSettings(); }
    if (this.activePage === "editors" || this.activePage === "labs") void this.loadLimits();
    if (this.activePage === "accounts") { void this.accountsPanel?.load(); void this.loadLimits(); }
    if (this.activePage === "enterprise") { void this.loadEnterprise(); }
    if (this.activePage === "notifications") { void this.loadLimits(); void this.loadPushStatus(); }
    if (this.activePage === "machines" || this.activePage === "about") void this.loadFleetUpdate();
    window.setTimeout(() => {
      if (this.openState) this.searchInput.focus();
    }, 0);
  }

  public async openToAccounts(): Promise<void> {
    this.forceProviders = true;
    this.query = "";
    this.searchInput.value = "";
    this.searchBrowseAll = false;
    this.activeHitIdx = 0;
    this.pendingScrollRow = null;
    this.litRowId = null;
    if (this.litTimer !== null) {
      window.clearTimeout(this.litTimer);
      this.litTimer = null;
    }
    this.syncSearchClear();
    await this.open("accounts");
  }

  public close(): void {
    this.openState = false;
    this.resetMachineSetup();
    this.cb.onOpenChange?.(false);
    this.accountsPanel?.dispose();
    this.forceProviders = false;
    this.query = "";
    this.searchInput.value = "";
    this.searchBrowseAll = false;
    this.activeHitIdx = 0;
    this.pendingScrollRow = null;
    this.litRowId = null;
    if (this.litTimer !== null) {
      window.clearTimeout(this.litTimer);
      this.litTimer = null;
    }
    this.syncSearchClear();
    this.backdrop.classList.add("bp-hidden");
    for (const id of this.ringTimers) window.clearTimeout(id);
    this.ringTimers = [];
    this.ringBusy.clear();
    this.ringPolls = 0;
    // a recording stops with the page that plays it
    if (this.activePage === "voice") this.paneEl.replaceChildren();
  }

  public refreshLocale(): void {
    this.titleEl.textContent = t("palette.settings", "Settings");
    this.closeBtn.setAttribute("aria-label", t("common.close", "Close"));
    if (this.openState) this.render();
  }

  public async refresh(): Promise<void> {
    if (!this.openState) return;
    this.render();
    await this.loadDevices();
    if (this.activePage === "notifications") void this.loadPushStatus();
    if (this.activePage === "machines" || this.activePage === "about") void this.loadFleetUpdate();
  }

  private clearSearch(): void {
    this.query = "";
    this.searchInput.value = "";
    this.searchBrowseAll = false;
    this.activeHitIdx = 0;
    this.pendingScrollRow = null;
    this.litRowId = null;
    if (this.litTimer !== null) {
      window.clearTimeout(this.litTimer);
      this.litTimer = null;
    }
    this.syncSearchClear();
    this.render();
  }

  private syncSearchClear(): void {
    this.searchClearBtn.classList.toggle("bp-hidden", this.query.length === 0);
  }

  private async loadDevices(): Promise<void> {
    const gen = ++this.loadGen;
    this.devicesLoading = !this.devicesLoaded;
    if (this.devicesLoading && this.openState) this.renderPane();
    try {
      const rows = await this.cb.onLoadDevices();
      if (gen !== this.loadGen) return;
      this.devicesRows = rows;
      this.devicesError = "";
      this.devicesLoaded = true;
    } catch (e) {
      if (gen !== this.loadGen) return;
      const msg = e instanceof Error && e.message ? e.message : "Not available from a browser";
      this.devicesError = `${msg} — manage paired devices in Backplane › Settings › Devices on desktop or a paired phone.`;
      this.devicesRows = [];
      this.devicesLoaded = true;
    } finally {
      if (gen === this.loadGen) {
        this.devicesLoading = false;
        if (this.openState) this.render();
      }
    }
  }

  /** Settings › Ring: the recordings as the hub lists them now (the search as last sent). */
  private async loadRing(): Promise<void> {
    if (!this.cb.onRingList || !(this.cb.hasRing?.() ?? false)) return;
    const gen = ++this.ringGen;
    this.ringLoading = !this.ringLoaded;
    if (this.ringLoading) this.showRing();
    try {
      const list = await this.cb.onRingList(this.ringQuery);
      if (gen !== this.ringGen) return;
      this.ringList = list;
      this.ringError = "";
      // a note this page sent to be heard stays busy while the hub hears one; once it hears none, it is done (or was refused)
      if (!list.busy) this.ringBusy.clear();
      // the hub is hearing: read again until it is not (a bounded number of times)
      if (list.busy && this.openState && this.ringPolls < 40) {
        this.ringPolls++;
        this.ringLater(3000);
      } else if (!list.busy) {
        this.ringPolls = 0;
      }
    } catch (e) {
      if (gen !== this.ringGen) return;
      this.ringError = e instanceof Error && e.message ? e.message : t("web.ring.error", "Could not load recordings.");
    } finally {
      if (gen === this.ringGen) {
        this.ringLoaded = true;
        this.ringLoading = false;
        this.showRing();
      }
    }
  }

  /** The list is read again in `ms` (while Settings is open). */
  private ringLater(ms: number): void {
    const id = window.setTimeout(() => {
      this.ringTimers = this.ringTimers.filter((x) => x !== id);
      if (this.openState) void this.loadRing();
    }, ms);
    this.ringTimers.push(id);
  }

  private ringIsBusy(id: string): boolean {
    return this.ringBusy.has(id) || this.ringList.busy === id;
  }

  /**
   * The Ring page as it is now. The same notes as are on show: their words change in place, so a recording that plays keeps
   * playing and the search field keeps its caret. Other notes (a search, a new recording): the page is drawn again.
   */
  private showRing(): void {
    if (!this.openState || this.activePage !== "voice" || (this.query.trim() && this.searchBrowseAll)) return;
    const ids = this.ringList.notes.map((n) => n.id);
    const shown = Array.from(this.ringRows.keys());
    const same = this.ringCountEl?.isConnected === true && this.ringShownQuery === this.ringQuery
      && ids.length === shown.length && ids.every((id, i) => id === shown[i]);
    if (!same) {
      this.renderPane();
      return;
    }
    if (this.ringCountEl) this.ringCountEl.textContent = this.ringCountLine();
    if (this.ringErrorEl) {
      this.ringErrorEl.textContent = this.ringError;
      this.ringErrorEl.classList.toggle("bp-hidden", !this.ringError);
    }
    for (const n of this.ringList.notes) this.fillRingNote(n);
  }

  private ringCountLine(): string {
    return this.ringLoading
      ? t("web.ring.loading", "Loading recordings…")
      : ringT(ringCountText(this.ringList.total, this.ringList.notes.length, this.ringQuery));
  }

  /** A note's words, who heard them and where it is, into its row. */
  private fillRingNote(n: RingNote): void {
    const r = this.ringRows.get(n.id);
    if (!r) return;
    const busy = this.ringIsBusy(n.id);
    r.state.className = "bp-status-pill " + (busy ? "accent" : n.state === "sent" ? "ok" : n.state === "failed" ? "bad" : "warn");
    r.state.textContent = ringT(ringStateText(n.state, busy));
    r.words.className = "bp-ring-words" + (n.words ? "" : " bp-dim");
    r.words.textContent = n.words || t("web.ring.no.words", "(no words)");
    r.meta.textContent = [ringT(ringHeardText(n)), n.unsure, n.error].filter(Boolean).join(" · ");
    for (const b of r.hear) b.disabled = busy;
  }

  private async hearRing(note: string, engine: "local" | "openai"): Promise<void> {
    if (!this.cb.onRingHear || this.ringIsBusy(note)) return;
    this.ringBusy.add(note);
    this.ringError = "";
    this.showRing();
    try {
      await this.cb.onRingHear(note, engine);
      // the hub hears it in its own time: the list is read again shortly (and on, while the hub says it is hearing)
      this.ringPolls = 0;
      this.ringLater(1500);
    } catch (e) {
      this.ringBusy.delete(note);
      this.ringError = e instanceof Error && e.message ? e.message : t("web.ring.error", "Could not load recordings.");
      this.showRing();
    }
  }

  private buildSearchItems(): SettingsSearchItem[] {
    const home = this.cb.onGetHome?.() ?? null;
    const noProvider = this.cb.onGetNoProvider?.() ?? null;
    const generalLbl = groupLabel("general", "App");
    const workspaceLbl = groupLabel("workspace", "Workspace");
    const systemLbl = groupLabel("system", "System");
    const generalTitle = pageTitle("general", "General");
    const accountsTitle = pageTitle("accounts", "Accounts");
    const enterpriseTitle = pageTitle("enterprise", "Enterprise");
    const notificationsTitle = pageTitle("notifications", "Notifications");
    const agentsTitle = pageTitle("agents", "Agents");
    const voiceTitle = pageTitle("voice", "Voice");
    const machinesTitle = pageTitle("machines", "Machines");
    const aboutTitle = pageTitle("about", "About");
    const items: SettingsSearchItem[] = [
      {
        pageId: "general",
        pageTitle: generalTitle,
        groupLabel: generalLbl,
        rowTitle: t("settings.theme", "Theme"),
        rowDetail: "Auto, Dark, or Light for this browser.",
        rowId: "general-theme",
        keywords: ["theme", "dark", "light", "dark mode", "light mode", "auto", "appearance", "colors", "colours"],
      },
      {
        pageId: "general",
        pageTitle: generalTitle,
        groupLabel: generalLbl,
        rowTitle: t("settings.lang", "Language"),
        rowDetail: "Interface language for this browser.",
        rowId: "general-language",
        keywords: ["locale", "english", "espanol", "japanese", "language", "font size", "scale"],
      },
      {
        pageId: "general",
        pageTitle: generalTitle,
        groupLabel: generalLbl,
        rowTitle: t("settings.streamer", "Streamer mode"),
        rowDetail: "Mask accounts, projects, paths, addresses and keys in drafts, messages and terminals. Hardware drawings stay visible." + (/Mac/.test(navigator.platform) ? " · ⌘⌥⇧S" : " · Ctrl+Alt+Shift+S"),
        rowId: "general-streamer",
        keywords: ["streamer", "privacy", "mask", "hide", "redact", "screen share", "recording", "obs"],
      },
      {
        pageId: "accounts",
        pageTitle: accountsTitle,
        groupLabel: generalLbl,
        rowTitle: noProvider ? trs(noProvider.head) : "Provider connections",
        rowDetail: "Connect Claude, Codex, Antigravity, or Google accounts.",
        rowId: "accounts-providers",
        keywords: ["accounts", "api key", "token", "secret", "credentials", "claude", "codex", "antigravity", "grok", "openai", "signin", "providers"],
      },
      {
        pageId: "accounts",
        pageTitle: accountsTitle,
        groupLabel: generalLbl,
        rowTitle: "Default per-task budget (USD)",
        rowDetail: "Pause autonomous turns at this spend cap.",
        rowId: "accounts-budget",
        keywords: ["budget", "spend", "limit", "cost", "cap", "max cost", "task budget", "money", "dollars", "tokens", "unlimited"],
      },
      {
        pageId: "accounts",
        pageTitle: accountsTitle,
        groupLabel: generalLbl,
        rowTitle: "Unattended 5-hour usage stop (%)",
        rowDetail: "Pause unattended runs at this 5-hour usage limit.",
        rowId: "accounts-quota-5h",
        keywords: ["quota", "usage", "limit", "5-hour", "five hour", "reserve", "unattended", "autonomous", "routine", "swarm", "pause", "stop", "percent", "threshold", "allowance"],
      },
      {
        pageId: "accounts",
        pageTitle: accountsTitle,
        groupLabel: generalLbl,
        rowTitle: "Unattended weekly usage stop (%)",
        rowDetail: "Pause unattended runs at this weekly usage limit.",
        rowId: "accounts-quota-weekly",
        keywords: ["quota", "usage", "limit", "weekly", "7-day", "seven day", "reserve", "unattended", "autonomous", "routine", "swarm", "pause", "stop", "percent", "threshold", "allowance"],
      },
      {
        pageId: "enterprise",
        pageTitle: enterpriseTitle,
        groupLabel: generalLbl,
        rowTitle: "Enterprise & Cloud",
        rowDetail: "SSO sign-in, desktop hub autolink, and cloud sync.",
        rowId: "enterprise-status",
        keywords: ["enterprise", "cloud", "sso", "autolink", "sync", "remote", "hub", "hubs"],
      },
      {
        pageId: "notifications",
        pageTitle: notificationsTitle,
        groupLabel: generalLbl,
        rowTitle: t("settings.notify.sound", "Notification sounds"),
        rowDetail: "Chime when an item needs attention.",
        rowId: "notifications-sound",
        keywords: ["sound", "chime", "audio", "alert", "ding", "mute", "notifications"],
      },
      {
        pageId: "notifications",
        pageTitle: notificationsTitle,
        groupLabel: generalLbl,
        rowTitle: t("settings.timezone", "Time zone"),
        rowDetail: "Time zone for schedules and quiet hours.",
        rowId: "notifications-timezone",
        keywords: ["timezone", "time zone", "clock", "utc", "gmt", "dst", "iana", "offset", "night", "quiet hours"],
      },
      {
        pageId: "agents",
        pageTitle: agentsTitle,
        groupLabel: workspaceLbl,
        rowTitle: "Permissions",
        rowDetail: "Tool approvals granted without prompting.",
        rowId: "agents-permissions",
        keywords: ["permissions", "grants", "approval", "approvals", "revoke", "allow", "tool"],
      },
      {
        pageId: "agents",
        pageTitle: agentsTitle,
        groupLabel: workspaceLbl,
        rowTitle: trs("Sandbox"),
        rowDetail: trs("What agent CLIs may write, read and reach on this machine."),
        rowId: "agents-sandbox",
        keywords: ["sandbox", "shield", "bwrap", "bubblewrap", "landlock", "seatbelt", "strict", "workspace", "writable", "isolation", "network"],
      },
      {
        pageId: "agents",
        pageTitle: agentsTitle,
        groupLabel: workspaceLbl,
        rowTitle: t("settings.skills.custom", "Custom skills"),
        rowDetail: "Custom SKILL.md workflows and built-in skills.",
        rowId: "agents-skills",
        keywords: ["skill", "skills", "custom", "skill.md", "bundled", "workflow", "autocomplete"],
      },
      {
        pageId: "voice",
        pageTitle: voiceTitle,
        groupLabel: workspaceLbl,
        rowTitle: "Ring & recordings",
        rowDetail: "Voice notes and recordings from Pebble Index.",
        rowId: "voice-recordings",
        keywords: ["ring", "pebble", "voice", "mic", "microphone", "dictation", "note", "recording", "play", "hear", "transcribe"],
      },
      {
        pageId: "machines",
        pageTitle: machinesTitle,
        groupLabel: workspaceLbl,
        rowTitle: "Assistant home",
        rowDetail: home?.name ? `${home.name}` : "Where your assistant runs and what stays local.",
        rowId: "machines-linked",
        keywords: ["cloud vm", "cloud", "vm", "assistant", "always-on", "home", "move", "online", "away", "queued", "machine", "pair", "server"],
      },
      {
        pageId: "machines",
        pageTitle: machinesTitle,
        groupLabel: workspaceLbl,
        rowTitle: "Paired devices",
        rowDetail: this.devicesRows.map((r) => `${r.title || r.head || ""} ${r.detail || r.text || ""}`).join(" ") || "Paired phones and browsers on this hub.",
        rowId: "machines-paired",
        keywords: ["phone", "pair", "pair phone", "qr code", "revoke", "browser", "proxy", "network"],
      },
      {
        pageId: "machines",
        pageTitle: machinesTitle,
        groupLabel: workspaceLbl,
        rowTitle: "Sign out this browser",
        rowDetail: "Revoke this browser's session cookie.",
        rowId: "machines-this-browser",
        keywords: ["logout", "sign out", "session", "cookie"],
      },
      {
        pageId: "about",
        pageTitle: aboutTitle,
        groupLabel: systemLbl,
        rowTitle: "Hub connection",
        rowDetail: "Browser client and connection diagnostics.",
        rowId: "about-connection",
        keywords: ["about", "version", "updates", "diagnostics", "privacy", "status"],
      },
    ];
    for (const r of this.devicesRows) {
      const title = r.title || r.head || "";
      if (title) {
        items.push({
          pageId: "machines",
          pageTitle: machinesTitle,
          groupLabel: workspaceLbl,
          rowTitle: title,
          rowDetail: r.detail || r.text || "",
          rowId: `machines-row-${settingRowSlug(title)}`,
          keywords: ["paired", "device"],
        });
      }
    }
    return items;
  }

  private render(): void {
    this.renderNav();
    this.renderPane();
  }

  private renderNav(): void {
    const frag = document.createDocumentFragment();
    const matches = filterSettingsNav(SETTINGS_PAGES, this.buildSearchItems(), this.query);
    const noProvider = this.cb.onGetNoProvider?.() ?? null;
    const home = this.cb.onGetHome?.() ?? null;

    if (matches.length === 0) {
      const empty = document.createElement("div");
      empty.className = "bp-settings-nav-empty";
      empty.setAttribute("data-testid", "settings-nav-empty");
      empty.textContent = "No matching settings";
      frag.appendChild(empty);
      this.navListEl.replaceChildren(frag);
      return;
    }

    let lastGroup = "";
    for (const match of matches) {
      const p = match.page;
      if (p.group !== lastGroup) {
        lastGroup = p.group;
        const g = SETTINGS_GROUPS.find((x) => x.id === p.group);
        if (g) {
          const head = document.createElement("div");
          head.className = "bp-settings-group";
          head.textContent = groupLabel(g.id, g.label);
          frag.appendChild(head);
        }
      }

      const btn = document.createElement("button");
      btn.type = "button";
      const isSelected = !this.searchBrowseAll && p.id === this.activePage;
      btn.className = "bp-settings-nav-item" + (isSelected ? " active" : "");
      btn.setAttribute("data-testid", `settings-nav-${p.id}`);

      const rowTop = document.createElement("div");
      rowTop.className = "bp-settings-nav-row";

      const iconWrap = document.createElement("span");
      iconWrap.className = "bp-settings-nav-icon";
      iconWrap.appendChild(makeNavIcon(p.icon));

      const label = document.createElement("span");
      label.className = "bp-settings-nav-label";
      label.textContent = pageTitle(p.id, p.title);

      rowTop.append(iconWrap, label);

      if (p.id === "accounts" && (noProvider || this.forceProviders)) {
        const dot = document.createElement("span");
        dot.className = "bp-settings-nav-dot warn";
        dot.title = "Action needed";
        rowTop.appendChild(dot);
      } else if (p.id === "machines" && home && (home.moving?.state === "failed" || !home.online)) {
        const dot = document.createElement("span");
        dot.className = "bp-settings-nav-dot " + (home.moving?.state === "failed" ? "bad" : "warn");
        dot.title = home.moving?.state === "failed" ? "Move failed" : "Offline";
        rowTop.appendChild(dot);
      }

      btn.appendChild(rowTop);

      if (match.hits.length > 0) {
        for (const hit of match.hits) {
          const hitEl = document.createElement("div");
          hitEl.className = "bp-settings-hit";
          hitEl.textContent = hit;
          btn.appendChild(hitEl);
        }
      }

      btn.addEventListener("click", () => {
        this.activePage = p.id;
        this.searchBrowseAll = false;
        this.litRowId = null;
        this.render();
        if (p.id === "voice") void this.loadRing();
        if (p.id === "agents") { void this.loadMcp(); void this.loadSkills(); void this.sandboxUi()?.refresh(); void this.loadApprovalGrants(); void this.loadFocusSettings(); }
        if (p.id === "editors" || p.id === "labs") void this.loadLimits();
    if (p.id === "accounts") { void this.accountsPanel?.load(); void this.loadLimits(); }
        if (p.id === "enterprise") void this.loadEnterprise();
        if (p.id === "notifications") { void this.loadLimits(); void this.loadPushStatus(); }
        if (p.id === "machines" || p.id === "about") void this.loadFleetUpdate();
      });
      frag.appendChild(btn);
    }

    this.navListEl.replaceChildren(frag);
    // narrow layout: the pages are one row of tabs, so keep the chosen one in view
    const chosen = this.navListEl.querySelector<HTMLElement>(".bp-settings-nav-item.active");
    if (chosen && this.navListEl.scrollWidth > this.navListEl.clientWidth) {
      this.navListEl.scrollLeft = Math.max(0, chosen.offsetLeft - (this.navListEl.clientWidth - chosen.offsetWidth) / 2);
    }
  }

  private openSearchHit(item: SettingsSearchItem): void {
    this.activePage = item.pageId;
    this.searchBrowseAll = false;
    if (item.rowId) this.advOpenPages.add(item.pageId);
    this.pendingScrollRow = item.rowId ?? null;
    this.litRowId = item.rowId ?? null;
    if (this.litTimer !== null) {
      window.clearTimeout(this.litTimer);
      this.litTimer = null;
    }
    this.render();
    if (item.pageId === "voice") void this.loadRing();
    if (item.pageId === "agents") { void this.loadMcp(); void this.loadSkills(); void this.sandboxUi()?.refresh(); void this.loadApprovalGrants(); void this.loadFocusSettings(); }
    if (item.pageId === "editors" || item.pageId === "labs") void this.loadLimits();
    if (item.pageId === "accounts") { void this.accountsPanel?.load(); void this.loadLimits(); }
    if (item.pageId === "enterprise") void this.loadEnterprise();
    if (item.pageId === "notifications") { void this.loadLimits(); void this.loadPushStatus(); }
    if (item.pageId === "machines" || item.pageId === "about") void this.loadFleetUpdate();
    if (this.litRowId) {
      const litId = this.litRowId;
      this.litTimer = window.setTimeout(() => {
        this.litTimer = null;
        if (this.litRowId === litId) {
          this.litRowId = null;
          this.paneEl.querySelectorAll(".bp-settings-row-lit").forEach((el) => el.classList.remove("bp-settings-row-lit"));
        }
      }, 1500);
    }
  }

  private sandboxUi(): SandboxSettings | null {
    if (!this.cb.onSandboxPage || !this.cb.onSandboxAct || !(this.cb.hasSandbox?.() ?? false)) return null;
    this.sandbox ??= new SandboxSettings(this.cb.onSandboxPage, this.cb.onSandboxAct, () => this.cb.onSandboxChanged?.());
    return this.sandbox;
  }

  private applyRowHighlight(rowEl: HTMLElement, rowId: string): void {
    rowEl.setAttribute("data-setting-row", rowId);
    if (this.litRowId === rowId) rowEl.classList.add("bp-settings-row-lit");
  }

  private renderPane(): void {
    const frag = document.createDocumentFragment();
    const q = this.query.trim();
    const active = document.activeElement;
    const edit = active instanceof HTMLInputElement && this.ownerSetup?.root.contains(active) ? active : null;

    if (this.activePage !== "machines" || q && this.searchBrowseAll || !this.cb.machineSetup?.allowed()) {
      this.ownerSetup?.dispose(); this.ownerSetup = undefined;
    }
    if (q && this.searchBrowseAll) {
      this.renderSearchResults(frag, q);
      this.paneEl.replaceChildren(frag);
      return;
    }

    const meta = SETTINGS_PAGES.find((p) => p.id === this.activePage) ?? SETTINGS_PAGES[0];
    const header = document.createElement("div");
    header.className = "bp-settings-pane-head";
    const h3 = document.createElement("h3");
    h3.textContent = pageHeaderTitle(meta);
    const sub = document.createElement("div");
    sub.className = "bp-settings-pane-sub";
    sub.textContent = pageSubtitle(meta);
    header.append(h3, sub);
    frag.appendChild(header);

    switch (meta.id) {
      case "general":
        this.renderAppearancePage(frag);
        break;
      case "accounts":
        this.renderProvidersPage(frag);
        this.appendGroupHeading(frag, "Limits & budgets");
        this.renderLimitsPage(frag);
        break;
      case "enterprise":
        this.renderEnterprisePage(frag);
        break;
      case "notifications":
        this.renderNotificationsPage(frag);
        break;
      case "agents":
        this.appendGroupHeading(frag, trs("Executive Focus"));
        this.renderFocusSettingsPage(frag);
        if (this.sandboxUi()) {
          this.appendGroupHeading(frag, trs("Sandbox"));
          const sec = this.sandboxUi()!.render();
          this.applyRowHighlight(sec, "agents-sandbox");
          frag.appendChild(sec);
        }
        this.appendGroupHeading(frag, "Permissions");
        this.renderPermissionsPage(frag);
        this.appendGroupHeading(frag, "MCP servers");
        this.renderMcpPage(frag);
        this.appendGroupHeading(frag, "Skills");
        this.renderSkillsPage(frag);
        break;
      case "voice":
        this.renderRingPage(frag);
        break;
      case "keybinds": frag.append(keybindPage(trs)); break;
      case "labs": {
        const available = this.hubLimits.kicadCodeSupported === true;
        const note = this.limitsError || (this.limitsLoading ? "Loading…" : available
          ? "Let agents use sandboxed JavaScript to inspect KiCad designs and apply a batch of edits. Start a new thread to use it."
          : "Requires a Linux x86-64 or ARM64 hub with sandbox support.");
        const row = this.makeSwitchRow("KiCad Code Mode", note, this.hubLimits.kicadCode === true,
          "kicad-code", "kicad-code", async next => {
            sw.disabled = true;
            await this.saveHubLimit("labs.kicad_code", next ? "on" : "off");
            this.renderPane();
          });
        const sw = row.querySelector("button")!;
        sw.disabled = !available || !this.cb.onSetLimit;
        const badge = document.createElement("span");
        badge.className = "bp-settings-beta";
        badge.textContent = "Beta";
        row.querySelector(".bp-settings-row-title")!.append(badge);
        frag.append(row);
        break;
      }
      case "editors": {
        frag.appendChild(this.makeSegmentedRow(t("eda.backend", "EDA backend"),
          t("eda.backend.detail", "Use either automatically, or prefer one when a project has both."),
          [{value:"auto", label:t("eda.auto", "Either (auto)")}, {value:"kicad", label:"KiCad"}, {value:"tscircuit", label:"tscircuit"}],
          this.hubLimits.edaBackend || "auto", "eda", "eda-backend", async value => {
            await this.saveHubLimit("eda.backend", value);
            this.renderPane();
          }));
        const row = document.createElement("div");
        row.className = "bp-settings-row";
        const label = document.createElement("strong");
        label.textContent = "tscircuit CLI";
        const status = document.createElement("span");
        label.style.whiteSpace = "nowrap";
        const full = this.hubLimits.tscircuitCli || "…";
        const [path, version] = full.split(" · ");
        status.title = full;
        status.textContent = version && path.length > 48 ? path.slice(0, 20) + "…" + path.slice(-26) : path;
        if (version) {
          const chip = document.createElement("code");
          chip.textContent = version;
          chip.style.marginInlineStart = "0.75em";
          status.append(chip);
        }
        row.append(label, status);
        frag.appendChild(row);
        break;
      }
      case "machines":
        frag.appendChild(
          renderFleetUpdateCard(this.fleetUpdate, this.fleetOptimistic, {
            onStart: (machines, providers, retryFailed) => { void this.startFleetUpdate(machines, providers, retryFailed); },
            onCancel: () => { void this.cancelFleetUpdate(); },
          }),
        );
        this.renderHomePage(frag);
        this.appendGroupHeading(frag, "Devices & browser");
        this.renderDevicesPage(frag);
        break;
      case "about":
        this.renderAboutPage(frag);
        break;
    }

    this.paneEl.replaceChildren(frag);
    if (edit?.isConnected) edit.focus({preventScroll:true});
    if (this.pendingScrollRow) {
      const targetId = this.pendingScrollRow;
      this.pendingScrollRow = null;
      const target = this.paneEl.querySelector<HTMLElement>(`[data-setting-row="${targetId}"]`);
      if (target) target.scrollIntoView({ behavior: "smooth", block: "center" });
    }
  }

  private renderSearchResults(frag: DocumentFragment, q: string): void {
    const hits = rankSearchItems(this.buildSearchItems(), q);
    const header = document.createElement("div");
    header.className = "bp-settings-pane-head";
    const h3 = document.createElement("h3");
    h3.textContent = hits.length === 0 ? `Nothing matches “${q}”` : "Search results";
    const sub = document.createElement("div");
    sub.className = "bp-settings-pane-sub";
    sub.textContent = hits.length === 0
      ? "Try a plainer word: theme, time zone, streamer, budget, language, providers, voice, sign out, devices or home."
      : `${hits.length} matching ${hits.length === 1 ? "setting" : "settings"} for “${q}”`;
    header.append(h3, sub);
    frag.appendChild(header);

    if (hits.length === 0) return;

    const activeIdx = Math.min(this.activeHitIdx, hits.length - 1);
    const list = document.createElement("div");
    list.className = "bp-settings-section";
    hits.forEach((match, idx) => {
      const btn = document.createElement("button");
      btn.type = "button";
      btn.className = "bp-settings-hit-row" + (idx === activeIdx ? " active" : "");
      if (match.item.rowId) btn.setAttribute("data-testid", `settings-hit-${match.item.rowId}`);

      const top = document.createElement("div");
      top.className = "bp-settings-hit-top";
      const titleWrap = document.createElement("span");
      titleWrap.className = "bp-settings-hit-title-wrap";
      const title = document.createElement("span");
      title.className = "bp-settings-hit-title";
      title.textContent = match.item.rowTitle;
      titleWrap.appendChild(title);
      if (match.why) {
        const why = document.createElement("span");
        why.className = "bp-settings-hit-why";
        why.textContent = `matches “${match.why}”`;
        titleWrap.appendChild(why);
      }
      const page = document.createElement("span");
      page.className = "bp-settings-hit-page";
      page.textContent = match.item.pageTitle;
      top.append(titleWrap, page);
      btn.appendChild(top);

      if (match.item.rowDetail) {
        const detail = document.createElement("div");
        detail.className = "bp-settings-hit-detail";
        detail.textContent = match.item.rowDetail;
        btn.appendChild(detail);
      }

      btn.addEventListener("click", () => this.openSearchHit(match.item));
      list.appendChild(btn);
    });
    frag.appendChild(list);
  }

  private appendGroupHeading(frag: DocumentFragment, label: string): void {
    const h = document.createElement("div");
    h.className = "bp-settings-group-heading";
    h.textContent = label;
    frag.appendChild(h);
  }

  private appendAdvancedFold(frag: DocumentFragment, pageId: SettingsPageId, count: number, build: (body: HTMLElement) => void): void {
    const wrap = document.createElement("div");
    wrap.className = "bp-settings-adv";
    const open = this.advOpenPages.has(pageId);
    const btn = document.createElement("button");
    btn.type = "button";
    btn.className = "bp-settings-adv-toggle" + (open ? " open" : "");
    btn.setAttribute("data-testid", `settings-adv-${pageId}`);
    btn.setAttribute("aria-expanded", String(open));
    btn.innerHTML = `<span class="bp-settings-adv-chev">${open ? "▾" : "▸"}</span><span class="bp-settings-adv-label">Advanced</span><span class="bp-settings-adv-count">${count}</span>`;
    btn.addEventListener("click", () => {
      if (this.advOpenPages.has(pageId)) this.advOpenPages.delete(pageId);
      else this.advOpenPages.add(pageId);
      this.renderPane();
    });
    wrap.appendChild(btn);
    if (open) {
      const body = document.createElement("div");
      body.className = "bp-settings-adv-body";
      build(body);
      wrap.appendChild(body);
    }
    frag.appendChild(wrap);
  }

  private renderAppearancePage(frag: DocumentFragment, onlyRows?: Set<string>): void {
    const card = document.createElement("div");
    card.className = "bp-settings-card";
    const themePref = this.cb.onGetThemePref?.() ?? "auto";
    const hubTheme = this.cb.onGetHubTheme?.() ?? "dark";
    const resolvedTheme = resolveTheme(themePref, hubTheme);
    const localePref = this.cb.onGetLocalePref?.() ?? "auto";
    const themeTitle = t("settings.theme", "Theme");
    const langTitle = t("settings.lang", "Language");

    if (!onlyRows || onlyRows.has(themeTitle)) {
      const darkLabel = t("settings.theme.dark", "Dark");
      const lightLabel = t("settings.theme.light", "Light");
      const themeDesc = themePref === "auto"
        ? `Following hub theme (${hubTheme === "light" ? lightLabel : darkLabel}).`
        : `${resolvedTheme === "light" ? lightLabel : darkLabel} in this browser.`;

      card.appendChild(this.makeSegmentedRow(
        themeTitle,
        themeDesc,
        [
          { value: "auto", label: "Auto" },
          { value: "dark", label: darkLabel },
          { value: "light", label: lightLabel },
        ],
        themePref,
        "settings-theme",
        "general-theme",
        (next) => {
          this.cb.onSetThemePref?.(next as WebThemePref);
          this.render();
        },
      ));
    }

    if (!onlyRows || onlyRows.has("Open in Editor")) {
      const target = editorTarget();
      const pick = (next: string) => {
        try { localStorage.setItem("bp.editor", next); } catch { return; }
        this.render();
      };
      const row = this.makeSegmentedRow(
        "Open in Editor", "Set the host editor or custom command in desktop Settings → General. Local handlers need the same path on this computer.",
        [{ value: "host", label: "Host desktop" }, { value: "local", label: "Local URI handler" }],
        target === "host" ? "host" : "local", "settings-editor", "general-editor",
        next => pick(next === "host" ? "host" : "vscode"),
      );
      card.appendChild(row);
      if (target === "host") {
        const label = row.querySelector('[data-testid="settings-editor-host"]');
        if (label) this.cb.onGetHostEditor?.().then(name => {
          label.textContent = name ? "Host · " + name : "Host · unavailable";
        }).catch(() => {});
      } else {
        card.appendChild(this.makeSegmentedRow(
          "Local editor", "Uses the selected application’s registered URI handler.",
          [
            { value: "vscode", label: "VS Code" },
            { value: "vscode-insiders", label: "Insiders" },
            { value: "cursor", label: "Cursor" },
            { value: "windsurf", label: "Windsurf" },
            { value: "zed", label: "Zed" },
          ],
          target, "settings-local-editor", "general-local-editor", pick,
        ));
      }
    }

    if (!onlyRows || onlyRows.has(langTitle)) {
      card.appendChild(this.makeSegmentedRow(
        langTitle,
        "Interface language for this browser.",
        [
          { value: "auto", label: t("settings.lang.auto", "Automatic") },
          { value: "en", label: t("settings.lang.en", "English") },
          { value: "es", label: t("settings.lang.es", "Español") },
          { value: "ja", label: t("settings.lang.ja", "日本語") },
        ],
        localePref,
        "settings-locale",
        "general-language",
        (next) => {
          this.cb.onSetLocalePref?.(next as WebLocalePref);
          this.render();
        },
      ));
    }

    const streamerTitle = t("settings.streamer", "Streamer mode");
    if (!onlyRows || onlyRows.has(streamerTitle)) {
      const streamerOn = this.getStreamer();
      const streamerRow = this.makeSwitchRow(
        streamerTitle,
        "Mask accounts, projects, paths, addresses and keys in drafts, messages and terminals. Hardware drawings stay visible." + (/Mac/.test(navigator.platform) ? " · ⌘⌥⇧S" : " · Ctrl+Alt+Shift+S"),
        streamerOn,
        "settings-streamer",
        "general-streamer",
        (next) => {
          this.setStreamer(next);
          this.render();
        },
      );
      const example = document.createElement("div");
      example.className = "bp-settings-row-detail";
      example.textContent = "Preview · sam@example.org · /home/sam/board";
      if (streamerOn) {
        const counts = document.createElement("span");
        counts.className = "bp-streamer-counts";
        counts.textContent = "…";
        example.append(document.createElement("br"), "Projects / accounts / groups · ", counts);
      }
      streamerRow.querySelector(".bp-settings-row-info")!.append(example);
      card.appendChild(streamerRow);
    }
    if (card.childElementCount > 0) {
      if (!onlyRows) this.appendGroupHeading(frag, "This browser");
      frag.appendChild(card);
    }
  }

  private renderEnterprisePage(frag: DocumentFragment): void {
    const sec = document.createElement("section");
    sec.className = "bp-settings-section";
    sec.setAttribute("data-testid", "settings-enterprise");
    this.renderEnterpriseCard(sec);
    frag.appendChild(sec);
  }

  private renderAboutPage(frag: DocumentFragment): void {
    frag.appendChild(
      renderFleetUpdateCard(
        this.fleetUpdate,
        this.fleetOptimistic,
        {
          onStart: (machines, providers) => { void this.startFleetUpdate(machines, providers); },
          onCancel: () => { void this.cancelFleetUpdate(); },
          onOpenMachines: () => { void this.open("machines"); },
        },
        true,
      ),
    );
    frag.appendChild(
      renderSilentAutoUpdateSection(this.fleetUpdate?.silent ?? null, (patch) => {
        void this.setFleetSilent(patch);
      }),
    );

    this.appendGroupHeading(frag, "Client & privacy");
    const sec = document.createElement("section");
    sec.className = "bp-settings-section";
    sec.setAttribute("data-testid", "settings-about");

    const connRow = document.createElement("div");
    connRow.className = "bp-settings-row";
    this.applyRowHighlight(connRow, "about-connection");
    const connInfo = document.createElement("div");
    connInfo.className = "bp-settings-row-info";
    const connTitle = document.createElement("div");
    connTitle.className = "bp-settings-row-title";
    connTitle.textContent = "Web client";
    const connDetail = document.createElement("div");
    connDetail.className = "bp-settings-row-detail";
    connDetail.textContent = `Connected to ${window.location.host || "local hub"}.`;
    connInfo.append(connTitle, connDetail);
    const pill = document.createElement("span");
    pill.className = "bp-status-pill ok";
    pill.textContent = "Connected";
    connRow.append(connInfo, pill);
    sec.appendChild(connRow);

    const privRow = document.createElement("div");
    privRow.className = "bp-settings-row";
    const privInfo = document.createElement("div");
    privInfo.className = "bp-settings-row-info";
    const privTitle = document.createElement("div");
    privTitle.className = "bp-settings-row-title";
    privTitle.textContent = "Privacy policy";
    const privDetail = document.createElement("div");
    privDetail.className = "bp-settings-row-detail";
    privDetail.textContent = "Anonymous counts only; never designs or secrets.";
    privInfo.append(privTitle, privDetail);
    const privLink = document.createElement("a");
    privLink.className = "bp-link-btn";
    privLink.href = "https://backplane.works/privacy";
    privLink.target = "_blank";
    privLink.rel = "noopener noreferrer";
    privLink.textContent = "Open privacy";
    privRow.append(privInfo, privLink);
    sec.appendChild(privRow);
    frag.appendChild(sec);

    this.appendAdvancedFold(frag, "about", 2, (body) => {
      const diagRow = document.createElement("div");
      diagRow.className = "bp-settings-row";
      diagRow.innerHTML = `<div class="bp-settings-row-info"><div class="bp-settings-row-title">Browser timezone</div><div class="bp-settings-row-detail">${this.getAutoTimezone()}</div></div>`;
      const uaRow = document.createElement("div");
      uaRow.className = "bp-settings-row";
      uaRow.innerHTML = `<div class="bp-settings-row-info"><div class="bp-settings-row-title">Locale preference</div><div class="bp-settings-row-detail">${this.cb.onGetLocalePref?.() ?? "auto"} · theme ${this.cb.onGetThemePref?.() ?? "auto"}</div></div>`;
      body.append(diagRow, uaRow);
    });
  }

  public setFleetUpdate(snap: FleetUpdateSnapshot | null): void {
    if (!snap) return;
    this.fleetUpdate = snap;
    if (!snap.running) this.fleetOptimistic = false;
    if (this.openState && (this.activePage === "machines" || this.activePage === "about")) {
      this.renderPane();
    }
  }

  private async loadFleetUpdate(): Promise<void> {
    if (!this.cb.onFleetUpdateStatus) return;
    try {
      const snap = await this.cb.onFleetUpdateStatus();
      if (snap) {
        this.fleetUpdate = snap;
        if (!snap.running) this.fleetOptimistic = false;
        if (this.openState && (this.activePage === "machines" || this.activePage === "about")) {
          this.renderPane();
        }
      }
    } catch { /* ignore */ }
  }

  private async startFleetUpdate(machines?: string[], providers?: string[], retryFailed?: boolean): Promise<void> {
    if (!this.cb.onFleetUpdateStart || this.fleetOptimistic) return;
    this.fleetOptimistic = true;
    if (this.openState && (this.activePage === "machines" || this.activePage === "about")) {
      this.renderPane();
    }
    try {
      const res = await this.cb.onFleetUpdateStart(machines, providers, retryFailed);
      if (res?.state) this.fleetUpdate = res.state;
    } catch {
      this.fleetOptimistic = false;
    } finally {
      if (!this.fleetUpdate?.running) this.fleetOptimistic = false;
      if (this.openState && (this.activePage === "machines" || this.activePage === "about")) {
        this.renderPane();
      }
    }
  }

  private async cancelFleetUpdate(): Promise<void> {
    if (!this.cb.onFleetUpdateCancel) return;
    try {
      const snap = await this.cb.onFleetUpdateCancel();
      if (snap) this.fleetUpdate = snap;
    } catch { /* ignore */ }
    this.fleetOptimistic = false;
    if (this.openState && (this.activePage === "machines" || this.activePage === "about")) {
      this.renderPane();
    }
  }

  private async setFleetSilent(patch: { app?: boolean; providers?: boolean; peers?: boolean }): Promise<void> {
    if (!this.cb.onFleetUpdateSettings) return;
    try {
      const snap = await this.cb.onFleetUpdateSettings(patch);
      if (snap) this.fleetUpdate = snap;
      if (this.openState && (this.activePage === "machines" || this.activePage === "about")) {
        this.renderPane();
      }
    } catch { /* ignore */ }
  }

  private async loadPushStatus(): Promise<void> {
    if (!this.cb.onLoadPushStatus) return;
    const gen = ++this.pushGen;
    this.pushLoading = !this.pushStatus;
    if (this.pushLoading && this.openState && this.activePage === "notifications") {
      this.renderPane();
    }
    try {
      const raw = await this.cb.onLoadPushStatus();
      if (gen !== this.pushGen) return;
      this.pushStatus = parsePushStatus(raw);
      this.pushError = "";
    } catch (e) {
      if (gen !== this.pushGen) return;
      this.pushError = e instanceof Error && e.message ? e.message : t("push.ui.load.failed", "Could not load notification status.");
    } finally {
      if (gen === this.pushGen) {
        this.pushLoading = false;
        if (this.openState && this.activePage === "notifications") this.renderPane();
      }
    }
  }

  private async actNotify(action: string, value: string, fields: Record<string, string> = {}): Promise<void> {
    if (!this.cb.onNotifyAct) return;
    try {
      await this.cb.onNotifyAct(action, value, fields);
      this.pushError = "";
    } catch (e) {
      this.pushError = e instanceof Error && e.message ? e.message : t("push.ui.load.failed", "Could not load notification status.");
    }
    await this.loadPushStatus();
  }

  private async runPushTest(force: boolean): Promise<void> {
    if (!this.cb.onPushTest || this.pushTestBusy) return;
    this.pushTestBusy = true;
    this.pushTestError = "";
    if (this.openState && this.activePage === "notifications") this.renderPane();
    try {
      const raw = await this.cb.onPushTest(force);
      this.pushTestResult = parsePushTest(raw);
    } catch (e) {
      this.pushTestResult = null;
      this.pushTestError = e instanceof Error && e.message ? e.message : t("push.ui.err.unknown", "Push delivery failed.");
    } finally {
      this.pushTestBusy = false;
      await this.loadPushStatus();
      if (this.openState && this.activePage === "notifications") this.renderPane();
    }
  }

  private renderNotificationsPage(frag: DocumentFragment): void {
    const snap = this.pushStatus;
    const settings = snap?.settings ?? {};
    const nowSec = Math.floor(Date.now() / 1000);

    if (this.pushError) {
      const errBanner = document.createElement("div");
      errBanner.className = "bp-notify-banner bad";
      errBanner.setAttribute("data-testid", "notify-load-error");
      const msg = document.createElement("span");
      msg.textContent = this.pushError;
      const retry = document.createElement("button");
      retry.type = "button";
      retry.className = "bp-btn";
      retry.textContent = t("push.ui.retry", "Retry");
      retry.addEventListener("click", () => { void this.loadPushStatus(); });
      errBanner.append(msg, retry);
      frag.appendChild(errBanner);
    }

    // Browsers require a user gesture for this device's notification permission.
    if (typeof Notification !== "undefined" && Notification.permission === "default" &&
        typeof Notification.requestPermission === "function") {
      const allow = document.createElement("button");
      allow.type = "button";
      allow.className = "bp-btn";
      allow.textContent = t("ios.alerts.allow", "Allow alerts");
      allow.addEventListener("click", async () => {
        allow.disabled = true;
        try {
          if (await Notification.requestPermission() !== "default") allow.remove();
        } catch { /* Permission may be blocked by browser policy. */ }
        finally { allow.disabled = false; }
      });
      frag.appendChild(allow);
    }

    // Section 1: What to notify me about
    const sec1 = document.createElement("div");
    sec1.className = "bp-notify-sec-head";
    sec1.textContent = t("push.ui.sec.categories", "What to notify me about");
    frag.appendChild(sec1);

    const allOff = snap ? snap.all_off : areAllCategoriesOff(settings);
    if (allOff) {
      const banner = document.createElement("div");
      banner.className = "bp-notify-banner warn";
      banner.setAttribute("data-testid", "notify-all-off-banner");
      const title = document.createElement("strong");
      title.textContent = t("push.ui.all.off.title", "Phone notifications are off");
      const note = document.createElement("div");
      note.className = "bp-notify-banner-note";
      note.textContent = t(
        "push.ui.all.off.note",
        "Every alert category is turned off. Turn on at least one category below to receive mobile pushes.",
      );
      banner.append(title, note);
      frag.appendChild(banner);
    }

    const catCard = document.createElement("div");
    catCard.className = "bp-settings-card";
    for (const cat of PUSH_CATEGORIES) {
      const on = isCategoryOn(settings, cat);
      catCard.appendChild(
        this.makeSwitchRow(
          t(cat.titleKey, cat.titleFallback),
          t(cat.noteKey, cat.noteFallback),
          on,
          `notify-cat-${cat.key.replace(/\./g, "-")}`,
          `notifications-${cat.key.replace(/\./g, "-")}`,
          (nextOn) => {
            const next = nextOn ? "on" : "off";
            if (this.pushStatus) {
              this.pushStatus.settings[cat.key] = next;
              this.pushStatus.all_off = areAllCategoriesOff(this.pushStatus.settings);
              this.renderPane();
            }
            void this.actNotify("setting", `${cat.key}=${next}`);
          },
        ),
      );
    }
    frag.appendChild(catCard);

    // Section 2: While I'm active on desktop or web
    const sec2 = document.createElement("div");
    sec2.className = "bp-notify-sec-head";
    sec2.textContent = t("push.ui.sec.active", "While I'm active on desktop or web");
    frag.appendChild(sec2);

    const timeoutVal = normalizeTimeoutValue(snap?.timeout_s ?? settings["notify.desk.timeout.s"] ?? "60");
    const timeoutDetail = timeoutVal === "0"
      ? t("push.ui.timeout.off.note", "Off pushes immediately to your phone even while desktop or web is focused.")
      : t(
          "push.ui.timeout.note",
          "After this timeout, unread alerts fire once to your phone. Reading or answering on desktop or web cancels the pending push.",
        );
    frag.appendChild(
      this.makeSegmentedRow(
        t("push.ui.timeout.label", "Hold phone notifications while I'm active on desktop or web for"),
        timeoutDetail,
        TIMEOUT_PRESETS.map((p) => ({ value: p.value, label: t(p.labelKey, p.labelFallback) })),
        timeoutVal,
        "notify-desk-timeout",
        "notifications-timeout",
        (next) => {
          if (this.pushStatus) {
            this.pushStatus.timeout_s = Number.parseInt(next, 10) || 0;
            this.pushStatus.settings["notify.desk.timeout.s"] = next;
            this.renderPane();
          }
          void this.actNotify("setting", `notify.desk.timeout.s=${next}`);
        },
      ),
    );

    if (snap) {
      const live = document.createElement("div");
      live.className = "bp-notify-live";
      live.setAttribute("data-testid", "notify-active-summary");
      const activeKind = snap.active_sessions.find((s) => s.active)?.kind ?? snap.active_sessions[0]?.kind ?? "desktop";
      const kindWord = activeKind === "web" ? t("push.ui.kind.web", "web") : t("push.ui.kind.desktop", "desktop");
      const preset = TIMEOUT_PRESETS.find((p) => p.value === timeoutVal);
      const timeoutLabel = preset ? t(preset.labelKey, preset.labelFallback) : `${timeoutVal}s`;
      const parts: string[] = [];
      if (snap.any_active && timeoutVal !== "0") {
        parts.push(t("push.ui.active.now", "Active on {kind} now — holding phone alerts for {timeout}.", { kind: kindWord, timeout: timeoutLabel }));
      } else {
        parts.push(t("push.ui.active.none", "No active desktop or web session — phone alerts deliver immediately."));
      }
      if (snap.deferred_count > 0) {
        if (snap.next_deferred_in_s != null && snap.next_deferred_in_s > 0) {
          const inStr = formatCountdown(snap.next_deferred_in_s, t);
          parts.push(
            t(
              "push.ui.active.deferred.in",
              "{count, plural, one {# notification will reach your phone in {in} unless you read it.} other {# notifications will reach your phone in {in} unless you read them.}}",
              { count: snap.deferred_count, in: inStr },
            ),
          );
        } else {
          parts.push(
            t(
              "push.ui.active.deferred",
              "{count, plural, one {# notification waiting on your desktop or web activity.} other {# notifications waiting on your desktop or web activity.}}",
              { count: snap.deferred_count },
            ),
          );
        }
      }
      live.textContent = parts.join(" ");
      frag.appendChild(live);
    }

    // Section 3: Devices & delivery
    const sec3 = document.createElement("div");
    sec3.className = "bp-notify-sec-head bp-notify-sec-row";
    const sec3Title = document.createElement("span");
    sec3Title.textContent = t("push.ui.sec.devices", "Devices & delivery");
    sec3.appendChild(sec3Title);
    if (snap) {
      const [tKey, tFb] = transportKeyFor(snap.transport);
      const pill = document.createElement("span");
      pill.className = "bp-status-pill " + (snap.transport === "unconfigured" ? "warn" : "ok");
      pill.setAttribute("data-testid", "notify-transport-pill");
      pill.textContent = t(tKey, tFb);
      sec3.appendChild(pill);
    }
    frag.appendChild(sec3);

    if (snap && snap.transport === "unconfigured") {
      const warn = document.createElement("div");
      warn.className = "bp-notify-banner warn";
      warn.setAttribute("data-testid", "notify-unconfigured-note");
      warn.textContent = t(
        "push.ui.err.apnsunconfigured",
        "Push delivery is not configured on this hub. Sign in to Backplane Enterprise or configure an APNs key on the hub.",
      );
      frag.appendChild(warn);
    }

    const devices = snap?.devices ?? [];
    if (devices.length === 0) {
      const empty = document.createElement("div");
      empty.className = "bp-notify-empty";
      empty.setAttribute("data-testid", "notify-devices-empty");
      const et = document.createElement("div");
      et.className = "bp-notify-empty-title";
      et.textContent = t("push.ui.devices.empty.title", "No mobile devices registered");
      const en = document.createElement("div");
      en.className = "bp-notify-empty-note";
      en.textContent = t(
        "push.ui.devices.empty.note",
        "Open the Backplane iOS or Android app and allow notifications to register a device with this hub.",
      );
      empty.append(et, en);
      frag.appendChild(empty);
    } else {
      const list = document.createElement("div");
      list.className = "bp-notify-device-list";
      list.setAttribute("data-testid", "notify-device-list");
      for (const dev of devices) {
        const card = document.createElement("div");
        card.className = "bp-notify-device-card" + (dev.last_status === "error" || dev.last_status === "dead" ? " has-error" : "");
        card.setAttribute("data-testid", `notify-device-${dev.handle}`);

        const top = document.createElement("div");
        top.className = "bp-notify-device-top";

        const nameWrap = document.createElement("div");
        nameWrap.className = "bp-notify-device-name-wrap";
        const nameEl = document.createElement("span");
        nameEl.className = "bp-notify-device-name";
        const displayName = displayDeviceName(dev.name, t);
        nameEl.textContent = displayName;
        nameEl.title = displayName;

        const badges = document.createElement("div");
        badges.className = "bp-notify-badges";
        const platBadge = document.createElement("span");
        platBadge.className = "bp-notify-badge";
        platBadge.textContent = dev.platform === "android"
          ? t("push.ui.platform.android", "Android")
          : t("push.ui.platform.ios", "iOS");
        const [eKey, eFb] = envKeyFor(dev.env);
        const envBadge = document.createElement("span");
        envBadge.className = "bp-notify-badge" + (dev.env === "sandbox" ? " warn" : "");
        envBadge.textContent = t(eKey, eFb);
        badges.append(platBadge, envBadge);
        nameWrap.append(nameEl, badges);

        const muteBtn = document.createElement("button");
        muteBtn.type = "button";
        muteBtn.className = "bp-btn bp-notify-mute-btn";
        muteBtn.textContent = dev.mute
          ? t("push.ui.device.unmute.btn", "Unmute")
          : t("push.ui.device.mute.btn", "Mute");
        muteBtn.addEventListener("click", () => {
          void this.actNotify("notify-mute", `${dev.handle}=${dev.mute ? "off" : "on"}`);
        });
        top.append(nameWrap, muteBtn);
        card.appendChild(top);

        const meta = document.createElement("div");
        meta.className = "bp-notify-device-meta";
        const regStr = formatRelativeTime(dev.registered_at, nowSec, t);
        const [sKey, sFb] = statusKeyFor(dev.last_status);
        const lastStr = dev.last_at > 0
          ? t("push.ui.device.last.push", "Last push: {status} ({time})", {
              status: t(sKey, sFb),
              time: formatRelativeTime(dev.last_at, nowSec, t),
            })
          : t("push.ui.device.last.none", "No pushes sent yet");
        const muteTag = dev.mute ? ` · ${t("push.ui.device.muted", "Muted")}` : "";
        meta.textContent = `${t("push.ui.device.registered", "Registered {time}", { time: regStr })} · ${lastStr}${muteTag}`;
        card.appendChild(meta);

        if (dev.last_status === "error" || dev.last_status === "dead" || dev.last_raw_code) {
          const errBox = document.createElement("div");
          errBox.className = "bp-notify-device-err";
          const [ek, efb] = errorKeyForRawCode(dev.last_raw_code, dev.last_error_hint || dev.last_error);
          const human = document.createElement("div");
          human.className = "bp-notify-device-err-human";
          human.textContent = t(ek, efb);
          errBox.appendChild(human);
          if (dev.last_raw_code) {
            const raw = document.createElement("div");
            raw.className = "bp-notify-device-err-raw";
            raw.textContent = t("push.ui.err.code", "Code: {code}", { code: dev.last_raw_code });
            errBox.appendChild(raw);
          }
          card.appendChild(errBox);
        }

        list.appendChild(card);
      }
      frag.appendChild(list);
    }

    // Test push controls
    const testWrap = document.createElement("div");
    testWrap.className = "bp-notify-test-wrap";

    const testBar = document.createElement("div");
    testBar.className = "bp-notify-test-bar";

    const testBtn = document.createElement("button");
    testBtn.type = "button";
    testBtn.className = "bp-btn bp-btn-primary";
    testBtn.setAttribute("data-testid", "notify-test-push-btn");
    testBtn.disabled = this.pushTestBusy || devices.length === 0;
    testBtn.textContent = this.pushTestBusy
      ? t("push.ui.test.sending", "Sending test…")
      : t("push.ui.test.btn", "Send test notification");
    testBtn.addEventListener("click", () => {
      void this.runPushTest(true);
    });
    testBar.appendChild(testBtn);

    if (devices.length === 0) {
      const why = document.createElement("span");
      why.className = "bp-notify-test-reason";
      why.setAttribute("data-testid", "notify-test-disabled-reason");
      why.textContent = t("push.ui.test.disabled.nodevices", "Register a phone first to send a test notification.");
      testBar.appendChild(why);
    }
    testWrap.appendChild(testBar);

    if (this.pushTestError) {
      const box = document.createElement("div");
      box.className = "bp-notify-test-result bad";
      box.textContent = this.pushTestError;
      testWrap.appendChild(box);
    } else if (this.pushTestResult) {
      const res = this.pushTestResult;
      const box = document.createElement("div");
      box.className = "bp-notify-test-result " + (res.suppressed ? "warn" : res.failed > 0 ? "bad" : "ok");
      box.setAttribute("data-testid", "notify-test-result");
      if (res.suppressed) {
        const line = document.createElement("div");
        line.textContent = t(
          "push.ui.test.suppressed",
          "Suppressed because you are active on desktop or web. Use Send anyway to bypass the hold.",
        );
        const anyway = document.createElement("button");
        anyway.type = "button";
        anyway.className = "bp-btn";
        anyway.textContent = t("push.ui.test.anyway", "Send anyway");
        anyway.addEventListener("click", () => { void this.runPushTest(true); });
        box.append(line, anyway);
      } else {
        const summary = document.createElement("div");
        if (res.sent > 0 && res.failed > 0) {
          summary.textContent = t("push.ui.test.mixed", "Test notification: {sent} delivered, {failed} failed.", { sent: res.sent, failed: res.failed });
        } else if (res.failed > 0) {
          summary.textContent = t("push.ui.test.failed", "{count, plural, one {Test notification failed on # device.} other {Test notification failed on # devices.}}", { count: res.failed });
        } else {
          summary.textContent = t("push.ui.test.sent", "{count, plural, one {Test notification sent to # device.} other {Test notification sent to # devices.}}", { count: res.sent });
        }
        box.appendChild(summary);
        for (const r of res.results) {
          const item = document.createElement("div");
          item.className = "bp-notify-test-device";
          const [sk, sfb] = statusKeyFor(r.status);
          let line = `${displayDeviceName(r.name, t)}: ${t(sk, sfb)}`;
          if (r.raw_code) {
            const [ek, efb] = errorKeyForRawCode(r.raw_code, r.hint || r.reason);
            line += ` — ${t(ek, efb)} (${t("push.ui.err.code", "Code: {code}", { code: r.raw_code })})`;
          }
          item.textContent = line;
          box.appendChild(item);
        }
      }
      testWrap.appendChild(box);
    }
    frag.appendChild(testWrap);

    // Time zone (settings search's `notifications-timezone`): dropped from this page by the push-clients rewrite, back here
    const tzRow = document.createElement("label");
    tzRow.className = "bp-settings-row";
    tzRow.append(t("settings.timezone", "Time zone"), createTzDropdown({
      current: this.hubLimits.timeZone || "auto",
      options: [{value:"auto", label:this.getAutoTimezone(), offset:"", abbr:""}, ...buildTzOptions()],
      onSelect: async zone => { await this.saveHubLimit("person.tz", zone); this.renderPane(); },
    }));
    this.applyRowHighlight(tzRow, "notifications-timezone");
    frag.appendChild(tzRow);
  }

  private async loadLimits(): Promise<void> {
    if (!this.cb.onLoadLimits) return;
    const gen = ++this.limitsGen;
    this.limitsLoading = !this.limitsLoaded;
    if (this.limitsLoading && this.openState && (this.activePage === "accounts" || this.activePage === "notifications" || this.activePage === "editors" || this.activePage === "labs")) {
      this.renderPane();
    }
    try {
      const snap = await this.cb.onLoadLimits(this.activePage === "editors");
      if (gen !== this.limitsGen) return;
      this.hubLimits = snap ?? {};
      this.limitsError = "";
      this.limitsLoaded = true;
    } catch (e) {
      if (gen !== this.limitsGen) return;
      this.limitsError = e instanceof Error && e.message ? e.message : "Could not load hub limits.";
      this.limitsLoaded = true;
    } finally {
      if (gen === this.limitsGen) {
        this.limitsLoading = false;
        if (this.openState && (this.activePage === "accounts" || this.activePage === "notifications" || this.activePage === "editors" || this.activePage === "labs")) {
          this.renderPane();
        }
      }
    }
  }

  private async saveHubLimit(key: HubLimitKey, value: string): Promise<boolean> {
    if (!this.cb.onSetLimit) return false;
    try {
      const updated = await this.cb.onSetLimit(key, value);
      if (updated && typeof updated === "object") {
        this.hubLimits = { ...this.hubLimits, ...updated };
      } else {
        if (key === "labs.kicad_code") this.hubLimits.kicadCode = value === "on";
        else if (key === "eda.backend") this.hubLimits.edaBackend = value;
        else if (key === "person.tz") this.hubLimits.timeZone = value === "auto" ? "" : value;
        else if (key === "task.budget.default_usd") this.hubLimits.budgetDefault = value;
        else if (key === "quota.stop.five_hour_pct") this.hubLimits.quotaFiveHour = value;
        else if (key === "quota.stop.weekly_pct") this.hubLimits.quotaWeekly = value;
      }
      this.limitsError = "";
      return true;
    } catch (e) {
      const msg = e instanceof Error && e.message ? e.message : "Could not save setting.";
      if (key === "labs.kicad_code") this.limitsError = msg;
      else if (key === "task.budget.default_usd") this.budgetError = msg;
      else if (key === "quota.stop.five_hour_pct") this.q5hError = msg;
      else if (key === "quota.stop.weekly_pct") this.qwkError = msg;
      return false;
    }
  }

  private hasLimitsControl(): boolean {
    return Boolean(
      this.cb.onSetLimit ||
      this.cb.onSetDefaultBudget ||
      this.cb.onSetQuotaStop5h ||
      this.cb.onSetQuotaStopWeekly,
    );
  }

  private getAutoTimezone(): string {
    return (this.hubLimits.timeZoneAuto ?? "").trim() || detectBrowserZone();
  }

  private getStreamer(): boolean {
    if (this.cb.onGetStreamer) return this.cb.onGetStreamer();
    return isStreamerOn();
  }

  private setStreamer(on: boolean): void {
    if (this.cb.onSetStreamer) {
      this.cb.onSetStreamer(on);
      return;
    }
    setStreamerPref(on);
  }

  private renderLimitsPage(frag: DocumentFragment): void {
    const sec = document.createElement("section");
    sec.className = "bp-settings-section";
    sec.setAttribute("data-testid", "settings-limits");

    if (!this.hasLimitsControl()) {
      const row = document.createElement("div");
      row.className = "bp-settings-row";
      row.setAttribute("data-testid", "settings-limits-managed");
      this.applyRowHighlight(row, "accounts-budget");
      const info = document.createElement("div");
      info.className = "bp-settings-row-info";
      const head = document.createElement("div");
      head.className = "bp-settings-row-title";
      head.textContent = "Managed on the hub";
      const sub = document.createElement("div");
      sub.className = "bp-settings-row-detail";
      sub.textContent = "Default per-task budgets and unattended 5-hour/weekly usage stop thresholds are enforced by the hub. Set them in the Backplane desktop app under Settings → Threads and git.";
      info.append(head, sub);
      row.appendChild(info);
      sec.appendChild(row);
      frag.appendChild(sec);
      return;
    }

    if (this.limitsLoading) {
      const loading = document.createElement("div");
      loading.className = "bp-settings-empty";
      loading.textContent = "Loading limits…";
      sec.appendChild(loading);
      frag.appendChild(sec);
      return;
    }

    if (this.limitsError) {
      const err = document.createElement("div");
      err.className = "bp-settings-notice bad";
      const txt = document.createElement("div");
      txt.className = "bp-settings-row-detail";
      txt.textContent = this.limitsError;
      err.appendChild(txt);
      sec.appendChild(err);
    }

    const curBudget = (this.cb.onGetDefaultBudget?.() ?? this.hubLimits.budgetDefault ?? "").trim();
    sec.appendChild(this.makeLimitRow({
      rowId: "accounts-budget",
      testIdPrefix: "settings-budget",
      title: "Default per-task budget (USD)",
      note: "Pause autonomous turns at this spend cap.",
      placeholder: "Off (unlimited)",
      current: curBudget,
      draft: this.budgetDraft,
      error: this.budgetError,
      presets: BUDGET_PRESETS.map((v) => ({ value: v, label: `$${v}` })),
      onDraft: (v) => { this.budgetDraft = v; },
      onApply: (raw) => {
        const res = parseBudgetUsd(raw);
        if (!res.ok) {
          this.budgetError = res.error;
          this.renderPane();
          return;
        }
        this.budgetError = "";
        this.budgetDraft = null;
        if (this.cb.onSetDefaultBudget) {
          void Promise.resolve(this.cb.onSetDefaultBudget(res.canonical)).then(() => this.renderPane());
        } else {
          void this.saveHubLimit("task.budget.default_usd", res.canonical).then(() => this.renderPane());
        }
      },
    }));

    const cur5h = (this.cb.onGetQuotaStop5h?.() ?? this.hubLimits.quotaFiveHour ?? "").trim();
    sec.appendChild(this.makeLimitRow({
      rowId: "accounts-quota-5h",
      testIdPrefix: "settings-quota-5h",
      title: "Unattended 5-hour usage stop (%)",
      note: "Pause unattended runs at this 5-hour usage limit.",
      placeholder: "Off",
      current: cur5h,
      draft: this.q5hDraft,
      error: this.q5hError,
      presets: QUOTA_PRESETS.map((v) => ({ value: v, label: `${v}%` })),
      onDraft: (v) => { this.q5hDraft = v; },
      onApply: (raw) => {
        const res = parseQuotaStopPct(raw);
        if (!res.ok) {
          this.q5hError = res.error;
          this.renderPane();
          return;
        }
        this.q5hError = "";
        this.q5hDraft = null;
        if (this.cb.onSetQuotaStop5h) {
          void Promise.resolve(this.cb.onSetQuotaStop5h(res.canonical)).then(() => this.renderPane());
        } else {
          void this.saveHubLimit("quota.stop.five_hour_pct", res.canonical).then(() => this.renderPane());
        }
      },
    }));

    const curWk = (this.cb.onGetQuotaStopWeekly?.() ?? this.hubLimits.quotaWeekly ?? "").trim();
    sec.appendChild(this.makeLimitRow({
      rowId: "accounts-quota-weekly",
      testIdPrefix: "settings-quota-weekly",
      title: "Unattended weekly usage stop (%)",
      note: "Pause unattended runs at this weekly usage limit.",
      placeholder: "Off",
      current: curWk,
      draft: this.qwkDraft,
      error: this.qwkError,
      presets: QUOTA_PRESETS.map((v) => ({ value: v, label: `${v}%` })),
      onDraft: (v) => { this.qwkDraft = v; },
      onApply: (raw) => {
        const res = parseQuotaStopPct(raw);
        if (!res.ok) {
          this.qwkError = res.error;
          this.renderPane();
          return;
        }
        this.qwkError = "";
        this.qwkDraft = null;
        if (this.cb.onSetQuotaStopWeekly) {
          void Promise.resolve(this.cb.onSetQuotaStopWeekly(res.canonical)).then(() => this.renderPane());
        } else {
          void this.saveHubLimit("quota.stop.weekly_pct", res.canonical).then(() => this.renderPane());
        }
      },
    }));

    frag.appendChild(sec);
  }

  private makeLimitRow(opts: {
    rowId: string;
    testIdPrefix: string;
    title: string;
    note: string;
    placeholder: string;
    current: string;
    draft: string | null;
    error: string;
    presets: ReadonlyArray<{ value: string; label: string }>;
    onDraft: (v: string) => void;
    onApply: (raw: string) => void;
  }): HTMLElement {
    const row = document.createElement("div");
    row.className = "bp-settings-row";
    this.applyRowHighlight(row, opts.rowId);

    const info = document.createElement("div");
    info.className = "bp-settings-row-info";
    const title = document.createElement("div");
    title.className = "bp-settings-row-title";
    title.textContent = opts.title;
    const detail = document.createElement("div");
    detail.className = "bp-settings-row-detail" + (opts.error ? " bp-bad" : "");
    detail.textContent = opts.error || opts.note;
    info.append(title, detail);

    const controls = document.createElement("div");
    controls.className = "bp-settings-limit-controls";

    const inputRow = document.createElement("div");
    inputRow.className = "bp-settings-limit-input-row";
    const input = document.createElement("input");
    input.type = "text";
    input.className = "bp-settings-limit-input";
    input.placeholder = opts.placeholder;
    input.value = opts.draft !== null ? opts.draft : opts.current;
    input.setAttribute("aria-label", opts.title);
    input.setAttribute("data-testid", `${opts.testIdPrefix}-input`);
    input.addEventListener("input", () => opts.onDraft(input.value));
    input.addEventListener("keydown", (e) => {
      if (e.key === "Enter") {
        e.preventDefault();
        opts.onApply(input.value);
      }
    });

    const saveBtn = document.createElement("button");
    saveBtn.type = "button";
    saveBtn.className = "bp-chip";
    saveBtn.textContent = t("common.save", "Save");
    saveBtn.setAttribute("data-testid", `${opts.testIdPrefix}-save`);
    saveBtn.addEventListener("click", () => opts.onApply(input.value));
    inputRow.append(input, saveBtn);

    const chips = document.createElement("div");
    chips.className = "bp-chip-group";
    chips.setAttribute("role", "group");
    chips.setAttribute("aria-label", opts.title);

    const offBtn = document.createElement("button");
    offBtn.type = "button";
    const isOff = opts.current === "";
    offBtn.className = "bp-chip" + (isOff ? " active" : "");
    offBtn.textContent = "Off";
    offBtn.setAttribute("aria-pressed", isOff ? "true" : "false");
    offBtn.setAttribute("data-testid", `${opts.testIdPrefix}-off`);
    offBtn.addEventListener("click", () => opts.onApply(""));
    chips.appendChild(offBtn);

    for (const preset of opts.presets) {
      const btn = document.createElement("button");
      btn.type = "button";
      const active = opts.current === preset.value;
      btn.className = "bp-chip" + (active ? " active" : "");
      btn.textContent = preset.label;
      btn.setAttribute("aria-pressed", active ? "true" : "false");
      btn.setAttribute("data-testid", `${opts.testIdPrefix}-${preset.value}`);
      btn.addEventListener("click", () => opts.onApply(preset.value));
      chips.appendChild(btn);
    }

    controls.append(inputRow, chips);
    row.append(info, controls);
    return row;
  }

  private makeSwitchRow(
    titleText: string,
    detailText: string,
    checked: boolean,
    testIdPrefix: string,
    rowId: string,
    onToggle: (next: boolean) => void,
    extraEl?: HTMLElement,
  ): HTMLElement {
    const row = document.createElement("div");
    row.className = "bp-settings-row";
    this.applyRowHighlight(row, rowId);

    const info = document.createElement("div");
    info.className = "bp-settings-row-info";
    const title = document.createElement("div");
    title.className = "bp-settings-row-title";
    title.textContent = titleText;
    const detail = document.createElement("div");
    detail.className = "bp-settings-row-detail";
    detail.textContent = detailText;
    info.append(title, detail);

    const ctrl = document.createElement("div");
    ctrl.className = "bp-settings-switch-wrap";
    if (extraEl) ctrl.appendChild(extraEl);

    const sw = document.createElement("button");
    sw.type = "button";
    sw.className = "bp-switch" + (checked ? " on" : "");
    sw.setAttribute("role", "switch");
    sw.setAttribute("aria-checked", checked ? "true" : "false");
    sw.setAttribute("aria-label", titleText);
    sw.setAttribute("data-testid", `${testIdPrefix}-switch`);
    const thumb = document.createElement("span");
    thumb.className = "bp-switch-thumb";
    sw.appendChild(thumb);
    sw.addEventListener("click", () => onToggle(!checked));
    ctrl.appendChild(sw);

    row.append(info, ctrl);
    return row;
  }

  private makeSegmentedRow(
    titleText: string,
    detailText: string,
    options: Array<{ value: string; label: string }>,
    current: string,
    testIdPrefix: string,
    rowId: string,
    onPick: (value: string) => void,
  ): HTMLElement {
    const row = document.createElement("div");
    row.className = "bp-settings-row";
    this.applyRowHighlight(row, rowId);

    const info = document.createElement("div");
    info.className = "bp-settings-row-info";
    const title = document.createElement("div");
    title.className = "bp-settings-row-title";
    title.textContent = titleText;
    const detail = document.createElement("div");
    detail.className = "bp-settings-row-detail";
    detail.textContent = detailText;
    info.append(title, detail);

    const group = document.createElement("div");
    group.className = "bp-chip-group";
    group.setAttribute("role", "group");
    group.setAttribute("aria-label", titleText);

    for (const opt of options) {
      const btn = document.createElement("button");
      btn.type = "button";
      const active = opt.value === current;
      btn.className = "bp-chip" + (active ? " active" : "");
      btn.textContent = opt.label;
      btn.setAttribute("aria-pressed", active ? "true" : "false");
      btn.setAttribute("data-testid", `${testIdPrefix}-${opt.value}`);
      btn.addEventListener("click", () => onPick(opt.value));
      group.appendChild(btn);
    }

    row.append(info, group);
    return row;
  }

  private async loadApprovalGrants(): Promise<void> {
    if (!this.cb.onGetApprovalGrants) return;
    try {
      this.approvalGrants = await this.cb.onGetApprovalGrants();
      if (this.openState && this.activePage === "agents") this.renderPane();
    } catch {
      // keep existing grants on transient error
    }
  }

  private async loadFocusSettings(): Promise<void> {
    if (!this.cb.onGetFocusSettings) return;
    try {
      this.focusSettings = await this.cb.onGetFocusSettings();
      if (this.openState && this.activePage === "agents") this.renderPane();
    } catch {
      // keep existing focus settings on transient error
    }
  }

  private renderFocusSettingsPage(frag: DocumentFragment): void {
    const sec = document.createElement("div");
    sec.className = "bp-settings-section";
    sec.setAttribute("data-testid", "settings-executive-focus");

    const addToggleRow = (
      rowId: string,
      title: string,
      detail: string,
      settingKey: string,
      options: Array<[string, string]>,
      current: string,
    ) => {
      const row = document.createElement("div");
      row.className = "bp-settings-row";
      row.setAttribute("data-setting-row", rowId);
      const info = document.createElement("div");
      info.className = "bp-settings-row-info";
      const ttl = document.createElement("div");
      ttl.className = "bp-settings-row-title";
      ttl.textContent = title;
      const det = document.createElement("div");
      det.className = "bp-settings-row-detail";
      det.textContent = detail;
      info.append(ttl, det);

      const group = document.createElement("div");
      group.className = "bp-chip-group";
      for (const [val, lbl] of options) {
        const btn = document.createElement("button");
        btn.type = "button";
        const isActive = current === val;
        btn.className = "bp-chip" + (isActive ? " active" : "");
        btn.setAttribute("aria-pressed", isActive ? "true" : "false");
        btn.setAttribute("data-testid", `focus-setting-${settingKey}-${val}`);
        btn.textContent = lbl;
        btn.addEventListener("click", async () => {
          if (!this.cb.onSetFocusSetting) return;
          this.focusSettings = await this.cb.onSetFocusSetting(settingKey, val);
          if (this.openState && this.activePage === "agents") this.renderPane();
        });
        group.appendChild(btn);
      }
      row.append(info, group);
      sec.appendChild(row);
    };

    addToggleRow(
      "focus-enabled",
      trs("Executive Focus (Chief of Staff)"),
      trs("Opt-in Focus & Brief view and Uberbot activity-driven briefs, commitment radar, and End-of-Day Sweep."),
      "focus.enabled",
      [["off", "Off"], ["on", "On"]],
      this.focusSettings.enabled ? "on" : "off",
    );

    if (this.focusSettings.enabled) {
      addToggleRow(
        "focus-rhythm",
        trs("Brief & sweep rhythm"),
        trs("Adaptive follows your real message activity and stays silent during creative bursts; Manual runs only on demand."),
        "focus.rhythm",
        [["adaptive", "Adaptive"], ["manual", "Manual"]],
        this.focusSettings.rhythm === "manual" ? "manual" : "adaptive",
      );
      addToggleRow(
        "focus-solo-calendar",
        trs("Solo personal calendar blocks"),
        trs("Allow solo focus blocks with zero external attendees. Emails and external calendar invites always require 1-click approval."),
        "focus.solo_calendar",
        [["off", "Off"], ["on", "On"]],
        this.focusSettings.soloCalendar ? "on" : "off",
      );
    }
    frag.appendChild(sec);
  }

  /** The accounts panel, made once (its element is kept across redraws, so a code being pasted is never wiped) and read when first shown. */
  private accountsPanelFor(): AccountsPanel | null {
    const { onAccountsPage: page, onAccountView: view, onAccountAct: act } = this.cb;
    if (!page || !view || !act) return null;
    if (!this.accountsPanel) {
      this.accountsPanel = new AccountsPanel({ page, view, act, hubName: () => this.cb.onGetHubName?.() ?? "" });
      void this.accountsPanel.load();
    }
    return this.accountsPanel;
  }

  private async loadEnterprise(): Promise<void> {
    if (!this.cb.onLoadEnterprise) return;
    try {
      this.enterpriseStatus = await this.cb.onLoadEnterprise();
      if (this.openState && this.activePage === "enterprise") this.renderPane();
    } catch {
      // Older hubs may not implement the `enterprise` RPC; fail silently.
    }
  }

  private renderEnterpriseCard(sec: HTMLElement): void {
    if (!this.cb.onLoadEnterprise) return;
    const st = this.enterpriseStatus;
    const row = document.createElement("div");
    row.className = "bp-settings-row";
    row.setAttribute("data-testid", "settings-enterprise-card");

    const info = document.createElement("div");
    info.className = "bp-settings-row-info";

    const titleRow = document.createElement("div");
    titleRow.className = "bp-settings-row-title-wrap";
    const title = document.createElement("span");
    title.className = "bp-settings-row-title";
    title.textContent = t("enterprise.title", "Backplane Enterprise");

    const pill = document.createElement("span");
    if (st?.connected) {
      const expired = st.connection_status === "expired";
      pill.className = "bp-status-pill " + (expired ? "bad" : "ok");
      pill.textContent = expired
        ? t("enterprise.status.expired", "Sign-in expired")
        : t("enterprise.status.connected", "Connected");
    } else {
      pill.className = "bp-status-pill";
      pill.textContent = t("enterprise.status.disconnected", "Not signed in");
    }
    titleRow.append(title, pill);
    info.appendChild(titleRow);

    const detail = document.createElement("div");
    detail.className = "bp-settings-row-detail";
    const rhView = st?.connected
      ? formatRemoteHubStatus(st.remote_hub, {
          cloudVm: t("enterprise.remote.cloud.vm", "Cloud VM"),
          online: t("enterprise.remote.online", "Online"),
          offline: t("enterprise.remote.offline", "Offline"),
          configured: t("enterprise.remote.configured", "Configured"),
        })
      : null;
    if (st?.connected) {
      const parts: string[] = [];
      if (st.email) parts.push(st.email);
      if (st.org_name) parts.push(st.org_name);
      if (st.url) parts.push(st.url);
      if (rhView) parts.push(rhView.text);
      detail.textContent = parts.join(" · ");
    } else {
      detail.textContent = t(
        "enterprise.web.manage.desktop",
        "Sign in and manage Backplane Cloud credentials in the Backplane desktop app under Settings → Enterprise.",
      );
    }
    info.appendChild(detail);

    const cpView = st?.connected ? formatCloudProgress(st.cloudProgress ?? st.cloud_progress) : null;
    if (cpView) {
      const stepEl = document.createElement("div");
      stepEl.className = "bp-settings-row-detail" + (cpView.isFailed ? " bp-bad" : "");
      stepEl.setAttribute("data-testid", "enterprise-cloud-progress");
      const summary = cpView.steps
        .map((s) => {
          const mark = s.state === "done" ? "✓" : s.state === "active" ? "●" : s.state === "failed" ? "!" : "○";
          return `${mark} ${trs(s.label)}`;
        })
        .join("  →  ");
      stepEl.textContent = cpView.elapsedLabel ? `${summary} (${cpView.elapsedLabel})` : summary;
      info.appendChild(stepEl);
      if (cpView.error) {
        const errEl = document.createElement("div");
        errEl.className = "bp-settings-row-detail bp-bad";
        errEl.textContent = trs(cpView.error);
        info.appendChild(errEl);
      }
    }

    let linkView: ReturnType<typeof formatEnterpriseAutolink> = null;
    if (st?.connected && st.autolink?.enabled === true) {
      const view = linkView = formatEnterpriseAutolink(st.autolink, {
        label: t("enterprise.autolink.label"),
        thisDesktop: t("enterprise.autolink.this.desktop"),
        connected: t("enterprise.autolink.connected"),
        linking: t("enterprise.autolink.linking"),
        reconnecting: t("enterprise.autolink.reconnecting"),
        starting: t("enterprise.autolink.starting"),
        unlinked: t("enterprise.autolink.unlinked"),
        authExpired: t("enterprise.autolink.auth.expired"),
        error: t("enterprise.autolink.error"),
      });
      if (view) {
        const alEl = document.createElement("div");
        alEl.className = "bp-settings-row-detail" + (view.tone === "bad" ? " bp-bad" : "");
        alEl.setAttribute("data-testid", "enterprise-autolink-status");
        alEl.textContent = view.text;
        info.appendChild(alEl);
      }
    }

    if (this.enterpriseMsg) {
      const msg = document.createElement("div");
      msg.className = "bp-settings-row-detail" + (this.enterpriseMsg.bad ? " bp-bad" : "");
      msg.textContent = this.enterpriseMsg.text;
      info.appendChild(msg);
    }

    const btns = document.createElement("div");
    btns.className = "bp-set-btns";
    if (st?.connected && this.cb.onSyncEnterprise) {
      const syncBtn = document.createElement("button");
      syncBtn.type = "button";
      syncBtn.className = "bp-link-btn primary";
      syncBtn.disabled = this.enterpriseBusy;
      syncBtn.setAttribute("data-testid", "enterprise-sync-now");
      syncBtn.textContent = t("enterprise.sync.now", "Sync settings now");
      syncBtn.addEventListener("click", () => {
        if (!this.cb.onSyncEnterprise || this.enterpriseBusy) return;
        this.enterpriseBusy = true;
        this.enterpriseMsg = null;
        this.renderPane();
        void this.cb.onSyncEnterprise()
          .then((res) => {
            this.enterpriseStatus = res;
            const sent = res.sync_result?.sent ?? 0;
            const restored = res.sync_result?.restored ?? 0;
            this.enterpriseMsg = {
              text: `${t("enterprise.sync.done", "Settings synced")} (${sent} / ${restored})`,
              bad: false,
            };
          })
          .catch((e: unknown) => {
            this.enterpriseMsg = {
              text: e instanceof Error ? e.message : String(e),
              bad: true,
            };
          })
          .finally(() => {
            this.enterpriseBusy = false;
            if (this.openState && this.activePage === "enterprise") this.renderPane();
          });
      });
      btns.appendChild(syncBtn);
      // this desktop's link: Unlink, and Link (after an unlink) or Reconnect, as the desktop app offers them
      const linkBtn = (testid: string, label: string, link: boolean): void => {
        const b = document.createElement("button");
        b.type = "button";
        b.className = "bp-link-btn";
        b.disabled = this.enterpriseBusy;
        b.setAttribute("data-testid", testid);
        if (this.enterpriseBusy && link) {
          b.setAttribute("aria-busy", "true");
          b.classList.add("bp-btn-busy");
          b.textContent = t("machines.setup.ui.busy.connecting", "Connecting…");
        } else {
          b.textContent = label;
        }
        b.addEventListener("click", () => {
          if (!this.cb.onEnterpriseLink || this.enterpriseBusy) return;
          this.enterpriseBusy = true;
          this.enterpriseMsg = null;
          this.renderPane();
          void this.cb.onEnterpriseLink(link)
            .then((res) => { this.enterpriseStatus = res; })
            .catch((e: unknown) => {
              this.enterpriseMsg = { text: e instanceof Error ? e.message : String(e), bad: true };
            })
            .finally(() => {
              this.enterpriseBusy = false;
              if (this.openState && this.activePage === "enterprise") this.renderPane();
            });
        });
        btns.appendChild(b);
      };
      if (linkView && this.cb.onEnterpriseLink) {
        if (linkView.canReconnect) {
          linkBtn("enterprise-autolink-reconnect", t(linkView.isUnlinked ? "enterprise.autolink.link" : "enterprise.autolink.reconnect"), true);
        }
        if (linkView.canUnlink) linkBtn("enterprise-autolink-unlink", t("enterprise.autolink.unlink"), false);
      }
      if (rhView?.canWake) {
        const wakeBtn = document.createElement("button");
        wakeBtn.type = "button";
        wakeBtn.className = "bp-link-btn";
        wakeBtn.disabled = this.enterpriseBusy;
        wakeBtn.setAttribute("data-testid", "enterprise-remote-wake");
        wakeBtn.textContent = trs(rhView.isSleeping ? "Wake Cloud Hub" : "Reconnect Cloud Hub");
        wakeBtn.addEventListener("click", () => {
          if (this.enterpriseBusy) return;
          this.enterpriseBusy = true;
          this.enterpriseMsg = null;
          this.renderPane();
          void this.loadEnterprise().finally(() => {
            this.enterpriseBusy = false;
            if (this.openState && this.activePage === "enterprise") this.renderPane();
          });
        });
        btns.appendChild(wakeBtn);
      }
    } else {
      const link = document.createElement("a");
      link.className = "bp-link-btn";
      link.href = "backplane://settings/enterprise";
      link.setAttribute("data-testid", "enterprise-open-accounts");
      link.textContent = "Open in desktop app";
      btns.appendChild(link);
    }

    row.append(info, btns);
    sec.appendChild(row);
  }

  private renderProvidersPage(frag: DocumentFragment): void {
    const noProvider = this.cb.onGetNoProvider?.() ?? null;
    const sec = document.createElement("section");
    sec.className = "bp-settings-section";
    sec.setAttribute("data-testid", "settings-providers");
    const accounts = this.accountsPanelFor();

    if (accounts) {
      if (noProvider || this.forceProviders) {
        const notice = document.createElement("div");
        notice.className = "bp-settings-notice warn";
        this.applyRowHighlight(notice, "accounts-providers");
        const info = document.createElement("div");
        info.className = "bp-settings-row-info";
        const head = document.createElement("div");
        head.className = "bp-settings-row-title";
        head.textContent = noProvider ? trs(noProvider.head) : t("provider.notice.head", "No AI provider connected");
        const sub = document.createElement("div");
        sub.className = "bp-settings-row-detail";
        sub.textContent = t("web.accounts.below", "Sign in to a provider below: the sign-in opens in this browser.");
        info.append(head, sub);
        notice.appendChild(info);
        sec.appendChild(notice);
      }
      sec.appendChild(accounts.root);
    } else if (noProvider || this.forceProviders) {
      const notice = document.createElement("div");
      notice.className = "bp-settings-notice warn";
      this.applyRowHighlight(notice, "accounts-providers");
      const info = document.createElement("div");
      info.className = "bp-settings-row-info";
      const head = document.createElement("div");
      head.className = "bp-settings-row-title";
      head.textContent = noProvider ? trs(noProvider.head) : t("provider.notice.head", "No AI provider connected");
      const sub = document.createElement("div");
      sub.className = "bp-settings-row-detail";
      sub.textContent = t(
        "web.settings.providers.browser",
        "Connect a provider in the Backplane desktop or mobile app under Settings → Accounts.",
      );
      info.append(head, sub);

      const btns = document.createElement("div");
      btns.className = "bp-set-btns";
      const link = document.createElement("a");
      link.className = "bp-link-btn primary";
      link.href = noProvider?.url || "backplane://settings/accounts";
      link.setAttribute("data-testid", "settings-open-accounts");
      link.textContent = noProvider ? trs(noProvider.button) : t("provider.notice.button", "Open Settings → Accounts");
      btns.appendChild(link);
      notice.append(info, btns);
      sec.appendChild(notice);
    } else {
      const row = document.createElement("div");
      row.className = "bp-settings-row";
      this.applyRowHighlight(row, "accounts-providers");
      const info = document.createElement("div");
      info.className = "bp-settings-row-info";
      const titleRow = document.createElement("div");
      titleRow.className = "bp-settings-row-title-wrap";
      const title = document.createElement("span");
      title.className = "bp-settings-row-title";
      title.textContent = "Provider connections";
      const pill = document.createElement("span");
      pill.className = "bp-status-pill ok";
      pill.textContent = t("gpui.acct.connected", "Connected");
      titleRow.append(title, pill);

      const detail = document.createElement("div");
      detail.className = "bp-settings-row-detail";
      detail.textContent = "Provider sign-ins, fallback order, API keys, and usage limits are managed in the Backplane desktop or mobile app.";
      info.append(titleRow, detail);

      const btns = document.createElement("div");
      btns.className = "bp-set-btns";
      const link = document.createElement("a");
      link.className = "bp-link-btn";
      link.href = "backplane://settings/accounts";
      link.setAttribute("data-testid", "settings-open-accounts");
      link.textContent = t("provider.notice.button", "Open Settings → Accounts");
      btns.appendChild(link);
      row.append(info, btns);
      sec.appendChild(row);
    }

    frag.appendChild(sec);
  }

  private renderPermissionsPage(frag: DocumentFragment): void {
    const sec = document.createElement("div");
    sec.className = "bp-settings-section";
    sec.setAttribute("data-testid", "settings-permissions-grants");
    sec.appendChild(
      renderPermissionsGrants(this.approvalGrants, {
        onRevoke: async (id) => {
          if (!this.cb.onRevokeApprovalGrant) return;
          this.approvalGrants = await this.cb.onRevokeApprovalGrant(id);
          if (this.openState && this.activePage === "agents") this.renderPane();
        },
      }),
    );
    frag.appendChild(sec);
  }

  private renderDevicesPage(frag: DocumentFragment, onlyRows?: Set<string>): void {
    const showSelf = !onlyRows || onlyRows.has("This browser");
    const showPaired = !onlyRows || onlyRows.has("Paired devices") || this.devicesRows.some((r) => onlyRows.has(r.title || r.head || ""));

    if (showSelf) {
      // This browser (session logout)
      const selfHead = document.createElement("div");
      selfHead.className = "bp-settings-subhead";
      selfHead.textContent = "This browser";
      frag.appendChild(selfHead);

      const selfRow = document.createElement("div");
      selfRow.className = "bp-settings-row";
      this.applyRowHighlight(selfRow, "machines-this-browser");
      const selfInfo = document.createElement("div");
      selfInfo.className = "bp-settings-row-info";
      const selfTitle = document.createElement("div");
      selfTitle.className = "bp-settings-row-title";
      selfTitle.textContent = "Browser session";
      const selfDetail = document.createElement("div");
      selfDetail.className = "bp-settings-row-detail";
      selfDetail.textContent = "Sign out and revoke this browser's session cookie.";
      selfInfo.append(selfTitle, selfDetail);

      const logoutBtn = document.createElement("button");
      logoutBtn.type = "button";
      logoutBtn.className = "primary stop";
      logoutBtn.textContent = t("agy.signout", "Sign out");
      logoutBtn.setAttribute("data-testid", "logout-btn");
      logoutBtn.addEventListener("click", () => {
        logoutBtn.disabled = true;
        void this.cb.onLogout().catch(() => {
          selfDetail.setAttribute("role", "alert");
          selfDetail.className = "bp-settings-row-detail bp-bad";
          selfDetail.textContent = t("web.logout.failed", "Could not confirm sign-out. Try again.");
          logoutBtn.disabled = false;
        });
      });
      selfRow.append(selfInfo, logoutBtn);
      frag.appendChild(selfRow);
    }

    if (!showPaired) return;

    // Paired devices from hub
    const devHead = document.createElement("div");
    devHead.className = "bp-settings-subhead";
    devHead.textContent = "Paired devices";
    this.applyRowHighlight(devHead, "machines-paired");
    frag.appendChild(devHead);

    if (this.devicesLoading) {
      const loading = document.createElement("div");
      loading.className = "bp-settings-empty";
      loading.textContent = "Loading paired devices…";
      frag.appendChild(loading);
      return;
    }

    if (this.devicesError) {
      const err = document.createElement("div");
      err.className = "bp-settings-notice bad";
      const txt = document.createElement("div");
      txt.className = "bp-settings-row-detail";
      txt.textContent = this.devicesError;
      err.appendChild(txt);
      frag.appendChild(err);
      return;
    }

    const visibleDevices = !onlyRows || onlyRows.has("Paired devices")
      ? this.devicesRows
      : this.devicesRows.filter((r) => onlyRows.has(r.title || r.head || ""));

    if (visibleDevices.length === 0) {
      const empty = document.createElement("div");
      empty.className = "bp-settings-empty";
      empty.textContent = "No paired devices listed.";
      frag.appendChild(empty);
    } else {
      for (const r of visibleDevices) {
        const rowEl = document.createElement("div");
        rowEl.className = "bp-settings-row";
        const devTitle = r.title || r.head || "";
        if (devTitle) this.applyRowHighlight(rowEl, `devices-row-${settingRowSlug(devTitle)}`);

        const info = document.createElement("div");
        info.className = "bp-settings-row-info";
        const titleWrap = document.createElement("div");
        titleWrap.className = "bp-settings-row-title-wrap";
        const lbl = document.createElement("span");
        lbl.className = "bp-settings-row-title";
        lbl.textContent = r.title || r.head || "";
        titleWrap.appendChild(lbl);

        const detailText = r.detail || r.text || "";
        if (detailText) {
          const pill = document.createElement("span");
          const low = detailText.toLowerCase();
          pill.className = "bp-status-pill " + (low.includes("this browser") ? "accent" : "neutral");
          pill.textContent = detailText;
          titleWrap.appendChild(pill);
        }
        info.appendChild(titleWrap);
        if (r.costCard) {
          const cc = renderCloudCostCard(r.costCard, { showButtons: false });
          if (cc) info.appendChild(cc);
        }
        rowEl.appendChild(info);

        if (r.buttons?.length) {
          const btns = document.createElement("div");
          btns.className = "bp-set-btns";
          for (const b of r.buttons) {
            const btn = document.createElement("button");
            btn.type = "button";
            if (b.primary) btn.className = "primary";
            if (b.danger) btn.className = "primary stop";
            btn.textContent = b.label || t("common.remove", "Remove");
            btn.addEventListener("click", () => {
              btn.disabled = true;
              void this.cb.onDevicesAct(b.action, b.value).finally(() => { void this.refresh(); });
            });
            btns.appendChild(btn);
          }
          rowEl.appendChild(btns);
        }
        frag.appendChild(rowEl);
      }
    }

    if (!onlyRows) {
      const note = document.createElement("div");
      note.className = "bp-settings-footnote";
      note.textContent = "Pair new browsers or phones, configure Tailscale HTTPS forwarding, or revoke access in desktop or mobile Settings → Devices.";
      frag.appendChild(note);
    }
  }

  private renderRingPage(frag: DocumentFragment): void {
    const sec = document.createElement("section");
    sec.className = "bp-settings-section";
    sec.setAttribute("data-testid", "settings-ring");
    this.applyRowHighlight(sec, "voice-recordings");

    if (!this.cb.onRingList || !(this.cb.hasRing?.() ?? false)) {
      const empty = document.createElement("div");
      empty.className = "bp-settings-empty";
      empty.textContent = "No voice recordings yet. Microphone and speech-to-text settings are managed in the desktop app.";
      sec.appendChild(empty);
      frag.appendChild(sec);
      return;
    }

    // the search: what was said, sent on Enter or Search
    const bar = document.createElement("form");
    bar.className = "bp-ring-search";
    const input = document.createElement("input");
    input.type = "search";
    input.className = "bp-ring-search-input";
    input.placeholder = t("ring.search.what.you.said", "Search what you said");
    input.setAttribute("aria-label", t("ring.search.what.you.said", "Search what you said"));
    input.setAttribute("data-testid", "ring-search");
    input.value = this.ringDraft;
    input.addEventListener("input", () => { this.ringDraft = input.value; });
    const go = document.createElement("button");
    go.type = "submit";
    go.className = "primary";
    go.textContent = t("common.search", "Search");
    bar.append(input, go);
    if (this.ringQuery) {
      const all = document.createElement("button");
      all.type = "button";
      all.className = "bp-btn-ghost";
      all.textContent = t("ring.show.all", "Show all");
      all.addEventListener("click", () => {
        this.ringDraft = "";
        this.ringQuery = "";
        void this.loadRing();
      });
      bar.appendChild(all);
    }
    bar.addEventListener("submit", (e) => {
      e.preventDefault();
      this.ringQuery = this.ringDraft.trim();
      void this.loadRing();
    });
    sec.appendChild(bar);

    const err = document.createElement("div");
    err.className = "bp-settings-notice bad" + (this.ringError ? "" : " bp-hidden");
    err.setAttribute("data-testid", "ring-error");
    err.textContent = this.ringError;
    sec.appendChild(err);
    this.ringErrorEl = err;

    const count = document.createElement("div");
    count.className = "bp-ring-count";
    count.setAttribute("data-testid", "ring-count");
    count.textContent = this.ringCountLine();
    sec.appendChild(count);
    this.ringCountEl = count;

    this.ringRows.clear();
    this.ringShownQuery = this.ringQuery;
    for (const n of this.ringList.notes) sec.appendChild(this.renderRingNote(n));
    const foot = document.createElement("div");
    foot.className = "bp-settings-footnote";
    foot.textContent = "Microphone and speech-to-text settings are managed in the desktop app.";
    sec.appendChild(foot);
    frag.appendChild(sec);
  }

  private renderRingNote(n: RingNote): HTMLElement {
    const row = document.createElement("div");
    row.className = "bp-ring-note" + (n.state === "failed" ? " bad" : "");
    row.setAttribute("data-testid", `ring-note-${n.id}`);

    const head = document.createElement("div");
    head.className = "bp-ring-note-head";
    const when = document.createElement("span");
    when.className = "bp-settings-row-title";
    const said = n.said > 0 ? new Date(n.said * 1000).toLocaleString(getLocale(), { dateStyle: "medium", timeStyle: "short" }) : "";
    when.textContent = [said, n.gesture].filter(Boolean).join(" · ");
    const state = document.createElement("span");
    head.append(when, state);
    const words = document.createElement("div");
    const meta = document.createElement("div");
    meta.className = "bp-settings-row-detail";
    const hear: HTMLButtonElement[] = [];

    const acts = document.createElement("div");
    acts.className = "bp-ring-acts";
    const src = ringAudioPath(n.play);
    if (src) {
      const audio = document.createElement("audio");
      audio.className = "bp-ring-audio";
      audio.controls = true;
      audio.preload = "none";
      audio.src = src;
      audio.setAttribute("data-testid", `ring-audio-${n.id}`);
      acts.appendChild(audio);
      for (const [engine, label] of [
        ["local", t("ring.hear.again.local", "Hear again (local)")],
        ["openai", t("ring.hear.again.openai", "Hear again (OpenAI)")],
      ] as const) {
        const b = document.createElement("button");
        b.type = "button";
        b.className = "bp-btn-ghost";
        b.textContent = label;
        b.setAttribute("data-testid", `ring-hear-${engine}-${n.id}`);
        hear.push(b);
        b.addEventListener("click", () => { void this.hearRing(n.id, engine); });
        acts.appendChild(b);
      }
    }
    if (n.thread && this.cb.onOpenThread) {
      const b = document.createElement("button");
      b.type = "button";
      b.className = "bp-btn-ghost";
      b.textContent = t("ring.what.happened", "What happened");
      b.addEventListener("click", () => {
        this.close();
        this.cb.onOpenThread?.(n.thread);
      });
      acts.appendChild(b);
    }

    row.append(head, words, meta);
    if (acts.childElementCount > 0) row.appendChild(acts);
    this.ringRows.set(n.id, { state, words, meta, hear });
    this.fillRingNote(n);
    return row;
  }

  private renderHomePage(frag: DocumentFragment): void {
    if (this.cb.machineSetup?.allowed()) {
      this.ownerSetup ??= new MachineSetup(this.cb.machineSetup);
      frag.appendChild(this.ownerSetup.root);
      return;
    }
    const home = this.cb.onGetHome?.() ?? null;
    const sec = document.createElement("section");
    sec.className = "bp-settings-section";
    sec.setAttribute("data-testid", "settings-home");
    const view = machinesView(home, this.cb.onGetHubName?.() ?? "", (key, fallback, args) => t(key, fallback, args));

    if (!view) {
      const empty = document.createElement("div");
      empty.className = "bp-settings-empty";
      empty.textContent = t("web.machines.none", "This hub did not say where Uberbot runs. Update Backplane on the computer it runs on.");
      sec.appendChild(empty);
      frag.appendChild(sec);
      return;
    }
    const el = (tag: string, cls: string, text = ""): HTMLElement => {
      const n = document.createElement(tag);
      n.className = cls;
      if (text) n.textContent = text;
      return n;
    };
    const pill = (text: string, tone: string): HTMLElement => el("span", `bp-status-pill ${tone || "neutral"}`, text);
    const subhead = (text: string): HTMLElement => el("div", "bp-settings-subhead", text);

    // where the uberbot runs: the one thing this page is for
    sec.appendChild(subhead("Assistant home"));
    const row = el("div", "bp-settings-row");
    row.setAttribute("data-testid", "machines-where");
    this.applyRowHighlight(row, "machines-linked");
    const info = el("div", "bp-settings-row-info");
    const titleWrap = el("div", "bp-settings-row-title-wrap");
    titleWrap.append(el("span", "bp-settings-row-title", view.where), pill(view.kind, "neutral"), pill(view.state.text, view.state.tone));
    const sub = el("div", "bp-settings-row-detail" + (view.detailTone === "bad" ? " bp-bad" : view.detailTone === "warn" ? " bp-warn" : ""), view.detail);
    sub.setAttribute("data-testid", "machines-where-detail");
    info.append(titleWrap, sub);
    row.appendChild(info);
    sec.appendChild(row);

    const permission = el("div","bp-settings-row bp-machines-permission");
    permission.setAttribute("data-testid","machines-do");
    permission.append(el("strong","","Pairing is read-only here"),
      el("div","bp-settings-row-detail","Fleet updates run from this browser. Grant Machines control in Settings → Devices on the desktop or phone to pair or move machines."));
    sec.prepend(permission);
    const stepRow = (label: string, note: string, mark: string, tone: string): HTMLElement => {
      const r = el("div", "bp-settings-row bp-machines-step" + (mark ? ` ${mark}` : ""));
      const m = el("span", "bp-machines-mark", mark === "done" ? "\u2713" : mark === "todo" ? "\u25CB" : "");
      m.setAttribute("aria-hidden", "true");
      const i = el("div", "bp-settings-row-info");
      const title = el("span", "bp-settings-row-title", label);
      if (mark) title.setAttribute("aria-label", `${label} (${mark === "done" ? t("tour.done", "Done") : t("inbox.task.todo", "To do")})`);
      i.appendChild(title);
      if (note) i.appendChild(el("div", "bp-settings-row-detail" + (tone === "bad" ? " bp-bad" : tone === "warn" ? " bp-warn" : ""), note));
      r.append(m, i);
      return r;
    };
    // what is left to do, as the hub lists it (the same checklist the desktop and the phones show)
    if (view.steps.length > 0) {
      const list = el("div", "bp-machines-steps");
      list.setAttribute("data-testid", "machines-steps");
      const lines = (note: string): string => note.split("\n").map((l) => trs(l)).join("\n");
      // the hub's own heading for a machine's list ("Set up cloud-vm") is the section's; without one, ours
      if (!view.steps[0].intro) sec.appendChild(subhead(t("web.machines.steps", "Finish setting up")));
      for (const s of view.steps) {
        if (s.intro) {
          list.appendChild(subhead(trs(s.label)));
          if (s.note) list.appendChild(el("div", "bp-settings-row-detail bp-machines-lead", lines(s.note)));
        } else {
          const row = stepRow(trs(s.label), lines(s.note), s.mark, s.tone);
          if (s.sub) row.classList.add("bp-machines-sub");
          if (s.phase) row.dataset.phase = s.phase;
          list.appendChild(row);
        }
      }
      sec.appendChild(list);
    }

    // nothing linked yet: the same three steps, all still to do
    if (view.hint) {
      sec.appendChild(subhead(view.hint.title));
      const lead = el("div", "bp-settings-row-detail bp-machines-lead bp-machines-do", view.hint.detail);
      lead.setAttribute("data-testid", "machines-hint");
      sec.appendChild(lead);
      for (const h of view.hint.steps) sec.appendChild(stepRow(h.label, h.note, "todo", ""));
    }

    if (view.machines.length > 0) {
      sec.appendChild(subhead(t("web.machines.yours", "Your machines")));
      // whether the bot may run builds and tools there: the hub's sentence, shown only (the answer is changed on the computer or the phone)
      const tools = machineToolsLines(home?.machines);
      for (const [at, m] of view.machines.entries()) {
        const r = el("div", "bp-settings-row");
        r.setAttribute("data-testid", "machines-machine");
        const i = el("div", "bp-settings-row-info");
        const tw = el("div", "bp-settings-row-title-wrap");
        // (what it is, a Cloud VM or a computer, leads the hub's note: no pill saying it twice)
        tw.appendChild(el("span", "bp-settings-row-title", m.name));
        i.appendChild(tw);
        if (m.note) i.appendChild(el("div", "bp-settings-row-detail bp-machines-note" + (m.tone === "bad" ? " bp-bad" : m.tone === "warn" ? " bp-warn" : ""), m.note.split("\n").map((l) => l.split(" · ").map((x) => trs(x)).join(" · ")).join("\n")));
        if (tools[at]) i.appendChild(machineToolsLine(tools[at]));
        r.appendChild(i);
        if (m.terminalLink && this.cb.onMachineTerminal) {
          const link = m.terminalLink;
          const button = document.createElement("button");
          button.className = "bp-btn-ghost";
          button.textContent = trs("Open terminal");
          button.onclick = () => this.cb.onMachineTerminal?.(link, m.name);
          r.appendChild(button);
        }
        sec.appendChild(r);
      }
    }

    frag.appendChild(sec);
  }

  /** Refresh MCP Settings live when hub pushes `mcp.oauth` or `info.mcp` updates. */
  public refreshMcpIfOpen(): void {
    if (this.openState && this.activePage === "agents") {
      void this.loadMcp();
    }
  }

  private syncMcpPoll(): void {
    const needsPoll = this.openState && this.activePage === "agents" && this.mcpRows.some((r) => r.pill?.tone === "busy");
    if (needsPoll && this.mcpPollTimer === null) {
      this.mcpPollTimer = window.setInterval(() => {
        if (!this.openState || this.activePage !== "agents") {
          this.stopMcpPoll();
          return;
        }
        void this.loadMcp();
      }, 1000);
    } else if (!needsPoll) {
      this.stopMcpPoll();
    }
  }

  private stopMcpPoll(): void {
    if (this.mcpPollTimer !== null) {
      window.clearInterval(this.mcpPollTimer);
      this.mcpPollTimer = null;
    }
  }

  private async loadMcp(): Promise<void> {
    if (!this.cb.onMcpPage || !(this.cb.hasMcp?.() ?? true)) return;
    const gen = ++this.mcpGen;
    this.mcpLoading = !this.mcpLoaded;
    if (this.mcpLoading && this.openState && this.activePage === "agents") this.renderPane();
    try {
      const reply = await this.cb.onMcpPage(this.mcpUi, this.mcpFields);
      if (gen !== this.mcpGen) return;
      this.mcpRows = Array.isArray(reply.rows) ? reply.rows : [];
      this.mcpUi = reply.ui ?? {};
      this.mcpError = "";
      this.mcpLoaded = true;
      this.syncMcpPoll();
    } catch (e) {
      if (gen !== this.mcpGen) return;
      this.mcpError = e instanceof Error ? e.message : "Could not load MCP servers";
    } finally {
      if (gen === this.mcpGen) {
        this.mcpLoading = false;
        if (this.openState && this.activePage === "agents") this.renderPane();
      }
    }
  }

  private async actMcp(action: string, value: string): Promise<void> {
    if (action === "open-url") {
      if (/^https?:\/\//i.test(value)) window.open(value, "_blank", "noopener,noreferrer");
      return;
    }
    if (!this.cb.onMcpAct) return;
    const gen = ++this.mcpGen;
    try {
      const extra: Record<string, string> = {};
      if (action === "mcp-oauth-start" || action === "mcp-oauth-reauth") {
        extra.callback_mode = "hub";
        extra.origin = window.location.origin;
      }
      const reply = await this.cb.onMcpAct(action, value, this.mcpUi, this.mcpFields, extra);
      if (gen !== this.mcpGen) return;
      this.mcpRows = Array.isArray(reply.rows) ? reply.rows : [];
      this.mcpUi = reply.ui ?? {};
      this.mcpError = "";
      if (reply.open_url && /^https?:\/\//i.test(reply.open_url)) {
        window.open(reply.open_url, "_blank", "noopener,noreferrer");
      }
      this.syncMcpPoll();
      this.renderPane();
    } catch (e) {
      if (gen !== this.mcpGen) return;
      this.mcpError = e instanceof Error ? e.message : "Action failed";
      this.renderPane();
    }
  }

  private mcpButtons(buttons: SkillPageButton[], toggle?: { on: boolean; action: string; value: string }, press?: { action: string; value: string }): HTMLElement {
    const bar = document.createElement("div");
    bar.className = "bp-settings-row-actions";
    bar.style.display = "flex";
    bar.style.flexWrap = "wrap";
    bar.style.gap = "6px";
    for (const b of buttons) {
      if (toggle && b.action === toggle.action && b.action === "mcp-toggle") continue;
      if (press && b.action === press.action && b.action === "mcp-view") continue;
      const btn = document.createElement("button");
      btn.type = "button";
      btn.className = "bp-settings-btn" + (b.on ? " primary" : "");
      btn.textContent = trs(b.label);
      btn.setAttribute("data-testid", `mcp-btn-${b.action}-${b.value}`);
      btn.setAttribute("aria-label", trs(b.label));
      btn.addEventListener("click", (ev) => {
        ev.stopPropagation();
        void this.actMcp(b.action, b.value);
      });
      bar.appendChild(btn);
    }
    return bar;
  }

  private renderMcpPage(frag: DocumentFragment): void {
    const sec = document.createElement("section");
    sec.className = "bp-settings-section";
    sec.setAttribute("data-testid", "settings-mcp");
    this.applyRowHighlight(sec, "agents-mcp");

    if (!this.cb.onMcpPage) {
      const empty = document.createElement("div");
      empty.className = "bp-settings-empty";
      empty.textContent = "This hub does not expose MCP settings yet.";
      sec.appendChild(empty);
      frag.appendChild(sec);
      return;
    }

    if (this.mcpLoading) {
      const loading = document.createElement("div");
      loading.className = "bp-settings-empty";
      loading.textContent = "Loading MCP servers…";
      sec.appendChild(loading);
      frag.appendChild(sec);
      return;
    }

    if (this.mcpError) {
      const err = document.createElement("div");
      err.className = "bp-settings-notice bad";
      const txt = document.createElement("div");
      txt.className = "bp-settings-row-detail";
      txt.textContent = this.mcpError;
      const dismiss = document.createElement("button");
      dismiss.type = "button";
      dismiss.textContent = t("common.dismiss", "Dismiss");
      dismiss.addEventListener("click", () => {
        this.mcpError = "";
        this.renderPane();
      });
      err.append(txt, dismiss);
      sec.appendChild(err);
    }

    for (const r of this.mcpRows) {
      const wrap = document.createElement("div");
      if (r.in) wrap.className = "bp-skill-in";

      if (r.kind === "head") {
        const bar = document.createElement("div");
        bar.className = "bp-settings-row";
        const info = document.createElement("div");
        info.className = "bp-settings-row-info";
        const note = document.createElement("div");
        note.className = "bp-settings-row-detail";
        note.textContent = r.note ? trs(r.note) : "";
        info.appendChild(note);
        bar.appendChild(info);
        if (r.buttons?.length) bar.appendChild(this.mcpButtons(r.buttons));
        wrap.appendChild(bar);
      } else if (r.kind === "group") {
        const h = document.createElement("div");
        h.className = "bp-settings-subhead";
        h.textContent = trs(r.label);
        wrap.appendChild(h);
      } else if (r.kind === "notice") {
        const n = document.createElement("div");
        n.className = `bp-settings-notice ${r.tone || ""}`.trim();
        const info = document.createElement("div");
        info.className = "bp-settings-row-info";
        info.style.minWidth = "0";
        const lbl = document.createElement("div");
        lbl.className = "bp-settings-row-title";
        lbl.textContent = trs(r.label);
        info.appendChild(lbl);
        if (r.note) {
          const det = document.createElement("div");
          det.className = "bp-settings-row-detail";
          det.textContent = trs(r.note);
          info.appendChild(det);
        }
        n.appendChild(info);
        if (r.buttons?.length) n.appendChild(this.mcpButtons(r.buttons));
        wrap.appendChild(n);
      } else if (r.kind === "empty") {
        const empty = document.createElement("div");
        empty.className = "bp-settings-empty";
        empty.textContent = trs(r.label);
        wrap.appendChild(empty);
      } else if (r.kind === "card") {
        const card = document.createElement("div");
        card.className = "bp-settings-row bp-skill-card" + (r.open ? " open" : "");
        card.style.flexWrap = "wrap";
        card.style.gap = "8px";
        if (r.id) card.setAttribute("data-testid", `mcp-card-${r.id}`);
        const info = document.createElement("div");
        info.className = "bp-settings-row-info";
        info.style.minWidth = "0";
        info.style.flex = "1 1 220px";
        const titleWrap = document.createElement("div");
        titleWrap.className = "bp-settings-row-title-wrap";
        titleWrap.style.display = "flex";
        titleWrap.style.flexWrap = "wrap";
        titleWrap.style.alignItems = "center";
        titleWrap.style.gap = "6px";
        const title = document.createElement("span");
        title.className = "bp-settings-row-title";
        title.style.overflowWrap = "anywhere";
        title.textContent = r.title || r.label;
        titleWrap.appendChild(title);
        if (r.pill?.text) {
          const pill = document.createElement("span");
          const tone = r.pill.tone === "dim" ? "neutral" : r.pill.tone;
          pill.className = `bp-status-pill ${tone}`;
          pill.setAttribute("role", "status");
          pill.setAttribute("aria-live", "polite");
          pill.setAttribute("data-testid", `mcp-pill-${r.id || r.label}`);
          pill.textContent = trs(r.pill.text);
          titleWrap.appendChild(pill);
        }
        info.appendChild(titleWrap);
        if (r.sub) {
          const sub = document.createElement("div");
          sub.className = "bp-settings-row-detail";
          sub.style.fontFamily = "var(--bp-mono, monospace)";
          sub.style.overflowWrap = "anywhere";
          sub.textContent = r.sub;
          info.appendChild(sub);
        }
        if (r.meta) {
          const meta = document.createElement("div");
          meta.className = "bp-settings-row-detail";
          meta.textContent = r.meta;
          info.appendChild(meta);
        }
        card.appendChild(info);
        const controls = document.createElement("div");
        controls.style.display = "flex";
        controls.style.alignItems = "center";
        controls.style.gap = "8px";
        controls.style.flexWrap = "wrap";
        if (r.buttons?.length) controls.appendChild(this.mcpButtons(r.buttons, r.toggle, r.press));
        if (r.toggle) {
          const tgl = document.createElement("input");
          tgl.type = "checkbox";
          tgl.checked = Boolean(r.toggle.on);
          tgl.setAttribute("role", "switch");
          tgl.setAttribute("aria-checked", String(Boolean(r.toggle.on)));
          tgl.setAttribute("aria-label", `Enable ${r.title || r.label}`);
          tgl.setAttribute("data-testid", `mcp-toggle-${r.id || r.label}`);
          tgl.style.width = "16px";
          tgl.style.height = "16px";
          tgl.style.cursor = "pointer";
          tgl.style.accentColor = "var(--bp-accent, #3b82f6)";
          tgl.addEventListener("click", (e) => { e.stopPropagation(); });
          tgl.addEventListener("change", (e) => {
            e.stopPropagation();
            void this.actMcp(r.toggle!.action, r.toggle!.value);
          });
          controls.appendChild(tgl);
        }
        if (controls.childNodes.length > 0) card.appendChild(controls);
        if (r.press) {
          card.style.cursor = "pointer";
          card.addEventListener("click", () => { void this.actMcp(r.press!.action, r.press!.value); });
        }
        wrap.appendChild(card);
      } else if (r.kind === "actions" && r.buttons?.length) {
        const bar = document.createElement("div");
        bar.className = "bp-settings-row";
        if (r.note) {
          const det = document.createElement("div");
          det.className = "bp-settings-row-detail";
          det.textContent = trs(r.note);
          bar.appendChild(det);
        }
        bar.appendChild(this.mcpButtons(r.buttons));
        wrap.appendChild(bar);
      }
      if (wrap.childNodes.length > 0) sec.appendChild(wrap);
    }

    frag.appendChild(sec);
  }

  private async loadSkills(): Promise<void> {
    if (!this.cb.onSkillsPage || !(this.cb.hasSkills?.() ?? false)) return;
    const gen = ++this.skillsGen;
    this.skillsLoading = !this.skillsLoaded;
    if (this.skillsLoading && this.openState && this.activePage === "agents") this.renderPane();
    try {
      const reply = await this.cb.onSkillsPage(this.skillsUi, this.skillsFields);
      if (gen !== this.skillsGen) return;
      this.skillsRows = Array.isArray(reply.rows) ? reply.rows : [];
      this.skillsUi = reply.ui ?? {};
      this.skillsError = "";
      this.skillsLoaded = true;
    } catch (e) {
      if (gen !== this.skillsGen) return;
      const why = e instanceof Error ? e.message : "";
      this.skillsDenied = /not allowed for browser/i.test(why);
      this.skillsError = this.skillsDenied ? "" : (why || "Could not load skills.");
      this.skillsLoaded = true;
    } finally {
      if (gen === this.skillsGen) {
        this.skillsLoading = false;
        if (this.openState && this.activePage === "agents") this.renderPane();
      }
    }
  }

  private async actSkills(action: string, value: string): Promise<void> {
    if (!this.cb.onSkillsAct) return;
    const gen = ++this.skillsGen;
    if (action === "skill-view" && (value === "" || value === "add" || value.startsWith("edit:"))) {
      this.skillsFields = {};
    }
    try {
      const reply = await this.cb.onSkillsAct(action, value, this.skillsUi, this.skillsFields);
      if (gen !== this.skillsGen) return;
      this.skillsRows = Array.isArray(reply.rows) ? reply.rows : [];
      this.skillsUi = reply.ui ?? {};
      this.skillsError = "";
      if (action === "skill-add" || action === "skill-save" || action === "skill-remove") {
        this.skillsFields = {};
      }
    } catch (e) {
      if (gen !== this.skillsGen) return;
      this.skillsError = e instanceof Error && e.message ? e.message : "Could not update skills.";
    } finally {
      if (gen === this.skillsGen && this.openState && this.activePage === "agents") {
        this.renderPane();
      }
    }
  }

  private renderSkillsPage(frag: DocumentFragment): void {
    const sec = document.createElement("section");
    sec.className = "bp-settings-section";
    sec.setAttribute("data-testid", "settings-skills");
    this.applyRowHighlight(sec, "agents-skills");

    if (!this.cb.onSkillsPage || !(this.cb.hasSkills?.() ?? false)) {
      const empty = document.createElement("div");
      empty.className = "bp-settings-empty";
      empty.textContent = "This hub does not expose Skills management yet.";
      sec.appendChild(empty);
      frag.appendChild(sec);
      return;
    }

    if (this.skillsLoading) {
      const loading = document.createElement("div");
      loading.className = "bp-settings-empty";
      loading.textContent = t("settings.skills.loading", "Loading skills…");
      sec.appendChild(loading);
      frag.appendChild(sec);
      return;
    }

    if (this.skillsDenied) {
      const row = document.createElement("div");
      row.className = "bp-settings-row";
      row.setAttribute("data-testid", "settings-skills-managed");
      const info = document.createElement("div");
      info.className = "bp-settings-row-info";
      const title = document.createElement("div");
      title.className = "bp-settings-row-title";
      title.textContent = t("settings.skills.managed.title", "Managed in the desktop app");
      const detail = document.createElement("div");
      detail.className = "bp-settings-row-detail";
      detail.textContent = t("settings.skills.managed.detail", "Skills run with your agents, so adding, editing and removing them is done in the Backplane desktop app: Settings → Skills. Skills you add there work in threads you start from this browser.");
      info.append(title, detail);
      row.appendChild(info);
      sec.appendChild(row);
      frag.appendChild(sec);
      return;
    }

    if (this.skillsError) {
      const err = document.createElement("div");
      err.className = "bp-settings-notice bad";
      const txt = document.createElement("div");
      txt.className = "bp-settings-row-detail";
      txt.textContent = this.skillsError;
      const dismiss = document.createElement("button");
      dismiss.type = "button";
      dismiss.textContent = t("common.dismiss", "Dismiss");
      dismiss.addEventListener("click", () => {
        this.skillsError = "";
        this.renderPane();
      });
      err.append(txt, dismiss);
      sec.appendChild(err);
    }

    for (const r of this.skillsRows) {
      const wrap = document.createElement("div");
      if (r.in) wrap.className = "bp-skill-in";

      if (r.kind === "head") {
        const bar = document.createElement("div");
        bar.className = "bp-settings-row";
        const info = document.createElement("div");
        info.className = "bp-settings-row-info";
        const note = document.createElement("div");
        note.className = "bp-settings-row-detail";
        note.textContent = r.note ? trs(r.note) : "";
        info.appendChild(note);
        bar.appendChild(info);
        if (r.buttons?.length) bar.appendChild(this.skillButtons(r.buttons));
        wrap.appendChild(bar);
      } else if (r.kind === "group") {
        const h = document.createElement("div");
        h.className = "bp-settings-subhead";
        h.textContent = trs(r.label);
        wrap.appendChild(h);
      } else if (r.kind === "notice") {
        const n = document.createElement("div");
        n.className = `bp-settings-notice ${r.tone || ""}`.trim();
        const info = document.createElement("div");
        info.className = "bp-settings-row-info";
        const lbl = document.createElement("div");
        lbl.className = "bp-settings-row-title";
        lbl.textContent = trs(r.label);
        info.appendChild(lbl);
        if (r.note) {
          const det = document.createElement("div");
          det.className = "bp-settings-row-detail";
          det.textContent = trs(r.note);
          info.appendChild(det);
        }
        n.appendChild(info);
        if (r.buttons?.length) n.appendChild(this.skillButtons(r.buttons));
        wrap.appendChild(n);
      } else if (r.kind === "empty") {
        const empty = document.createElement("div");
        empty.className = "bp-settings-empty";
        const lbl = document.createElement("div");
        lbl.className = "bp-settings-row-title";
        lbl.textContent = trs(r.label);
        empty.appendChild(lbl);
        if (r.note) {
          const det = document.createElement("div");
          det.className = "bp-settings-row-detail";
          det.textContent = trs(r.note);
          empty.appendChild(det);
        }
        wrap.appendChild(empty);
      } else if (r.kind === "panel") {
        const p = document.createElement("div");
        p.className = "bp-settings-row bp-skill-panel";
        const info = document.createElement("div");
        info.className = "bp-settings-row-info";
        const lbl = document.createElement("div");
        lbl.className = "bp-settings-row-title";
        lbl.textContent = trs(r.label);
        info.appendChild(lbl);
        if (r.note) {
          const det = document.createElement("div");
          det.className = "bp-settings-row-detail";
          det.textContent = r.note;
          info.appendChild(det);
        }
        p.appendChild(info);
        if (r.buttons?.length) p.appendChild(this.skillButtons(r.buttons));
        wrap.appendChild(p);
      } else if (r.kind === "code") {
        const pre = document.createElement("pre");
        pre.className = "bp-skill-code";
        pre.textContent = r.text || "";
        wrap.appendChild(pre);
      } else if (r.kind === "card") {
        const card = document.createElement("div");
        card.className = "bp-settings-row bp-skill-card" + (r.open ? " open" : "");
        if (r.id) card.setAttribute("data-testid", `skill-card-${r.id}`);
        const info = document.createElement("div");
        info.className = "bp-settings-row-info";
        const titleWrap = document.createElement("div");
        titleWrap.className = "bp-settings-row-title-wrap";
        const title = document.createElement("span");
        title.className = "bp-settings-row-title";
        title.textContent = r.title || r.label;
        titleWrap.appendChild(title);
        if (r.badge) {
          const badge = document.createElement("span");
          badge.className = "bp-status-pill warn";
          badge.textContent = trs(r.badge);
          titleWrap.appendChild(badge);
        }
        if (r.pill?.text) {
          const pill = document.createElement("span");
          pill.className = `bp-status-pill ${r.pill.tone === "dim" ? "neutral" : r.pill.tone}`;
          pill.textContent = trs(r.pill.text);
          titleWrap.appendChild(pill);
        }
        info.appendChild(titleWrap);
        if (r.sub) {
          const sub = document.createElement("div");
          sub.className = "bp-settings-row-detail";
          sub.textContent = r.sub;
          info.appendChild(sub);
        }
        if (r.meta) {
          const meta = document.createElement("div");
          meta.className = "bp-settings-row-detail";
          meta.textContent = r.meta;
          info.appendChild(meta);
        }
        card.appendChild(info);
        if (r.buttons?.length) card.appendChild(this.skillButtons(r.buttons));
        wrap.appendChild(card);
      } else {
        const rowEl = document.createElement("div");
        rowEl.className = "bp-settings-row" + (r.fields?.length ? " bp-skill-form-row" : "");
        const info = document.createElement("div");
        info.className = "bp-settings-row-info";
        if (r.label) {
          const lbl = document.createElement("div");
          lbl.className = "bp-settings-row-title";
          lbl.textContent = trs(r.label);
          info.appendChild(lbl);
        }
        if (r.note) {
          const det = document.createElement("div");
          det.className = "bp-settings-row-detail";
          det.textContent = trs(r.note);
          info.appendChild(det);
        }
        rowEl.appendChild(info);
        if (r.fields?.length) {
          for (const f of r.fields) {
            if (!(f.name in this.skillsFields) && f.value) {
              this.skillsFields[f.name] = f.value;
            }
            const cur = this.skillsFields[f.name] ?? f.value ?? "";
            const input = (f.lines && f.lines > 1)
              ? document.createElement("textarea")
              : document.createElement("input");
            if (input instanceof HTMLTextAreaElement) {
              input.rows = f.lines ?? 6;
              input.className = "bp-skill-textarea";
            } else {
              input.type = "text";
              input.className = "bp-skill-input";
            }
            input.placeholder = f.hint || "";
            input.value = cur;
            input.setAttribute("data-testid", `skill-field-${f.name}`);
            input.addEventListener("input", () => {
              this.skillsFields[f.name] = input.value;
            });
            rowEl.appendChild(input);
          }
        }
        if (r.buttons?.length) rowEl.appendChild(this.skillButtons(r.buttons));
        wrap.appendChild(rowEl);
      }

      sec.appendChild(wrap);
    }

    frag.appendChild(sec);
  }

  private skillButtons(buttons: SkillPageButton[]): HTMLElement {
    const group = document.createElement("div");
    group.className = "bp-settings-switch-wrap";
    for (const b of buttons) {
      const lbl = b.label.trim().toLowerCase();
      if (lbl === "on" || lbl === "off") {
        const sw = document.createElement("button");
        sw.type = "button";
        const checked = b.on;
        sw.className = "bp-switch" + (checked ? " on" : "");
        sw.setAttribute("role", "switch");
        sw.setAttribute("aria-checked", checked ? "true" : "false");
        sw.setAttribute("aria-label", checked ? "Enabled" : "Disabled");
        sw.setAttribute("data-testid", `skill-btn-${b.action}`);
        const thumb = document.createElement("span");
        thumb.className = "bp-switch-thumb";
        sw.appendChild(thumb);
        sw.addEventListener("click", () => {
          sw.disabled = true;
          void this.actSkills(b.action, b.value);
        });
        group.appendChild(sw);
      } else {
        const btn = document.createElement("button");
        btn.type = "button";
        btn.className = "bp-chip" + (b.on ? " active" : "");
        btn.textContent = trs(b.label);
        btn.setAttribute("data-testid", `skill-btn-${b.action}`);
        btn.addEventListener("click", () => {
          btn.disabled = true;
          void this.actSkills(b.action, b.value);
        });
        group.appendChild(btn);
      }
    }
    return group;
  }
}
