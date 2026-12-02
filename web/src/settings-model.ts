// Pure Web Settings model: taxonomy, semantic search/filter, budget/quota parsers,
// and browser preference resolution. Zero DOM imports so it can be unit tested with bun test.

export type WebThemePref = "auto" | "dark" | "light";
export type WebLocalePref = "auto" | "en" | "es" | "ja";
export type SettingsPageId = "appearance" | "limits" | "providers" | "skills" | "ring" | "devices" | "home";
export type SettingsGroupId = "general" | "ai" | "connect";

export interface SettingsGroupMeta {
  id: SettingsGroupId;
  label: string;
}

export interface SettingsPageMeta {
  id: SettingsPageId;
  group: SettingsGroupId;
  title: string;
  subtitle: string;
  icon: "sun" | "sliders" | "cpu" | "zap" | "mic" | "link" | "globe";
  keywords: string[];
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
  { id: "general", label: "General" },
  { id: "ai", label: "Agents and tools" },
  { id: "connect", label: "Connect" },
];

export const SETTINGS_PAGES: readonly SettingsPageMeta[] = [
  {
    id: "appearance",
    group: "general",
    title: "Appearance",
    subtitle: "Theme, language, time zone, and screen-sharing privacy for this browser.",
    icon: "sun",
    keywords: [
      "theme", "dark", "light", "dark mode", "light mode", "auto", "color", "colour",
      "colours", "colors", "palette", "font size", "scale", "language", "locale",
      "english", "espanol", "japanese", "time zone", "timezone", "tz", "clock",
      "utc", "dst", "gmt", "streamer", "privacy", "mask", "hide", "redact",
      "screen share", "recording", "obs",
    ],
  },
  {
    id: "limits",
    group: "general",
    title: "Limits & budgets",
    subtitle: "Optional per-task spend caps and unattended usage stop thresholds.",
    icon: "sliders",
    keywords: [
      "budget", "spend", "limit", "cost", "cap", "max cost", "task budget",
      "money", "dollars", "usd", "tokens", "unlimited", "quota", "usage",
      "5-hour", "five hour", "weekly", "7-day", "seven day", "reserve",
      "unattended", "autonomous", "routine", "swarm", "pause", "stop",
      "percent", "threshold", "allowance",
    ],
  },
  {
    id: "providers",
    group: "ai",
    title: "AI providers",
    subtitle: "Sign this hub in to its AI providers and Google.",
    icon: "cpu",
    keywords: [
      "accounts", "api key", "token", "secret", "credential", "vault", "sign in", "login", "oauth", "device code", "google", "gmail", "calendar",
      "claude", "codex", "antigravity", "grok", "openai", "anthropic",
      "signin", "login", "model", "fallback", "failover", "usage limit",
    ],
  },
  {
    id: "skills",
    group: "ai",
    title: "Skills",
    subtitle: "Custom and built-in skills available across all AI providers.",
    icon: "zap",
    keywords: ["skill", "skills", "custom", "skill.md", "bundled", "prompt", "workflow", "instructions"],
  },
  {
    id: "ring",
    group: "ai",
    title: "Ring",
    subtitle: "Voice notes from your Pebble ring. Its webhook is set up in the desktop or mobile app.",
    icon: "mic",
    keywords: [
      "pebble", "index", "voice", "mic", "microphone", "dictation", "whisper",
      "note", "notes", "recording", "recordings", "play", "hear", "transcribe",
      "audio", "search",
    ],
  },
  {
    id: "devices",
    group: "connect",
    title: "Devices & browser",
    subtitle: "This browser session and paired devices on this hub.",
    icon: "link",
    keywords: [
      "sign out", "logout", "session", "cookie", "revoke", "paired", "phone",
      "android", "iphone", "qr code", "pair phone", "browser", "pair",
      "proxy", "network", "tailscale", "vpn", "remote",
    ],
  },
  {
    id: "home",
    group: "connect",
    title: "Home machine",
    subtitle: "Which machine hosts your always-on hub and bots.",
    icon: "globe",
    keywords: [
      "host", "boat", "move", "online", "away", "queued", "linked",
      "proxy", "network", "backup", "tailscale", "tailnet", "remote",
    ],
  },
];

/**
 * Plain-English synonym table ported from `native/host/src/present/settings.rs` (`ALSO`).
 * Maps normalized row IDs or lowercase row titles to extra searchable phrases.
 */
export const SETTINGS_SYNONYMS: Readonly<Record<string, readonly string[]>> = {
  "appearance-theme": ["dark mode", "light mode", "colours", "colors", "palette", "appearance", "night mode"],
  "appearance-language": ["locale", "english", "espanol", "japanese", "language", "translation", "i18n"],
  "appearance-timezone": ["timezone", "time zone", "clock", "utc", "gmt", "dst", "iana", "offset", "schedule", "night"],
  "appearance-streamer": ["streamer", "privacy", "mask", "hide", "redact", "screen share", "recording", "obs", "anonymous"],
  "limits-budget": ["budget", "spend", "limit", "cost", "cap", "max cost", "task budget", "money", "dollars", "usd", "tokens", "unlimited"],
  "limits-quota-5h": ["quota", "usage", "limit", "5-hour", "five hour", "5h", "reserve", "unattended", "autonomous", "routine", "swarm", "pause", "stop", "percent", "threshold", "allowance"],
  "limits-quota-weekly": ["quota", "usage", "limit", "weekly", "7-day", "seven day", "reserve", "unattended", "autonomous", "routine", "swarm", "pause", "stop", "percent", "threshold", "allowance"],
  "providers-connections": ["accounts", "api key", "token", "secret", "credential", "vault", "claude", "codex", "antigravity", "grok", "openai", "signin", "fallback", "failover", "enterprise", "cloud", "sync"],
  "skills-custom": ["skill", "skills", "custom", "skill.md", "bundled", "workflow", "autocomplete", "prompt", "instructions"],
  "ring-recordings": ["pebble", "voice", "mic", "microphone", "dictation", "whisper", "note", "recording", "play", "hear", "transcribe", "audio"],
  "devices-this-browser": ["logout", "sign out", "session", "cookie", "revoke"],
  "devices-paired": ["phone", "pair", "pair phone", "qr code", "android", "iphone", "revoke", "browser", "proxy", "network", "tailscale", "remote"],
  "home-machine": ["boat", "move", "online", "away", "queued", "machine", "proxy", "network", "backup", "tailscale", "tailnet"],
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
