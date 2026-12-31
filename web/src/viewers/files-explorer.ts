import { mediaCopyButton } from "../media-copy";
import { isImeEvent, shortcutKey } from "../dom";
import { editorButton, openEditor, opensProgram } from "../editor";
// The Files page: a side explorer (tree, git badges, fuzzy filter, keys, context menu, drag-out) beside the file it opened, in the
// viewer that suits it: code and text in CodeMirror (lazy /assets/editor.js) with Save, Find/Replace and a git Diff; Markdown rendered;
// CSV/TSV as a sortable virtualized table; pictures with zoom and pan; PDFs and videos in place; boards, schematics and CAD handed to
// their tabs. Every write goes through the hub (data/1 `files.act`: guarded save, trash, duplicate, new file, new folder, rename) and
// Reveal / Open with the default app through `files.reveal` on the machine the files are on. All dynamic text is textContent.

import type { ViewerHostApi } from "../app";
import { t, trs } from "../i18n";
import { assetUrl } from "../asset-url";
import { renderMarkdown } from "../md";
import type { PaneHandle } from "./panes";
import type { CodeEditorHandle, CodeEditorOptions } from "./editor";
import {
  badgeOf, baseName, dragPayload, ext, formatSize, fuzzyFilter, handoffOf, iconOf, joinPath, languageOf, menuFor, nameProblem, parentOf,
  cellValue, isTextKind, loadIfChanged, pageAsset, parseCsv, scopeLabel, sepOf, sortedOrder, viewModes, viewerOf, withHits, type DiffMode, type Loaded, type MenuItem, type ViewerKind,
} from "./files-model";
import { mountMediaPlayer, type MediaPlayerHandle } from "./media-player";
import { mountArchiveView, mountFontView, mountHexView, mountHtmlView, mountJsonView, rangeSource, type RichView } from "./rich-views";

/** `why`: the hub lists it, and says why it cannot be opened. */
interface Entry { dir: boolean; size: number; name: string; why?: string }
interface Doc {
  path: string;
  kind: ViewerKind;
  /** "view" draws the file's own viewer (rendered Markdown, the table); "edit" the text editor. Code is always "edit". */
  mode: "view" | "edit";
  diff: DiffMode;
  head: string | null;
  sha: string;
  saved: string;
  text: string;
  dirty: boolean;
  size: number;
  binary: boolean;
  truncated: boolean;
  loaded: boolean;
  conflict: string | null; // null = no conflict, "" = file absent, otherwise the current disk hash
  line: number;
  /** The bytes instead of the file's own viewer (the head's Hex switch). */
  hex: boolean;
  saving: boolean;
  saveAgain: { overwrite: boolean } | null;
  reloadGen: number;
}
type EditorModule = { mountCodeEditor(host: HTMLElement, o: CodeEditorOptions): CodeEditorHandle };

function el<K extends keyof HTMLElementTagNameMap>(tag: K, cls?: string, text?: string): HTMLElementTagNameMap[K] {
  const n = document.createElement(tag);
  if (cls) n.className = cls;
  if (text !== undefined) n.textContent = text;
  return n;
}
function btn(cls: string, text: string, title?: string, onClick?: (e: MouseEvent) => void): HTMLButtonElement {
  const b = el("button", cls, text);
  b.type = "button";
  if (title) { b.title = title; b.setAttribute("aria-label", title); }
  if (onClick) b.addEventListener("click", onClick);
  return b;
}
/** `a/b/../c` → `a/c`; a path that climbs out of the project gives "". */
function normalizeRel(p: string): string {
  const out: string[] = [];
  for (const part of p.split("/")) {
    if (!part || part === ".") continue;
    if (part === "..") { if (!out.length) return ""; out.pop(); } else out.push(part);
  }
  return out.join("/");
}
const isMac = typeof navigator !== "undefined" && /Mac/i.test(navigator.platform);
const MOD = isMac ? "⌘" : "Ctrl+";
let editorModule: Promise<EditorModule> | null = null;
function loadEditor(): Promise<EditorModule> {
  if (!editorModule) {
    const url = assetUrl("editor.js"); // a runtime string: the chunk is fetched, never bundled into app.js
    editorModule = import(/* @vite-ignore */ url) as Promise<EditorModule>;
    editorModule.catch(() => { editorModule = null; });
  }
  return editorModule;
}

