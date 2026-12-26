// The pure parts of the Files viewers that read bytes (viewers/rich-views.ts): a zip's central directory, a tar's headers, the tree
// both make, a hex row, what a file is by its first bytes, and a JSON value's one-line summary. No DOM, no fetch: each has a test.

export interface ArchiveEntry {
  path: string;
  dir: boolean;
  size: number;
  /** Bytes it takes in the archive (a tar's are its size). */
  packed: number;
  /** zip: where its local header is; tar: where its bytes are. */
  offset: number;
  /** zip: 0 stored, 8 deflate, others cannot be opened here. tar: 0. */
  method: number;
  encrypted: boolean;
  /** Seconds since 1970, 0 when the archive does not say. */
  mtime: number;
}

const u16 = (b: Uint8Array, o: number) => b[o] | (b[o + 1] << 8);
const u32 = (b: Uint8Array, o: number) => (b[o] | (b[o + 1] << 8) | (b[o + 2] << 16) | (b[o + 3] << 24)) >>> 0;
const u64 = (b: Uint8Array, o: number) => u32(b, o) + u32(b, o + 4) * 4294967296;
const utf8 = new TextDecoder("utf-8");
const latin1 = new TextDecoder("latin1");

function cleanPath(p: string): string {
  return p.replace(/\\/g, "/").replace(/^(\.\/)+/, "").replace(/^\/+/, "").replace(/\/{2,}/g, "/");
}

/** MS-DOS date and time → seconds since 1970 (as UTC: a zip does not say its zone). */
export function dosTime(date: number, time: number): number {
  if (!date) return 0;
  const t = Date.UTC(1980 + (date >> 9), ((date >> 5) & 15) - 1, date & 31, time >> 11, (time >> 5) & 63, (time & 31) * 2);
  return Number.isFinite(t) ? Math.floor(t / 1000) : 0;
}

/** Where a zip's central directory is, from the file's last bytes (`tail`, which starts at `tailStart` in the file). */
export function findZipDirectory(tail: Uint8Array, tailStart: number): { offset: number; size: number; count: number } | null {
  for (let i = tail.length - 22; i >= 0; i--) {
    if (u32(tail, i) !== 0x06054b50) continue;
    let count = u16(tail, i + 10), size = u32(tail, i + 12), offset = u32(tail, i + 16);
    if (count === 0xffff || size === 0xffffffff || offset === 0xffffffff) {
      // zip64: the locator sits just before, and names where the zip64 end record is
      const loc = i - 20;
      if (loc < 0 || u32(tail, loc) !== 0x07064b50) return null;
      const rec = u64(tail, loc + 8) - tailStart;
      if (rec < 0 || rec + 56 > tail.length || u32(tail, rec) !== 0x06064b50) return null;
      count = u64(tail, rec + 32); size = u64(tail, rec + 40); offset = u64(tail, rec + 48);
    }
    return { offset, size, count };
  }
  return null;
}

/** The entries a zip's central directory lists. A cut-off directory gives what it has. */
export function parseZipDirectory(cd: Uint8Array, limit = 100000): ArchiveEntry[] {
  const out: ArchiveEntry[] = [];
  let o = 0;
  while (o + 46 <= cd.length && out.length < limit && u32(cd, o) === 0x02014b50) {
    const flags = u16(cd, o + 8), method = u16(cd, o + 10);
    let packed = u32(cd, o + 20), size = u32(cd, o + 24), offset = u32(cd, o + 42);
    const n = u16(cd, o + 28), m = u16(cd, o + 30), k = u16(cd, o + 32);
    if (o + 46 + n > cd.length) break;
    const nameBytes = cd.subarray(o + 46, o + 46 + n);
    const name = flags & 0x800 ? utf8.decode(nameBytes) : decodeLoose(nameBytes);
    // zip64 extra: the sizes and offset that did not fit, in this order
    let x = o + 46 + n;
    const xEnd = Math.min(cd.length, x + m);
    while (x + 4 <= xEnd) {
      const id = u16(cd, x), len = u16(cd, x + 2);
      if (id === 0x0001) {
        let q = x + 4;
        if (size === 0xffffffff && q + 8 <= xEnd) { size = u64(cd, q); q += 8; }
        if (packed === 0xffffffff && q + 8 <= xEnd) { packed = u64(cd, q); q += 8; }
        if (offset === 0xffffffff && q + 8 <= xEnd) { offset = u64(cd, q); }
      }
      x += 4 + len;
    }
    const path = cleanPath(name);
    const dir = name.endsWith("/") || name.endsWith("\\");
    if (path) out.push({ path: dir ? path.replace(/\/$/, "") : path, dir, size, packed, offset, method, encrypted: (flags & 1) === 1, mtime: dosTime(u16(cd, o + 14), u16(cd, o + 12)) });
    o += 46 + n + m + k;
  }
  return out;
}

