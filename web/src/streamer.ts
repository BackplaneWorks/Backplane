// Streamer mode for the web UI, ported from the desktop client's native/gpui/src/streamer.rs.
// While it is on, what would identify the person or open their accounts is not drawn: every text node and tooltip the page shows
// goes through `Masker.mask`; editable fields (inputs, textareas, contenteditable) are left as typed, so carets stay where they are.
// The identifiers come from the hub (`privacy.ids`) and from what the page itself shows (projects, groups); patterns catch the rest
// (any email, home path, tailnet name, IP address, phone number, key-shaped token, a link's secret, a pairing code).
// The masker is pure: the same identifiers and text give the same edits.
import { t } from "./i18n";

export const EMAIL = "•••@•••";
export const HOME = "~";
export const MACHINE = "machine";
export const USER = "user";
export const HIDDEN = "•••";
export const IP = "•.•.•.•";
export const TAILNET = "•••.ts.net";

export interface ProjectId {
  title: string;
  folder: string;
}

export interface Ids {
  emails: string[];
  names: string[];
  users: string[];
  homes: string[];
  /** account labels, in the hub's order: drawn "account N" */
  labels: string[];
  projects: ProjectId[];
  groups: string[];
}

export function emptyIds(): Ids {
  return { emails: [], names: [], users: [], homes: [], labels: [], projects: [], groups: [] };
}

const lc = (s: string) => s.toLowerCase();
const cmpCi = (a: string, b: string) => (lc(a) < lc(b) ? -1 : lc(a) > lc(b) ? 1 : 0);

export function folderBasename(path: string): string {
  const trimmed = path.trim().replace(/[/\\]+$/, "");
  if (!trimmed || trimmed.endsWith(":")) return "";
  const parts = trimmed.split(/[/\\]/);
  return (parts[parts.length - 1] ?? "").trim();
}

function pushProject(list: ProjectId[], title: string, folder: string): void {
  const tt = title.trim();
  const f = folder.trim();
  if (!tt && !f) return;
  if (!f && ["scratch", "chats", "chats with no project"].includes(lc(tt))) return;
  if (tt) {
    const existing = list.find((p) => lc(p.title) === lc(tt));
    if (existing) {
      if (!existing.folder && f) existing.folder = f;
      if (!f || lc(existing.folder) === lc(f)) return;
    }
  }
  if (list.some((p) => lc(p.title) === lc(tt) && lc(p.folder) === lc(f))) return;
  list.push({ title: tt, folder: f });
}

function pushUniqueCi(list: string[], s: string): void {
  const v = s.trim();
  if (v && !list.some((x) => lc(x) === lc(v))) list.push(v);
}

function sortProjects(list: ProjectId[]): void {
  list.sort((a, b) => cmpCi(a.title, b.title) || cmpCi(a.folder, b.folder));
}

function strs(v: unknown): string[] {
  return Array.isArray(v) ? v.filter((x): x is string => typeof x === "string") : [];
}

/** The hub's `privacy.ids` answer. */
export function idsFromHub(v: unknown): Ids {
  const o = (v && typeof v === "object" ? v : {}) as Record<string, unknown>;
  const projects: ProjectId[] = [];
  for (const p of Array.isArray(o.projects) ? o.projects : []) {
    if (typeof p === "string") pushProject(projects, p, "");
    else if (p && typeof p === "object") {
      const r = p as Record<string, unknown>;
      pushProject(projects, String(r.title ?? ""), String(r.folder ?? ""));
    }
  }
  sortProjects(projects);
  const groups: string[] = [];
  for (const g of strs(o.groups)) pushUniqueCi(groups, g);
  groups.sort(cmpCi);
  return { emails: strs(o.emails), names: strs(o.names), users: strs(o.users), homes: strs(o.homes), labels: strs(o.labels), projects, groups };
}

export function mergeIds(a: Ids, b: Ids): Ids {
  const out: Ids = { emails: [...a.emails], names: [...a.names], users: [...a.users], homes: [...a.homes], labels: [...a.labels], projects: a.projects.map((p) => ({ ...p })), groups: [...a.groups] };
  for (const k of ["emails", "names", "users", "homes", "labels"] as const) for (const x of b[k]) pushUniqueCi(out[k], x);
  for (const p of b.projects) pushProject(out.projects, p.title, p.folder);
  sortProjects(out.projects);
  for (const g of b.groups) pushUniqueCi(out.groups, g);
  out.groups.sort(cmpCi);
  return out;
}

// Common email local-parts that should not be masked as standalone words in ordinary text.
const GENERIC_LOCAL = new Set([
  "admin", "administrator", "root", "user", "info", "support", "help", "sales", "contact", "hello",
  "mail", "email", "team", "billing", "noreply", "no-reply", "postmaster", "webmaster", "hostmaster",
  "abuse", "security", "privacy", "accounts", "account", "service", "services", "office", "work",
  "home", "personal", "default", "claude", "codex", "build", "test", "demo", "guest", "member",
  "owner", "staff", "engineering", "design", "product", "hardware", "firmware", "software",
  "backplane", "system", "notifications", "alerts", "news", "updates", "feedback", "jobs",
  "careers", "press", "media", "legal", "finance", "orders", "order", "shop", "store", "github", "gitlab",
]);