export function mountFilesExplorer(
  stage: HTMLElement,
  api: ViewerHostApi,
  threadId: string,
  onOpenViewer: (kind: string, relPath: string) => void,
  initial?: { path?: string; line?: number },
  onScope?: (label: string) => void,
  editorLoader: () => Promise<EditorModule> = loadEditor,
): PaneHandle {
  let alive = true;
  const far = threadId.includes("~");
  const listings = new Map<string, Entry[]>();
  const expanded = new Set<string>([""]);
  let badges: Record<string, string> = {};
  let rootAbs = "";
  let branch = "";
  let sel = "";
  let filter = "";
  let allPaths: string[] | null = null;
  let listing: Promise<{ files?: string[]; more?: boolean }> | null = null;
  function invalidatePaths(): void { allPaths = null; listing = null; }
  /** The project has more files than `allPaths`: the hub searches those, and `farther` are its matches for the text last typed. */
  let more = false;
  let farther: string[] = [];
  const docs: Doc[] = [];
  let active = -1;
  let editor: CodeEditorHandle | null = null;
  let editorDoc: Doc | null = null;
  /** The byte or media viewer on show (hex, archive, JSON tree, font, player): torn down before the next draw. */
  let rich: RichView | MediaPlayerHandle | null = null;
  let editing: { kind: "rename" | "new-file" | "new-folder"; path: string; dir: string } | null = null;
  let flat: { path: string; dir: boolean; depth: number; size: number; hits?: number[]; why?: string }[] = [];
  let sideW = Math.max(200, Math.min(520, Number(localStorage.getItem("bp.fx.side") || 270)));
  let bodyGen = 0;

  // ---------------------------------------------------------------- frame
  const root = el("div", "bp-pane bp-fx");
  root.setAttribute("data-testid", "pane-files");
  const side = el("aside", "bp-fx-side");
  side.style.width = `${sideW}px`;
  const head = el("div", "bp-fx-head");
  const title = el("span", "bp-fx-title", "Explorer");
  const branchEl = el("span", "bp-fx-branch");
  const tools = el("div", "bp-fx-tools");
  tools.append(
    btn("bp-fx-ib", "+", "New File…", () => startNew("new-file", selDir())),
    btn("bp-fx-ib", "⊞", "New Folder…", () => startNew("new-folder", selDir())),
    btn("bp-fx-ib", "↻", "Refresh", () => void refreshAll(true)),
    btn("bp-fx-ib", "⊟", "Collapse All", () => { expanded.clear(); expanded.add(""); drawTree(); }),
  );
  head.append(title, branchEl, tools);
  const filterWrap = el("div", "bp-fx-filterwrap");
  const filterIn = el("input", "bp-fx-filter");
  filterIn.type = "search";
  filterIn.placeholder = "Filter files…";
  filterIn.spellcheck = false;
  filterIn.setAttribute("data-testid", "files-filter");
  const filterKey = el("kbd", "bp-fx-kbd", "/");
  filterWrap.append(filterIn, filterKey);
  const tree = el("div", "bp-fx-tree");
  tree.tabIndex = 0;
  tree.setAttribute("role", "tree");
  tree.setAttribute("aria-label", "Project files");
  tree.setAttribute("data-testid", "files-list");
  const sideFoot = el("div", "bp-fx-foot");
  side.append(head, filterWrap, tree, sideFoot);

  const grip = el("div", "bp-fx-grip");
  grip.setAttribute("role", "separator");
  grip.title = "Drag to resize";

  const main = el("section", "bp-fx-main");
  main.setAttribute("data-testid", "files-preview");
  const tabs = el("div", "bp-fx-tabs");
  tabs.setAttribute("role", "tablist");
  const vhead = el("div", "bp-fx-vhead");
  const conflictBar = el("div", "bp-fx-conflict");
  conflictBar.hidden = true;
  const body = el("div", "bp-fx-body");
  const status = el("div", "bp-fx-status");
  main.append(tabs, vhead, conflictBar, body, status);

  const menu = el("div", "bp-fx-menu");
  menu.setAttribute("role", "menu");
  menu.hidden = true;
  const toast = el("div", "bp-fx-toast");
  toast.hidden = true;
  const confirmBox = el("div", "bp-fx-confirm");
  confirmBox.hidden = true;

  root.append(side, grip, main, menu, toast, confirmBox);
  stage.replaceChildren(root);

  // ---------------------------------------------------------------- data
  async function rpc<T>(m: import("../methods").Family<"files">, p: Record<string, unknown>): Promise<T> {
    return api.hub.rpc<T>(m, { thread: threadId, ...p });
  }
  async function list(dir: string): Promise<Entry[]> {
    const r = await rpc<{ entries?: Entry[] }>("files.entries", dir ? { path: dir } : {});
    const e = Array.isArray(r?.entries) ? r.entries.slice() : [];
    e.sort((a, b) => (a.dir === b.dir ? a.name.localeCompare(b.name, undefined, { numeric: true }) : a.dir ? -1 : 1));
    return e;
  }
  async function loadDir(dir: string): Promise<boolean> {
    try {
      const e = await list(dir);
      if (!alive) return false;
      const before = JSON.stringify(listings.get(dir) ?? null);
      listings.set(dir, e);
      return before !== JSON.stringify(e);
    } catch (err) {
      if (!alive) return false;
      if (!listings.has(dir)) listings.set(dir, []);
      if (dir === "") note(err instanceof Error ? err.message : String(err), true);
      return false;
    }
  }
  async function loadGit(): Promise<boolean> {
    try {
      const r = await rpc<{ badges?: Record<string, string>; branch?: string; root?: string; scope?: { label?: string; literal?: boolean } }>("files.git", {});
      if (!alive) return false;
      if (r?.scope) onScope?.(scopeLabel(r.scope, trs));
      const before = JSON.stringify(badges);
      badges = r?.badges ?? {};
      branch = r?.branch ?? "";
      if (r?.root) rootAbs = r.root;
      branchEl.textContent = branch ? `⎇ ${branch}` : "";
      branchEl.hidden = !branch;
      return before !== JSON.stringify(badges);
    } catch { return false; }
  }
  async function refreshAll(force: boolean): Promise<void> {
    const dirs = [...expanded].filter((d) => d === "" || listings.has(d));
    const changed = await Promise.all([...dirs.map(loadDir), loadGit()]);
    if (!alive) return;
    if (force) invalidatePaths();
    if (force || changed.some(Boolean)) drawTree();
  }

  // ---------------------------------------------------------------- tree
  function rebuildFlat(): void {
    flat = [];
    if (filter.trim()) {
      const pool = allPaths ? withHits(allPaths, farther) : [...listings.entries()].flatMap(([d, es]) => es.filter((e) => !e.dir).map((e) => joinPath(d, e.name)));
      for (const m of fuzzyFilter(filter, pool, 400)) flat.push({ path: m.path, dir: false, depth: 0, size: -1, hits: m.hits });
      return;
    }
    const walk = (dir: string, depth: number) => {
      for (const e of listings.get(dir) ?? []) {
        const p = joinPath(dir, e.name);
        flat.push({ path: p, dir: e.dir, depth, size: e.size, why: e.why });
        if (e.dir && expanded.has(p)) {
          if (editing && editing.kind !== "rename" && editing.dir === p) flat.push({ path: "\0new", dir: editing.kind === "new-folder", depth: depth + 1, size: 0 });
          walk(p, depth + 1);
        }
      }
    };
    if (editing && editing.kind !== "rename" && editing.dir === "") flat.push({ path: "\0new", dir: editing.kind === "new-folder", depth: 0, size: 0 });
    walk("", 0);
  }
  function selDir(): string {
    const r = flat.find((f) => f.path === sel);
    if (!r) return "";
    return r.dir ? r.path : parentOf(r.path);
  }

  function drawTree(): void {
    rebuildFlat();
    const keepScroll = tree.scrollTop;
    tree.replaceChildren();
    if (!flat.length) {
      tree.append(el("div", "bp-fx-empty", filter.trim() ? `No file matches “${filter.trim()}”` : listings.has("") ? "This folder is empty" : "Loading…"));
    }
    for (const row of flat) tree.append(drawRow(row));
    tree.scrollTop = keepScroll;
    const n = filter.trim() ? `${flat.length} match${flat.length === 1 ? "" : "es"}` : `${[...listings.values()].reduce((a, e) => a + e.length, 0)} items`;
    sideFoot.textContent = far ? `${n} · on a linked machine` : n;
  }

  function drawRow(row: { path: string; dir: boolean; depth: number; size: number; hits?: number[]; why?: string }): HTMLElement {
    if (row.path === "\0new" && editing) return nameInput(row.depth, row.dir, "", (name) => commitNew(name));
    const r = el("div", "bp-fx-row" + (row.dir ? " is-dir" : "") + (row.path === sel ? " is-sel" : "") + (docs[active]?.path === row.path ? " is-open" : ""));
    r.setAttribute("role", "treeitem");
    r.dataset.path = row.path;
    r.style.paddingLeft = `${8 + row.depth * 14}px`;
    if (row.dir) r.setAttribute("aria-expanded", String(expanded.has(row.path)));
    if (editing?.kind === "rename" && editing.path === row.path) return nameInput(row.depth, row.dir, baseName(row.path), (name) => commitRename(name));
    const name = baseName(row.path);
    const ic = iconOf(name, row.dir, expanded.has(row.path));
    const icon = el("span", `bp-fx-ic fx-ic-${ic.tone}`, ic.glyph);
    const label = el("span", "bp-fx-name");
    if (row.hits && row.hits.length) {
      // the match: the file's name bright, its folder dim, the letters typed marked
      const nameAt = row.path.lastIndexOf("/") + 1;
      const hit = new Set(row.hits);
      const part = (from: number, to: number, cls: string) => {
        const span = el("span", cls);
        // letters beside each other in one piece: one of two characters (an emoji, a letter and its mark) is not drawn in halves
        for (let i = from, j; i < to; i = j) {
          for (j = i + 1; j < to && hit.has(j) === hit.has(i); j++);
          const s = row.path.slice(i, j);
          span.append(hit.has(i) ? el("mark", "bp-fx-hit", s) : document.createTextNode(s));
        }
        return span;
      };
      label.append(part(nameAt, row.path.length, "bp-fx-n"));
      if (nameAt > 0) label.append(part(0, nameAt - 1, "bp-fx-dirpart"));
    } else label.textContent = name;
    if (row.why) label.append(el("span", "bp-fx-dirpart", row.why));
    r.title = row.path + (row.why ? ` · ${row.why}` : "") + (row.size > 0 ? ` · ${formatSize(row.size)}` : "");
    r.append(icon, label);
    if (!far && !row.why) r.append(editorButton(() => void openEditor(api.hub, threadId, row.path, 1), true));
    const doc = docs.find((d) => d.path === row.path);
    if (doc?.dirty) r.append(el("span", "bp-fx-dot", "●"));
    const b = badgeOf(badges, row.path);
    if (b) {
      r.classList.add(`git-${b.tone}`);
      if (b.letter) { const s = el("span", `bp-fx-badge git-${b.tone}`, b.letter); s.title = b.title; r.append(s); }
    }
    // drag out: the browser's own drag carries the file (DownloadURL / uri-list) to the desktop, a file manager or another app
    r.draggable = true;
    r.addEventListener("dragstart", (e) => {
      if (!e.dataTransfer) return;
      const p = dragPayload(location.origin, threadId, row.path, row.dir);
      for (const [k, v] of Object.entries(p)) e.dataTransfer.setData(k, v);
      e.dataTransfer.effectAllowed = "copy";
      r.classList.add("is-dragging");
      note(`Drop anywhere outside Backplane to save “${name}${row.dir ? ".zip" : ""}”`);
    });
    r.addEventListener("dragend", () => r.classList.remove("is-dragging"));
    r.addEventListener("click", (e) => { select(row.path); if (row.why) return; if (row.dir) toggle(row.path); else void open(row.path, 0, e.altKey); });
    r.addEventListener("dblclick", (e) => { if (!row.dir && viewerOf(row.path) === "markdown") { e.preventDefault(); void open(row.path, 0, true); } });
    r.addEventListener("contextmenu", (e) => { e.preventDefault(); select(row.path); showMenu(row.path, row.dir, e.clientX, e.clientY); });
    return r;
  }

  function nameInput(depth: number, dir: boolean, value: string, commit: (name: string) => void): HTMLElement {
    const r = el("div", "bp-fx-row is-editing");
    r.style.paddingLeft = `${8 + depth * 14}px`;
    const ic = iconOf(value || (dir ? "folder" : "new.txt"), dir);
    const inp = el("input", "bp-fx-rename");
    inp.value = value;
    inp.spellcheck = false;
    inp.setAttribute("aria-label", dir ? "Folder name" : "File name");
    const msg = el("div", "bp-fx-rename-msg");
    const check = () => { const p = nameProblem(inp.value); inp.classList.toggle("is-bad", !!p && inp.value !== ""); msg.textContent = inp.value ? p : ""; return p; };
    inp.addEventListener("input", check);
    inp.addEventListener("keydown", (e) => {
      e.stopPropagation();
      if (isImeEvent(e)) return;
      if (e.key === "Enter") { if (!check()) commit(inp.value.trim()); }
      else if (e.key === "Escape") { editing = null; drawTree(); tree.focus(); }
    });
    inp.addEventListener("blur", () => setTimeout(() => { if (editing && alive && document.activeElement !== inp) { editing = null; drawTree(); } }, 120));
    r.append(el("span", `bp-fx-ic fx-ic-${ic.tone}`, ic.glyph), inp, msg);
    requestAnimationFrame(() => {
      inp.focus();
      const dot = value.lastIndexOf(".");
      inp.setSelectionRange(0, dot > 0 && !dir ? dot : value.length);
    });
    return r;
  }

  function select(path: string): void {
    sel = path;
    tree.querySelectorAll(".bp-fx-row.is-sel").forEach((n) => n.classList.remove("is-sel"));
    const r = tree.querySelector<HTMLElement>(`.bp-fx-row[data-path="${CSS.escape(path)}"]`);
    r?.classList.add("is-sel");
    r?.scrollIntoView({ block: "nearest" });
  }
  async function toggle(dir: string, open?: boolean): Promise<void> {
    const want = open ?? !expanded.has(dir);
    if (want) { expanded.add(dir); if (!listings.has(dir)) { drawTree(); await loadDir(dir); } }
    else expanded.delete(dir);
    if (alive) drawTree();
  }
  async function reveal(path: string): Promise<void> {
    // every folder on the way open, then the row selected
    const parts = parentOf(path).split("/").filter(Boolean);
    let at = "";
    for (const p of parts) { at = joinPath(at, p); expanded.add(at); if (!listings.has(at)) await loadDir(at); }
    drawTree();
    select(path);
  }

  // ---------------------------------------------------------------- keys
  tree.addEventListener("keydown", (e) => {
    if (editing || isImeEvent(e)) return;
    const i = flat.findIndex((f) => f.path === sel);
    const row = flat[i];
    const go = (j: number) => { const r = flat[Math.max(0, Math.min(flat.length - 1, j))]; if (r) select(r.path); };
    switch (e.key) {
      case "ArrowDown": go(i + 1); break;
      case "ArrowUp": go(i < 0 ? flat.length - 1 : i - 1); break;
      case "Home": go(0); break;
      case "End": go(flat.length - 1); break;
      case "PageDown": go(i + 15); break;
      case "PageUp": go(i - 15); break;
      case "ArrowRight": if (row?.dir) { if (!expanded.has(row.path)) void toggle(row.path, true); else go(i + 1); } break;
      case "ArrowLeft": if (row?.dir && expanded.has(row.path)) void toggle(row.path, false); else if (row) { const p = parentOf(row.path); if (p) select(p); } break;
      case "Enter": if (row) { if (row.dir) void toggle(row.path); else void open(row.path, 0, false); } break;
      case " ": if (row && !row.dir) void open(row.path, 0, false); break;
      case "F2": if (row) startRename(row.path, row.dir); break;
      case "Delete": case "Backspace": if (row && (e.key === "Delete" || e.metaKey)) askTrash(row.path, row.dir); else return; break;
      case "/": filterIn.focus(); break;
      case "ContextMenu": if (row) { const r = tree.querySelector<HTMLElement>(".bp-fx-row.is-sel")?.getBoundingClientRect(); showMenu(row.path, row.dir, (r?.left ?? 0) + 40, r?.bottom ?? 0); } break;
      default:
        if (e.key === "c" && e.altKey && (e.metaKey || e.ctrlKey) && row) { void copy(e.shiftKey ? row.path : absOf(row.path), e.shiftKey ? "Relative path copied" : "Path copied"); break; }
        return;
    }
    e.preventDefault();
  });
  let filterT = 0;
  filterIn.addEventListener("input", () => {
    filter = filterIn.value;
    clearTimeout(filterT);
    filterT = window.setTimeout(async () => {
      if (filter.trim() && allPaths === null && !far) {
        // The first callback uses the latest text when the list arrives. A refresh
        // may have invalidated this request and started another one meanwhile.
        if (listing) return;
        const request = listing = rpc<{ files?: string[]; more?: boolean }>("files.find", {});
        const r = await request.catch(() => null);
        if (!alive || listing !== request) return;
        listing = null;
        if (r) {
          clearTimeout(filterT);
          allPaths = Array.isArray(r.files) ? r.files : [];
          more = r.more === true;
          farther = [];
        }
      }
      if (alive) { drawTree(); if (flat[0]) select(flat[0].path); }
      // the matcher here ignores spaces, the hub's does not
      const typed = filter, q = typed.replace(/\s+/g, "");
      if (!alive || !more || !q || allPaths === null) return;
      try {
        const r = await rpc<{ files?: string[]; q?: string }>("files.find", { q });
        if (!alive || filter !== typed || r?.q !== q || !Array.isArray(r.files)) return;
        farther = r.files;
        const atFirst = !flat[0] || flat[0].path === sel;
        drawTree();
        if (atFirst && flat[0]) select(flat[0].path);
      } catch { /* the files listed here are on show */ }
    }, 60);
  });
  filterIn.addEventListener("keydown", (e) => {
    if (isImeEvent(e)) return;
    if (e.key === "Escape") { filterIn.value = ""; filter = ""; drawTree(); tree.focus(); }
    else if (e.key === "ArrowDown") { e.preventDefault(); tree.focus(); if (flat[0]) select(flat[0].path); }
    else if (e.key === "Enter") { e.preventDefault(); const r = flat.find((f) => f.path === sel) ?? flat[0]; if (r && !r.dir) void open(r.path, 0, false).then(() => { if (r.path && filter) void reveal(r.path); }); }
  });
  tree.addEventListener("contextmenu", (e) => { if (e.target === tree) { e.preventDefault(); showMenu("", true, e.clientX, e.clientY); } });

  // ---------------------------------------------------------------- menu
  function absOf(rel: string): string { return rootAbs ? (rel ? `${rootAbs.replace(/\/$/, "")}/${rel}` : rootAbs) : rel; }
  function showMenu(path: string, dir: boolean, x: number, y: number): void {
    menu.replaceChildren();
    const items = menuFor(path, dir, far);
    const buttons: HTMLButtonElement[] = [];
    for (const it of items) {
      if (it.sep) { menu.append(el("div", "bp-fx-sep")); continue; }
      const b = el("button", "bp-fx-mi" + (it.danger ? " is-danger" : ""));
      b.type = "button";
      b.setAttribute("role", "menuitem");
      b.dataset.id = it.id;
      b.disabled = !!it.disabled;
      if (it.hint) b.title = it.hint;
      b.append(el("span", "bp-fx-ml", it.label), el("span", "bp-fx-mk", it.key ?? (it.disabled && far ? "remote" : "")));
      b.addEventListener("click", () => { hideMenu(); void act(it, path, dir); });
      menu.append(b);
      buttons.push(b);
    }
    menu.hidden = false;
    const box = root.getBoundingClientRect();
    const mw = 248, mh = menu.offsetHeight || 360;
    menu.style.left = `${Math.min(x - box.left, box.width - mw - 6)}px`;
    menu.style.top = `${Math.max(4, Math.min(y - box.top, box.height - mh - 6))}px`;
    buttons.find((b) => !b.disabled)?.focus();
    menu.onkeydown = (e) => {
      if (isImeEvent(e)) return;
      const live = buttons.filter((b) => !b.disabled);
      const k = live.indexOf(document.activeElement as HTMLButtonElement);
      if (e.key === "ArrowDown") { live[(k + 1) % live.length]?.focus(); e.preventDefault(); }
      else if (e.key === "ArrowUp") { live[(k - 1 + live.length) % live.length]?.focus(); e.preventDefault(); }
      else if (e.key === "Escape") { hideMenu(); tree.focus(); }
    };
  }
  function hideMenu(): void { menu.hidden = true; }
  const outside = (e: MouseEvent) => { if (!menu.hidden && !menu.contains(e.target as Node)) hideMenu(); };
  document.addEventListener("mousedown", outside, true);

  async function act(it: MenuItem, path: string, dir: boolean): Promise<void> {
    switch (it.id) {
      case "open": return open(path, 0, false);
      case "edit": return open(path, 0, true);
      case "handoff": { const h = handoffOf(path); if (h) onOpenViewer(h.kind, path); return; }
      case "reveal": case "open-default": {
        try { await rpc("files.reveal", { path, how: it.id === "reveal" ? "reveal" : "open" }); note(it.id === "reveal" ? `Shown in the file manager on the hub's machine` : `Opened “${baseName(path)}” with its default app`); }
        catch (e) { note(e instanceof Error ? e.message : String(e), true); }
        return;
      }
      case "download": return download(path, dir);
      case "copy-path": return copy(absOf(path), "Path copied");
      case "copy-rel": return copy(path || ".", "Relative path copied");
      case "new-file": return startNew("new-file", dir ? path : parentOf(path));
      case "new-folder": return startNew("new-folder", dir ? path : parentOf(path));
      case "rename": return startRename(path, dir);
      case "duplicate": {
        try {
          const r = await rpc<{ path?: string }>("files.act", { op: "duplicate", path });
          if (!alive) return;
          await loadDir(parentOf(path));
          if (!alive) return;
          drawTree(); if (r?.path) select(r.path); note(`Duplicated as “${baseName(r?.path ?? "")}”`);
        } catch (e) { reportActError(path, e); }
        return;
      }
      case "trash": return askTrash(path, dir);
    }
  }
  function download(path: string, dir: boolean): void {
    const a = el("a");
    a.href = `${dir ? "/files/zip" : "/files/get"}?thread=${encodeURIComponent(threadId)}&path=${encodeURIComponent(path)}`;
    a.download = (baseName(path) || "project") + (dir ? ".zip" : "");
    document.body.append(a); a.click(); a.remove();
  }
  async function copy(text: string, what: string): Promise<void> {
    try { await navigator.clipboard.writeText(text); note(`${what}: ${text}`); } catch { note("The clipboard is not available here", true); }
  }
  function startNew(kind: "new-file" | "new-folder", dir: string): void {
    filter = ""; filterIn.value = "";
    editing = { kind, path: "", dir };
    if (dir) expanded.add(dir);
    drawTree();
  }
  function reportActError(path: string, err: unknown): void {
    const msg = err instanceof Error ? err.message : String(err);
    if (alive) { note(msg, true); }
    else { const name = baseName(path) || path; api.onError?.(name ? `${name}: ${msg}` : msg); }
  }
  function startRename(path: string, dir: boolean): void { editing = { kind: "rename", path, dir: parentOf(path) }; void dir; drawTree(); }
  async function commitNew(name: string): Promise<void> {
    if (!editing) return;
    const e = editing; editing = null;
    const path = joinPath(e.dir, name);
    try {
      await rpc("files.act", { op: e.kind === "new-folder" ? "mkdir" : "newfile", path });
      if (!alive) return;
      await loadDir(e.dir); await loadGit();
      if (!alive) return;
      if (e.kind === "new-folder") { expanded.add(path); listings.set(path, []); }
      drawTree(); select(path);
      if (e.kind === "new-file") void open(path, 0, true);
    } catch (err) { reportActError(path, err); if (alive) drawTree(); }
  }
  async function commitRename(name: string): Promise<void> {
    if (!editing) return;
    const from = editing.path; editing = null;
    if (name === baseName(from)) { drawTree(); return; }
    const d = docs.find((x) => x.path === from);
    if (d?.dirty) { note("Save or discard the open edits before renaming", true); drawTree(); return; }
    try {
      const r = await rpc<{ path?: string }>("files.act", { op: "rename", path: from, to: name });
      if (!alive) return;
      const to = r?.path ?? joinPath(parentOf(from), name);
      if (d) { d.path = to; d.kind = viewerOf(to); }
      if (expanded.delete(from)) expanded.add(to);
      await loadDir(parentOf(from)); await loadGit();
      if (!alive) return;
      drawTree(); select(to); drawTabs(); if (d && docs[active] === d) drawDoc();
      note(`Renamed to “${name}”`);
    } catch (err) { reportActError(from, err); if (alive) drawTree(); }
  }
  function askTrash(path: string, dir: boolean): void {
    confirmBox.replaceChildren();
    const msg = el("div", "bp-fx-cmsg");
    msg.append(el("strong", "", `Move “${baseName(path)}” to the Trash?`), el("div", "bp-dim", dir ? "The folder and everything in it can be restored from the Trash." : "It can be restored from the Trash."));
    const yes = btn("bp-v-btn is-danger", "Move to Trash", undefined, async () => {
      confirmBox.hidden = true;
      try {
        await rpc("files.act", { op: "trash", path });
        if (!alive) return;
        const i = docs.findIndex((d) => d.path === path || d.path.startsWith(path + "/"));
        if (i >= 0) closeDoc(i, true);
        await loadDir(parentOf(path)); await loadGit();
        if (!alive) return;
        drawTree(); note(`Moved “${baseName(path)}” to the Trash`);
      } catch (e) { reportActError(path, e); }
      if (alive) tree.focus();
    });
    const no = btn("bp-v-btn", "Cancel", undefined, () => { confirmBox.hidden = true; tree.focus(); });
    const row = el("div", "bp-fx-cacts"); row.append(no, yes);
    confirmBox.append(msg, row);
    confirmBox.hidden = false;
    confirmBox.onkeydown = (e) => { if (!isImeEvent(e) && e.key === "Escape") no.click(); };
    yes.focus();
  }

  let toastT = 0;
  function note(text: string, bad = false): void {
    toast.textContent = text;
    toast.classList.toggle("is-bad", bad);
    toast.hidden = false;
    clearTimeout(toastT);
    toastT = window.setTimeout(() => { toast.hidden = true; }, bad ? 5000 : 2600);
  }

  // ---------------------------------------------------------------- documents
  async function open(path: string, line: number, asText: boolean): Promise<void> {
    let i = docs.findIndex((d) => d.path === path);
    if (i < 0) {
      const kind = viewerOf(path);
      const doc: Doc = { path, kind, mode: asText || kind === "code" ? "edit" : "view", diff: "off", head: null, sha: "", saved: "", text: "", dirty: false, size: 0, binary: false, truncated: false, loaded: false, conflict: null, line, hex: false, saving: false, saveAgain: null, reloadGen: 0 };
      // one preview tab: an unedited one is replaced, as an editor's preview tab is
      const prev = docs.findIndex((d, k) => k === active && !d.dirty && d.mode === "view");
      if (prev >= 0 && docs.length >= 6) { docs.splice(prev, 1, doc); i = prev; } else { docs.push(doc); i = docs.length - 1; }
      if (docs.length > 12) { const k = docs.findIndex((d, j) => j !== i && !d.dirty); if (k >= 0) { docs.splice(k, 1); if (k < i) i--; } }
    } else {
      if (asText) docs[i].mode = "edit";
      if (line) docs[i].line = line;
    }
    keepEditorText();
    active = i;
    drawTabs();
    drawTree();
    await drawDoc();
  }
  function keepEditorText(): void {
    const d = docs[active];
    if (d && editor && editorDoc === d) {
      d.text = editor.text();
      d.dirty = d.text !== d.saved;
    }
  }
  async function loadDoc(d: Doc): Promise<void> {
    const r = await rpc<Loaded>("files.load", { path: d.path });
    d.sha = r.sha; d.saved = r.text; d.text = r.text; d.size = r.size; d.binary = r.binary; d.truncated = r.truncated; d.loaded = true; d.dirty = false; d.conflict = null;
  }
  function closeDoc(i: number, force = false): void {
    const d = docs[i];
    if (!d) return;
    if (i === active) keepEditorText();
    if (d.dirty && !force && !confirm(`Discard unsaved changes to “${baseName(d.path)}”?`)) return;
    docs.splice(i, 1);
    if (active >= docs.length) active = docs.length - 1;
    else if (i < active) active--;
    else if (i === active) active = Math.min(i, docs.length - 1);
    drawTabs(); drawTree(); void drawDoc();
  }

  function drawTabs(): void {
    tabs.replaceChildren();
    tabs.hidden = docs.length === 0;
    docs.forEach((d, i) => {
      const t = el("div", "bp-fx-tab" + (i === active ? " is-active" : "") + (d.mode === "view" && !d.dirty ? " is-preview" : ""));
      t.setAttribute("role", "tab");
      t.setAttribute("aria-selected", String(i === active));
      t.title = d.path;
      const ic = iconOf(baseName(d.path), false);
      t.append(el("span", `bp-fx-ic fx-ic-${ic.tone}`, ic.glyph), el("span", "bp-fx-tname", baseName(d.path)));
      const x = btn("bp-fx-tx" + (d.dirty ? " is-dirty" : ""), d.dirty ? "●" : "×", d.dirty ? "Unsaved changes — close" : "Close", (e) => { e.stopPropagation(); closeDoc(i); });
      t.append(x);
      t.addEventListener("click", () => { if (i === active) return; keepEditorText(); active = i; drawTabs(); drawTree(); void drawDoc(); });
      t.addEventListener("auxclick", (e) => { if (e.button === 1) closeDoc(i); });
      tabs.append(t);
    });
  }

  function seg(options: { id: string; label: string; title: string }[], current: string, pick: (id: string) => void): HTMLElement {
    const s = el("div", "bp-fx-seg");
    s.setAttribute("role", "radiogroup");
    for (const o of options) {
      const b = btn("bp-fx-segb" + (o.id === current ? " is-on" : ""), o.label, o.title, () => pick(o.id));
      b.setAttribute("role", "radio");
      b.setAttribute("aria-checked", String(o.id === current));
      s.append(b);
    }
    return s;
  }

  function drawHead(d: Doc | undefined): void {
    vhead.replaceChildren();
    vhead.hidden = !d;
    if (!d) return;
    const crumbs = el("div", "bp-fx-crumbs");
    const parts = d.path.split("/");
    parts.forEach((p, k) => {
      if (k) crumbs.append(el("span", "bp-fx-csep", "›"));
      const c = btn("bp-fx-crumb" + (k === parts.length - 1 ? " is-file" : ""), p, k === parts.length - 1 ? "Show in the explorer" : `Show ${p}`, () => void reveal(parts.slice(0, k + 1).join("/")));
      crumbs.append(c);
    });
    if (d.dirty) crumbs.append(el("span", "bp-fx-dirty", "Unsaved"));
    const acts = el("div", "bp-fx-acts");
    const textual = d.kind === "code" || d.mode === "edit";
    const modes = viewModes(d.kind, d.path);
    if (modes && !d.hex) {
      acts.append(seg([
        { id: "view", label: modes.view, title: modes.viewTitle },
        { id: "edit", label: "Source", title: "Edit the text" },
      ], d.mode, (m) => { keepEditorText(); d.mode = m as Doc["mode"]; void drawDoc(); }));
    }
    if (!isTextKind(d.kind) && d.mode === "view") {
      const hx = btn("bp-fx-ab" + (d.hex ? " is-on" : ""), "Hex", d.hex ? "Back to the viewer" : "The file's bytes, as hex and ASCII", () => { d.hex = !d.hex; void drawDoc(); });
      hx.setAttribute("aria-pressed", String(d.hex));
      hx.setAttribute("data-testid", "files-hex-toggle");
      acts.append(hx);
    }
    if (textual && !d.binary) {
      acts.append(seg([
        { id: "off", label: "Edit", title: "Edit the file" },
        { id: "inline", label: "Diff", title: "Changes since the last commit, inline" },
        { id: "split", label: "Split", title: "Last commit and now, side by side" },
      ], d.diff, (m) => void setDiff(d, m as DiffMode)));
      acts.append(btn("bp-fx-ab", "Find", `Find and replace (${MOD}F)`, () => editor?.find()));
      const save = btn("bp-fx-ab is-primary", "Save", `Save (${MOD}S)`, () => void saveDoc(d));
      save.disabled = !d.dirty || d.truncated;
      save.setAttribute("data-testid", "files-save");
      acts.append(save);
    }
    const h = handoffOf(d.path);
    if (h) acts.append(btn("bp-fx-ab is-primary", h.label, `Open ${baseName(d.path)} in its tab`, () => onOpenViewer(h.kind, d.path)));
    const more = btn("bp-fx-ab bp-fx-more", "⋯", "More actions", (e) => { const r = (e.currentTarget as HTMLElement).getBoundingClientRect(); showMenu(d.path, false, r.left - 200, r.bottom + 2); });
    acts.append(btn("bp-fx-ab bp-fx-reveal", isMac ? "Reveal" : "Open Folder", far ? "On another machine: use Download" : "Show it in the file manager", () => void act({ id: "reveal", label: "" }, d.path, false)), more);
    (acts.lastChild?.previousSibling as HTMLButtonElement).disabled = far;
    vhead.append(crumbs, acts);
  }

  // the status line's caret place: one element, kept across redraws, the editor writes into it
  const curEl = el("span", "bp-fx-st bp-fx-cur");
  let curText = "";
  function drawStatus(d: Doc | undefined, extra = ""): void {
    status.replaceChildren();
    if (d && editor && curText) { curEl.textContent = curText; status.append(curEl); }
    status.hidden = !d;
    if (!d) return;
    const parts: string[] = [];
    if (extra) parts.push(extra);
    if (d.kind === "code" || d.mode === "edit") parts.push(languageOf(d.path) === "plain" ? "Plain Text" : languageOf(d.path).replace(/^./, (c) => c.toUpperCase()).replace("Sexpr", "S-expression"));
    if (d.size) parts.push(formatSize(d.size));
    if (d.truncated) parts.push("Read-only: too large to edit here");
    const b = badgeOf(badges, d.path);
    if (b && b.letter) parts.push(b.title);
    for (const p of parts) status.append(el("span", "bp-fx-st", p));
    const saved = el("span", "bp-fx-st bp-fx-saved" + (d.dirty ? " is-dirty" : ""), d.dirty ? "● Unsaved changes" : d.loaded ? "Saved" : "");
    status.append(saved);
  }

  async function setDiff(d: Doc, m: DiffMode): Promise<void> {
    if (m !== "off" && d.head === null) {
      try {
        const r = await rpc<{ head?: string | null }>("files.git", { path: d.path });
        d.head = typeof r?.head === "string" ? r.head : "";
        if (r?.head == null) note("Git holds no earlier version of this file: everything shows as added");
      } catch (e) { note(e instanceof Error ? e.message : String(e), true); return; }
    }
    d.diff = m;
    if (docs[active] === d) {
      drawHead(d);
      if (editorDoc === d) editor?.diff(m, d.head);
    }
  }

  async function saveDoc(d: Doc, overwrite = false): Promise<void> {
    if (d.truncated) return;
    if (d.saving) {
      d.saveAgain = { overwrite: overwrite || Boolean(d.saveAgain?.overwrite) };
      return;
    }
    const isShown = () => docs[active] === d && editorDoc === d && editor !== null;
    if (!isShown() && !d.loaded) return;
    d.saving = true;
    let nextOverwrite = overwrite;
    try {
      while (alive) {
        const genAtStart = d.reloadGen;
        const text = isShown() ? editor!.text() : d.text;
        const r = await rpc<{ sha?: string; conflict?: boolean }>("files.act", { op: "save", path: d.path, text, base: nextOverwrite && d.conflict !== null ? d.conflict : d.sha });
        if (!alive || d.reloadGen !== genAtStart) { d.saveAgain = null; return; }
        if (r?.conflict) {
          d.conflict = r.sha ?? "";
          d.saveAgain = null;
          if (docs[active] === d) drawConflict(d);
          return;
        }
        d.sha = r?.sha ?? d.sha;
        d.saved = text;
        d.conflict = null;
        d.size = new TextEncoder().encode(text).length;
        if (isShown()) {
          d.text = editor!.text();
          editor!.saved(text);
        }
        d.dirty = d.text !== d.saved;
        drawTabs();
        drawTreeSoon();
        if (docs[active] === d) {
          conflictBar.hidden = true;
          drawHead(d);
          drawStatus(d);
        }
        note(`Saved ${baseName(d.path)}`);
        void loadGit().then((ch) => { if (ch && alive) drawTree(); });
        const queued = d.saveAgain;
        d.saveAgain = null;
        if (!queued) break;
        nextOverwrite = queued.overwrite;
      }
    } catch (e) {
      d.saveAgain = null;
      note(e instanceof Error ? e.message : String(e), true);
    } finally {
      d.saving = false;
    }
  }
  function drawConflict(d: Doc): void {
    conflictBar.replaceChildren();
    conflictBar.hidden = d.conflict === null;
    if (d.conflict === null) return;
    if (d.conflict === "") {
      conflictBar.append(
        el("span", "bp-fx-cfmsg", t("viewer.file.missing", "The file is no longer in the folder: {name}", { name: d.path })),
        btn("bp-v-btn", t("common.save", "Save"), undefined, () => void saveDoc(d, true)),
      );
      return;
    }
    conflictBar.append(
      el("span", "bp-fx-cfmsg", `“${baseName(d.path)}” changed on disk since you opened it.`),
      btn("bp-v-btn", "Compare", "Your text beside the file on disk", async () => {
        try {
          const r = await rpc<Loaded>("files.load", { path: d.path });
          d.head = r.text; d.diff = "split";
          if (docs[active] === d) { drawHead(d); if (editorDoc === d) editor?.diff("split", r.text); }
        } catch (e) { note(String(e), true); }
      }),
      btn("bp-v-btn", "Reload", "Drop your edits and load the file from disk", async () => {
        d.reloadGen++;
        d.saveAgain = null;
        try { await loadDoc(d); } catch (err) { reportActError(d.path, err); return; }
        if (docs[active] === d && editorDoc === d && editor) { editor.replace(d.text); editor.saved(d.text); }
        if (docs[active] === d) { conflictBar.hidden = true; drawTabs(); drawHead(d); drawStatus(d); }
      }),
      btn("bp-v-btn is-danger", "Overwrite", "Save your text over the file on disk", () => void saveDoc(d, true)),
    );
  }
  let treeSoon = 0;
  function drawTreeSoon(): void { clearTimeout(treeSoon); treeSoon = window.setTimeout(() => { if (alive) drawTree(); }, 50); }

  async function drawDoc(): Promise<void> {
    const gen = ++bodyGen;
    if (editor) { editor.destroy(); editor = null; editorDoc = null; }
    if (rich) { rich.destroy(); rich = null; }
    body.replaceChildren();
    body.className = "bp-fx-body";
    const d = docs[active];
    drawHead(d);
    conflictBar.hidden = true;
    if (!d) {
      drawStatus(undefined);
      const w = el("div", "bp-fx-welcome");
      w.append(el("div", "bp-fx-wt", "Pick a file"), el("div", "bp-dim", `Click a file to open it. Right-click for Reveal, Rename, Duplicate and Trash. Drag a file out of the list to drop it in another app.`));
      const keys = el("div", "bp-fx-keys");
      for (const [k, v] of [["/", "Filter files"], ["↑ ↓ ← →", "Move, open folders"], ["Enter", "Open"], ["F2", "Rename"], ["Del", "Move to Trash"], [`${MOD}S`, "Save"], [`${MOD}F`, "Find and replace"]]) keys.append(el("kbd", "bp-fx-kbd", k), el("span", "", v));
      w.append(keys);
      body.append(w);
      api.onPageChange?.("files", "Files", "", "");
      return;
    }
    api.onPageChange?.("files", baseName(d.path), baseName(d.path), d.path);
    const url = (inline: boolean) => `/files/get?thread=${encodeURIComponent(threadId)}&path=${encodeURIComponent(d.path)}${inline ? "&inline=1" : ""}`;
    const bytes = () => rangeSource(`/files/get?thread=${encodeURIComponent(threadId)}&path=${encodeURIComponent(d.path)}&raw=1`, d.size);
    const hooks = { status: (t: string) => { if (docs[active] === d && gen === bodyGen) drawStatus(d, t); }, note };
    if (d.hex && d.mode === "view" && !isTextKind(d.kind)) {
      drawStatus(d);
      rich = mountHexView(body, bytes(), hooks);
      return;
    }
    const textual = isTextKind(d.kind) || d.mode === "edit";
    const wantsEditor = d.mode === "edit" || d.kind === "code";
    let editorP: Promise<EditorModule> | null = null;
    if (textual && !d.loaded) {
      body.append(el("div", "bp-fx-empty", "Loading…"));
      if (wantsEditor) {
        editorP = editorLoader();
        editorP.catch(() => { /* handled below if this file still needs the editor */ });
      }
      try { await loadDoc(d); } catch (e) { if (gen === bodyGen) { body.replaceChildren(el("div", "bp-fx-empty is-bad", e instanceof Error ? e.message : String(e))); } return; }
      if (gen !== bodyGen) return;
      body.replaceChildren();
      drawHead(d);
    }
    if (textual && d.binary) {
      // no text to show or edit: its bytes, as any binary's
      drawStatus(d);
      rich = mountHexView(body, bytes(), hooks);
      return;
    }
    if (wantsEditor) {
      body.classList.add("is-editor");
      const host = el("div", "bp-fx-cm");
      body.append(host);
      let mod: EditorModule;
      try { mod = await (editorP ?? editorLoader()); } catch { if (gen === bodyGen) host.replaceChildren(el("div", "bp-fx-empty is-bad", "The editor could not load")); return; }
      if (gen !== bodyGen) return;
      editorDoc = d;
      editor = mod.mountCodeEditor(host, {
        path: d.path, text: d.text, readOnly: d.truncated,
        onDirty: (dirty) => { d.dirty = dirty; drawTabs(); if (docs[active] === d) { drawHead(d); drawStatus(d); } drawTreeSoon(); },
        onSave: () => void saveDoc(d),
        onCursor: (l, c, s) => { curText = `Ln ${l}, Col ${c}${s ? ` (${s} selected)` : ""}`; curEl.textContent = curText; if (!curEl.isConnected) status.prepend(curEl); },
      });
      editor.saved(d.saved);
      if (d.diff !== "off") editor.diff(d.diff, d.head);
      if (d.line) { editor.goto(d.line); d.line = 0; }
      curText = "Ln 1, Col 1";
      drawStatus(d);
      if (d.conflict !== null) drawConflict(d);
      return;
    }
    drawStatus(d);
    switch (d.kind) {
      case "markdown": {
        const w = el("div", "bp-fx-md");
        const art = el("article", "bp-fx-mdart");
        art.append(renderMarkdown(d.text, { onOpenLink: api.openLink, document: { thread: threadId, path: d.path } }));
        w.append(art);
        body.append(w);
        return;
      }
      case "csv": return drawCsv(d);
      case "json": rich = mountJsonView(body, d.text, d.path, hooks); return;
      case "html": {
        // from its text, sanitised (rich-views.ts): the hub never serves a page as a page
        if (!d.loaded) {
          try { await loadDoc(d); } catch (e) { if (gen === bodyGen) body.replaceChildren(el("div", "bp-fx-empty is-bad", e instanceof Error ? e.message : String(e))); return; }
          if (gen !== bodyGen) return;
        }
        rich = mountHtmlView(body, d.text, {
          resolve: (src) => `/files/get?thread=${encodeURIComponent(threadId)}&path=${encodeURIComponent(normalizeRel(pageAsset(d.path, src)))}&inline=1`,
          openLink: api.openLink ? (href) => api.openLink?.(href) : undefined,
        });
        drawStatus(d, d.truncated ? "Showing the first part" : "");
        return;
      }
      case "archive": rich = mountArchiveView(body, bytes(), d.path, hooks); return;
      case "font": rich = mountFontView(body, bytes(), hooks); return;
      case "binary": rich = mountHexView(body, bytes(), hooks); return;
      case "audio": {
        const w = el("div", "bp-fx-audio");
        const p = mountMediaPlayer({
          kind: "audio", src: url(true), title: baseName(d.path), downloadUrl: url(false),
          onMeta: (m) => hooks.status(`${Math.floor(m.duration / 60)}:${String(Math.floor(m.duration % 60)).padStart(2, "0")}`),
          onError: () => { if (gen === bodyGen) w.replaceChildren(card(d, "This sound does not play in the browser", "Download it, or open it with the default app.", url(false))); },
        });
        rich = p;
        w.append(p.el);
        body.append(w);
        return;
      }
      case "image": {
        if (ext(d.path) !== "svg") return drawImage(d, url(true));
        // a drawing is shown from its text, as an inert picture (an <img> runs no script and fetches nothing): the hub never serves SVG as itself
        if (!d.loaded) {
          try { await loadDoc(d); } catch (e) { if (gen === bodyGen) body.replaceChildren(el("div", "bp-fx-empty is-bad", e instanceof Error ? e.message : String(e))); return; }
          if (gen !== bodyGen) return;
        }
        if (d.truncated || d.binary) { body.append(card(d, "This drawing is too large to show here", "Download it, or open it with the default app.", url(false))); return; }
        return drawImage(d, `data:image/svg+xml;charset=utf-8,${encodeURIComponent(d.text)}`);
      }
      case "pdf": {
        const f = el("iframe", "bp-fx-pdf");
        f.title = baseName(d.path);
        f.src = url(true);
        body.append(f);
        return;
      }
      case "video": {
        const w = el("div", "bp-fx-video");
        const p = mountMediaPlayer({
          kind: "video", src: url(true), title: baseName(d.path), downloadUrl: url(false),
          onMeta: (m) => hooks.status(`${m.width}×${m.height} · ${Math.floor(m.duration / 60)}:${String(Math.floor(m.duration % 60)).padStart(2, "0")}`),
          onError: () => { if (gen === bodyGen) w.replaceChildren(card(d, "This video does not play in the browser", "Download it, or open it with the default app.", url(false))); },
        });
        rich = p;
        w.append(p.el);
        body.append(w);
        return;
      }
      default: {
        const h = handoffOf(d.path);
        const kindWord = d.kind === "board" ? "KiCad board" : d.kind === "schematic" ? "KiCad schematic" : d.kind === "mech" ? "3D / CAD model" : "Binary file";
        body.append(card(d, kindWord, h ? `${h.label} to see it in Backplane's viewer.` : "Download it, or open it with the default app.", url(false), h));
      }
    }
  }

  function card(d: Doc, what: string, how: string, dl: string, h?: { kind: string; label: string } | null): HTMLElement {
    const c = el("div", "bp-fx-card");
    const ic = iconOf(baseName(d.path), false);
    c.append(el("div", `bp-fx-bigic fx-ic-${ic.tone}`, ic.glyph), el("div", "bp-fx-ct", baseName(d.path)), el("div", "bp-dim", `${what}${d.size ? ` · ${formatSize(d.size)}` : ""}`), el("div", "bp-fx-ch", how));
    const row = el("div", "bp-fx-cacts");
    if (h) row.append(btn("bp-v-btn is-primary", h.label, undefined, () => onOpenViewer(h.kind, d.path)));
    if (d.kind === "board" || d.kind === "schematic" || (d.kind === "mech" && d.path.endsWith(".sc"))) row.append(btn("bp-v-btn", "Edit as Text", undefined, () => void open(d.path, 0, true)));
    const a = el("a", "bp-v-btn", "Download"); a.href = dl; a.download = baseName(d.path); row.append(a, mediaCopyButton("bp-v-btn", () => dl, a.download));
    if (!far) row.append(btn("bp-v-btn", "Open with Default App", undefined, () => void act({ id: "open-default", label: "" }, d.path, false)));
    c.append(row);
    return c;
  }

  // ------------------------------------------------------------ CSV / TSV
  function drawCsv(d: Doc): void {
    const sep = sepOf(d.path, d.text);
    const { rows, truncated } = parseCsv(d.text, sep);
    const header = rows[0] ?? [];
    const data = rows.slice(1);
    const cols = Math.max(header.length, ...data.slice(0, 500).map((r) => r.length));
    let sortCol = -1, desc = false, q = "";
    let order = sortedOrder(data, -1, false);
    const wrap = el("div", "bp-fx-csv");
    const bar = el("div", "bp-fx-csvbar");
    const find = el("input", "bp-fx-filter bp-fx-csvfind");
    find.type = "search"; find.placeholder = "Filter rows…";
    const count = el("span", "bp-fx-csvcount");
    bar.append(find, count, el("span", "bp-dim", sep === "\t" ? "Tab-separated" : sep === ";" ? "Semicolon-separated" : "Comma-separated"));
    if (truncated) bar.append(el("span", "bp-fx-warn", "Showing the first 200,000 rows"));
    const scroller = el("div", "bp-fx-csvscroll");
    const table = el("div", "bp-fx-grid");
    // column widths from the first rows' text (monospace-ish estimate), clamped
    const widths = Array.from({ length: cols }, (_, c) => Math.max(56, Math.min(340, 14 + 7.4 * Math.max((header[c] ?? "").length + 2, ...data.slice(0, 200).map((r) => (r[c] ?? "").length)))));
    const tmpl = `52px ${widths.map((w) => `${Math.round(w)}px`).join(" ")}`;
    const hdr = el("div", "bp-fx-grow bp-fx-ghead");
    hdr.style.gridTemplateColumns = tmpl;
    const ROW = 26;
    const spacer = el("div", "bp-fx-gspace");
    const rowsEl = el("div", "bp-fx-grows");
    table.append(hdr, spacer);
    spacer.append(rowsEl);
    scroller.append(table);
    wrap.append(bar, scroller);
    body.append(wrap);
    function drawHeader(): void {
      hdr.replaceChildren(el("div", "bp-fx-gc bp-fx-gn", "#"));
      for (let c = 0; c < cols; c++) {
        const h = el("div", "bp-fx-gc bp-fx-gh" + (c === sortCol ? " is-sorted" : ""));
        h.append(el("span", "", header[c] || `Column ${c + 1}`), el("span", "bp-fx-sort", c === sortCol ? (desc ? "▼" : "▲") : "↕"));
        h.title = "Sort";
        h.addEventListener("click", () => { if (sortCol === c) { if (desc) { sortCol = -1; desc = false; } else desc = true; } else { sortCol = c; desc = false; } apply(); });
        hdr.append(h);
      }
    }
    function apply(): void {
      order = sortedOrder(data, sortCol, desc);
      if (q) { const l = q.toLowerCase(); order = order.filter((i) => data[i].some((cell) => cell.toLowerCase().includes(l))); }
      count.textContent = `${order.length.toLocaleString()} of ${data.length.toLocaleString()} rows · ${cols} columns`;
      spacer.style.height = `${order.length * ROW}px`;
      drawHeader();
      paint(true);
    }
    let lastFirst = -1;
    function paint(force = false): void {
      const first = Math.max(0, Math.floor(scroller.scrollTop / ROW) - 10);
      if (!force && first === lastFirst) return;
      lastFirst = first;
      const n = Math.ceil(scroller.clientHeight / ROW) + 20;
      rowsEl.style.transform = `translateY(${first * ROW}px)`;
      rowsEl.replaceChildren();
      for (let k = first; k < Math.min(order.length, first + n); k++) {
        const r = data[order[k]];
        const line = el("div", "bp-fx-grow" + (k % 2 ? " is-odd" : ""));
        line.style.gridTemplateColumns = tmpl;
        line.append(el("div", "bp-fx-gc bp-fx-gn", String(order[k] + 2)));
        for (let c = 0; c < cols; c++) { const cell = el("div", "bp-fx-gc", r[c] ?? ""); if (cellValue(r[c] ?? "") !== null) cell.classList.add("is-num"); cell.title = r[c] ?? ""; line.append(cell); }
        rowsEl.append(line);
      }
    }
    scroller.addEventListener("scroll", () => paint());
    let ft = 0;
    find.addEventListener("input", () => { clearTimeout(ft); ft = window.setTimeout(() => { q = find.value.trim(); apply(); }, 80); });
    apply();
    requestAnimationFrame(() => paint(true));
    drawStatus(d, `${data.length.toLocaleString()} rows`);
  }

  // ------------------------------------------------------------ image
  function drawImage(d: Doc, src: string): void {
    const wrap = el("div", "bp-fx-img");
    const bar = el("div", "bp-fx-imgbar");
    const stageEl = el("div", "bp-fx-imgstage");
    const img = el("img", "bp-fx-imgel");
    img.alt = baseName(d.path);
    img.draggable = false;
    let z = 1, x = 0, y = 0, fit = 1;
    /** An SVG with a viewBox and no width or height: the browser gives it no natural size, so it gets a nominal one and scales freely. */
    let sizeless = false;
    const zl = el("span", "bp-fx-zoom", "Fit");
    const applyT = () => { img.style.transform = `translate(${x}px, ${y}px) scale(${z})`; zl.textContent = `${Math.round(z * 100)}%`; };
    const doFit = () => {
      const w = img.naturalWidth || img.offsetWidth || 1, h = img.naturalHeight || img.offsetHeight || 1;
      // a drawing with no size of its own fills the pane; pixels never grow past 1:1 on their own
      fit = Math.min((stageEl.clientWidth - 32) / w, (stageEl.clientHeight - 32) / h, sizeless ? Infinity : 1);
      z = fit; x = (stageEl.clientWidth - w * z) / 2; y = (stageEl.clientHeight - h * z) / 2; applyT();
    };
    const zoomAt = (f: number, cx: number, cy: number) => { const nz = Math.max(0.05, Math.min(32, z * f)); x = cx - (cx - x) * (nz / z); y = cy - (cy - y) * (nz / z); z = nz; applyT(); };
    bar.append(
      btn("bp-fx-ab", "−", "Zoom out", () => zoomAt(1 / 1.25, stageEl.clientWidth / 2, stageEl.clientHeight / 2)), zl,
      btn("bp-fx-ab", "+", "Zoom in", () => zoomAt(1.25, stageEl.clientWidth / 2, stageEl.clientHeight / 2)),
      btn("bp-fx-ab", "Fit", "Fit to the pane", doFit),
      btn("bp-fx-ab", "1:1", "Actual pixels", () => { zoomAt(1 / z, stageEl.clientWidth / 2, stageEl.clientHeight / 2); }),
      btn("bp-fx-ab", "◐", "Checkerboard / plain background", () => stageEl.classList.toggle("is-plain")),
    );
    const dims = el("span", "bp-fx-imgdims");
    bar.append(mediaCopyButton("bp-fx-ab", () => img.src, d.path, true), dims);
    const applyBase = applyT;
    // past 3× the pixels are the point: no smoothing
    const applyAll = () => { applyBase(); img.classList.toggle("is-pixel", z >= 3 && !sizeless); };
    img.addEventListener("load", () => {
      sizeless = !img.naturalWidth || !img.naturalHeight;
      if (sizeless) img.style.width = "512px";
      doFit(); applyAll();
      const what = sizeless ? "Vector, no fixed size" : `${img.naturalWidth} × ${img.naturalHeight} px`;
      dims.textContent = d.size ? `${what} · ${formatSize(d.size)}` : what;
      drawStatus(d, what);
    });
    img.addEventListener("error", () => { body.replaceChildren(card(d, "This picture does not show in the browser", "Download it, open it with the default app, or see its bytes with Hex.", `/files/get?thread=${encodeURIComponent(threadId)}&path=${encodeURIComponent(d.path)}`)); });
    // the pane resized: a fitted picture stays fitted, a zoomed one stays where it is
    const ro = new ResizeObserver(() => { if (img.complete && Math.abs(z - fit) < 0.001) doFit(); });
    ro.observe(stageEl);
    stageEl.tabIndex = 0;
    stageEl.addEventListener("keydown", (e) => {
      const cx = stageEl.clientWidth / 2, cy = stageEl.clientHeight / 2;
      if (e.key === "+" || e.key === "=") zoomAt(1.25, cx, cy);
      else if (e.key === "-" || e.key === "_") zoomAt(1 / 1.25, cx, cy);
      else if (e.key === "0" || e.key === "f" || e.key === "F") doFit();
      else if (e.key === "1") zoomAt(1 / z, cx, cy);
      else if (e.key.startsWith("Arrow")) { const s = e.shiftKey ? 200 : 40; x += e.key === "ArrowLeft" ? s : e.key === "ArrowRight" ? -s : 0; y += e.key === "ArrowUp" ? s : e.key === "ArrowDown" ? -s : 0; applyT(); }
      else return;
      e.preventDefault();
      img.classList.toggle("is-pixel", z >= 3 && !sizeless);
    });
    stageEl.addEventListener("wheel", () => img.classList.toggle("is-pixel", z >= 3 && !sizeless), { passive: true });
    rich = { destroy: () => ro.disconnect() };
    stageEl.addEventListener("wheel", (e) => { e.preventDefault(); const r = stageEl.getBoundingClientRect(); zoomAt(Math.exp(-e.deltaY * 0.0015), e.clientX - r.left, e.clientY - r.top); }, { passive: false });
    let drag: { sx: number; sy: number; x: number; y: number } | null = null;
    stageEl.addEventListener("pointerdown", (e) => { drag = { sx: e.clientX, sy: e.clientY, x, y }; stageEl.setPointerCapture(e.pointerId); stageEl.classList.add("is-panning"); });
    stageEl.addEventListener("pointermove", (e) => { if (!drag) return; x = drag.x + e.clientX - drag.sx; y = drag.y + e.clientY - drag.sy; applyT(); });
    stageEl.addEventListener("pointerup", () => { drag = null; stageEl.classList.remove("is-panning"); });
    stageEl.addEventListener("dblclick", (e) => { const r = stageEl.getBoundingClientRect(); if (Math.abs(z - fit) < 0.01) zoomAt(2 / z, e.clientX - r.left, e.clientY - r.top); else doFit(); });
    img.src = src;
    stageEl.append(img);
    wrap.append(bar, stageEl);
    body.append(wrap);
  }

  // ---------------------------------------------------------------- resize, live refresh, keys
  grip.addEventListener("pointerdown", (e) => {
    const sx = e.clientX, sw = sideW;
    grip.setPointerCapture(e.pointerId);
    const move = (m: PointerEvent) => { sideW = Math.max(180, Math.min(560, sw + m.clientX - sx)); side.style.width = `${sideW}px`; };
    const up = () => { grip.removeEventListener("pointermove", move); grip.removeEventListener("pointerup", up); localStorage.setItem("bp.fx.side", String(sideW)); };
    grip.addEventListener("pointermove", move);
    grip.addEventListener("pointerup", up);
  });
  const onKey = (e: KeyboardEvent) => {
    // Leave the privacy toggle available everywhere, including here.
    if ((e.ctrlKey || e.metaKey) && e.shiftKey && e.altKey && e.code === "KeyS") return;
    // Let CodeMirror and the file fields handle the key first. Keep typing and
    // editor chords out of the window shortcuts without cancelling text input.
    if (e.target instanceof Element && e.target.closest(".cm-editor, input, textarea, [contenteditable=true]")) {
      e.stopPropagation();
    }
    if (e.defaultPrevented || isImeEvent(e) || e.shiftKey || e.altKey) return;
    const mod = isMac ? e.metaKey : e.ctrlKey;
    const k = shortcutKey(e);
    if (mod && k === "s") { e.preventDefault(); const d = docs[active]; if (d && editor) void saveDoc(d); }
    if (mod && k === "w" && docs[active]) { e.preventDefault(); closeDoc(active); }
  };
  root.addEventListener("keydown", onKey);
  const beforeUnload = (e: BeforeUnloadEvent) => { if (docs.some((d) => d.dirty) && !opensProgram()) { e.preventDefault(); e.returnValue = ""; } };
  window.addEventListener("beforeunload", beforeUnload);

  // a watch by polling: the expanded folders, git's badges, and the open file (reloaded when unedited, a conflict bar when edited)
  let ticks = 0;
  const live = window.setInterval(async () => {
    if (!alive || document.hidden) return;
    ticks++;
    const dirs = [...expanded].filter((d) => d === "" || listings.has(d));
    const changed = (await Promise.all(dirs.map(loadDir))).some(Boolean);
    const gitChanged = ticks % 2 === 0 ? await loadGit() : false;
    if (!alive) return;
    if ((changed || gitChanged) && !editing && menu.hidden) { if (changed) invalidatePaths(); drawTree(); }
    const d = docs[active];
    if (d && d.loaded && d.conflict === null && !d.saving && (isTextKind(d.kind) || d.mode === "edit")) {
      try {
        const r = await loadIfChanged((p) => rpc("files.load", p), d.path, d.sha);
        if (r && r.sha !== d.sha && docs[active] === d && !d.saving) {
          const hasUnsaved = d.dirty || (editorDoc === d && editor ? editor.dirty() : d.text !== d.saved);
          if (hasUnsaved) { d.conflict = r.sha; drawConflict(d); }
          else { d.sha = r.sha; d.saved = r.text; d.text = r.text; d.size = r.size; if (editorDoc === d && editor) { editor.replace(r.text); editor.saved(r.text); } else void drawDoc(); note(`${baseName(d.path)} changed on disk: reloaded`); }
        }
      } catch { /* gone: the tree shows it */ }
    }
  }, 3000);

  void (async () => {
    await Promise.all([loadDir(""), loadGit()]);
    if (!alive) return;
    drawTree();
    if (initial?.path) { await reveal(initial.path); await open(initial.path, initial.line ?? 0, false); }
    else void drawDoc();
  })();

  return {
    destroy(): void {
      alive = false;
      clearInterval(live);
      if (editor) editor.destroy();
      if (rich) { rich.destroy(); rich = null; }
      document.removeEventListener("mousedown", outside, true);
      root.removeEventListener("keydown", onKey);
      window.removeEventListener("beforeunload", beforeUnload);
    },
  };
}
