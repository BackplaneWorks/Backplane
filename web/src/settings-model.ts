// Pure Web Settings model: taxonomy, semantic search/filter, budget/quota parsers,
// and browser preference resolution. Zero DOM imports so it can be unit tested with bun test.

export type WebThemePref = "auto" | "dark" | "light";
export type WebLocalePref = "auto" | "en" | "es" | "ja";
export type SettingsPageId = "general" | "accounts" | "enterprise" | "notifications" | "agents" | "voice" | "machines" | "editors" | "keybinds" | "labs" | "about";
export type SettingsGroupId = "general" | "workspace" | "system";

export interface SettingsGroupMeta {
  id: SettingsGroupId;
  label: string;
}

export interface SettingsPageMeta {
  id: SettingsPageId;
  group: SettingsGroupId;
  /** Single-noun sidebar nav label (1:1 across all 4 clients). */
  title: string;
  /** Full page header title (1:1 across all 4 clients). */
  headerTitle: string;
  subtitle: string;
  icon: "sun" | "user" | "globe" | "bell" | "cpu" | "mic" | "link" | "sliders" | "zap" | "flask-conical" | "info";
  keywords: string[];
}

/** Map legacy Web/hub page IDs to the canonical 9-section slugs so deep links never break. */
export function canonSettingsPage(raw: string | null | undefined): SettingsPageId {
  switch ((raw ?? "").trim().toLowerCase()) {
    case "general":
    case "appearance":
    case "threads":
    case "mouse":
    case "browser":
    case "git":
      return "general";
    case "accounts":
    case "limits":
    case "providers":
    case "keys":
    case "usage":
    case "ordering":
      return "accounts";
    case "enterprise":
    case "hubs":
      return "enterprise";
    case "notifications":
    case "timezone":
      return "notifications";
    case "agents":
    case "permissions":
    case "skills":
    case "mcp":
    case "rules":
    case "writing":
      return "agents";
    case "voice":
    case "ring":
      return "voice";
    case "keybinds": return "keybinds";
    case "editors":
      return "editors";
    case "machines":
    case "devices":
    case "home":
    case "web":
      return "machines";
    case "labs": return "labs";
    case "about":
    case "privacy":
    case "setup":
    case "network":
    case "import":
    case "developer":
    case "improve":
    case "improvements":
      return "about";
    default:
      return "general";
  }
}

export interface SettingsSearchItem {
  pageId: SettingsPageId;
  pageTitle: string;
  groupLabel: string;
  rowTitle: string;
  rowDetail: string;
  rowId?: string;
  keywords?: string[];
}

export interface EnterpriseAutolinkStatus {
  enabled?: boolean;
  state?: string;
  machineId?: string;
  machineName?: string;
  certExpiresAt?: string;
  reason?: string;
  updatedAt?: number;
}

export interface CloudProgressInput {
  phase?: string;
  step?: number;
  failedStep?: number;
  failed_step?: number;
  failed_phase?: string;
  failedPhase?: string;
  vmId?: string;
  vmName?: string;
  startedMs?: number;
  started_ms?: number;
  phaseMs?: number;
  phase_ms?: number;
  elapsedMs?: number;
  elapsed_ms?: number;
  error?: string;
  action?: string;
  actionValue?: string;
  action_value?: string;
  retry?: boolean;
  retry_action?: string;
  retryAction?: string;
  retry_value?: string;
  retryValue?: string;
}

export interface CloudProgressStepView {
  id: string;
  label: string;
  state: "done" | "active" | "todo" | "failed";
}

export interface CloudProgressView {
  phase: string;
  steps: CloudProgressStepView[];
  elapsedLabel: string;
  error: string;
  canRetry: boolean;
  retryAction: string;
  retryValue: string;
  isReady: boolean;
  isFailed: boolean;
}

export const CLOUD_PHASES: ReadonlyArray<readonly [string, string]> = [
  ["signing_in", "Signing in"],
  ["creating", "Creating Cloud Hub"],
  ["booting", "Booting"],
  ["pairing", "Pairing this device"],
  ["ready", "Ready"],
];

