import { mediaCopyButton } from "../media-copy";
import { isImeEvent } from "../dom";
// The Files viewers that read a file's bytes or shape (files-explorer.ts mounts them): the hex inspector, the archive inspector
// (zip, tar, tar.gz, gz), the JSON tree, the font specimen. Bytes come by range from the hub (`/files/get?raw=1`), so a large
// file costs only what is on show. Parsing is archive-model.ts; here is only DOM. All dynamic text is textContent.

import {
  archiveFormat, archiveRows, archiveTotals, findZipDirectory, hexRow, jsonChildren, jsonKind, jsonPath, jsonSummary, looksText,
  parseJsonDoc, parseTar, parseZipDirectory, sniffMagic, zipDataOffset, type ArchiveEntry,
} from "./archive-model";
import { formatSize } from "./files-model";

export interface RichView { destroy(): void }
export interface RichHooks {
  /** The status line's extra text (dimensions, counts). */
  status(text: string): void;
  /** A short notice (copied, failed). */
  note(text: string, bad?: boolean): void;
}

function el<K extends keyof HTMLElementTagNameMap>(tag: K, cls?: string, text?: string): HTMLElementTagNameMap[K] {
  const n = document.createElement(tag);
  if (cls) n.className = cls;
  if (text !== undefined) n.textContent = text;
  return n;
}
function btn(cls: string, text: string, title: string, onClick: (e: MouseEvent) => void): HTMLButtonElement {
  const b = el("button", cls, text);
  b.type = "button";
  b.title = title; b.setAttribute("aria-label", title);
  b.addEventListener("click", onClick);
  return b;
}
function message(text: string, bad = false): HTMLElement { return el("div", "bp-fx-empty" + (bad ? " is-bad" : ""), text); }

// ------------------------------------------------------------------ bytes

/** A file's bytes, read by range. */
export interface ByteSource {
  /** The size, known after the first read (or at once for bytes in memory). */
  size(): Promise<number>;
  /** Bytes `[start, end)`, clamped to the file. */
  read(start: number, end: number): Promise<Uint8Array>;
}

export function memorySource(b: Uint8Array): ByteSource {
  return { size: async () => b.length, read: async (a, z) => b.subarray(Math.max(0, a), Math.min(b.length, z)) };
}

/** The hub's ranged bytes of one file. A reply without `Content-Range` is the whole file. */
export function rangeSource(url: string, knownSize = 0): ByteSource {
  let size = knownSize > 0 ? knownSize : -1;
  let whole: Uint8Array | null = null;
  async function read(start: number, end: number): Promise<Uint8Array> {
    if (whole) return whole.subarray(Math.max(0, start), Math.min(whole.length, end));
    if (end <= start) return new Uint8Array(0);
    const resp = await fetch(url, { headers: { Range: `bytes=${start}-${end - 1}` }, credentials: "same-origin" });
    if (resp.status === 416) { const m = /\/(\d+)/.exec(resp.headers.get("Content-Range") || ""); if (m) size = Number(m[1]); return new Uint8Array(0); }
    if (!resp.ok) throw new Error((await resp.text().catch(() => "")) || `The file could not be read (${resp.status})`);
    const buf = new Uint8Array(await resp.arrayBuffer());
    const m = /bytes (\d+)-(\d+)\/(\d+)/.exec(resp.headers.get("Content-Range") || "");
    if (resp.status === 206 && m) { size = Number(m[3]); return buf; }
    whole = buf; size = buf.length;
    return whole.subarray(Math.max(0, start), Math.min(whole.length, end));
  }
  return {
    async size(): Promise<number> { if (size < 0) await read(0, 1); return Math.max(0, size); },
    read,
  };
}

/** A span that may be longer than one reply (the hub answers at most 32 MB at a time). */
async function readAll(src: ByteSource, start: number, end: number): Promise<Uint8Array> {
  const out = new Uint8Array(Math.max(0, end - start));
  let at = 0;
  while (at < out.length) {
    const part = await src.read(start + at, end);
    if (part.length === 0) break;
    out.set(part.subarray(0, Math.min(part.length, out.length - at)), at);
    at += part.length;
  }
  return at >= out.length ? out : out.subarray(0, at);
}

async function inflate(data: Uint8Array, format: "deflate-raw" | "gzip", cap: number): Promise<{ bytes: Uint8Array; truncated: boolean }> {
  const ds = new DecompressionStream(format);
  const stream = new Blob([data as BlobPart]).stream().pipeThrough(ds);
  const reader = stream.getReader();
  const parts: Uint8Array[] = [];
  let n = 0, truncated = false;
  try {
    for (;;) {
      const { done, value } = await reader.read();
      if (done) break;
      parts.push(value);
      n += value.length;
      if (n > cap) { truncated = true; void reader.cancel().catch(() => {}); break; }
    }
  } catch (e) {
    // a cut-off stream still gave what came before the cut
    if (n === 0) throw e;
    truncated = true;
  }
  const out = new Uint8Array(Math.min(n, cap));
  let o = 0;
  for (const p of parts) { const take = Math.min(p.length, out.length - o); out.set(p.subarray(0, take), o); o += take; if (o >= out.length) break; }
  return { bytes: out, truncated };
}

