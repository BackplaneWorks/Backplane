// i18n helper backed by build-time filtered catalogs from i18n/{en,es,ja}.msg.
// eslint-disable-next-line @typescript-eslint/ban-ts-comment
// @ts-ignore virtual module injected by web/build.ts
import { CATALOGS } from "virtual:i18n";
import { assetUrl } from "./asset-url";
import { interpolate, orderNote, silentFolder } from "./i18n-format";

const preloadedI18n = (globalThis as { __bpI18n?: Record<string, Record<string, string>> }).__bpI18n;
if (preloadedI18n) {
  for (const lang in preloadedI18n) {
    CATALOGS[lang] = { ...CATALOGS[lang], ...preloadedI18n[lang] };
  }
}

/** Languages whose words for the page itself are in. (The viewer pane brings its own few words in every language: having some is not having these.) */
const pageWords = new Set(Object.keys(CATALOGS).filter((lang) => Object.keys(CATALOGS[lang]).length > 0));

let currentLocale = detectLocale();
const localeListeners = new Set<(locale: string) => void>();
const loadingLocales = new Map<string, Promise<void>>();

// Reverse lookup: English string -> catalog key (mirrors GPUI's trs() for hub-supplied labels & whys).
const EN_TO_KEY = new Map<string, string>();
/** Takes up the words that come with a chunk of the page (the viewer pane's), for `t` and `trs`. */
export function addWords(more: typeof CATALOGS): void {
  for (const lang in more) CATALOGS[lang] = { ...CATALOGS[lang], ...more[lang] };
  for (const [k, v] of Object.entries(more.en || {})) {
    if (typeof v === "string" && !EN_TO_KEY.has(v)) {
      EN_TO_KEY.set(v, k);
    }
  }
}
addWords(CATALOGS);

function detectLocale(): string {
  const nav = (typeof navigator !== "undefined" && navigator.language) ? navigator.language.toLowerCase() : "en";
  if (nav.startsWith("ja")) return "ja";
  if (nav.startsWith("es")) return "es";
  return "en";
}

function syncDocumentLang(): void {
  if (typeof document !== "undefined" && document.documentElement) {
    document.documentElement.lang = currentLocale;
  }
}

syncDocumentLang();

export function onLocaleChange(fn: (locale: string) => void): () => void {
  localeListeners.add(fn);
  return () => { localeListeners.delete(fn); };
}

export function ensureLocale(locale: string): Promise<void> {
  if (locale !== "es" && locale !== "ja") return Promise.resolve();
  if (pageWords.has(locale)) return Promise.resolve();
  if (typeof document === "undefined" || !document.head) return Promise.resolve();
  const existing = loadingLocales.get(locale);
  if (existing) return existing;
  const p = new Promise<void>((resolve) => {
    const s = document.createElement("script");
    s.src = assetUrl(`i18n-${locale}.js`);
    s.onload = () => {
      const got = (globalThis as { __bpI18n?: Record<string, Record<string, string>> }).__bpI18n?.[locale];
      if (got) {
        addWords({ [locale]: got });
        pageWords.add(locale);
        if (currentLocale === locale) {
          for (const fn of localeListeners) fn(currentLocale);
        }
      }
      loadingLocales.delete(locale);
      resolve();
    };
    s.onerror = () => { loadingLocales.delete(locale); resolve(); };
    document.head.appendChild(s);
  });
  loadingLocales.set(locale, p);
  return p;
}

export function setLocale(locale: string | undefined | null): boolean {
  if (!locale) return false;
  const low = locale.toLowerCase();
  const next = low.startsWith("ja") ? "ja" : low.startsWith("es") ? "es" : low.startsWith("en") ? "en" : "";
  if (!next) return false;
  const changed = next !== currentLocale;
  currentLocale = next;
  syncDocumentLang();
  if (next !== "en") void ensureLocale(next);
  if (changed) {
    for (const fn of localeListeners) fn(currentLocale);
  }
  return changed;
}

export function getLocale(): string {
  return currentLocale;
}

export function t(key: string, fallback?: string, vars?: Record<string, string | number>): string {
  const cat = CATALOGS[currentLocale] || CATALOGS.en || {};
  const text = cat[key] ?? CATALOGS.en?.[key] ?? fallback ?? key;
  return interpolate(text, vars);
}

export function trs(english: string): string {
  if (!english) return "";
  const key = EN_TO_KEY.get(english);
  if (key) return t(key, english);
  const refusal = /^Not run: this bot may not use tools on (.+?) yet\. Allow it in Settings, Machines\.$/.exec(english);
  if (refusal) {
    return t("bot.tools.not.allowed.on.machine", english, { machine: refusal[1] });
  }
  const late = /^Fetching (.+?) took more than 2 s, so this thread starts from the (?:copy fetched (.+?) ago|last fetched copy)\.$/.exec(english);
  if (late) return late[2] ? t("thread.fetch.late", english, { base: late[1], age: late[2] }) : t("thread.fetch.late.undated", english, { base: late[1] });
  const parts = /^Parts not checked: (.+?), (\d+) of (\d+) lines\. This matters only if the fab places the parts\.$/.exec(english);
  const why = parts && ({ "the service did not answer": "silent", "the service is busy": "busy", "the service refused": "refused", "the service did not answer in time": "late" } as Record<string, string>)[parts[1]];
  if (parts && why) return t(`review.parts.${why}`, english, { n: parts[2], of: parts[3] });
  const note = orderNote(CATALOGS.en || {}, english);
  if (note) return t(note.key, english, note.vars);
  return folderSilent(english) ?? english;
}

/** The hub's answer to a request its browser policy refuses (native/host/src/data/webpolicy.rs). */
export const NOT_FOR_BROWSER = "not allowed for browser";
/** What the person reads for it, and where a control would only be refused. */
export function refusedLine(): string {
  return t("web.refused", "Not available in a browser. Use the desktop app.");
}

/** The hub's words for a project's folder that does not answer (its drive is gone), in the person's language; null for any other text. */
export function folderSilent(english: string): string | null {
  const folder = silentFolder(english);
  return folder === null ? null : t("project.folder.silent", english, { folder });
}