/** UTF-8 when the bytes are valid UTF-8, else Latin-1 (old zips and tars name files in a code page; this never throws). */
function decodeLoose(b: Uint8Array): string {
  try { return new TextDecoder("utf-8", { fatal: true }).decode(b); } catch { return latin1.decode(b); }
}

/** Where an entry's bytes begin, from its local header (30 bytes plus the name and extra it carries). */
export function zipDataOffset(localHeader: Uint8Array, headerOffset: number): number | null {
  if (localHeader.length < 30 || u32(localHeader, 0) !== 0x04034b50) return null;
  return headerOffset + 30 + u16(localHeader, 26) + u16(localHeader, 28);
}

function tarString(b: Uint8Array, o: number, n: number): string {
  let e = o;
  while (e < o + n && b[e] !== 0) e++;
  return decodeLoose(b.subarray(o, e));
}
function tarNumber(b: Uint8Array, o: number, n: number): number {
  if (b[o] & 0x80) { // GNU base-256
    let v = 0;
    for (let i = o + 1; i < o + n; i++) v = v * 256 + b[i];
    return v;
  }
  const s = tarString(b, o, n).trim();
  const v = parseInt(s, 8);
  return Number.isFinite(v) ? v : 0;
}
function paxRecords(b: Uint8Array): Record<string, string> {
  const out: Record<string, string> = {};
  let o = 0;
  while (o < b.length) {
    let sp = o;
    while (sp < b.length && b[sp] !== 0x20) sp++;
    const len = parseInt(latin1.decode(b.subarray(o, sp)), 10);
    if (!Number.isFinite(len) || len <= 0 || o + len > b.length) break;
    const rec = utf8.decode(b.subarray(sp + 1, o + len - 1));
    const eq = rec.indexOf("=");
    if (eq > 0) out[rec.slice(0, eq)] = rec.slice(eq + 1);
    o += len;
  }
  return out;
}

/** The entries of a tar (ustar, GNU long names, pax paths and sizes). `truncated`: the bytes ended before the archive did. */
export function parseTar(b: Uint8Array, limit = 100000): { entries: ArchiveEntry[]; truncated: boolean } {
  const entries: ArchiveEntry[] = [];
  let o = 0, longName = "", pax: Record<string, string> = {};
  while (o + 512 <= b.length && entries.length < limit) {
    let zero = true;
    for (let i = o; i < o + 512; i++) if (b[i] !== 0) { zero = false; break; }
    if (zero) return { entries, truncated: false };
    let size = tarNumber(b, o + 124, 12);
    const type = String.fromCharCode(b[o + 156] || 0x30);
    const data = o + 512;
    const next = data + Math.ceil(size / 512) * 512;
    if (type === "L" || type === "x" || type === "g") {
      const body = b.subarray(data, Math.min(b.length, data + size));
      if (type === "L") longName = tarString(body, 0, body.length);
      else if (type === "x") pax = paxRecords(body);
      o = next;
      continue;
    }
    let name = tarString(b, o, 100);
    if (latin1.decode(b.subarray(o + 257, o + 262)) === "ustar") {
      const prefix = tarString(b, o + 345, 155);
      if (prefix) name = `${prefix}/${name}`;
    }
    if (longName) name = longName;
    if (pax.path) name = pax.path;
    if (pax.size && Number.isFinite(Number(pax.size))) size = Number(pax.size);
    const mtime = pax.mtime ? Math.floor(Number(pax.mtime)) || 0 : tarNumber(b, o + 136, 12);
    longName = ""; pax = {};
    const dir = type === "5" || name.endsWith("/");
    const path = cleanPath(name).replace(/\/$/, "");
    // files and folders only: links and devices have nothing to show
    if (path && (dir || type === "0" || type === "\0" || type === "7")) entries.push({ path, dir, size: dir ? 0 : size, packed: dir ? 0 : size, offset: data, method: 0, encrypted: false, mtime });
    o = data + Math.ceil(size / 512) * 512;
  }
  // the end-of-archive blocks never came: the bytes stop inside an entry, or past the limit
  return { entries, truncated: o !== b.length || entries.length >= limit };
}

