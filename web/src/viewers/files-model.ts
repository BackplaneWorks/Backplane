// The side explorer's pure rules: which viewer a file opens in, its icon and language, fuzzy filtering, CSV parsing and sorting,
// git badges, the drag-out payload and the context menu's items. No DOM; tested in web/test/files-model.test.ts.

export type ViewerKind = "code" | "markdown" | "csv" | "json" | "html" | "image" | "pdf" | "video" | "audio" | "archive" | "font" | "board" | "schematic" | "mech" | "binary";
export type DiffMode = "off" | "inline" | "split";

export function ext(name: string): string {
  const b = baseName(name);
  const i = b.lastIndexOf(".");
  return i <= 0 ? "" : b.slice(i + 1).toLowerCase();
}
export function baseName(path: string): string { return path.slice(path.lastIndexOf("/") + 1); }
/** The project file a page's picture names: `%20` is a space there, the rest of an address is no name. */
export function pageAsset(page: string, src: string): string {
  let rel = src.split(/[?#]/)[0];
  try { rel = decodeURIComponent(rel); } catch { /* no escapes: the name as it is */ }
  return joinPath(parentOf(page), rel);
}
export function parentOf(path: string): string { const i = path.lastIndexOf("/"); return i < 0 ? "" : path.slice(0, i); }
export function joinPath(dir: string, name: string): string { return dir ? `${dir}/${name}` : name; }

const IMAGE = new Set(["png", "apng", "jpg", "jpeg", "gif", "webp", "svg", "bmp", "ico", "avif", "tif", "tiff"]);
const VIDEO = new Set(["mp4", "webm", "mov", "m4v", "mkv", "3gp", "ogv"]);
const AUDIO = new Set(["wav", "mp3", "ogg", "oga", "flac", "m4a", "aac", "opus", "weba"]);
const SOLIDCRAFT_CAD_EXTS = new Set([
  "sc",
  "solidcraft",
  "step",
  "stp",
  "osd",
  "stl",
  "3mf",
  "iges",
  "igs",
  "obj",
  "glb",
]);

export function isImportOnlyStep(path: string): boolean {
  return /\.(?:stpx|ste?pz|ste?p\.gz)$/i.test(path.trim());
}

export function isSolidCraftCad(path: string): boolean {
  const clean = path.trim().toLowerCase();
  const dot = clean.lastIndexOf(".");
  if (dot <= 0) return false;
  return isImportOnlyStep(clean) || SOLIDCRAFT_CAD_EXTS.has(clean.slice(dot + 1));
}
/** Archives whose contents the inspector lists (zip and its many disguises, tar, gzip). */
const ARCHIVE = new Set(["zip", "jar", "whl", "apk", "epub", "docx", "xlsx", "pptx", "odt", "ods", "odp", "vsix", "nupkg", "tar", "tgz", "gz"]);
const FONT = new Set(["ttf", "otf", "woff", "woff2"]);
const JSON_TREE = new Set(["json", "jsonl", "ndjson", "geojson", "webmanifest", "map"]);
/** Bytes with no viewer of their own: the hex inspector. */
const BINARY = new Set(["7z", "xz", "bz2", "zst", "rar", "exe", "dll", "so", "dylib", "bin", "o", "a", "class", "wasm", "elf", "img", "iso", "dmg", "deb", "rpm", "msi", "pyc", "db", "sqlite", "sqlite3", "dat", "uf2", "dfu", "pcapng", "pcap", "psd", "heic", "eot", "mid", "aiff", "wma", "avi", "wmv", "flv"]);

/** The viewer a file opens in. `.circuit.tsx` is tscircuit's board source: code, with Electronics one click away. */
export function viewerOf(name: string): ViewerKind {
  const e = ext(name);
  if (e === "kicad_pcb") return "board";
  if (e === "kicad_sch") return "schematic";
  if (isSolidCraftCad(name)) return "mech";
  if (e === "md" || e === "markdown" || e === "mdx") return "markdown";
  if (e === "csv" || e === "tsv") return "csv";
  if (JSON_TREE.has(e)) return "json";
  if (e === "html" || e === "htm") return "html";
  if (IMAGE.has(e)) return "image";
  if (e === "pdf") return "pdf";
  if (VIDEO.has(e)) return "video";
  if (AUDIO.has(e)) return "audio";
  if (ARCHIVE.has(e)) return "archive";
  if (FONT.has(e)) return "font";
  if (BINARY.has(e)) return "binary";
  return "code";
}
/** Kinds with a rendered view and a text one, and what each side is called (the head's Preview / Source switch). */
export function viewModes(kind: ViewerKind, name = ""): { view: string; viewTitle: string } | null {
  switch (kind) {
    case "markdown": return { view: "Preview", viewTitle: "Rendered Markdown" };
    case "csv": return { view: "Table", viewTitle: "Sortable table" };
    case "json": return { view: "Tree", viewTitle: "Collapsible tree" };
    case "html": return { view: "Preview", viewTitle: "The page, sandboxed: no scripts, nothing fetched" };
    case "image": return ext(name) === "svg" ? { view: "Picture", viewTitle: "The drawing" } : null;
    default: return null;
  }
}
/** Kinds whose view is drawn from the file's text (loaded through `files.load`), not from its bytes. */
export function isTextKind(kind: ViewerKind): boolean {
  return kind === "code" || kind === "markdown" || kind === "csv" || kind === "json";
}
export interface Loaded { text: string; sha: string; size: number; binary: boolean; truncated: boolean }
/** Asks for an open file again, naming the version the page holds: the file when it changed on disk, null when not. A hub that knows
 * `have` leaves the text out of an unchanged answer; an older one sends it, and its hash says the same. */
export async function loadIfChanged(load: (p: { path: string; have: string }) => Promise<Loaded & { same?: boolean }>, path: string, have: string): Promise<Loaded | null> {
  const r = await load({ path, have });
  return r.same || r.sha === have ? null : r;
}
/** The Backplane tab a design file hands off to ("" for none). */
export function handoffOf(name: string): { kind: string; label: string } | null {
  const v = viewerOf(name);
  if (v === "board") return { kind: "board", label: "Open in Electronics" };
  if (v === "schematic") return { kind: "schematic", label: "Open in Electronics" };
  if (v === "mech") return { kind: "mech", label: "Open in Mech" };
  if (name.toLowerCase().endsWith(".circuit.tsx")) return { kind: "board", label: "Open in Electronics" };
  return null;
}

/** CodeMirror's language for a path (editor.ts maps each to a parser). */
export function languageOf(path: string): string {
  const n = baseName(path).toLowerCase();
  const e = ext(n);
  if (n === "dockerfile" || n === "makefile" || n === ".bashrc" || n === ".zshrc") return "shell";
  if (n === "cargo.lock") return "toml";
  switch (e) {
    case "rs": return "rust";
    case "py": case "pyi": return "python";
    case "ts": case "tsx": case "mts": case "cts": return "typescript";
    case "js": case "jsx": case "mjs": case "cjs": return "javascript";
    case "json": case "jsonc": case "json5": case "kicad_pro": case "kicad_prl": case "ipynb": case "geojson": case "webmanifest": case "map": return "json";
    case "md": case "markdown": case "mdx": return "markdown";
    case "c": case "h": case "cc": case "cpp": case "cxx": case "hpp": case "hh": case "ino": case "wgsl": case "glsl": case "swift": case "kt": case "java": case "go": return "cpp";
    case "yaml": case "yml": return "yaml";
    case "toml": return "toml";
    case "css": case "scss": return "css";
    case "sh": case "bash": case "zsh": case "fish": case "env": return "shell";
    case "kicad_sch": case "kicad_pcb": case "kicad_sym": case "kicad_mod": case "kicad_dru": case "kicad_wks": case "kicad_mbsch": case "kicad_mbasm": case "sexpr": case "net": case "sc": case "lisp": case "scm": return "sexpr";
    default: return "plain";
  }
}

/** A row's icon: a short glyph and the colour class it takes (files.css `.fx-ic-*`). */
export function iconOf(name: string, dir: boolean, open = false): { glyph: string; tone: string } {
  if (dir) return { glyph: open ? "▾" : "▸", tone: "dir" };
  const e = ext(name);
  const n = name.toLowerCase();
  if (n.endsWith(".circuit.tsx")) return { glyph: "⌁", tone: "pcb" };
  switch (viewerOf(name)) {
    case "board": return { glyph: "▦", tone: "pcb" };
    case "schematic": return { glyph: "⏚", tone: "sch" };
    case "mech": return { glyph: "◆", tone: "cad" };
    case "markdown": return { glyph: "¶", tone: "doc" };
    case "csv": return { glyph: "▤", tone: "csv" };
    case "image": return { glyph: "◩", tone: "img" };
    case "pdf": return { glyph: "▣", tone: "pdf" };
    case "video": return { glyph: "▶", tone: "vid" };
    case "audio": return { glyph: "♪", tone: "vid" };
    case "archive": return { glyph: "▥", tone: "bin" };
    case "font": return { glyph: "Aa", tone: "doc" };
    case "json": return { glyph: "{}", tone: "cfg" };
    case "html": return { glyph: "‹›", tone: "code-html" };
    case "binary": return { glyph: "◌", tone: "bin" };
    default: break;
  }
  if (["rs", "ts", "tsx", "js", "jsx", "py", "c", "h", "cpp", "hpp", "go", "swift", "kt", "java", "sh", "wgsl"].includes(e)) return { glyph: "‹›", tone: `code-${languageOf(name)}` };
  if (["json", "toml", "yaml", "yml", "lock", "ini", "cfg", "conf", "env", "kicad_pro", "kicad_prl", "kicad_dru"].includes(e)) return { glyph: "{}", tone: "cfg" };
  if (e.startsWith("kicad_") || ["gbr", "gtl", "gbl", "gts", "gbs", "gto", "gbo", "gm1", "drl", "pos"].includes(e)) return { glyph: "▦", tone: "pcb" };
  return { glyph: "≡", tone: "txt" };
}

/** Fuzzy match: every query character in order (case-insensitive). Higher is better; null when it does not match.
 *  Consecutive runs, a match at a word start (after / _ - . or a case change) and a match in the file's own name score more. */
export function fuzzy(query: string, path: string): { score: number; hits: number[] } | null {
  const q = query.trim().normalize("NFC").toLowerCase().replace(/\s+/g, "");
  if (!q) return { score: 0, hits: [] };
  // "\u00fc" is one character to a keyboard and two in a name a Mac wrote: compared in one spelling, the marks counted in the name as it is
  const f = /^[\0-\x7f]*$/.test(path) ? null : oneSpelling(path);
  const m = match(q, f ? f.text : path);
  if (m && f) m.hits = [...new Set(m.hits.flatMap((h) => { const [from, to] = f.at[h]; return Array.from({ length: to - from }, (_, i) => from + i); }))];
  return m;
}
/** The text with each letter in one spelling, and for each of its characters where that letter stands in `s`. */
function oneSpelling(s: string): { text: string; at: [number, number][] } {
  let text = "";
  const at: [number, number][] = [];
  for (const m of s.matchAll(/(?:[\u1100-\u115f][\u1160-\u11ff]*|[^])\p{M}*/gu)) {
    const one = m[0].normalize("NFC");
    text += one;
    for (let i = 0; i < one.length; i++) at.push([m.index, m.index + m[0].length]);
  }
  return { text, at };
}
function match(q: string, path: string): { score: number; hits: number[] } | null {
  // letter by letter, so that a place in `p` is the same place in `path` (one letter's lower case is two)
  const low = path.toLowerCase(), p = low.length === path.length ? low : Array.from(path, (c) => { const l = c.toLowerCase(); return l.length === c.length ? l : c; }).join("");
  const nameAt = path.lastIndexOf("/") + 1;
  const hits: number[] = [];
  let score = 0, pi = 0, run = 0;
  for (let qi = 0; qi < q.length; qi++) {
    const c = q[qi];
    let found = -1;
    for (let j = pi; j < p.length; j++) if (p[j] === c) { found = j; break; }
    if (found < 0) return null;
    const prev = found > 0 ? path[found - 1] : "/";
    const boundary = "/_-. ".includes(prev) || (prev === prev.toLowerCase() && path[found] !== path[found].toLowerCase());
    run = hits.length && hits[hits.length - 1] === found - 1 ? run + 1 : 0;
    score += 1 + run * 3 + (boundary ? 4 : 0) + (found >= nameAt ? 2 : 0) - Math.min(3, (found - pi) * 0.05);
    hits.push(found);
    pi = found + 1;
  }
  // a short path with the same matches is the better one; the whole name typed ranks first
  score -= path.length * 0.01;
  if (baseName(p).startsWith(q)) score += 10;
  return { score, hits };
}
/** The paths a filter searches: the project's list, and the hub's matches that list does not hold. */
export function withHits(paths: string[], hits: string[]): string[] {
  if (!hits.length) return paths;
  const have = new Set(paths);
  return [...paths, ...hits.filter((p) => !have.has(p))];
}
export function fuzzyFilter(query: string, paths: string[], limit = 200): { path: string; hits: number[] }[] {
  const out: { path: string; score: number; hits: number[] }[] = [];
  for (const path of paths) { const m = fuzzy(query, path); if (m) out.push({ path, score: m.score, hits: m.hits }); }
  out.sort((a, b) => b.score - a.score || a.path.localeCompare(b.path));
  return out.slice(0, limit).map(({ path, hits }) => ({ path, hits }));
}

/** RFC 4180 CSV (or TSV): quoted fields with "" escapes and newlines inside quotes; a trailing newline ends no empty row. At most `maxRows`. */
export function parseCsv(text: string, sep = ",", maxRows = 200000): { rows: string[][]; truncated: boolean } {
  const rows: string[][] = [];
  let row: string[] = [], f = "", q = false, i = 0;
  if (text.charCodeAt(0) === 0xfeff) i = 1;
  for (; i < text.length; i++) {
    const c = text[i];
    if (q) {
      if (c === '"') { if (text[i + 1] === '"') { f += '"'; i++; } else q = false; } else f += c;
    } else if (c === '"' && f === "") q = true;
    else if (c === sep) { row.push(f); f = ""; }
    else if (c === "\n" || c === "\r") {
      if (c === "\r" && text[i + 1] === "\n") i++;
      row.push(f); f = ""; rows.push(row); row = [];
      if (rows.length >= maxRows) return { rows, truncated: i < text.length - 1 };
    } else f += c;
  }
  if (f !== "" || row.length) { row.push(f); rows.push(row); }
  return { rows, truncated: false };
}
export function sepOf(name: string, text: string): string {
  if (ext(name) === "tsv") return "\t";
  const nl = text.indexOf("\n");
  const first = text.slice(0, nl < 0 ? 2000 : nl);
  const count = (ch: string) => first.split(ch).length - 1;
  return count(";") > count(",") && count(";") > count("\t") ? ";" : count("\t") > count(",") ? "\t" : ",";
}
/** Numbers (with units a BOM writes: 10k, 4.7uF, 100nF, 1M, 5%, or an exponent as SPICE does: 1.0e-06) compare by value; everything else
 *  naturally ("R2" before "R10"). Micro and ohm have two code points each. The desktop's `value_of` (codeedit.rs) reads the same numbers. */
export function cellValue(s: string): number | null {
  const m = /^\s*([-+]?(?:\d+(?:\.\d*)?|\.\d+)(?:[eE][-+]?\d{1,3})?)\s*([pnuµ\u03bcmkKMG]?)\s*(?:[A-Za-zΩ\u2126%]*)\s*$/.exec(s);
  if (!m) return null;
  const mult: Record<string, number> = { p: 1e-12, n: 1e-9, u: 1e-6, "µ": 1e-6, "\u03bc": 1e-6, m: 1e-3, k: 1e3, K: 1e3, M: 1e6, G: 1e9 };
  const v = parseFloat(m[1]) * (m[2] ? mult[m[2]] : 1);
  return Number.isFinite(v) ? (v === 0 ? 0 : v) : null;
}
const collator = new Intl.Collator(undefined, { numeric: true, sensitivity: "base" });
export function compareCells(a: string, b: string): number {
  const x = cellValue(a), y = cellValue(b);
  if (x !== null && y !== null) return x < y ? -1 : x > y ? 1 : 0;
  if (x !== null) return -1;
  if (y !== null) return 1;
  return collator.compare(a, b);
}
/** The body rows' order for a sort on column `col` (stable; -1 is the file's order). */
export function sortedOrder(rows: string[][], col: number, desc: boolean): number[] {
  const n = rows.length;
  const idx = new Array<number>(n);
  for (let i = 0; i < n; i++) idx[i] = i;
  if (col < 0 || n <= 1) return idx;
  const nums = new Float64Array(n);
  const isNum = new Uint8Array(n);
  const strs = new Array<string>(n);
  for (let i = 0; i < n; i++) {
    const s = rows[i][col] ?? "";
    const v = cellValue(s);
    if (v !== null) {
      isNum[i] = 1;
      nums[i] = v;
    } else {
      strs[i] = s;
    }
  }
  idx.sort((i, j) => {
    const ai = isNum[i], aj = isNum[j];
    let c: number;
    if (ai && aj) c = nums[i] < nums[j] ? -1 : nums[i] > nums[j] ? 1 : 0;
    else if (ai) c = -1;
    else if (aj) c = 1;
    else c = collator.compare(strs[i], strs[j]);
    return (desc ? -c : c) || i - j;
  });
  return idx;
}

/** git's letter for a path as the tree shows it, with its title. */
export function badgeOf(badges: Record<string, string>, path: string): { letter: string; tone: string; title: string } | null {
  const b = badges[path];
  if (!b) return null;
  switch (b) {
    case "M": return { letter: "M", tone: "mod", title: "Modified" };
    case "A": return { letter: "A", tone: "add", title: "Added" };
    case "D": return { letter: "D", tone: "del", title: "Deleted" };
    case "R": return { letter: "R", tone: "add", title: "Renamed" };
    case "U": return { letter: "!", tone: "del", title: "Conflict" };
    case "?": return { letter: "U", tone: "new", title: "Untracked" };
    case "!": return { letter: "", tone: "ign", title: "Ignored" };
    default: return { letter: "•", tone: "mod", title: "Holds changes" };
  }
}

/** What dragging a row out of the browser carries: Chrome/Edge's `DownloadURL` (drop on the desktop, Finder, Explorer, Nautilus
 *  saves the file), `text/uri-list` (other apps fetch it) and the path as text (a chat composer, a terminal). A folder is its zip. */
export function dragPayload(origin: string, thread: string, path: string, dir: boolean): Record<string, string> {
  const q = `thread=${encodeURIComponent(thread)}&path=${encodeURIComponent(path)}`;
  const url = `${origin}${dir ? "/files/zip" : "/files/get"}?${q}`;
  const name = (baseName(path) || "project") + (dir ? ".zip" : "");
  const mime = dir ? "application/zip" : "application/octet-stream";
  return { DownloadURL: `${mime}:${name.replace(/:/g, "_")}:${url}`, "text/uri-list": url, "text/plain": path };
}

export interface MenuItem { id: string; label: string; key?: string; disabled?: boolean; hint?: string; danger?: boolean; sep?: boolean }
/** The context menu for a row (`path` "" is the project's root, from the empty space under the tree). Reveal and Open with the
 *  default app act on the machine the files are on: for a linked machine's thread they are offered disabled with Download instead. */
export function menuFor(path: string, dir: boolean, far: boolean): MenuItem[] {
  const root = path === "";
  const farHint = far ? "The file is on another machine: Download it instead" : undefined;
  const sep = (id: string): MenuItem => ({ id, label: "", sep: true });
  const items: MenuItem[] = [];
  if (!dir) items.push({ id: "open", label: "Open", key: "Enter" });
  if (!dir && viewerOf(path) !== "binary" && viewerOf(path) !== "code") items.push({ id: "edit", label: "Edit as Text" });
  const h = !dir ? handoffOf(path) : null;
  if (h) items.push({ id: "handoff", label: h.label });
  if (items.length) items.push(sep("s0"));
  items.push({ id: "reveal", label: revealLabel(), disabled: far, hint: farHint });
  if (!root) items.push({ id: "open-default", label: "Open with Default App", disabled: far, hint: farHint });
  items.push({ id: "download", label: dir ? "Download as Zip" : "Download" });
  items.push(sep("s1"));
  // a linked machine's absolute path names a folder of that machine, of no use here: only the project path is offered (as the desktop)
  if (!far) items.push({ id: "copy-path", label: "Copy Path", key: "⌥⌘C" });
  items.push({ id: "copy-rel", label: "Copy Relative Path", key: "⇧⌥⌘C" });
  items.push(sep("s2"));
  items.push({ id: "new-file", label: "New File…" }, { id: "new-folder", label: "New Folder…" });
  if (!root) {
    items.push({ id: "rename", label: "Rename…", key: "F2" }, { id: "duplicate", label: "Duplicate" });
    items.push(sep("s3"));
    items.push({ id: "trash", label: "Move to Trash", key: "Del", danger: true });
  }
  return items;
}
export function revealLabel(platform = typeof navigator !== "undefined" ? navigator.platform : ""): string {
  if (/Mac/i.test(platform)) return "Reveal in Finder";
  if (/Win/i.test(platform)) return "Reveal in File Explorer";
  return "Open in Folder";
}

export function formatSize(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes < 0) return "";
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1 << 20) return `${(bytes / 1024).toFixed(bytes < 10240 ? 1 : 0)} KB`;
  if (bytes < 1 << 30) return `${(bytes / (1 << 20)).toFixed(1)} MB`;
  return `${(bytes / (1 << 30)).toFixed(2)} GB`;
}
/** A name the host accepts for a new file or a rename (ops.rs `plain_name`): one visible component. */
export function nameProblem(name: string): string {
  const n = name.trim();
  if (!n) return "A name is needed";
  if (n === "." || n === "..") return "Not a file name";
  if (n.startsWith(".")) return "Hidden names are not created here";
  if (/[/\\\0\n\r\t]/.test(n)) return "A name holds no slash";
  if (n.length > 255) return "That name is too long";
  return "";
}

/** What the listed folder is called, from `files.git`'s `scope` (the hub's files_root_crumb, as the desktop's trail names it): "Project" for the
 *  project's own folder, "This thread's copy" for a thread's worktree with no name (both in the person's language through `tr`), or the
 *  thread's name (`literal`: never translated). Windows QA F6 (0.17). */
export function scopeLabel(scope: { label?: string; literal?: boolean } | null | undefined, tr: (english: string) => string): string {
  const label = scope?.label ?? "";
  if (!label) return "";
  return scope?.literal ? label : tr(label);
}