// ------------------------------------------------------------------ hex

const HEX_ROW = 20, HEX_HEAD = 23, HEX_PAGE = 64 * 1024, HEX_MAX_PX = 8_000_000;

/** Hex and ASCII, any size: only the rows on show are read and drawn. */
export function mountHexView(host: HTMLElement, src: ByteSource, hooks: RichHooks, what = ""): RichView {
  let alive = true;
  const wrap = el("div", "bp-fx-hex");
  wrap.setAttribute("data-testid", "files-hex");
  const bar = el("div", "bp-fx-imgbar");
  const kind = el("span", "bp-fx-hexkind", what);
  const go = el("input", "bp-fx-filter bp-fx-hexgo");
  go.type = "text"; go.placeholder = "Go to offset (hex or 0d…)"; go.spellcheck = false;
  go.setAttribute("aria-label", "Go to offset");
  const sizeEl = el("span", "bp-dim");
  bar.append(kind, go, sizeEl);
  const head = el("div", "bp-fx-hexrow bp-fx-hexhead");
  head.append(el("span", "bp-fx-hexoff", "Offset"), el("span", "bp-fx-hexbytes", "00 01 02 03 04 05 06 07  08 09 0a 0b 0c 0d 0e 0f"), el("span", "bp-fx-hexascii", "ASCII"));
  const scroller = el("div", "bp-fx-hexscroll");
  scroller.tabIndex = 0;
  const spacer = el("div", "bp-fx-hexspace");
  const rows = el("div", "bp-fx-hexrows");
  spacer.append(rows);
  // the header rides inside the scroller (sticky), so it moves sideways with the rows in a narrow pane
  scroller.append(head, spacer);
  wrap.append(bar, scroller);
  host.append(wrap);

  let size = 0, total = 0, digits = 8;
  const pages = new Map<number, Uint8Array>();
  const loading = new Set<number>();
  const page = (i: number): Uint8Array | null => {
    const got = pages.get(i);
    if (got) return got;
    if (!loading.has(i)) {
      loading.add(i);
      void src.read(i * HEX_PAGE, Math.min(size, (i + 1) * HEX_PAGE)).then((b) => {
        loading.delete(i);
        if (!alive) return;
        pages.set(i, b);
        if (pages.size > 24) { const first = pages.keys().next().value; if (first !== undefined && first !== i) pages.delete(first); }
        paint(true);
      }).catch((e) => { loading.delete(i); if (alive) hooks.note(e instanceof Error ? e.message : String(e), true); });
    }
    return null;
  };
  const visibleRows = (): number => Math.max(1, Math.floor((scroller.clientHeight - HEX_HEAD) / HEX_ROW));
  const firstRow = (): number => {
    const vis = visibleRows();
    const span = scroller.scrollHeight - scroller.clientHeight;
    if (span <= 0) return 0;
    // past the tallest element a browser lays out, the scrollbar is a share of the file, not a pixel count
    return Math.max(0, Math.min(total - vis, Math.round((scroller.scrollTop / span) * (total - vis))));
  };
  let last = -1;
  function paint(force = false): void {
    if (!alive || total === 0) return;
    const first = firstRow();
    if (!force && first === last) return;
    last = first;
    // the rows ride the viewport: whole rows only, so the last one never spills past the spacer
    const n = visibleRows();
    rows.style.transform = `translateY(${scroller.scrollTop}px)`;
    const frag = document.createDocumentFragment();
    for (let r = first; r < Math.min(total, first + n); r++) {
      const off = r * 16;
      const p = page(Math.floor(off / HEX_PAGE));
      const line = el("div", "bp-fx-hexrow");
      if (p) {
        const h = hexRow(p, off % HEX_PAGE, off - (off % HEX_PAGE), 16, digits);
        line.append(el("span", "bp-fx-hexoff", h.off), el("span", "bp-fx-hexbytes", h.hex), el("span", "bp-fx-hexascii", h.ascii));
      } else {
        line.append(el("span", "bp-fx-hexoff", off.toString(16).padStart(digits, "0")), el("span", "bp-fx-hexbytes bp-dim", "…"));
      }
      frag.append(line);
    }
    rows.replaceChildren(frag);
  }
  scroller.addEventListener("scroll", () => paint());
  const ro = new ResizeObserver(() => paint(true));
  ro.observe(scroller);
  const gotoOffset = (off: number) => {
    const row = Math.max(0, Math.min(total - 1, Math.floor(off / 16)));
    const vis = visibleRows();
    const span = scroller.scrollHeight - scroller.clientHeight;
    scroller.scrollTop = total > vis ? (row / (total - vis)) * span : 0;
    paint(true);
  };
  go.addEventListener("keydown", (e) => {
    if (isImeEvent(e) || e.key !== "Enter") return;
    const s = go.value.trim().toLowerCase().replace(/_/g, "");
    const off = /^0d\d+$/.test(s) ? parseInt(s.slice(2), 10) : /^(0x)?[0-9a-f]+$/.test(s) ? parseInt(s.replace(/^0x/, ""), 16) : NaN;
    if (!Number.isFinite(off) || off >= size) { hooks.note(`No such offset in this file (it has ${size.toLocaleString()} bytes)`, true); return; }
    gotoOffset(off);
  });
  scroller.addEventListener("keydown", (e) => {
    if (e.key === "Home") { e.preventDefault(); scroller.scrollTop = 0; }
    if (e.key === "End") { e.preventDefault(); scroller.scrollTop = scroller.scrollHeight; }
  });

  void (async () => {
    try {
      size = await src.size();
      if (!alive) return;
      total = Math.ceil(size / 16);
      digits = size > 0xffffffff ? 12 : 8;
      spacer.style.height = `${Math.min(HEX_MAX_PX, total * HEX_ROW)}px`;
      sizeEl.textContent = `${size.toLocaleString()} bytes`;
      if (size === 0) { scroller.replaceChildren(message("This file is empty")); return; }
      if (!what) {
        const first = await src.read(0, Math.min(size, 512));
        if (!alive) return;
        kind.textContent = sniffMagic(first) || (looksText(first) ? "Text" : "Binary data");
      }
      hooks.status(kind.textContent || "");
      paint(true);
    } catch (e) {
      if (alive) scroller.replaceChildren(message(e instanceof Error ? e.message : String(e), true));
    }
  })();

  return { destroy(): void { alive = false; ro.disconnect(); pages.clear(); } };
}