export interface ArchiveRow { path: string; name: string; depth: number; dir: boolean; size: number; packed: number; count: number; entry: ArchiveEntry | null }

/** The archive as a tree, folders first then names, each folder with what it holds; `collapsed` folders keep their row and hide the rest. */
export function archiveRows(entries: readonly ArchiveEntry[], collapsed: ReadonlySet<string> = new Set()): ArchiveRow[] {
  interface Node { name: string; path: string; dir: boolean; size: number; packed: number; count: number; entry: ArchiveEntry | null; kids: Map<string, Node> }
  const root: Node = { name: "", path: "", dir: true, size: 0, packed: 0, count: 0, entry: null, kids: new Map() };
  for (const e of entries) {
    const parts = e.path.split("/").filter(Boolean);
    let at = root;
    parts.forEach((p, i) => {
      const last = i === parts.length - 1;
      let n = at.kids.get(p);
      if (!n) { n = { name: p, path: at.path ? `${at.path}/${p}` : p, dir: !last || e.dir, size: 0, packed: 0, count: 0, entry: null, kids: new Map() }; at.kids.set(p, n); }
      if (last) { n.entry = e; if (e.dir) n.dir = true; }
      if (!e.dir) { n.size += e.size; n.packed += e.packed; if (!last) n.count++; }
      at = n;
    });
  }
  const out: ArchiveRow[] = [];
  const walk = (n: Node, depth: number) => {
    const kids = [...n.kids.values()].sort((a, b) => (a.dir === b.dir ? a.name.localeCompare(b.name, undefined, { numeric: true }) : a.dir ? -1 : 1));
    for (const k of kids) {
      out.push({ path: k.path, name: k.name, depth, dir: k.dir, size: k.size, packed: k.packed, count: k.count, entry: k.entry });
      if (k.dir && !collapsed.has(k.path)) walk(k, depth + 1);
    }
  };
  walk(root, 0);
  return out;
}

/** Files, folders and bytes, for the bar. */
export function archiveTotals(entries: readonly ArchiveEntry[]): { files: number; size: number; packed: number } {
  let files = 0, size = 0, packed = 0;
  for (const e of entries) if (!e.dir) { files++; size += e.size; packed += e.packed; }
  return { files, size, packed };
}

export type ArchiveFormat = "zip" | "tar" | "tar.gz" | "gz" | "7z" | "other";
export function archiveFormat(name: string): ArchiveFormat {
  const l = name.toLowerCase();
  if (/\.(tar\.gz|tgz)$/.test(l)) return "tar.gz";
  if (l.endsWith(".tar")) return "tar";
  if (/\.(zip|jar|whl|apk|ipa|epub|docx|xlsx|pptx|odt|ods|odp|kicad_pcm|vsix|nupkg|crx|3mf)$/.test(l)) return "zip";
  if (l.endsWith(".gz")) return "gz";
  if (l.endsWith(".7z")) return "7z";
  return "other";
}

// ------------------------------------------------------------------ hex