// Common project/folder words: still masked in explicit project slots (a whole label), not in free prose.
const GENERIC_PROJECT = new Set([
  "backplane", "project", "projects", "group", "groups", "chats", "quick chats", "scratch", "default",
  "untitled", "pinned", "recent", "quiet", "active", "archived", "settled", "running", "snoozed",
  "needs you", "all projects", "documents", "desktop", "downloads", "repos", "workspace", "work",
  "code", "dev", "src", "home", "tmp", "temp", "test", "tests", "docs", "doc", "app", "web", "api",
  "lib", "bin", "out", "dist", "build", "hardware", "firmware", "software", "board", "boards", "mech",
  "extra", "mfg", "local", "share", "cache", "config", "settings", "main", "master", "personal",
  "private", "public", "shared", "common", "core", "notes", "tools", "scripts", "demo", "example",
  "examples", "sample", "samples", "template", "templates", "sandbox", "playground", "archive",
  "backup", "client", "clients", "server", "mobile", "android", "ios", "linux", "macos", "windows",
  "kicad", "solidcraft", "freecad", "altium", "claude", "codex", "user", "users", "admin", "root",
  "model", "models", "thread", "threads", "account", "accounts", "machine", "viewer", "files",
  "terminal", "browser", "plan", "review", "order",
]);
const GENERIC_GROUP_EXTRA = new Set(["other", "misc", "general", "office", "team", "internal", "external", "cloud", "infra", "ops"]);
// a machine called by a common word names nobody, and masking the word would garble ordinary text
const GENERIC_MACHINE = new Set([
  "desktop", "laptop", "server", "workstation", "computer", "home", "office", "mini", "macbook", "imac", "ubuntu", "debian",
  "fedora", "arch", "raspberrypi", "router", "nas", "localhost", "machine", "user",
]);

type Edit = [number, number, string];

const code = (s: string, i: number) => s.charCodeAt(i);
const isDigit = (c: number) => c >= 48 && c <= 57;
const isUpper = (c: number) => c >= 65 && c <= 90;
const isAlpha = (c: number) => isUpper(c) || (c >= 97 && c <= 122);
const isAlnum = (c: number) => isAlpha(c) || isDigit(c);
const isHex = (c: number) => isDigit(c) || (c >= 65 && c <= 70) || (c >= 97 && c <= 102);
const isWord = (c: number) => isAlnum(c) || c >= 0x80;
const isSpace = (c: number) => c === 32 || (c >= 9 && c <= 13);
const inSet = (c: number, chars: string) => chars.indexOf(String.fromCharCode(c)) >= 0;

function indicesOf(hay: string, needle: string): number[] {
  const out: number[] = [];
  if (!needle) return out;
  let i = hay.indexOf(needle);
  while (i >= 0) {
    out.push(i);
    i = hay.indexOf(needle, i + needle.length);
  }
  return out;
}

/** Whether `n` chars at `i` stand as a word of their own (a `-` joins words: "boat-hub2"). */
function wordAt(s: string, i: number, n: number): boolean {
  const before = i === 0 || !(isWord(code(s, i - 1)) || (code(s, i - 1) === 45 && i >= 2 && isWord(code(s, i - 2))));
  const e = i + n;
  const after = e >= s.length || !(isWord(code(s, e)) || (code(s, e) === 45 && e + 1 < s.length && isWord(code(s, e + 1))));
  return before && after;
}
const pathChar = (c: number) => !(isSpace(c) || inSet(c, "/\\\"'`)]><,;:*|"));

function homePaths(s: string, out: Edit[]): void {
  for (const pre of ["/home/", "/users/", ":\\users\\", ":/users/", "\\\\users\\\\"]) {
    for (const i of indicesOf(s, pre)) {
      let start = i;
      if (pre.startsWith(":")) {
        if (i === 0 || !isAlpha(code(s, i - 1))) continue;
        start = i - 1;
      }
      let e = i + pre.length;
      while (e < s.length && pathChar(code(s, e))) e++;
      if (e > i + pre.length) out.push([start, e, HOME]);
    }
  }
}

const localChar = (c: number) => isAlnum(c) || inSet(c, "._%+-");
const domainChar = (c: number) => isAlnum(c) || inSet(c, ".-");

function emails(s: string, out: Edit[]): void {
  for (const at of indicesOf(s, "@")) {
    let l = at;
    while (l > 0 && localChar(code(s, l - 1))) l--;
    while (l < at && s[l] === ".") l++;
    let r = at + 1;
    while (r < s.length && domainChar(code(s, r))) r++;
    while (r > at + 1 && (s[r - 1] === "." || s[r - 1] === "-")) r--;
    if (l === at || r === at + 1) continue;
    const dom = s.slice(at + 1, r);
    const dot = dom.lastIndexOf(".");
    if (dot <= 0) continue;
    const tld = dom.slice(dot + 1);
    if (tld.length < 2 || !/^[A-Za-z]+$/.test(tld)) continue;
    if (s.slice(l, at) === "git") continue;
    out.push([l, r, EMAIL]);
  }
}

function tailnet(lower: string, out: Edit[]): void {
  for (const i of indicesOf(lower, ".ts.net")) {
    const end = i + 7;
    if (end < lower.length && domainChar(code(lower, end)) && lower[end] !== ".") continue;
    let l = i;
    while (l > 0 && domainChar(code(lower, l - 1))) l--;
    if (l < i) out.push([l, end, TAILNET]);
  }
}

function digitsAt(s: string, i: number): number {
  let n = 0;
  while (i + n < s.length && isDigit(code(s, i + n))) n++;
  return n;
}