// ------------------------------------------------------------------ archives

const ARCHIVE_MEM_CAP = 256 << 20, INNER_CAP = 32 << 20, TEXT_PREVIEW_CAP = 512 << 10;
const INNER_IMAGE: Record<string, string> = { png: "image/png", jpg: "image/jpeg", jpeg: "image/jpeg", gif: "image/gif", webp: "image/webp", bmp: "image/bmp", avif: "image/avif", ico: "image/x-icon" };

/** What an archive holds, as a tree with sizes; a file in it opens beside the list (text, a picture, or hex). */
export function mountArchiveView(host: HTMLElement, src: ByteSource, name: string, hooks: RichHooks): RichView {
  let alive = true;
  let inner: RichView | null = null;
  let blobUrl = "";
  const format = archiveFormat(name);
  const wrap = el("div", "bp-fx-arc");
  wrap.setAttribute("data-testid", "files-archive");
  const bar = el("div", "bp-fx-imgbar");
  const find = el("input", "bp-fx-filter bp-fx-csvfind");
  find.type = "search"; find.placeholder = "Filter entries…"; find.spellcheck = false;
  const count = el("span", "bp-fx-csvcount");
  const warn = el("span", "bp-fx-warn");
  warn.hidden = true;
  bar.append(find, count, warn);
  const split = el("div", "bp-fx-arcsplit");
  const list = el("div", "bp-fx-arclist");
  list.setAttribute("role", "tree");
  list.tabIndex = 0;
  const pane = el("div", "bp-fx-arcpane");
  pane.hidden = true;
  split.append(list, pane);
  wrap.append(bar, split);
  host.append(wrap);
  list.append(message("Reading the archive…"));

  let entries: ArchiveEntry[] = [];
  let tarBytes: Uint8Array | null = null;
  const collapsed = new Set<string>();
  let q = "", selected = "";

  function draw(): void {
    const l = q.toLowerCase();
    const shown = l ? entries.filter((e) => e.path.toLowerCase().includes(l)) : entries;
    const rows = archiveRows(shown, l ? new Set() : collapsed);
    const t = archiveTotals(entries);
    count.textContent = `${t.files.toLocaleString()} ${t.files === 1 ? "file" : "files"} · ${formatSize(t.size)}${format === "zip" && t.size > 0 ? ` · ${formatSize(t.packed)} packed (${Math.round((t.packed / t.size) * 100)}%)` : ""}`;
    hooks.status(`${t.files.toLocaleString()} files · ${formatSize(t.size)} unpacked`);
    const frag = document.createDocumentFragment();
    const cap = 5000;
    for (const r of rows.slice(0, cap)) {
      const row = el("div", "bp-fx-arcrow" + (r.dir ? " is-dir" : "") + (r.path === selected ? " is-sel" : ""));
      row.setAttribute("role", "treeitem");
      row.style.paddingLeft = `${8 + r.depth * 14}px`;
      row.title = r.path;
      const open = r.dir && !collapsed.has(r.path);
      row.append(
        el("span", "bp-fx-tw", r.dir ? (open || l ? "▾" : "▸") : ""),
        el("span", "bp-fx-arcname", r.name + (r.entry?.encrypted ? " 🔒" : "")),
        el("span", "bp-fx-arcmeta", r.dir ? `${r.count.toLocaleString()} ${r.count === 1 ? "file" : "files"}` : r.entry?.mtime ? new Date(r.entry.mtime * 1000).toISOString().slice(0, 16).replace("T", " ") : ""),
        el("span", "bp-fx-arcsize", formatSize(r.size)),
      );
      row.addEventListener("click", () => {
        if (r.dir) { if (collapsed.has(r.path)) collapsed.delete(r.path); else collapsed.add(r.path); draw(); }
        else if (r.entry) void openEntry(r.entry);
      });
      frag.append(row);
    }
    if (rows.length > cap) frag.append(message(`Showing the first ${cap.toLocaleString()} of ${rows.length.toLocaleString()} rows: filter to narrow`));
    if (rows.length === 0) frag.append(message(entries.length ? "No entry matches" : "This archive is empty"));
    list.replaceChildren(frag);
  }

  async function entryBytes(e: ArchiveEntry): Promise<{ bytes: Uint8Array; truncated: boolean }> {
    if (tarBytes) return { bytes: tarBytes.subarray(e.offset, Math.min(tarBytes.length, e.offset + Math.min(e.size, INNER_CAP))), truncated: e.size > INNER_CAP };
    if (e.encrypted) throw new Error("This entry is encrypted");
    if (e.method !== 0 && e.method !== 8) throw new Error("This entry is packed with a method the browser cannot unpack");
    const head = await src.read(e.offset, e.offset + 30);
    const at = zipDataOffset(head, e.offset);
    if (at === null) throw new Error("This entry's header is damaged");
    const packed = await readAll(src, at, at + Math.min(e.packed, INNER_CAP));
    if (e.method === 0) return { bytes: packed, truncated: e.packed > INNER_CAP };
    const r = await inflate(packed, "deflate-raw", INNER_CAP);
    return { bytes: r.bytes, truncated: r.truncated || e.packed > INNER_CAP };
  }

  function closeInner(): void {
    inner?.destroy(); inner = null;
    if (blobUrl) { URL.revokeObjectURL(blobUrl); blobUrl = ""; }
  }

  async function openEntry(e: ArchiveEntry): Promise<void> {
    selected = e.path;
    draw();
    closeInner();
    pane.hidden = false;
    wrap.classList.add("has-pane");
    const headEl = el("div", "bp-fx-arcphead");
    const title = el("span", "bp-fx-arcptitle", e.path);
    title.title = e.path;
    const acts = el("span", "bp-fx-arcpacts");
    const bodyEl = el("div", "bp-fx-arcpbody");
    bodyEl.append(message("Unpacking…"));
    headEl.append(title, acts, btn("bp-fx-ab", "×", "Close the preview", () => { closeInner(); pane.hidden = true; wrap.classList.remove("has-pane"); selected = ""; draw(); }));
    pane.replaceChildren(headEl, bodyEl);
    try {
      const { bytes, truncated } = await entryBytes(e);
      if (!alive || selected !== e.path) return;
      const base = e.path.slice(e.path.lastIndexOf("/") + 1);
      const save = el("a", "bp-fx-ab", "Save");
      const saveUrl = URL.createObjectURL(new Blob([bytes as BlobPart]));
      blobUrl = saveUrl;
      save.href = saveUrl; save.download = base; save.title = truncated ? "Save the part that was unpacked" : "Save this file";
      acts.append(save, mediaCopyButton("bp-fx-ab", () => save.href, base));
      bodyEl.replaceChildren();
      const ext = base.includes(".") ? base.slice(base.lastIndexOf(".") + 1).toLowerCase() : "";
      const note = truncated ? `Showing the first ${formatSize(bytes.length)}` : "";
      if (INNER_IMAGE[ext] && !truncated) {
        const img = el("img", "bp-fx-arcimg");
        img.alt = base;
        // an <img> needs a typed blob; SVG is left as text, since a picture from an archive must never run or fetch anything
        const u = URL.createObjectURL(new Blob([bytes as BlobPart], { type: INNER_IMAGE[ext] }));
        URL.revokeObjectURL(saveUrl); save.href = u; blobUrl = u;
        img.src = u;
        img.addEventListener("load", () => { title.textContent = `${e.path} · ${img.naturalWidth} × ${img.naturalHeight}`; });
        const st = el("div", "bp-fx-arcimgstage");
        st.append(img);
        bodyEl.append(st);
      } else if (looksText(bytes)) {
        const pre = el("pre", "bp-fx-arctext");
        pre.textContent = new TextDecoder("utf-8").decode(bytes.subarray(0, TEXT_PREVIEW_CAP));
        bodyEl.append(pre);
        if (bytes.length > TEXT_PREVIEW_CAP || note) bodyEl.append(el("div", "bp-fx-warn bp-fx-arcnote", bytes.length > TEXT_PREVIEW_CAP ? `Showing the first ${formatSize(TEXT_PREVIEW_CAP)}` : note));
      } else {
        inner = mountHexView(bodyEl, memorySource(bytes), { status: () => {}, note: hooks.note });
        if (note) bodyEl.append(el("div", "bp-fx-warn bp-fx-arcnote", note));
      }
    } catch (err) {
      if (alive && selected === e.path) bodyEl.replaceChildren(message(err instanceof Error ? err.message : String(err), true));
    }
  }

  let ft = 0;
  find.addEventListener("input", () => { clearTimeout(ft); ft = window.setTimeout(() => { q = find.value.trim(); draw(); }, 80); });

  void (async () => {
    try {
      const size = await src.size();
      if (!alive) return;
      if (format === "zip") {
        const tailStart = Math.max(0, size - 66_000);
        const tail = await src.read(tailStart, size);
        const dir = findZipDirectory(tail, tailStart);
        if (!dir) throw new Error("This is not a zip archive, or its directory is damaged");
        const cd = dir.offset >= tailStart ? tail.subarray(dir.offset - tailStart, dir.offset - tailStart + dir.size) : await readAll(src, dir.offset, dir.offset + dir.size);
        entries = parseZipDirectory(cd);
        if (entries.length < dir.count) { warn.textContent = `Showing ${entries.length.toLocaleString()} of ${dir.count.toLocaleString()} entries`; warn.hidden = false; }
      } else if (format === "tar" || format === "tar.gz" || format === "gz") {
        if (size > ARCHIVE_MEM_CAP) throw new Error(`This archive is over ${formatSize(ARCHIVE_MEM_CAP)}: download it to open it`);
        let bytes = await readAll(src, 0, size);
        let cut = false;
        if (format !== "tar") { const r = await inflate(bytes, "gzip", ARCHIVE_MEM_CAP); bytes = r.bytes; cut = r.truncated; }
        if (!alive) return;
        if (format === "gz" && sniffMagic(bytes) !== "tar archive") {
          // one packed file: show it as the single entry it is
          const innerName = name.replace(/\.gz$/i, "") || "data";
          tarBytes = bytes;
          entries = [{ path: innerName.slice(innerName.lastIndexOf("/") + 1), dir: false, size: bytes.length, packed: size, offset: 0, method: 0, encrypted: false, mtime: 0 }];
        } else {
          const t = parseTar(bytes);
          tarBytes = bytes; entries = t.entries; cut = cut || t.truncated;
        }
        if (cut) { warn.textContent = "The archive ends early: showing what could be read"; warn.hidden = false; }
      } else {
        const first = await src.read(0, Math.min(size, 512));
        throw new Error(`${sniffMagic(first) || "This archive"}: its contents cannot be listed in the browser. Download it, or see its bytes with Hex.`);
      }
      if (!alive) return;
      // large trees open folded past the first level
      if (entries.length > 400) for (const r of archiveRows(entries)) if (r.dir && r.depth >= 1) collapsed.add(r.path);
      draw();
      if (entries.length === 1 && !entries[0].dir) void openEntry(entries[0]);
    } catch (e) {
      if (alive) { list.replaceChildren(message(e instanceof Error ? e.message : String(e), true)); count.textContent = ""; }
    }
  })();

  return { destroy(): void { alive = false; clearTimeout(ft); closeInner(); tarBytes = null; } };
}

