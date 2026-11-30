// Pure Web Settings model: taxonomy, search/filter, and browser preference resolution.
// Zero DOM imports so it can be unit tested directly with bun test.

export type WebThemePref = "auto" | "dark" | "light";
export type WebLocalePref = "auto" | "en" | "es" | "ja";
export type SettingsPageId = "appearance" | "providers" | "skills" | "ring" | "devices" | "home";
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
  icon: "sun" | "cpu" | "zap" | "mic" | "link" | "globe";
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

export interface SettingsSearchMatch {
  item: SettingsSearchItem;
  rank: number;
  why: string;
}

export interface SettingsNavMatch {
  page: SettingsPageMeta;
  hits: string[];
}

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
    subtitle: "Kept in this browser only. Never sent to the hub.",
    icon: "sun",
    keywords: ["theme", "dark", "light", "dark mode", "light mode", "auto", "color", "font size", "scale", "language", "locale", "english", "espanol", "japanese"],
  },
  {
    id: "providers",
    group: "ai",
    title: "AI providers",
    subtitle: "Account sign-ins live in the desktop or mobile app.",
    icon: "cpu",
    keywords: ["accounts", "api key", "token", "secret", "claude", "codex", "antigravity", "grok", "openai", "anthropic", "signin", "login", "model"],
  },
  {
    id: "skills",
    group: "ai",
    title: "Skills",
    subtitle: "Custom and built-in skills available across all AI providers.",
    icon: "zap",
    keywords: ["skill", "custom", "skill.md", "bundled", "prompt", "workflow"],
  },
  {
    id: "ring",
    group: "ai",
    title: "Ring",
    subtitle: "Voice notes from your Pebble ring. Its webhook is set up in the desktop or mobile app.",
    icon: "mic",
    keywords: ["pebble", "index", "voice", "mic", "microphone", "dictation", "note", "notes", "recording", "recordings", "play", "hear", "transcribe", "search"],
  },
  {
    id: "devices",
    group: "connect",
    title: "Devices & browser",
    subtitle: "This browser session and paired devices on this hub.",
    icon: "link",
    keywords: ["sign out", "logout", "session", "cookie", "revoke", "paired", "phone", "qr code", "pair phone", "browser", "pair", "proxy", "network"],
  },
  {
    id: "home",
    group: "connect",
    title: "Home machine",
    subtitle: "Which machine hosts your always-on hub and bots.",
    icon: "globe",
    keywords: ["host", "boat", "move", "online", "away", "queued", "linked", "proxy", "network", "backup"],
  },
];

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
    const kwLow = (item.keywords ?? []).join(" ").toLowerCase();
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
        [it.rowTitle, it.rowDetail, it.pageTitle, it.groupLabel, ...(it.keywords ?? [])].join(" "),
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