function ipv4(s: string, out: Edit[]): void {
  let i = 0;
  while (i < s.length) {
    if (!isDigit(code(s, i)) || (i > 0 && (isAlnum(code(s, i - 1)) || s[i - 1] === "."))) {
      i++;
      continue;
    }
    const start = i;
    let j = i;
    let parts = 0;
    let ok = true;
    while (parts < 4) {
      const n = digitsAt(s, j);
      if (n === 0 || n > 3 || Number(s.slice(j, j + n)) > 255) {
        ok = false;
        break;
      }
      j += n;
      parts++;
      if (parts < 4) {
        if (j < s.length && s[j] === ".") j++;
        else {
          ok = false;
          break;
        }
      }
    }
    if (ok && (j >= s.length || !(isAlnum(code(s, j)) || (s[j] === "." && j + 1 < s.length && isDigit(code(s, j + 1)))))) {
      const ip = s.slice(start, j);
      const version = /\b(?:version|ver|kicad|release|build)[ \t\x60*]*$/i.test(s.slice(Math.max(0, start - 32), start))
        || /^-(?:bp|rc|beta|alpha)\./.test(s.slice(j));
      const subnet = ip.startsWith("255.") && /^1+0*$/.test(ip.split(".").map(n => Number(n).toString(2).padStart(8,"0")).join(""));
      if (!version && !subnet && !ip.startsWith("127.") && !ip.startsWith("0.")) {
        let e = j;
        if (e + 1 < s.length && s[e] === ":" && isDigit(code(s, e + 1))) e += 1 + digitsAt(s, e + 1);
        out.push([start, e, IP]);
      }
      i = j;
    } else i = Math.max(j, i + 1);
  }
}

function ipv6(s: string, out: Edit[]): void {
  let i = 0;
  while (i < s.length) {
    const c = code(s, i);
    if (!(isHex(c) || c === 58) || (i > 0 && (isAlnum(code(s, i - 1)) || s[i - 1] === ":"))) {
      i++;
      continue;
    }
    let j = i;
    while (j < s.length && (isHex(code(s, j)) || s[j] === ":")) j++;
    const tk = s.slice(i, j);
    const groups = tk.split(":");
    const groupsOk = groups.every((g) => g.length <= 4);
    const colons = groups.length - 1;
    const afterOk = j >= s.length || !(isAlnum(code(s, j)) || s[j] === "_");
    if (groupsOk && afterOk && tk !== "::1" && tk !== "::" &&
        (colons === 7 && groups.every(Boolean) ||
         tk.includes("::") && !tk.includes(":::") && tk.indexOf("::") === tk.lastIndexOf("::") && groups.filter(Boolean).length < 8)) {
      out.push([i, j, IP]);
    }
    i = Math.max(j, i + 1);
  }
}