const HEX = "0123456789abcdef";
/** One row of the hex view: the offset, the bytes in two groups of eight, and their printable ASCII. */
export function hexRow(b: Uint8Array, start: number, base = 0, width = 16, offsetDigits = 8): { off: string; hex: string; ascii: string } {
  let hex = "", ascii = "";
  for (let i = 0; i < width; i++) {
    if (i === width / 2) hex += " ";
    if (start + i < b.length) {
      const v = b[start + i];
      hex += HEX[v >> 4] + HEX[v & 15] + " ";
      ascii += v >= 0x20 && v < 0x7f ? String.fromCharCode(v) : "·";
    } else hex += "   ";
  }
  return { off: (base + start).toString(16).padStart(offsetDigits, "0"), hex: hex.trimEnd(), ascii };
}

/** What a file is by its first bytes ("" when they say nothing). */
export function sniffMagic(b: Uint8Array): string {
  const at = (o: number, ...sig: number[]) => sig.every((v, i) => b[o + i] === v);
  const str = (o: number, s: string) => s.split("").every((c, i) => b[o + i] === c.charCodeAt(0));
  if (b.length < 4) return "";
  if (at(0, 0x89, 0x50, 0x4e, 0x47)) return "PNG image";
  if (at(0, 0xff, 0xd8, 0xff)) return "JPEG image";
  if (str(0, "GIF8")) return "GIF image";
  if (str(0, "RIFF") && str(8, "WEBP")) return "WebP image";
  if (str(0, "RIFF") && str(8, "WAVE")) return "WAV audio";
  if (str(0, "RIFF") && str(8, "AVI ")) return "AVI video";
  if (str(0, "%PDF")) return "PDF document";
  if (at(0, 0x50, 0x4b, 0x03, 0x04) || at(0, 0x50, 0x4b, 0x05, 0x06)) return "Zip archive";
  if (at(0, 0x1f, 0x8b)) return "gzip data";
  if (at(0, 0x37, 0x7a, 0xbc, 0xaf, 0x27, 0x1c)) return "7-Zip archive";
  if (at(0, 0xfd, 0x37, 0x7a, 0x58, 0x5a, 0x00)) return "XZ data";
  if (str(0, "BZh")) return "bzip2 data";
  if (at(0, 0x28, 0xb5, 0x2f, 0xfd)) return "Zstandard data";
  if (at(0, 0x7f, 0x45, 0x4c, 0x46)) return `ELF ${b[4] === 2 ? "64-bit" : "32-bit"} ${b[16] === 3 ? "shared object" : b[16] === 2 ? "executable" : b[16] === 1 ? "object" : "file"}`;
  if (str(0, "MZ")) return "Windows executable (PE)";
  if (at(0, 0xcf, 0xfa, 0xed, 0xfe) || at(0, 0xfe, 0xed, 0xfa, 0xcf) || at(0, 0xca, 0xfe, 0xba, 0xbe)) return "Mach-O binary";
  if (at(0, 0x00, 0x61, 0x73, 0x6d)) return "WebAssembly module";
  if (str(4, "ftyp")) return str(8, "avif") ? "AVIF image" : str(8, "M4A") ? "MPEG-4 audio" : str(8, "qt") ? "QuickTime video" : "MPEG-4 media";
  if (at(0, 0x1a, 0x45, 0xdf, 0xa3)) return "Matroska / WebM media";
  if (str(0, "OggS")) return "Ogg media";
  if (str(0, "fLaC")) return "FLAC audio";
  if (str(0, "ID3") || (b[0] === 0xff && (b[1] & 0xe0) === 0xe0)) return "MPEG audio";
  if (str(0, "wOFF")) return "WOFF font";
  if (str(0, "wOF2")) return "WOFF2 font";
  if (str(0, "OTTO")) return "OpenType font";
  if (at(0, 0x00, 0x01, 0x00, 0x00) && b.length > 12 && b[4] === 0 && b[5] < 64) return "TrueType font";
  if (str(0, "SQLite format 3")) return "SQLite database";
  if (str(0, "glTF")) return "glTF binary model";
  if (str(0, "II*\0") || str(0, "MM\0*")) return "TIFF image";
  if (at(0, 0x00, 0x00, 0x01, 0x00)) return "Windows icon";
  if (str(0, "BM")) return "BMP image";
  if (str(0, "ISO-10303-21")) return "STEP model";
  if (str(257, "ustar")) return "tar archive";
  return "";
}