// ------------------------------------------------------------------ JSON tree

const JSON_CHUNK = 200;

/** A JSON (or JSON Lines) document as a tree that folds; a key copies its path, a value copies itself. */
export function mountJsonView(host: HTMLElement, text: string, name: string, hooks: RichHooks): RichView {
  const wrap = el("div", "bp-fx-json");
  wrap.setAttribute("data-testid", "files-json");
  const doc = parseJsonDoc(text, name);
  if (doc.error) {
    wrap.append(message(`This is not valid JSON: ${doc.error}. Source shows the text.`, true));
    host.append(wrap);
    return { destroy(): void {} };
  }
  const bar = el("div", "bp-fx-imgbar");
  const find = el("input", "bp-fx-filter bp-fx-csvfind");
  find.type = "search"; find.placeholder = "Find a key or value…"; find.spellcheck = false;
  const pathEl = el("span", "bp-fx-jsonpath", "$");
  const tree = el("div", "bp-fx-jsontree");
  tree.setAttribute("role", "tree");
  host.append(wrap);

  const copy = (s: string, what: string) => { void navigator.clipboard?.writeText(s).then(() => hooks.note(`Copied ${what}`), () => hooks.note("Could not copy", true)); };
  let q = "";
  const matches = (k: string, v: unknown): boolean => {
    if (!q) return true;
    if (k.toLowerCase().includes(q)) return true;
    const kind = jsonKind(v);
    if (kind === "object" || kind === "array") return jsonChildren(v).some(([ck, cv]) => matches(ck, cv));
    return String(v).toLowerCase().includes(q);
  };

  function node(key: string, value: unknown, keys: (string | number)[], depth: number, open: boolean, index: boolean): HTMLElement {
    const kind = jsonKind(value);
    const box = el("div", "bp-fx-jn");
    const line = el("div", "bp-fx-jl");
    line.setAttribute("role", "treeitem");
    line.style.paddingLeft = `${6 + depth * 16}px`;
    const container = kind === "object" || kind === "array";
    const tw = el("span", "bp-fx-tw", container ? (open ? "▾" : "▸") : "");
    line.append(tw);
    if (keys.length) {
      const k = el("span", "bp-fx-jk" + (index ? " is-index" : ""), key);
      k.title = "Copy this path";
      k.addEventListener("click", (e) => { e.stopPropagation(); copy(jsonPath(keys), jsonPath(keys)); });
      line.append(k, el("span", "bp-fx-jc", ":"));
    }
    line.addEventListener("mouseenter", () => { pathEl.textContent = jsonPath(keys); });
    box.append(line);
    if (!container) {
      const shown = kind === "string" ? JSON.stringify(value) : String(value);
      const v = el("span", `bp-fx-jv is-${kind}`, shown.length > 2000 ? `${shown.slice(0, 2000)}…` : shown);
      v.title = "Copy this value";
      v.addEventListener("click", () => copy(kind === "string" ? String(value) : shown, "the value"));
      line.append(v);
      return box;
    }
    const sum = el("span", "bp-fx-js", jsonSummary(value));
    line.append(sum);
    let kidsEl: HTMLElement | null = null;
    const fill = () => {
      kidsEl = el("div", "bp-fx-jkids");
      const kids = jsonChildren(value).filter(([ck, cv]) => matches(ck, cv));
      const isArr = kind === "array";
      let at = 0;
      const more = () => {
        const end = Math.min(kids.length, at + JSON_CHUNK);
        const frag = document.createDocumentFragment();
        for (; at < end; at++) {
          const [ck, cv] = kids[at];
          frag.append(node(ck, cv, [...keys, isArr ? Number(ck) : ck], depth + 1, Boolean(q) && depth < 6, isArr));
        }
        kidsEl?.append(frag);
        if (at < kids.length) {
          const b = btn("bp-fx-ab bp-fx-jmore", `Show ${Math.min(JSON_CHUNK, kids.length - at)} more of ${(kids.length - at).toLocaleString()}`, "Show more", () => { b.remove(); more(); });
          b.style.marginLeft = `${22 + (depth + 1) * 16}px`;
          kidsEl?.append(b);
        }
      };
      more();
      box.append(kidsEl);
    };
    const set = (on: boolean) => {
      open = on;
      tw.textContent = on ? "▾" : "▸";
      line.setAttribute("aria-expanded", String(on));
      if (on && !kidsEl) fill();
      if (kidsEl) kidsEl.hidden = !on;
    };
    line.classList.add("is-fold");
    line.addEventListener("click", () => set(!open));
    set(open);
    return box;
  }

  const drawTree = (openDepth: number) => {
    tree.replaceChildren();
    const rootKind = jsonKind(doc.value);
    if (rootKind !== "object" && rootKind !== "array") { tree.append(node("", doc.value, [], 0, true, false)); return; }
    const kids = jsonChildren(doc.value).filter(([k, v]) => matches(k, v));
    if (kids.length === 0) { tree.append(message(q ? "Nothing matches" : jsonSummary(doc.value))); return; }
    const isArr = rootKind === "array";
    let at = 0;
    const more = () => {
      const end = Math.min(kids.length, at + JSON_CHUNK);
      const frag = document.createDocumentFragment();
      for (; at < end; at++) frag.append(node(kids[at][0], kids[at][1], [isArr ? Number(kids[at][0]) : kids[at][0]], 0, openDepth > 0 || (Boolean(q) && kids.length < 50), isArr));
      tree.append(frag);
      if (at < kids.length) { const b = btn("bp-fx-ab bp-fx-jmore", `Show ${Math.min(JSON_CHUNK, kids.length - at)} more of ${(kids.length - at).toLocaleString()}`, "Show more", () => { b.remove(); more(); }); tree.append(b); }
    };
    more();
  };
  const top = jsonChildren(doc.value).length;
  bar.append(
    find,
    btn("bp-fx-ab", "Expand", "Open the first level", () => drawTree(1)),
    btn("bp-fx-ab", "Collapse", "Fold everything", () => drawTree(0)),
    btn("bp-fx-ab", "Copy", "Copy the document, formatted", () => copy(JSON.stringify(doc.value, null, 2), "the document")),
    pathEl,
  );
  wrap.append(bar, tree);
  let ft = 0;
  find.addEventListener("input", () => { clearTimeout(ft); ft = window.setTimeout(() => { q = find.value.trim().toLowerCase(); drawTree(top <= 40 ? 1 : 0); }, 120); });
  drawTree(top <= 40 ? 1 : 0);
  hooks.status(doc.lines ? `${top.toLocaleString()} lines` : jsonSummary(doc.value).replace(/^[\[{] | [\]}]$/g, ""));
  return { destroy(): void { clearTimeout(ft); } };
}