function keys(s: string, out: Edit[]): void {
  const credential = /(?:\b(?:bearer|authorization:[ \t]*basic)[ \t]+|\b(?:[\w-]*[_-])?(?:api[_-]?key|access[_-]?token|refresh[_-]?token|token|secret|password|passwd|signature|session[_-]?id|client[_-]?secret|otp)["']?[ \t]*[:=][ \t]*["']?)([^\s"'\x60,;&<>)\]}]+)|\b(?:https?|ssh|ftp):\/\/([^\/\s?#]+)@|\b((?:sk-(?:proj-|ant-)?|gh[pousr]_|github_pat_|xox[baprs]-|glpat-|hf_|tskey-|AIza|AKIA|ASIA|npm_|pypi-|eyJ)[a-z0-9_.+\/=-]{10,})/gi;
  for (const match of s.matchAll(credential)) {
    const value = match[1] ?? match[2] ?? match[3]!;
    const start = match.index + match[0].length - value.length - (match[2] ? 1 : 0);
    const key = s.slice(match.index, start).trimEnd().replace(/[:=]$/, "").trimEnd();
    if (/^(token|secret|password|signature)$/.test(key) &&
        (/^(true|false|null|None|undefined|String|string|bool|boolean|number)$/.test(value) || value.startsWith("fn(") ||
         (value.endsWith("(") && s[start + value.length] === ")") || /^(cfg|config|self|this)\./.test(value))) continue;
    out.push([start, start + value.length, HIDDEN]);
  }

}

function invites(s: string, out: Edit[]): void {
  for (const i of indicesOf(s, "bp1:")) {
    if (i > 0 && isWord(code(s, i - 1))) continue;
    let e = i;
    while (e < s.length && !(isSpace(code(s, e)) || inSet(code(s, e), "\"'`)]><,"))) e++;
    const cols: number[] = [];
    for (let k = i + 4; k < e; k++) if (s[k] === ":") cols.push(k);
    if (cols.length >= 2 && cols[cols.length - 2]! > i + 4) out.push([cols[cols.length - 2]! + 1, e, HIDDEN]);
  }
}

function hexSecrets(s: string, out: Edit[]): void {
  let i = 0;
  while (i < s.length) {
    if (!isHex(code(s, i))) {
      i++;
      continue;
    }
    let j = i;
    while (j < s.length && isHex(code(s, j))) j++;
    const alone = (i === 0 || !(isWord(code(s, i - 1)) || s[i - 1] === "_")) && (j >= s.length || !(isWord(code(s, j)) || s[j] === "_"));
    const n = j - i;
    if (alone && (n === 32 || n === 48 || n === 64)) out.push([i, j, HIDDEN]);
    i = j;
  }
}

function urlSecrets(lower: string, out: Edit[]): void {
  const KEYS = ["token=", "invite=", "code=", "key=", "secret=", "auth=", "password=", "sig=", "access_token=", "otp="];
  for (const k of KEYS) {
    for (const i of indicesOf(lower, k)) {
      if (i === 0 || !inSet(code(lower, i - 1), "?&#_")) continue;
      const s0 = i + k.length;
      let e = s0;
      while (e < lower.length && !(isSpace(code(lower, e)) || inSet(code(lower, e), "&#\"')><`"))) e++;
      if (e > s0) out.push([s0, e, HIDDEN]);
    }
  }
}

function isNanp(tk: string): boolean {
  const shape = tk.replace(/[0-9]/g, "d");
  return shape === "(ddd) ddd-dddd" || shape === "(ddd)ddd-dddd" || shape === "ddd-ddd-dddd" || shape === "ddd.ddd.dddd";
}

function phones(s: string, out: Edit[]): void {
  let i = 0;
  while (i < s.length) {
    const c = code(s, i);
    const intl = s[i] === "+" && i + 1 < s.length && isDigit(code(s, i + 1)) && (i === 0 || !isAlnum(code(s, i - 1)));
    const nanp = (s[i] === "(" || isDigit(c)) && (i === 0 || !(isAlnum(code(s, i - 1)) || inSet(code(s, i - 1), ".-/:")));
    if (!intl && !nanp) {
      i++;
      continue;
    }
    let j = intl ? i + 1 : i;
    let digits = 0;
    let lastDigit = j;
    while (j < s.length && (isDigit(code(s, j)) || inSet(code(s, j), " -.()"))) {
      if (isDigit(code(s, j))) {
        digits++;
        lastDigit = j + 1;
      }
      if (s[j] === " " && s[j + 1] === " ") break;
      j++;
    }
    const tk = s.slice(i, lastDigit);
    const ok = intl ? digits >= 8 && digits <= 15 : digits === 10 && isNanp(tk);
    const afterOk = lastDigit >= s.length || !isAlnum(code(s, lastDigit));
    if (ok && afterOk) {
      out.push([i, lastDigit, HIDDEN]);
      i = lastDigit;
    } else i++;
  }
}

function codes(lower: string, s: string, out: Edit[]): void {
  for (const i of indicesOf(lower, "code")) {
    if (i > 0 && isWord(code(s, i - 1))) continue;
    let j = i + 4;
    if (s[j] === ":") j++;
    if (j >= s.length || s[j] !== " ") continue;
    j++;
    let e = j;
    while (e < s.length && (isUpper(code(s, e)) || isDigit(code(s, e)) || s[e] === "-")) e++;
    const n = s.slice(j, e).replace(/-/g, "").length;
    if (n >= 6 && n <= 12 && (e >= s.length || !isWord(code(s, e)))) out.push([j, e, HIDDEN]);
  }
}

/** Overlapping finds become one: the earliest start wins, the span grows to cover the others; the widest find's placeholder. */
function merge(found: Edit[]): Edit[] {
  found.sort((a, b) => a[0] - b[0] || b[1] - a[1]);
  const out: Array<[number, number, string, number]> = [];
  for (const [s, e, w] of found) {
    if (e <= s) continue;
    const last = out[out.length - 1];
    if (last && s < last[1]) {
      if (e > last[1]) {
        if (e - s > last[3]) {
          last[2] = w;
          last[3] = e - s;
        }
        last[1] = e;
      }
    } else out.push([s, e, w, e - s]);
  }
  return out.map(([s, e, w]) => [s, e, w]);
}

export function apply(s: string, edits: Edit[]): string {
  let out = "";
  let at = 0;
  for (const [st, en, w] of edits) {
    out += s.slice(at, st) + w;
    at = en;
  }
  return out + s.slice(at);
}

export interface MaskerLabels {
  account: (n: number) => string;
  project: (n: number) => string;
  group: (n: number) => string;
}

const DEFAULT_LABELS: MaskerLabels = {
  account: (n) => t("gpui.streamer.account", "account {n}", { n }),
  project: (n) => t("gpui.streamer.project", "Project {n}", { n }),
  group: (n) => t("gpui.streamer.group", "Group {n}", { n }),
};

/** The identifiers made ready for matching. */
export class Masker {
  private words: Array<[string, string]> = [];
  private users: string[] = [];
  private homes: string[] = [];
  private labels: Array<[string, string]> = [];
  private ciLabels: Array<[string, string]> = [];
  private textWords: Array<[string, string]> = [];
  private projectExact = new Map<string, string>();
  private groupExact = new Map<string, string>();

  readonly counts: string;
  constructor(ids: Ids, names: MaskerLabels = DEFAULT_LABELS) {
    this.counts = [ids.projects.length, ids.labels.length, ids.groups.length].join(" / ");
    const words: Array<[string, string]> = [];
    for (const e of ids.emails) {
      if (e.includes("@") && e.length >= 3) {
        words.push([lc(e), EMAIL]);
        const local = lc(e.split("@")[0]!.trim());
        if (local.length >= 4 && !GENERIC_LOCAL.has(local)) words.push([local, USER]);
      }
    }
    for (const n of ids.names) {
      const k = lc(n.trim());
      if (n.length >= 3 && !GENERIC_MACHINE.has(k)) {
        const with_ = /^[0-9.]+$|:/.test(k) ? IP : k.endsWith(".ts.net") ? TAILNET : n.trim().includes(" ") ? HIDDEN : MACHINE;
        words.push([lc(n), with_]);
      }
    }
    this.users = ids.users.filter((u) => u && !["root", "user", "admin"].includes(u)).map(lc);
    for (const u of this.users) if (u.length >= 4) words.push([u, USER]);
    this.words = dedupLongestFirst(words);
    this.homes = ids.homes.map((h) => h.replace(/[/\\]+$/, "")).filter((h) => h.length >= 3);

    const labels: Array<[string, string]> = [];
    const ciLabels: Array<[string, string]> = [];
    ids.labels.forEach((l, i) => {
      if (["claude", "codex", "default", "default account"].includes(lc(l))) return;
      const acct = names.account(i + 1);
      if (l.includes("@")) {
        const local = lc(l.split("@")[0]!.trim());
        if (local.length >= 4 && !GENERIC_LOCAL.has(local)) ciLabels.push([local, acct]);
      } else if (l.length >= 3) labels.push([l, acct]);
    });
    this.labels = dedupLongestFirst(labels);
    this.ciLabels = dedupLongestFirst(ciLabels);

    const projs: ProjectId[] = [];
    for (const p of ids.projects) pushProject(projs, p.title, p.folder);
    sortProjects(projs);
    const groups: string[] = [];
    for (const g of ids.groups) pushUniqueCi(groups, g);
    groups.sort(cmpCi);
    const textWords: Array<[string, string]> = [];
    projs.forEach((p, i) => {
      const ph = names.project(i + 1);
      for (const raw of [p.title, p.folder]) {
        const key = lc(raw.trim());
        if (!key) continue;
        if (!this.projectExact.has(key)) this.projectExact.set(key, ph);
        if (key.length >= 3 && !GENERIC_PROJECT.has(key)) {
          textWords.push([key, ph]);
          if (key.includes(" ")) for (const separator of ["-", "_", "%20"]) textWords.push([key.replaceAll(" ", separator), ph]);
        }
      }
    });
    groups.forEach((g, i) => {
      const ph = names.group(i + 1);
      const key = lc(g.trim());
      if (!key) return;
      if (!this.groupExact.has(key)) this.groupExact.set(key, ph);
      if (key.length >= 3 && !GENERIC_PROJECT.has(key) && !GENERIC_GROUP_EXTRA.has(key)) textWords.push([key, ph]);
    });
    this.textWords = dedupLongestFirst(textWords);
  }

  /** Every part of `s` to hide, with what is drawn instead: sorted, not overlapping. */
  edits(s: string): Edit[] {
    if (s.length < 2) return [];
    const found: Edit[] = [];
    const machineCode = /^(\S+) · enter it with /m.exec(s);
    if (machineCode) found.push([machineCode.index, machineCode.index + machineCode[1]!.length, HIDDEN]);
    const lower = lc(s);
    // lower-casing must keep offsets: when it does not (rare non-ASCII cases), match on the original
    const ci = lower.length === s.length ? lower : s;
    for (const h of this.homes) {
      for (const i of indicesOf(s, h)) {
        const e = i + h.length;
        if (e >= s.length || !pathChar(code(s, e))) found.push([i, e, HOME]);
      }
    }
    homePaths(ci, found);
    emails(s, found);
    tailnet(ci, found);
    for (const [l, w] of this.ciLabels) for (const i of indicesOf(ci, l)) if (wordAt(ci, i, l.length)) found.push([i, i + l.length, w]);
    for (const [l, w] of this.labels) for (const i of indicesOf(s, l)) if (wordAt(s, i, l.length)) found.push([i, i + l.length, w]);
    for (const [wd, w] of this.words) for (const i of indicesOf(ci, wd)) if (wordAt(ci, i, wd.length)) found.push([i, i + wd.length, w]);
    for (const [wd, w] of this.textWords) for (const i of indicesOf(ci, wd)) if (wordAt(ci, i, wd.length)) found.push([i, i + wd.length, w]);
    for (const u of this.users) {
      for (const i of indicesOf(ci, u)) {
        const end = i + u.length;
        if (wordAt(ci, i, u.length) && ci[end] === "@") found.push([i, end, USER]);
      }
    }
    ipv4(s, found);
    ipv6(s, found);
    keys(s, found);
    urlSecrets(ci, found);
    phones(s, found);
    codes(ci, s, found);
    invites(s, found);
    hexSecrets(s, found);
    return merge(found);
  }

  maskDraft(s: string): string {
    return apply(s, this.edits(s).map(([a, b]) => [a, b, s.slice(a, b).replace(/[^\n]/gu, "•")]));
  }

  mask(s: string): string {
    return apply(s, this.edits(s));
  }

  /** A whole label that is exactly a project's or group's name ("Project N" / "Group N", even generic or short names); else `mask`. */
  maskLabel(s: string): string {
    const key = lc(s.trim());
    const exact = this.projectExact.get(key) ?? this.groupExact.get(key);
    if (exact !== undefined && key) {
      const lead = s.match(/^\s*/)?.[0] ?? "";
      const trail = s.match(/\s*$/)?.[0] ?? "";
      return lead + exact + trail;
    }
    return this.mask(s);
  }

  maskProject(s: string): string {
    return this.projectExact.get(lc(s.trim())) ?? this.mask(s);
  }

  maskGroup(s: string): string {
    return this.groupExact.get(lc(s.trim())) ?? this.mask(s);
  }
}

function dedupLongestFirst(list: Array<[string, string]>): Array<[string, string]> {
  const sorted = [...list].sort((a, b) => b[0].length - a[0].length);
  const out: Array<[string, string]> = [];
  for (const x of sorted) if (!out.some((y) => y[0] === x[0])) out.push(x);
  return out;
}

// ---- on or off, and the page --------------------------------------------------------------------------------------------------------------

export const STORAGE_KEY = "bp.streamer";
export const CHANGE_EVENT = "bp-streamer";
export const BODY_CLASS = "bp-streamer-on";

function storage(): Storage | null {
  try {
    return typeof localStorage === "undefined" ? null : localStorage;
  } catch {
    return null;
  }
}

export function isStreamerOn(): boolean {
  return storage()?.getItem(STORAGE_KEY) === "1";
}

export function setStreamer(on: boolean): void {
  const st = storage();
  if (st) {
    if (on) st.setItem(STORAGE_KEY, "1");
    else st.removeItem(STORAGE_KEY);
  }
  if (typeof window !== "undefined") window.dispatchEvent(new CustomEvent(CHANGE_EVENT, { detail: { on } }));
}

/** Text in these is what the person types or a pixel grid: never rewritten (the desktop keeps carets with same-width masks). */
interface TerminalHost extends Element { bpWrappedRow?: (row: number) => boolean }
const SKIP_SELECTOR = "input, textarea, [contenteditable=''], [contenteditable='true'], [contenteditable='plaintext-only'], script, style, [data-no-mask]";
const MASKED_ATTRS = ["title", "aria-label", "aria-description", "alt", "placeholder", "data-tooltip", "href"] as const;
/** Explicit project/group slots (sidebar names, breadcrumb, palette place): a whole label that is a project's name, even a
 * generic or short one, becomes "Project N" here, as the desktop's `project_shown` does; elsewhere only prose matching applies. */
const MACHINE_SLOT = '.bp-crew-row-machine, .bp-row-machine, .bp-machine-menu [title], .bp-machine-menu [role="menuitemradio"] .bp-machine-name, [data-testid="machines-machine"] .bp-settings-row-title, .bp-machine-terminal header strong';
const SLOT_SELECTOR = ".bp-proj-name, .bp-folder-name, .bp-sec-title, .bp-wait-proj-name, .bp-crumb-proj, .bp-palette-place, [data-mask-slot]";

/**
 * Masks the live page while streamer mode is on: every text node and tooltip, again whenever the app redraws one, and restores
 * the originals when it is turned off. Whole labels that are a project's or group's name become "Project N" / "Group N".
 */
export class StreamerDom {
  private masker: Masker | null = null;
  private observer: MutationObserver | null = null;
  /** text node -> [original, what we drew] */
  private texts = new Map<Text, [string, string]>();
  /** element -> attribute -> [original, what we drew] */
  private attrs = new Map<Element, Map<string, [string, string]>>();
  private title: [string, string] | null = null;
  private indicator: HTMLElement | null = null;

  /** `pillAfter`: the indicator goes right after it (the top bar's "Backplane", as on the desktop); else fixed at the top right. */
  constructor(private root: HTMLElement, private onIndicatorClick: () => void, private pillAfter: HTMLElement | null = null) {}

  get on(): boolean {
    return this.masker !== null;
  }

  /** Turn masking on (or refresh its identifiers), or off with null. */
  setMasker(m: Masker | null): void {
    const was = this.masker;
    this.masker = m;
    if (!m) {
      if (was) this.restore();
      if (this.pillAfter) this.showIndicator();
      return;
    }
    if (was) this.restore();
    else { this.indicator?.remove(); this.indicator = null; }
    this.walk(this.root);
    this.flushInline();
    this.maskTitle();
    if (!this.observer) {
      this.observer = new MutationObserver((recs) => this.onMutations(recs));
      this.observer.observe(document.documentElement, { subtree: true, childList: true, characterData: true, attributes: true, attributeFilter: [...MASKED_ATTRS] });
    }
    this.root.addEventListener("input", this.updatePalette, true);
    document.body.classList.add(BODY_CLASS);
    this.showIndicator();
  }

  private skip(el: Element | null): boolean {
    return !!el && !!el.closest(SKIP_SELECTOR);
  }

  private walk(node: Node): void {
    if (node.nodeType === Node.TEXT_NODE) {
      this.maskText(node as Text);
      return;
    }
    if (node.nodeType !== Node.ELEMENT_NODE) return;
    const el = node as Element;
    this.maskAttrs(el);
    if (this.skip(el)) return;
    const tw = document.createTreeWalker(el, NodeFilter.SHOW_TEXT | NodeFilter.SHOW_ELEMENT, {
      acceptNode: (n) => {
        if (!(n instanceof Element) || !n.matches(SKIP_SELECTOR)) return NodeFilter.FILTER_ACCEPT;
        this.maskAttrs(n);
        return NodeFilter.FILTER_REJECT;
      },
    });
    for (let n = tw.nextNode(); n; n = tw.nextNode()) {
      if (n.nodeType === Node.TEXT_NODE) this.maskText(n as Text);
      else this.maskAttrs(n as Element);
    }
  }

  // A highlighter or emphasis can split an address across several sibling runs.
  // Coalesce only affected blocks, once per observer batch, and retain each
  // original text node so toggling off never destroys spans or event handlers.
  private inline = new Set<Element>();
  // xterm has already interpreted ANSI, cursor movements and split UTF-8 frames.
  // Read its logical rows before paint. Keep the terminal buffer, selection,
  // style spans and input entirely under xterm's control.
  private terminals = new Set<Element>();
  private flushTerminals(m: Masker): void {
    for (const grid of this.terminals) {
      if (!grid.isConnected) continue;
      const host = grid.closest(".bp-term-host, .bp-inline-term-host");
      const wrapped = (host as TerminalHost | null)?.bpWrappedRow;
      let text = "";
      const runs: Array<[Text,string,number]> = [];
      let index = 0;
      for (const row of grid.children) {
        if (index && !wrapped?.(index)) text += "\n";
        index++;
        const walker = document.createTreeWalker(row, NodeFilter.SHOW_TEXT);
        for (let n = walker.nextNode() as Text | null; n; n = walker.nextNode() as Text | null) {
          const prev = this.texts.get(n);
          const raw = prev && prev[1] === n.data ? prev[0] : n.data;
          runs.push([n, raw, text.length]);
          text += raw.replaceAll("\u00a0", " ");
        }
      }
      const edits = m.edits(text);
      let cursor = 0;
      for (const [n, raw, start] of runs) {
        const end = start + raw.length;
        while (cursor < edits.length && edits[cursor]![1] <= start) cursor++;
        const local: Edit[] = [];
        for (let i = cursor; i < edits.length; i++) {
          const [a,b] = edits[i]!;
          if (a >= end) break;
          const lo = Math.max(0, a-start), hi = Math.min(b,end)-start;
          local.push([lo, hi, raw.slice(lo,hi).replace(/./gu, "•")]);
        }
        const shown = apply(raw, local);
        if (shown === n.data) continue;
        if (shown === raw) this.texts.delete(n);
        else this.texts.set(n, [raw, shown]);
        n.data = shown;
      }
    }
    this.terminals.clear();
  }
  private flushInline(): void {
    const m = this.masker;
    if (!m) return;
    this.flushTerminals(m);
    for (const block of this.inline) {
      if (!block.isConnected) continue;
      const walker = document.createTreeWalker(block, NodeFilter.SHOW_TEXT);
      const runs: Array<[Text, string, number]> = [];
      let full = "";
      for (let n = walker.nextNode() as Text | null; n; n = walker.nextNode() as Text | null) {
        if (this.skip(n.parentElement)) continue;
        const prev = this.texts.get(n);
        const raw = prev && prev[1] === n.data ? prev[0] : n.data;
        runs.push([n, raw, full.length]);
        full += raw;
      }
      if (runs.length < 2) continue;
      const edits = m.edits(full);
      let cursor = 0;
      for (const [n, raw, start] of runs) {
        const end = start + raw.length;
        while (cursor < edits.length && edits[cursor]![1] <= start) cursor++;
        const local: Edit[] = [];
        for (let i = cursor; i < edits.length; i++) {
          const [a, b, replacement] = edits[i]!;
          if (a >= end) break;
          local.push([Math.max(a - start, 0), Math.min(b, end) - start, a < start ? "" : replacement]);
        }
        if (!local.length) continue;
        const shown = apply(raw, local);
        if (n.data === shown) continue;
        this.texts.set(n, [raw, shown]);
        n.data = shown;
      }
    }
    this.inline.clear();
  }

  private maskText(n: Text): void {
    const m = this.masker;
    if (!m || this.skip(n.parentElement)) return;
    const cur = n.nodeValue ?? "";
    const prev = this.texts.get(n);
    if (prev && prev[1] === cur) return; // ours
    const parent = n.parentElement;
    const grid = parent?.closest(".xterm-rows");
    if (grid) { this.terminals.add(grid); return; }
    const block = parent?.closest("p, pre, .bp-thread-title, .bp-palette-label, .bp-code-inline");
    if (block?.childElementCount) this.inline.add(block);
    const privateCode = parent?.closest(".bp-accounts-code, .bp-device-code code, .bp-pair-code");
    const account = parent?.closest(".bp-accounts-row .bp-settings-row-title");
    const shown = parent?.matches(".bp-here-name") ? t("web.machines.kind.here", "This computer")
      : parent?.matches(MACHINE_SLOT) ? MACHINE
      : parent?.matches('[data-testid="accounts-head"]') ? t("web.accounts.title", "Accounts on this hub")
      : parent?.matches('[data-testid="accounts-head"] + .bp-settings-row-detail') ? t("web.machines.kind.here", "This computer")
      : parent?.matches(".bp-popout-proj") ? m.maskProject(cur)
      : parent?.matches(".bp-streamer-counts") ? m.counts
      : parent?.matches(".bp-vh-file") ? m.maskProject(cur)
      : privateCode || (account && m.mask(cur) === cur) ? HIDDEN
      : parent?.closest(SLOT_SELECTOR) ? m.maskLabel(cur) : m.mask(cur);
    if (shown === cur) {
      this.texts.delete(n);
      return;
    }
    this.texts.set(n, [cur, shown]);
    n.nodeValue = shown;
  }

  private updatePalette = (event: Event): void => {
    const field = event.target;
    if (field instanceof HTMLInputElement && field.matches(".bp-palette-input")) {
      field.classList.toggle("bp-private-query", !!this.masker?.edits(field.value).length);
    }
  };

  private protectStage(el: Element): void {
    if (!el.matches(".bp-browser-stage") || el.querySelector(":scope > .bp-private-view")) return;
    const control = document.createElement("button");
    control.type = "button";
    control.className = "bp-private-view";
    control.setAttribute("data-no-mask", "");
    const label = "Preview";
    const draw = (visible: boolean) => {
      el.classList.toggle("bp-show-view", visible);
      control.textContent = visible ? "View visible · Hide again" : label + " hidden · Show anyway";
      control.setAttribute("aria-pressed", String(visible));
    };
    control.addEventListener("click", () => draw(!el.classList.contains("bp-show-view")));
    draw(false);
    el.appendChild(control);
  }

  private maskAttrs(el: Element): void {
    const m = this.masker;
    if (!m) return;
    if (el === this.indicator) return;
    this.protectStage(el);
    if (el instanceof HTMLInputElement && el.matches(".bp-palette-input")) {
      el.classList.toggle("bp-private-query", !!m.edits(el.value).length);
    }
    for (const a of MASKED_ATTRS) {
      const cur = el.getAttribute(a);
      if (cur === null || cur.length < 2) continue;
      const map = this.attrs.get(el);
      const prev = map?.get(a);
      if (prev && prev[1] === cur) continue;
      // Chrome renders link targets in its status bar, outside the DOM.
      // Never replace a sensitive URL with a navigable, partially redacted URL.
      let shown = el.matches(MACHINE_SLOT + ", .bp-machine-terminal, .bp-here-name") ? MACHINE : m.maskLabel(cur);
      if (a === "href") {
        if (!el.matches("a, area")) continue;
        let decoded = cur;
        try { decoded = decodeURIComponent(cur); } catch { /* malformed escapes */ }
        if (shown !== cur || decoded !== m.mask(decoded) || /[?#].+=|^(mailto|tel):|^\/files\//i.test(cur)) shown = "#";
      }
      if (shown === cur) {
        map?.delete(a);
        continue;
      }
      const mm = map ?? new Map<string, [string, string]>();
      mm.set(a, [cur, shown]);
      this.attrs.set(el, mm);
      el.setAttribute(a, shown);
    }
  }

  private maskTitle(): void {
    const m = this.masker;
    if (!m) return;
    const cur = document.title;
    if (this.title && this.title[1] === cur) return;
    const shown = document.body.classList.contains("bp-popout-body") ? "Backplane" : m.mask(cur);
    this.title = shown === cur ? null : [cur, shown];
    if (shown !== cur) document.title = shown;
  }

  private onMutations(recs: MutationRecord[]): void {
    if (!this.masker) return;
    let prune = false;
    for (const r of recs) {
      if (r.type === "characterData") this.maskText(r.target as Text);
      else if (r.type === "attributes") {
        if (r.target instanceof Element) this.maskAttrs(r.target);
      } else {
        if (r.target === document.head || (r.target as Element).closest?.("title")) {
          this.maskTitle();
          continue;
        }
        r.addedNodes.forEach((n) => {
          if (n.isConnected && this.root.contains(n)) this.walk(n);
        });
        r.removedNodes.forEach((n) => {
          if (this.forget(n)) prune = true;
        });
      }
    }
    if (prune) this.pruneDisconnected();
    this.flushInline();
  }

  private forget(n: Node): boolean {
    if (n.isConnected) return false;
    if (n.nodeType === Node.TEXT_NODE) {
      this.texts.delete(n as Text);
      return false;
    }
    return n.nodeType === Node.ELEMENT_NODE;
  }

  private pruneDisconnected(): void {
    for (const tn of this.texts.keys()) if (!tn.isConnected) this.texts.delete(tn);
    for (const el of this.attrs.keys()) if (!el.isConnected) this.attrs.delete(el);
  }

  private restore(): void {
    this.observer?.disconnect();
    this.observer = null;
    for (const [n, [orig, shown]] of this.texts) if (n.nodeValue === shown) n.nodeValue = orig;
    for (const [el, map] of this.attrs) for (const [a, [orig, shown]] of map) if (el.getAttribute(a) === shown) el.setAttribute(a, orig);
    if (this.title && document.title === this.title[1]) document.title = this.title[0];
    this.texts.clear();
    this.attrs.clear();
    this.title = null;
    this.root.removeEventListener("input", this.updatePalette, true);
    this.root.querySelectorAll(".bp-private-view").forEach(el => el.remove());
    this.root.querySelectorAll(".bp-show-view,.bp-private-query").forEach(el => el.classList.remove("bp-show-view", "bp-private-query"));
    document.body.classList.remove(BODY_CLASS);
    this.indicator?.remove();
    this.indicator = null;
  }

  /** The desktop's indicator (ui.rs "streamer-on"): a small warn-coloured pill saying it is on; a click turns it off. */
  private showIndicator(): void {
    if (this.indicator?.isConnected) return;
    const b = document.createElement("button");
    b.type = "button";
    b.className = "bp-streamer-pill" + (this.pillAfter?.isConnected ? "" : " bp-streamer-pill-float");
    b.setAttribute("data-testid", "streamer-pill");
    b.setAttribute("data-no-mask", "");
    const dot = document.createElement("span");
    dot.className = "bp-streamer-dot";
    dot.setAttribute("aria-hidden", "true");
    b.append(dot, document.createTextNode(t("gpui.streamer.mode", "Streamer mode")));
    b.setAttribute("aria-pressed", "true");
    b.title = t("gpui.streamer.tip", "Streamer mode: emails, paths, machine names and codes are hidden. Click to turn it off.") + (/Mac/.test(navigator.platform) ? " · ⌘⌥⇧S" : " · Ctrl+Alt+Shift+S");
    if (!this.on) {
      b.classList.add("bp-streamer-off");
      b.setAttribute("data-testid", "streamer-enable");
      b.setAttribute("aria-pressed", "false");
      b.title = t("gpui.streamer.on", "Streamer mode: hide emails, paths and machine names") +
        (/Mac/.test(navigator.platform) ? " · ⌘⌥⇧S" : " · Ctrl+Alt+Shift+S");
      b.setAttribute("aria-label", b.title);
      b.replaceChildren(dot);
    }
    // The visible tooltip works in screen captures, including headless clients.
    b.dataset.hint = b.title;
    b.setAttribute("aria-label", b.title);
    b.removeAttribute("title");
    b.addEventListener("click", () => this.onIndicatorClick());
    if (this.pillAfter?.isConnected) this.pillAfter.after(b);
    else document.body.appendChild(b);
    this.indicator = b;
  }
}