export function isSafeAuthUrl(url: string): boolean {
  if (!url || url.length > 8000 || /[\s\x00-\x1f\x7f]/.test(url)) return false;
  let rest = "";
  let isHttps = false;
  if (url.startsWith("https://")) {
    isHttps = true;
    rest = url.slice("https://".length);
  } else if (url.startsWith("http://")) {
    rest = url.slice("http://".length);
  } else {
    return false;
  }
  const authority = rest.split(/[/?#]/, 1)[0] ?? "";
  if (!authority || authority.includes("@")) return false;
  if (isHttps) return true;
  const host = authority.startsWith("[")
    ? authority.slice(1).split("]", 1)[0] ?? ""
    : authority.split(":", 1)[0] ?? "";
  return host === "127.0.0.1" || host === "localhost" || host === "::1";
}

export function formatCloudElapsedMs(elapsedMs: number): string {
  const secs = Math.max(0, Math.floor(elapsedMs / 1000));
  if (secs < 60) return `${secs}s`;
  return `${Math.floor(secs / 60)}m ${String(secs % 60).padStart(2, "0")}s`;
}

function cloudPhaseIndex(phase: string): number {
  switch (phase) {
    case "signing_in":
    case "signing-in":
    case "waiting":
      return 0;
    case "creating":
    case "provisioning":
      return 1;
    case "booting":
    case "starting":
    case "waking":
      return 2;
    case "pairing":
    case "connecting":
      return 3;
    case "ready":
    case "online":
    case "paired":
      return 4;
    default:
      return -1;
  }
}

function cleanNoBoat(raw: string | undefined): string {
  const s = (raw ?? "").trim();
  return s.toLowerCase().includes("boat") ? "" : s;
}

export function formatCloudProgress(cp: CloudProgressInput | null | undefined): CloudProgressView | null {
  if (!cp || typeof cp !== "object") return null;
  const phase = (cp.phase ?? "").trim();
  if (!phase) return null;
  const isFailed = phase === "failed" || phase === "error";
  const isReady = phase === "ready" || phase === "online" || phase === "paired";
  const rawFailedStep = cp.failedStep ?? cp.failed_step;
  const activeIdx = isFailed
    ? typeof rawFailedStep === "number" && Number.isFinite(rawFailedStep)
      ? Math.max(0, Math.min(CLOUD_PHASES.length - 1, Math.floor(rawFailedStep)))
      : (() => {
          const idx = cloudPhaseIndex((cp.failed_phase ?? cp.failedPhase ?? "").trim());
          return idx >= 0 ? idx : 1;
        })()
    : typeof cp.step === "number" && Number.isFinite(cp.step)
      ? Math.max(0, Math.min(CLOUD_PHASES.length - 1, Math.floor(cp.step)))
      : cloudPhaseIndex(phase);
  if (activeIdx < 0) return null;

  const steps: CloudProgressStepView[] = CLOUD_PHASES.map(([id, label], idx) => {
    let state: CloudProgressStepView["state"];
    if (isReady) state = "done";
    else if (isFailed) state = idx < activeIdx ? "done" : idx === activeIdx ? "failed" : "todo";
    else state = idx < activeIdx ? "done" : idx === activeIdx ? "active" : "todo";
    return { id, label, state };
  });

  const directElapsed = cp.elapsedMs ?? cp.elapsed_ms;
  const started = cp.startedMs ?? cp.started_ms ?? 0;
  const phaseMs = cp.phaseMs ?? cp.phase_ms ?? 0;
  const elapsedLabel = typeof directElapsed === "number" && Number.isFinite(directElapsed) && directElapsed >= 0
    ? formatCloudElapsedMs(directElapsed)
    : started > 0 && phaseMs >= started
      ? formatCloudElapsedMs(phaseMs - started)
      : "";

  const hasExplicitAction = typeof cp.action === "string";
  const explicitAction = hasExplicitAction ? cp.action!.trim() : "";
  const canRetry = hasExplicitAction ? (explicitAction.length > 0 && (isFailed || !isReady)) : (isFailed && cp.retry !== false);
  const retryAction = hasExplicitAction
    ? explicitAction
    : (cp.retry_action ?? cp.retryAction ?? "").trim() || "enterprise-vm-create";
  const retryValue = hasExplicitAction
    ? (cp.actionValue ?? cp.action_value ?? "").trim()
    : (cp.retry_value ?? cp.retryValue ?? "").trim();

  return {
    phase,
    steps,
    elapsedLabel,
    error: cleanNoBoat(cp.error),
    canRetry,
    retryAction,
    retryValue,
    isReady,
    isFailed,
  };
}

export interface RemoteHubStatus {
  configured?: boolean;
  id?: string;
  vm_id?: string;
  status?: string;
  label?: string;
  url?: string;
}

export interface RemoteHubView {
  label: string;
  statusText: string;
  text: string;
  tone: "ok" | "accent" | "warn" | "bad" | "dim";
  vmId: string;
  canWake: boolean;
  isSleeping: boolean;
  isBusy: boolean;
}

export function formatRemoteHubStatus(
  rh: RemoteHubStatus | null | undefined,
  labels: { cloudVm?: string; online?: string; offline?: string; configured?: string } = {},
): RemoteHubView | null {
  if (!rh || rh.configured !== true) return null;
  const vm = labels.cloudVm ?? "Cloud VM";
  const rawLabel = cleanNoBoat(rh.label);
  const label = rawLabel || vm;
  const st = (rh.status ?? "").trim();
  const vmId = (rh.vm_id ?? rh.id ?? "").trim();
  let statusText: string;
  let tone: RemoteHubView["tone"] = "dim";
  let canWake = false;
  let isSleeping = false;
  let isBusy = false;
  switch (st) {
    case "up":
    case "online":
    case "running":
    case "ready":
      statusText = labels.online ?? "Online";
      tone = "ok";
      break;
    case "sleeping":
    case "stopped":
    case "suspended":
    case "paused":
      statusText = "Sleeping — wakes on open";
      tone = "dim";
      canWake = true;
      isSleeping = true;
      break;
    case "waking":
    case "starting":
    case "booting":
      statusText = "Waking…";
      tone = "accent";
      isBusy = true;
      break;
    case "creating":
    case "provisioning":
      statusText = "Creating Cloud Hub…";
      tone = "accent";
      isBusy = true;
      break;
    case "pairing":
      statusText = "Pairing this device…";
      tone = "accent";
      isBusy = true;
      break;
    case "down":
    case "offline":
      statusText = labels.offline ?? "Offline";
      tone = "warn";
      canWake = true;
      break;
    case "error":
    case "failed":
      statusText = "Needs attention";
      tone = "bad";
      canWake = true;
      break;
    default:
      statusText = labels.configured ?? "Configured";
      tone = "dim";
      break;
  }
  const text = label === vm ? `${vm}: ${statusText}` : `${vm} ${label}: ${statusText}`;
  return { label, statusText, text, tone, vmId, canWake, isSleeping, isBusy };
}

export interface EnterpriseAutolinkView {
  text: string;
  tone: "ok" | "warn" | "bad" | "dim";
  /** Link (after an unlink) or Reconnect is offered. */
  canReconnect: boolean;
  /** The person unlinked this desktop: the button says Link, not Reconnect. */
  isUnlinked: boolean;
  canUnlink: boolean;
}

export interface EnterpriseAutolinkLabels {
  label?: string;
  thisDesktop?: string;
  connected?: string;
  linking?: string;
  reconnecting?: string;
  starting?: string;
  unlinked?: string;
  authExpired?: string;
  error?: string;
}

/**
 * The desktop hub's own link to the account: its status line and which of Unlink and Link / Reconnect to offer.
 * `null` when the hub does not link itself (`autolink` absent) and when the server does not offer it
 * (`disabled_on_server`): nothing to show, nothing for the person to do.
 */
export function formatEnterpriseAutolink(
  al: EnterpriseAutolinkStatus | null | undefined,
  labels: EnterpriseAutolinkLabels = {},
): EnterpriseAutolinkView | null {
  if (!al || al.enabled !== true || al.state === "disabled_on_server") return null;
  const prefix = labels.label ?? "Desktop hub";
  const rawName = (al.machineName ?? "").trim();
  const name = !rawName || rawName.toLowerCase().includes("boat")
    ? (labels.thisDesktop ?? "This desktop")
    : rawName;
  const rawReason = (al.reason ?? "").trim();
  const reason = rawReason.toLowerCase().includes("boat") ? "" : rawReason;
  // one line: the prefix, the desktop's name (unless the state is the server's), the state, and the reason where it explains the state
  // the last three say what can be pressed: Reconnect (or Link), whether that is Link, and Unlink (as the desktop app offers them)
  const row = (label: string, tone: EnterpriseAutolinkView["tone"], named = true, why = false, canReconnect = false, isUnlinked = false, canUnlink = false): EnterpriseAutolinkView => ({
    text: `${prefix}: ${named ? `${name} · ` : ""}${label}${why && reason ? ` — ${reason}` : ""}`,
    tone,
    canReconnect,
    isUnlinked,
    canUnlink,
  });
  switch (al.state || "idle") {
    case "connected": return row(labels.connected ?? "Connected", "ok", true, false, false, false, true);
    case "linking": return row(labels.linking ?? "Linking…", "dim");
    case "reconnecting": return row(labels.reconnecting ?? "Reconnecting…", "warn", true, true, true, false, true);
    case "idle": return row(labels.starting ?? "Starting…", "dim", true, false, true);
    case "unlinked": return row(labels.unlinked ?? "Unlinked", "dim", true, false, true, true);
    case "unlinked_by_admin": return row(labels.unlinked ?? "Unlinked", "bad", true, true, false, true);
    case "auth_expired": return row(labels.authExpired ?? "Sign-in expired", "bad", false);
    default: return row(labels.error ?? "Link error", "bad", false, true, true);
  }
}

export interface SettingsSearchMatch {
  item: SettingsSearchItem;
  rank: number;
  why: string;
}

export interface SettingsNavMatch {
  page: SettingsPageMeta;
  hits: string[];
}

export type ValidationResult =
  | { ok: true; canonical: string }
  | { ok: false; error: string };

export const BUDGET_PRESETS = ["5", "10", "25", "50"] as const;
export const QUOTA_PRESETS = ["50", "75", "80", "90"] as const;

export const SETTINGS_GROUPS: readonly SettingsGroupMeta[] = [
  { id: "general", label: "App" },
  { id: "workspace", label: "Workspace" },
  { id: "system", label: "System" },
];

export const SETTINGS_PAGES: readonly SettingsPageMeta[] = [
  {
    id: "general",
    group: "general",
    title: "General",
    headerTitle: "General",
    subtitle: "Theme, language, and screen-sharing privacy.",
    icon: "sun",
    keywords: [
      "appearance", "theme", "dark", "light", "dark mode", "light mode", "auto", "color", "colour",
      "palette", "font size", "scale", "language", "locale", "english", "espanol", "japanese",
      "streamer", "privacy", "mask", "hide", "redact", "screen share", "recording", "obs",
    ],
  },
  {
    id: "keybinds", group: "general", title: "Keybinds", headerTitle: "Keybinds",
    subtitle: "Keyboard shortcuts for Backplane and your editors.", icon: "sliders", keywords: ["keyboard","shortcuts","hotkeys","rotate","route","wire","extrude","measure","command palette"],
  },
  {
    id: "accounts",
    group: "general",
    title: "Accounts",
    headerTitle: "Accounts & Providers",
    subtitle: "AI providers, spend caps, and unattended usage limits.",
    icon: "user",
    keywords: [
      "accounts", "providers", "ai providers", "api key", "token", "secret", "credential", "vault",
      "sign in", "login", "oauth", "google", "claude", "codex", "antigravity", "grok", "openai",
      "budget", "spend", "limit", "cost", "cap", "max cost", "task budget", "dollars", "usd",
      "unlimited", "quota", "usage", "5-hour", "weekly", "reserve", "unattended", "threshold",
    ],
  },
  {
    id: "enterprise",
    group: "general",
    title: "Enterprise",
    headerTitle: "Enterprise & Cloud",
    subtitle: "SSO sign-in, desktop hub autolink, and cloud sync.",
    icon: "globe",
    keywords: [
      "enterprise", "cloud", "sso", "autolink", "sync", "remote", "hub", "hubs", "connect", "unlink",
    ],
  },
  {
    id: "notifications",
    group: "general",
    title: "Notifications",
    headerTitle: "Notifications",
    subtitle: "Alert sounds, time zone, and quiet hours.",
    icon: "bell",
    keywords: [
      "notifications", "alerts", "sound", "chime", "test sound", "time zone", "timezone", "tz",
      "clock", "utc", "dst", "gmt", "quiet hours", "dnd", "do not disturb", "mute",
    ],
  },
  {
    id: "agents",
    group: "workspace",
    title: "Agents",
    headerTitle: "Agents & Permissions",
    subtitle: "Tool approvals, custom skills, and extensions.",
    icon: "cpu",
    keywords: [
      "agents", "permissions", "grants", "approval", "approvals", "revoke", "allow", "tool",
      "skill", "skills", "custom", "skill.md", "bundled", "prompt", "workflow", "instructions",
    ],
  },
  {
    id: "voice",
    group: "workspace",
    title: "Voice",
    headerTitle: "Voice & Audio",
    subtitle: "Ring recordings and voice notes.",
    icon: "mic",
    keywords: [
      "ring", "pebble", "index", "voice", "mic", "microphone", "dictation", "whisper",
      "note", "notes", "recording", "recordings", "play", "hear", "transcribe", "audio", "search",
    ],
  },
  {
    id: "machines",
    group: "workspace",
    title: "Machines",
    headerTitle: "Machines & Pairing",
    subtitle: "This browser session, paired devices, and linked computers.",
    icon: "link",
    keywords: [
      "devices", "sign out", "logout", "session", "cookie", "revoke", "paired", "phone",
      "android", "iphone", "qr code", "pair phone", "browser", "pair", "proxy", "network",
      "tailscale", "vpn", "remote", "host", "home", "cloud", "vm", "assistant", "always-on",
      "server", "move", "online", "away", "queued", "linked",
    ],
  },
  {
    id: "editors", group: "workspace", title: "Editors", headerTitle: "Hardware & Editors",
    subtitle: "PCB and schematic editors.", icon: "sliders", keywords: ["eda", "backend", "tscircuit", "kicad", "board", "schematic"],
  },
  {
    id: "labs", group: "system", title: "Labs", headerTitle: "Labs",
    subtitle: "Try experimental features on this hub.", icon: "flask-conical",
    keywords: ["beta", "kicad code mode", "experimental", "scripts"],
  },
  {
    id: "about",
    group: "system",
    title: "About",
    headerTitle: "About & System",
    subtitle: "Hub connection, browser diagnostics, and privacy.",
    icon: "info",
    keywords: [
      "about", "version", "updates", "diagnostics", "privacy", "system", "connection", "status",
    ],
  },
];

/**
 * Plain-English synonym table ported from `native/host/src/present/settings.rs` (`ALSO`).
 * Maps normalized row IDs or lowercase row titles to extra searchable phrases.
 */
export const SETTINGS_SYNONYMS: Readonly<Record<string, readonly string[]>> = {
  "general-theme": ["dark mode", "light mode", "colours", "colors", "palette", "appearance", "night mode"],
  "general-language": ["locale", "english", "espanol", "japanese", "language", "translation", "i18n"],
  "general-streamer": ["streamer", "privacy", "mask", "hide", "redact", "screen share", "recording", "obs", "anonymous"],
  "notifications-sound": ["sound", "chime", "audio", "alert", "ding", "mute", "notifications"],
  "notifications-timezone": ["timezone", "time zone", "clock", "utc", "gmt", "dst", "iana", "offset", "schedule", "night"],
  "notifications-categories": ["notifications", "push", "alerts", "approvals", "mailroom", "turns", "swarm", "system", "reminders"],
  "notifications-timeout": ["timeout", "hold", "active", "desktop", "web", "suppress", "suppression", "idle", "double"],
  "notifications-devices": ["apns", "fcm", "sandbox", "production", "iphone", "android", "test push", "diagnostics", "delivery", "error"],
  "accounts-budget": ["budget", "spend", "limit", "cost", "cap", "max cost", "task budget", "money", "dollars", "usd", "tokens", "unlimited"],
  "accounts-quota-5h": ["quota", "usage", "limit", "5-hour", "five hour", "5h", "reserve", "unattended", "autonomous", "routine", "swarm", "pause", "stop", "percent", "threshold", "allowance"],
  "accounts-quota-weekly": ["quota", "usage", "limit", "weekly", "7-day", "seven day", "reserve", "unattended", "autonomous", "routine", "swarm", "pause", "stop", "percent", "threshold", "allowance"],
  "accounts-providers": ["accounts", "api key", "token", "secret", "credential", "vault", "claude", "codex", "antigravity", "grok", "openai", "signin", "fallback", "failover"],
  "enterprise-status": ["enterprise", "cloud", "sso", "autolink", "sync", "remote", "hub"],
  "agents-permissions": ["permissions", "grants", "approval", "approvals", "revoke", "allow", "tool"],
  "agents-sandbox": ["sandbox", "shield", "bwrap", "bubblewrap", "landlock", "seatbelt", "strict", "workspace", "writable", "isolation", "network"],
  "agents-skills": ["skill", "skills", "custom", "skill.md", "bundled", "workflow", "autocomplete", "prompt", "instructions"],
  "voice-recordings": ["ring", "pebble", "voice", "mic", "microphone", "dictation", "whisper", "note", "recording", "play", "hear", "transcribe", "audio"],
  "machines-this-browser": ["logout", "sign out", "session", "cookie", "revoke"],
  "machines-paired": ["phone", "pair", "pair phone", "qr code", "android", "iphone", "revoke", "browser", "proxy", "network", "tailscale", "remote"],
  "machines-linked": ["cloud vm", "assistant", "always-on", "home", "move", "online", "away", "queued", "machine", "proxy", "network", "backup", "tailscale", "tailnet"],
  "about-connection": ["about", "version", "updates", "diagnostics", "privacy", "status"],
};

export function parseThemePref(raw: string | null | undefined): WebThemePref {
  if (raw === "dark" || raw === "light" || raw === "auto") return raw;
  return "auto";
}

export function parseLocalePref(raw: string | null | undefined): WebLocalePref {
  if (raw === "en" || raw === "es" || raw === "ja" || raw === "auto") return raw;
  return "auto";
}

export function resolveTheme(pref: WebThemePref, hubTheme?: string | null): "dark" | "light" {
  if (pref === "dark" || pref === "light") return pref;
  return hubTheme === "light" ? "light" : "dark";
}

/** Validate and canonicalize a per-task USD budget (matching `native/host/src/agents/budget.rs`). */
export function parseBudgetUsd(raw: string): ValidationResult {
  const s = raw.trim();
  if (!s || /^off$/i.test(s) || /^unlimited$/i.test(s)) {
    return { ok: true, canonical: "" };
  }
  const stripped = s.startsWith("$") ? s.slice(1).trim() : s;
  if (!/^\d+(?:\.\d{1,4})?$/.test(stripped)) {
    return { ok: false, error: "Enter a dollar amount like 5 or 12.50, or Off for unlimited." };
  }
  const val = Number.parseFloat(stripped);
  if (!Number.isFinite(val) || val < 0 || val > 100000) {
    return { ok: false, error: "Enter a dollar amount between 0.01 and 100000, or Off for unlimited." };
  }
  if (val === 0) return { ok: true, canonical: "" };
  const canonical = Number.isInteger(val) ? String(val) : String(Number(val.toFixed(2)));
  return { ok: true, canonical };
}

/** Validate and canonicalize an unattended usage stop threshold % (1..=99, matching `native/host/src/agents/quota.rs`). */
export function parseQuotaStopPct(raw: string): ValidationResult {
  const s = raw.trim();
  if (!s || /^off$/i.test(s)) {
    return { ok: true, canonical: "" };
  }
  const stripped = s.endsWith("%") ? s.slice(0, -1).trim() : s;
  if (!/^\d+$/.test(stripped)) {
    return { ok: false, error: "Enter a whole percentage from 1 to 99, or Off." };
  }
  const n = Number.parseInt(stripped, 10);
  if (n === 0) return { ok: true, canonical: "" };
  if (n < 1 || n >= 100) {
    return { ok: false, error: "Enter a whole percentage from 1 to 99, or Off." };
  }
  return { ok: true, canonical: String(n) };
}

export function settingRowSlug(label: string): string {
  return label
    .trim()
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-+|-+$/g, "");
}

function splitTerms(query: string): string[] {
  return query.trim().toLowerCase().split(/\s+/).filter(Boolean);
}

function effectiveKeywords(item: SettingsSearchItem): string[] {
  const extra = item.rowId ? SETTINGS_SYNONYMS[item.rowId] : undefined;
  if (!extra || extra.length === 0) return item.keywords ?? [];
  if (!item.keywords || item.keywords.length === 0) return Array.from(extra);
  return [...item.keywords, ...extra];
}

function matchesAllTerms(haystack: string, terms: string[]): boolean {
  if (terms.length === 0) return true;
  const low = haystack.toLowerCase();
  return terms.every((term) => low.includes(term));
}

export function rankSearchItems(
  items: readonly SettingsSearchItem[],
  query: string,
): SettingsSearchMatch[] {
  const terms = splitTerms(query);
  if (terms.length === 0) return [];
  const qLow = terms.join(" ");
  const out: Array<SettingsSearchMatch & { order: number }> = [];

  for (let i = 0; i < items.length; i++) {
    const item = items[i];
    const titleLow = item.rowTitle.toLowerCase();
    const detailLow = item.rowDetail.toLowerCase();
    const kws = effectiveKeywords(item);
    const kwLow = kws.join(" ").toLowerCase();
    const pageLow = `${item.pageTitle} ${item.groupLabel}`.toLowerCase();

    const inTitle = (t: string) => titleLow.includes(t);
    const inKw = (t: string) => kwLow.includes(t);
    const inDetail = (t: string) => detailLow.includes(t);
    const inPage = (t: string) => pageLow.includes(t);

    if (!terms.every((t) => inTitle(t) || inKw(t) || inDetail(t) || inPage(t))) continue;
    if (!terms.some((t) => inTitle(t) || inKw(t) || inDetail(t))) continue;

    let rank = 3;
    let why = "";
    if (terms.every(inTitle)) {
      rank = titleLow.startsWith(qLow) || titleLow.startsWith(terms[0]) ? 0 : 1;
    } else if (terms.every((t) => inTitle(t) || inKw(t) || inPage(t))) {
      rank = 2;
      if (kwLow.includes(qLow)) {
        why = query.trim();
      } else {
        const extra = terms.filter((t) => !inTitle(t));
        why = extra.length > 0 ? extra.join(" ") : query.trim();
      }
    }
    out.push({ item, rank, why, order: i });
  }

  out.sort((a, b) => a.rank - b.rank || a.order - b.order);
  return out.map(({ item, rank, why }) => ({ item, rank, why }));
}

export function filterSearchItems(
  items: readonly SettingsSearchItem[],
  query: string,
): SettingsSearchItem[] {
  return rankSearchItems(items, query).map((m) => m.item);
}

export function filterSettingsNav(
  pages: readonly SettingsPageMeta[],
  items: readonly SettingsSearchItem[],
  query: string,
): SettingsNavMatch[] {
  const terms = splitTerms(query);
  if (terms.length === 0) {
    return pages.map((page) => ({ page, hits: [] }));
  }

  const groupLabelById = new Map(SETTINGS_GROUPS.map((g) => [g.id, g.label]));
  const out: SettingsNavMatch[] = [];

  for (const page of pages) {
    const pageItems = items.filter((it) => it.pageId === page.id);
    const matchedRows = pageItems.filter((it) =>
      matchesAllTerms(
        [it.rowTitle, it.rowDetail, it.pageTitle, it.groupLabel, ...effectiveKeywords(it)].join(" "),
        terms,
      ),
    );
    const pageMatches = matchesAllTerms(
      [groupLabelById.get(page.group) ?? "", page.title, page.subtitle, ...page.keywords].join(" "),
      terms,
    );

    if (pageMatches || matchedRows.length > 0) {
      const hits: string[] = [];
      for (const r of matchedRows) {
        if (!hits.includes(r.rowTitle)) hits.push(r.rowTitle);
        if (hits.length >= 2) break;
      }
      out.push({ page, hits });
    }
  }
  return out;
}

// ---- Settings › Machines: where the uberbot runs and what is left to set up, in plain words ----
// The hub's `home` object (net/home.rs) is all a browser gets: pairing a machine, signing agents in on it and moving the uberbot are refused to
// browsers (data/webpolicy.rs), so this page explains and points at the desktop and phone apps. `steps` and `machines` are the hub's own rows
// (the Machines page's checklist and list, read-only), drawn as they come.

export interface HomeStepRow { label: string; note?: string; step?: string; tone?: string; intro?: boolean; sub?: boolean; phase?: string }
export interface HomeMachineRow { terminalLink?: string; name: string; kind?: string; note?: string; tone?: string }
export interface MachinesHome {
  kind: "local" | "peer" | "boat";
  name: string;
  online: boolean;
  queuedCount: number;
  canMoveHere: boolean;
  moving?: { to: string; state: "moving" | "failed"; step?: string; note?: string };
  steps?: HomeStepRow[];
  machines?: HomeMachineRow[];
}
export type MachinesTone = "ok" | "warn" | "bad" | "accent" | "neutral";
export interface MachinesView {
  /** The machine the uberbot runs on, as its row's title. */
  where: string;
  /** What kind of machine that is. */
  kind: string;
  state: { text: string; tone: MachinesTone };
  /** What runs there and what stays on the machine this browser talks to. */
  detail: string;
  detailTone: MachinesTone;
  /** "Move it back" is offered (the hub decides: `canMoveHere`). */
  moveBack: string;
  /** `intro`: the list's own heading ("Set up cloud-vm") and what it is for. */
  steps: Array<{ label: string; note: string; mark: "done" | "todo" | ""; tone: string; intro: boolean; sub?: boolean; phase?: string }>;
  machines: Array<{ terminalLink?: string; name: string; kind: string; note: string; tone: string }>;
  /** Shown when the uberbot runs on the hub's own machine and the hub lists nothing to finish: what a Cloud VM is for. */
  hint: { title: string; detail: string; steps: Array<{ label: string; note: string }> } | null;
  /** Where the pressing happens: this page only shows. */
  footnote: string;
}
/** `tr(key, English, args)`: the catalog's message for the key, else the English, with `{name}` arguments filled. */
export type MachinesTr = (key: string, fallback: string, args?: Record<string, string>) => string;

function cleanRows<T>(raw: unknown, each: (o: Record<string, unknown>) => T | null): T[] {
  if (!Array.isArray(raw)) return [];
  const out: T[] = [];
  for (const r of raw) {
    if (!r || typeof r !== "object") continue;
    const v = each(r as Record<string, unknown>);
    if (v) out.push(v);
  }
  return out;
}
const txt = (v: unknown): string => (typeof v === "string" ? v.trim() : "");

/** What the Machines page shows for `home` on the hub called `hub` (the machine this browser talks to); null when the hub sent no home. */
export function machinesView(home: MachinesHome | null, hub: string, tr: MachinesTr): MachinesView | null {
  if (!home) return null;
  const here = hub.trim() || tr("web.machines.kind.here", "This computer");
  const local = home.kind === "local";
  const cloud = home.kind === "boat";
  const name = home.name.trim() || (cloud ? tr("enterprise.remote.cloud.vm", "Cloud VM") : here);
  const args = { name, here };
  let state: MachinesView["state"] = { text: tr("web.machines.state.online", "Online"), tone: "ok" };
  let detail = local
    ? tr("web.machines.local", "Projects, hardware, and assistant run on {here} while it is on.", args)
    : cloud
      ? tr("web.machines.cloud", "Projects stay on {here}; assistant runs always-on on your Cloud VM.", args)
      : tr("web.machines.peer", "Projects stay on {here}; assistant runs on {name}.", args);
  let detailTone: MachinesTone = "neutral";
  const mv = home.moving;
  if (mv?.state === "moving") {
    const to = mv.to.trim() || name;
    if (mv.step === "retrying") {
      state = { text: tr("web.machines.state.retrying", "Reconnecting"), tone: "warn" };
      detail = tr("web.machines.moving.retrying", "Reconnecting to {to} — transfer paused, will resume automatically.", { to });
      detailTone = "warn";
    } else {
      state = { text: tr("web.machines.state.moving", "Moving"), tone: "accent" };
      detail = mv.step
        ? tr("web.machines.moving.step", "Moving Uberbot to {to}: {step}", { to, step: mv.step })
        : tr("web.machines.moving", "Moving Uberbot to {to}…", { to });
      detailTone = "accent";
    }
  } else if (mv?.state === "failed") {
    state = { text: tr("web.machines.state.failed", "Move failed"), tone: "bad" };
    let clean = (mv.note ?? "").replace(/^home\.[a-z_.]+:\s*/i, "").trim();
    if (/enospc|no space left on device/i.test(clean)) {
      clean = `${mv.to?.trim() || name} is out of disk space. Free up space there and try again.`;
    }
    detail = clean
      ? tr("web.machines.failed.note", "Uberbot did not move: {note}", { note: clean })
      : tr("web.machines.failed", "Uberbot did not move. It still runs where it was.");
    detailTone = "bad";
  } else if (!home.online) {
    state = { text: tr("web.machines.state.away", "Away"), tone: "warn" };
    detail = home.queuedCount > 0
      ? tr("web.machines.away.queued", "{name} does not answer, so Uberbot is out of reach. {n} of your messages wait for it and are sent when it is back.", { name, n: String(home.queuedCount) })
      : tr("web.machines.away", "{name} does not answer, so Uberbot is out of reach until it is back.", { name });
    detailTone = "warn";
  }
  const steps = cleanRows(home.steps, (o) => {
    const label = txt(o.label);
    if (!label) return null;
    const step = txt(o.step);
    const mark: "done" | "todo" | "" = step === "done" || step === "todo" ? step : "";
    return { label, note: txt(o.note), mark, tone: txt(o.tone), intro: o.intro === true, ...(o.sub === true ? {sub:true} : {}), ...(txt(o.phase) ? {phase:txt(o.phase)} : {}) };
  });
  const machines = cleanRows(home.machines, (o) => {
    const n = txt(o.name);
    return n ? { ...(txt(o.terminalLink) ? {terminalLink: txt(o.terminalLink)} : {}), name: n, kind: txt(o.kind), note: txt(o.note), tone: txt(o.tone) } : null;
  });
  const quiet = !mv && home.online;
  return {
    where: local ? here : name,
    kind: local ? tr("web.machines.kind.here", "This computer") : cloud ? tr("enterprise.remote.cloud.vm", "Cloud VM") : tr("web.machines.kind.peer", "Your other computer"),
    state,
    detail,
    detailTone,
    moveBack: home.canMoveHere ? tr("web.machines.move.back", "Move Uberbot back to {here}", args) : "",
    steps,
    machines,
    hint: local && quiet && steps.length === 0
      ? {
          title: tr("web.machines.hint.title", "Keep assistant running while {here} sleeps", args),
          detail: tr("web.machines.hint", "Pair a computer or Cloud VM, sign in your agents, then choose where Uberbot runs."),
          steps: [
            { label: tr("web.machines.hint.pair", "1. Pair a Cloud VM"), note: tr("web.machines.hint.pair.note", "Its threads and projects then show in your sidebar.") },
            { label: tr("web.machines.hint.sign", "2. Sign in your agents on it"), note: tr("web.machines.hint.sign.note", "Claude, Codex and the others sign in once on the Cloud VM.") },
            { label: tr("web.machines.hint.move", "3. Move assistant there"), note: tr("web.machines.hint.move.note", "Moves your assistant, bots, routines, and alerts.") + " " + tr("web.machines.hint.move.stays", "Projects, KiCad, and hardware stay on {here}.", args) },
          ],
        }
      : null,
    footnote: tr("web.machines.footnote", "This browser has read-only access to machine setup. Manage its access in Settings → Devices on the desktop or phone."),
  };
}