/** Text or not, by the bytes: no NULs, and (nearly) all of it printable or valid UTF-8. */
export function looksText(b: Uint8Array): boolean {
  const n = Math.min(b.length, 8192);
  if (n === 0) return true;
  let odd = 0;
  for (let i = 0; i < n; i++) {
    const v = b[i];
    if (v === 0) return false;
    if (v < 0x20 && v !== 9 && v !== 10 && v !== 13 && v !== 12 && v !== 27) odd++;
  }
  if (odd / n > 0.02) return false;
  // `stream`: the bytes may stop inside a character (the first 512 of a file, a cut-off preview), which is no error
  try { new TextDecoder("utf-8", { fatal: true }).decode(b.subarray(0, n), { stream: true }); return true; } catch { return n > 0 && odd === 0 && b.subarray(0, n).every((v) => v < 0x80 || v >= 0xa0); }
}

// ------------------------------------------------------------------ JSON tree

export type JsonKind = "object" | "array" | "string" | "number" | "boolean" | "null";
export function jsonKind(v: unknown): JsonKind {
  if (v === null || v === undefined) return "null";
  if (Array.isArray(v)) return "array";
  const t = typeof v;
  return t === "object" ? "object" : t === "string" ? "string" : t === "number" ? "number" : t === "boolean" ? "boolean" : "null";
}
/** A closed node's one line: `{ 3 keys }`, `[ 12 items ]`. */
export function jsonSummary(v: unknown): string {
  if (Array.isArray(v)) return v.length === 0 ? "[]" : `[ ${v.length} ${v.length === 1 ? "item" : "items"} ]`;
  if (v && typeof v === "object") { const n = Object.keys(v).length; return n === 0 ? "{}" : `{ ${n} ${n === 1 ? "key" : "keys"} }`; }
  return JSON.stringify(v) ?? "null";
}
/** A node's children as `[key, value]`, an array's keys its indexes. */
export function jsonChildren(v: unknown): [string, unknown][] {
  if (Array.isArray(v)) return v.map((x, i) => [String(i), x]);
  if (v && typeof v === "object") return Object.entries(v as Record<string, unknown>);
  return [];
}
/** The path to a node as a person would write it: `$.parts[3].mpn`, `$["odd key"]`. */
export function jsonPath(keys: readonly (string | number)[]): string {
  let s = "$";
  for (const k of keys) s += typeof k === "number" ? `[${k}]` : /^[A-Za-z_$][\w$]*$/.test(k) ? `.${k}` : `[${JSON.stringify(k)}]`;
  return s;
}
/** JSON, or JSON Lines when the whole text is not one value (each non-empty line its own). `error` says where a parse failed: in the whole
 *  text when not even the first line is a value, else in its line. */
export function parseJsonDoc(text: string, name = ""): { value: unknown; lines: boolean; error: string } {
  const jsonl = /\.(jsonl|ndjson)$/i.test(name);
  if (text.charCodeAt(0) === 0xfeff) text = text.slice(1);
  let whole = "";
  if (!jsonl) {
    try { return { value: JSON.parse(text), lines: false, error: "" }; } catch (e) {
      whole = e instanceof Error ? e.message : String(e);
      if (!text.trim().includes("\n")) return { value: null, lines: false, error: whole };
    }
  }
  const out: unknown[] = [];
  const rows = text.split(/\r?\n/);
  for (let i = 0; i < rows.length; i++) {
    const r = rows[i].trim();
    if (!r) continue;
    try { out.push(JSON.parse(r)); } catch (e) {
      if (whole && out.length === 0) return { value: null, lines: false, error: whole };
      return { value: null, lines: true, error: `Line ${i + 1}: ${e instanceof Error ? e.message : String(e)}` };
    }
  }
  return { value: out, lines: true, error: "" };
}