// ------------------------------------------------------------------ fonts

let fontSeq = 0;
const PANGRAM = "Sphinx of black quartz, judge my vow. 0123456789";
const GLYPHS = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789.,:;!?@#$%&*()[]{}<>/\\|+-=_~^'\"`€£¥©®™°µΩ±×÷≤≥≠→←↑↓";

/** A font shown in itself: a line you can type over at several sizes, and its letters, digits and marks. */
export function mountFontView(host: HTMLElement, src: ByteSource, hooks: RichHooks): RichView {
  let alive = true;
  let face: FontFace | null = null;
  const wrap = el("div", "bp-fx-font");
  wrap.setAttribute("data-testid", "files-font");
  wrap.append(message("Loading the font…"));
  host.append(wrap);
  void (async () => {
    try {
      const size = await src.size();
      if (size > 48 << 20) throw new Error("This font is too large to preview here");
      const bytes = await readAll(src, 0, size);
      if (!alive) return;
      const family = `bp-specimen-${++fontSeq}`;
      const f = new FontFace(family, bytes.buffer.slice(bytes.byteOffset, bytes.byteOffset + bytes.byteLength) as ArrayBuffer);
      await f.load();
      if (!alive) return;
      document.fonts.add(f);
      face = f;
      const bar = el("div", "bp-fx-imgbar");
      const sample = el("input", "bp-fx-filter bp-fx-fontin");
      sample.type = "text"; sample.value = PANGRAM; sample.spellcheck = false;
      sample.setAttribute("aria-label", "Sample text");
      bar.append(sample, el("span", "bp-dim", sniffMagic(bytes) || "Font"));
      const scroll = el("div", "bp-fx-fontscroll");
      const lines: HTMLElement[] = [];
      for (const px of [72, 48, 32, 24, 18, 14, 11]) {
        const row = el("div", "bp-fx-fontrow");
        const l = el("div", "bp-fx-fontline", PANGRAM);
        l.style.fontFamily = `"${family}"`;
        l.style.fontSize = `${px}px`;
        lines.push(l);
        row.append(el("span", "bp-fx-fontpx", `${px}`), l);
        scroll.append(row);
      }
      sample.addEventListener("input", () => { for (const l of lines) l.textContent = sample.value || PANGRAM; });
      const grid = el("div", "bp-fx-glyphs");
      for (const ch of Array.from(GLYPHS)) {
        const g = el("div", "bp-fx-glyph");
        const c = el("span", "bp-fx-glyphc", ch);
        c.style.fontFamily = `"${family}"`;
        g.append(c, el("span", "bp-fx-glyphu", `U+${(ch.codePointAt(0) ?? 0).toString(16).toUpperCase().padStart(4, "0")}`));
        g.title = "Copy this character";
        g.addEventListener("click", () => void navigator.clipboard?.writeText(ch).then(() => hooks.note(`Copied ${ch}`)));
        grid.append(g);
      }
      scroll.append(grid);
      wrap.replaceChildren(bar, scroll);
      hooks.status(sniffMagic(bytes) || "Font");
    } catch (e) {
      if (alive) wrap.replaceChildren(message(e instanceof Error && e.message && !/^(SyntaxError|NetworkError)/.test(e.name) ? e.message : "This font could not be read", true));
    }
  })();
  return { destroy(): void { alive = false; if (face) document.fonts.delete(face); } };
}

// ------------------------------------------------------------------ HTML

const HTML_DROP = new Set(["script", "iframe", "frame", "frameset", "object", "embed", "applet", "link", "meta", "base", "style", "template", "title", "head", "portal", "audio", "video", "source", "track"]);
const URL_ATTRS = new Set(["href", "src", "xlink:href", "action", "formaction", "poster", "background", "data", "srcset", "ping", "srcdoc", "manifest"]);
const NS_OK = new Set(["http://www.w3.org/1999/xhtml", "http://www.w3.org/2000/svg", "http://www.w3.org/1998/Math/MathML"]);

/** CSS that fetches nothing: every `url()` but a `data:` one and every `@import` is taken out. */
export function inertCss(css: string): string {
  return css
    .replace(/@import[^;]*;?/gi, "")
    .replace(/url\(\s*(['"]?)\s*(?!data:)[^)]*\)/gi, "url(data:,)")
    .replace(/expression\s*\(/gi, "x(");
}

/** The page's text made ready for an inert parse under the app's policy: a `style` attribute and a `<style>` block are parsed as
 *  plain data (the parser would otherwise report each one as blocked), and applied afterwards through the CSSOM, made inert. */
export function preparseHtml(html: string): string {
  return html
    .replace(/<style(\s[^>]*)?>/gi, '<script type="text/bp-css">')
    .replace(/<\/style\s*>/gi, "</script>")
    .replace(/<[a-zA-Z][^<>]*>/g, (tag) => tag.replace(/(\s)style(\s*=)/gi, "$1data-bp-style$2").replace(/(\s)on([a-z]+\s*=)/gi, "$1data-bp-on-$2"));
}

/** A page from its text, with nothing that runs or fetches: scripts, frames, handlers, forms' targets and outside addresses are left
 *  out; its own styles apply inside a shadow root, so they never reach the app. Links open through `openLink`; pictures of the
 *  project come through `resolve`. The app's own policy (`script-src 'self'`) stands behind this as well. */
export function mountHtmlView(host: HTMLElement, html: string, opts: { resolve(src: string): string | null; openLink?(href: string): void }): RichView {
  const wrap = el("div", "bp-fx-htmlwrap");
  wrap.setAttribute("data-testid", "files-html");
  const page = el("div", "bp-fx-htmlpage");
  const shadow = page.attachShadow({ mode: "open" });
  const parsed = new DOMParser().parseFromString(preparseHtml(html), "text/html");
  const sheets: CSSStyleSheet[] = [];
  const add = (css: string) => { try { const sh = new CSSStyleSheet(); sh.replaceSync(css); sheets.push(sh); } catch { /* a sheet that does not parse styles nothing */ } };
  // a browser's defaults for a page, then the page's own sheets with `body`/`html` pointed at the stand-in for them
  add(":host { display: block; all: initial; } .bp-body { display: block; margin: 8px; font: 16px/1.3 serif; color: #000; } img { max-width: 100%; } a { color: #0b57d0; cursor: pointer; text-decoration: underline; }");
  parsed.querySelectorAll('script[type="text/bp-css"]').forEach((st) => add(inertCss(st.textContent || "").replace(/(^|[\s,{};])(?:html|body|:root)(?=[\s,{.:#\[>+~])/gi, "$1.bp-body")));
  shadow.adoptedStyleSheets = sheets;
  let dropped = 0;
  const copy = (from: Node, to: Node, depth: number): void => {
    if (depth > 200) return;
    for (const n of Array.from(from.childNodes)) {
      if (n.nodeType === Node.TEXT_NODE) { to.appendChild(document.createTextNode(n.nodeValue || "")); continue; }
      if (n.nodeType !== Node.ELEMENT_NODE) continue;
      const e = n as Element;
      const tag = e.localName.toLowerCase();
      if (HTML_DROP.has(tag) || !NS_OK.has(e.namespaceURI || "") || (tag === "foreignobject")) { dropped++; continue; }
      if (tag === "img") {
        // a picture from outside the project is not fetched: its alt text stands in
        const v = (e.getAttribute("src") || "").trim();
        if (!/^data:image\/(png|jpeg|gif|webp|bmp|avif);/i.test(v) && (/^[a-z][a-z0-9+.-]*:|^\/\//i.test(v) || !v)) {
          dropped++;
          const alt = e.getAttribute("alt");
          if (alt) to.appendChild(document.createTextNode(`[${alt}]`));
          continue;
        }
      }
      const made = e.namespaceURI === "http://www.w3.org/1999/xhtml"
        ? document.createElement(tag.includes("-") ? "div" : tag === "form" ? "div" : tag)
        : document.createElementNS(e.namespaceURI, e.localName);
      for (const a of Array.from(e.attributes)) {
        const name = a.name.toLowerCase();
        if (name.startsWith("on") || name.startsWith("data-bp-on-") || name === "is" || name === "nonce" || name === "autofocus") continue;
        if (name === "style") continue;
        if (name === "data-bp-style") { (made as HTMLElement).style.cssText = inertCss(a.value); continue; }
        if (URL_ATTRS.has(name)) {
          const v = a.value.trim();
          if (name === "href" && tag === "a") {
            if (/^(https?:|mailto:)/i.test(v) || v.startsWith("#") || !/^[a-z][a-z0-9+.-]*:/i.test(v)) made.setAttribute("data-href", v);
          } else if (name === "src" && tag === "img") {
            const u = /^data:image\/(png|jpeg|gif|webp|bmp|avif);/i.test(v) ? v : /^[a-z][a-z0-9+.-]*:|^\/\//i.test(v) ? null : opts.resolve(v);
            if (u) made.setAttribute("src", u); else dropped++;
          } else if ((name === "href" || name === "xlink:href") && v.startsWith("#")) made.setAttribute(a.name, v);
          continue;
        }
        try { made.setAttribute(a.name, a.value); } catch { /* an attribute name the DOM refuses */ }
      }
      if (made instanceof HTMLInputElement || made instanceof HTMLButtonElement || made instanceof HTMLSelectElement || made instanceof HTMLTextAreaElement) made.disabled = true;
      copy(e, made, depth + 1);
      to.appendChild(made);
    }
  };
  const bodyEl = el("div", "bp-body");
  const srcBody = parsed.body;
  if (srcBody?.getAttribute("data-bp-style")) bodyEl.style.cssText = inertCss(srcBody.getAttribute("data-bp-style") || "");
  if (srcBody?.getAttribute("class")) bodyEl.className = `bp-body ${srcBody.getAttribute("class")}`;
  if (srcBody) copy(srcBody, bodyEl, 0);
  shadow.append(bodyEl);
  shadow.addEventListener("click", (ev) => {
    const a = (ev.target as Element | null)?.closest?.("a[data-href]");
    if (!a) return;
    ev.preventDefault();
    const href = a.getAttribute("data-href") || "";
    if (href.startsWith("#")) { shadow.getElementById(href.slice(1))?.scrollIntoView({ block: "start" }); return; }
    if (/^https?:/i.test(href)) window.open(href, "_blank", "noopener,noreferrer");
    else if (!/^mailto:/i.test(href)) opts.openLink?.(href);
  });
  const bar = el("div", "bp-fx-imgbar bp-fx-htmlbar");
  const note = `Static preview: scripts never run, nothing outside the project is fetched${dropped ? ` (${dropped} ${dropped === 1 ? "element" : "elements"} left out)` : ""}`;
  bar.append(el("span", "bp-dim", parsed.title ? `${parsed.title} · ${note}` : note));
  wrap.append(bar, page);
  host.append(wrap);
  return { destroy(): void {} };
}
