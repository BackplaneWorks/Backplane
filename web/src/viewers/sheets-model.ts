/**
 * Pure hierarchical schematic sheet model shared by the Web viewer's
 * 2D canvas hit-testing, Sheets picker, breadcrumb/parent bar, and inspector card.
 * Mirrors GPUI (`screens/plot.rs`, `screens/sheets.rs`), Android (`DataViewer.kt`), and iOS (`DesignReview.swift`).
 */

export interface SheetRow {
  depth: number;
  cycle: boolean;
  name: string;
  file: string;
  ordinal: number;
  /** Pre-order identifier (`file|ordinal`), unique only within this generation. */
  id: string;
  /** Bounding box of this sheet symbol on its parent sheet, in micrometres `[x0, y0, x1, y1]`. */
  boxUm: [number, number, number, number] | null;
  refs: Set<string>;
}

export interface SheetHit {
  id: string;
  boxUm: [number, number, number, number];
}

export interface SheetTarget {
  idOrPath: string;
  name: string;
}

const SCHEMATIC_NET_LAYERS = new Set([12, 13, 14, 16, 17, 18, 19, 22]);

export function normRoot(root: string): string {
  return root.replace(/\\/g, "/").replace(/\/+$/, "");
}

export function isAbsSheetPath(path: string): boolean {
  const p = path.replace(/\\/g, "/");
  return p.startsWith("/") || (/^[A-Za-z]:\//.test(p));
}

/** Lexically clean a sheet path (normalizing `\` -> `/`, `.` and `..`) without escaping above root prefix. */
export function cleanSheetPath(raw: string): string | null {
  const norm = raw.trim().replace(/\\/g, "/");
  if (!norm || norm.includes("\0")) return null;
  let prefix = "";
  let rest = norm;
  if (norm.startsWith("//")) {
    prefix = "//";
    rest = norm.slice(2);
  } else if (norm.startsWith("/")) {
    prefix = "/";
    rest = norm.slice(1);
  } else if (/^[A-Za-z]:\//.test(norm)) {
    prefix = norm.slice(0, 3);
    rest = norm.slice(3);
  }
  const stack: string[] = [];
  for (const seg of rest.split("/")) {
    if (seg === "" || seg === ".") continue;
    if (seg === "..") {
      if (stack.length === 0) return null;
      stack.pop();
    } else {
      stack.push(seg);
    }
  }
  if (stack.length === 0) return null;
  return prefix + stack.join("/");
}

export function normalizeWatchPath(path: string, root: string): string {
  if (!path) return "";
  const norm = path.replace(/\\/g, "/");
  if (isAbsSheetPath(norm) || !root) return norm;
  return `${normRoot(root)}/${norm.replace(/^\/+/, "")}`;
}

export function resolveProjectSheetPath(rawFile: string, currentFile: string, root = ""): string | null {
  const norm = rawFile.trim().replace(/\\/g, "/");
  if (!norm || norm.includes("\0")) return null;
  let joined: string;
  if (isAbsSheetPath(norm)) {
    joined = norm;
  } else {
    const absCur = normalizeWatchPath(currentFile, root);
    const slash = absCur.lastIndexOf("/");
    const baseDir = slash >= 0 ? absCur.slice(0, slash) : "";
    if (baseDir) {
      joined = `${baseDir}/${norm}`;
    } else if (root) {
      joined = `${normRoot(root)}/${norm.replace(/^\/+/, "")}`;
    } else {
      joined = norm;
    }
  }
  const cleaned = cleanSheetPath(joined);
  if (!cleaned) return null;
  if (root) {
    const r = normRoot(root);
    if (cleaned !== r && !cleaned.startsWith(`${r}/`)) return null;
  }
  return cleaned;
}

export function sheetFileMatches(sheetFile: string, path: string, root = ""): boolean {
  if (!sheetFile || !path) return false;
  const a = cleanSheetPath(sheetFile) ?? sheetFile.replace(/\\/g, "/");
  const bRaw = normalizeWatchPath(path, root);
  const b = cleanSheetPath(bRaw) ?? bRaw;
  return a === b || a === path.replace(/\\/g, "/");
}

function parseBoxUm(raw: string): [number, number, number, number] | null {
  const parts = raw.trim().split(/\s+/).map(Number);
  if (parts.length !== 4 || parts.some((n) => !Number.isFinite(n))) return null;
  const [x0, y0, x1, y1] = parts;
  return [
    Math.min(x0, x1) * 1000,
    Math.min(y0, y1) * 1000,
    Math.max(x0, x1) * 1000,
    Math.max(y0, y1) * 1000,
  ];
}

/** Parse hub `sheets` message (`rows`, `boxes` in mm, `refs`) into pre-order `SheetRow[]`. */
export function parseSheetRows(rowsText: string, boxesText = "", refsText = ""): SheetRow[] {
  const rectMap = new Map<string, string[]>();
  for (const line of boxesText.split("\n")) {
    if (!line) continue;
    const fields = line.split("\t");
    const parent = fields[0];
    if (!parent) continue;
    const vals = fields.slice(1);
    rectMap.set(parent, vals);
    const cleaned = cleanSheetPath(parent);
    if (cleaned && cleaned !== parent) rectMap.set(cleaned, vals);
  }
  const refMap = new Map<string, Set<string>>();
  for (const line of refsText.split("\n")) {
    if (!line) continue;
    const fields = line.split("\t");
    const file = fields[0];
    if (!file) continue;
    const set = new Set(fields.slice(1).filter(Boolean));
    refMap.set(file, set);
    const cleaned = cleanSheetPath(file);
    if (cleaned && cleaned !== file) refMap.set(cleaned, set);
  }
  const result: SheetRow[] = [];
  const stack: Array<{ file: string; next: number }> = [];
  for (const line of rowsText.split("\n")) {
    const f = line.split("\t");
    if (f.length < 4) continue;
    const depth = Number.parseInt(f[0], 10);
    if (!Number.isInteger(depth) || depth < 0 || depth > stack.length) continue;
    stack.length = depth;
    const rawFile = f[3];
    const file = cleanSheetPath(rawFile) ?? rawFile.replace(/\\/g, "/");
    let boxUm: [number, number, number, number] | null = null;
    if (depth > 0) {
      const parent = stack[depth - 1];
      const cells = rectMap.get(parent.file) ?? (cleanSheetPath(parent.file) ? rectMap.get(cleanSheetPath(parent.file)!) : undefined);
      const rawBox = cells?.[parent.next] ?? "";
      boxUm = rawBox ? parseBoxUm(rawBox) : null;
      parent.next += 1;
    }
    const ordinal = result.length;
    result.push({
      depth,
      cycle: f[1] === "1",
      name: f[2],
      file,
      ordinal,
      id: `${file}|${ordinal}`,
      boxUm,
      refs: refMap.get(rawFile) ?? refMap.get(file) ?? new Set(),
    });
    stack.push({ file: rawFile, next: 0 });
  }
  return result;
}

interface RootTree {
  gen: number;
  rows: SheetRow[];
}

/** Per-project-root sheet hierarchy store with generation ordering and reconnect reset. */
export class SheetHierarchyState {
  private byRoot = new Map<string, RootTree>();

  receive(slot: string, projectRoot: string, genStr: string | number, rowsText: string, boxesText = "", refsText = ""): boolean {
    if (slot) return false;
    const nextGen = typeof genStr === "number" ? genStr : Number.parseInt(genStr, 10);
    if (!Number.isFinite(nextGen) || nextGen < 0) return false;
    const key = normRoot(projectRoot);
    const prev = this.byRoot.get(key);
    if (prev && nextGen > 0 && prev.gen > 0 && nextGen < prev.gen) return false;
    const rows = parseSheetRows(rowsText, boxesText, refsText);
    this.byRoot.delete(key);
    this.byRoot.set(key, { gen: nextGen, rows });
    while (this.byRoot.size > 16) {
      const oldest = this.byRoot.keys().next().value;
      if (oldest === undefined) break;
      this.byRoot.delete(oldest);
    }
    return true;
  }

  resetGenerations(): void {
    for (const entry of this.byRoot.values()) entry.gen = 0;
  }

  clear(): void {
    this.byRoot.clear();
  }

  sheetsFor(projectRoot: string, currentPath = "", topSheet = ""): SheetRow[] {
    const key = normRoot(projectRoot);
    const rows = this.byRoot.get(key)?.rows
      ?? (key && this.byRoot.size === 1 ? this.byRoot.get("")?.rows : undefined)
      ?? [];
    if (rows.length === 0) return [];
    if (topSheet && !sheetFileMatches(rows[0].file, topSheet, projectRoot)) {
      if (!currentPath || !rows.some((r) => sheetFileMatches(r.file, currentPath, projectRoot))) {
        return [];
      }
    }
    if (currentPath && !rows.some((r) => sheetFileMatches(r.file, currentPath, projectRoot))) {
      return [];
    }
    return rows;
  }
}

export function activeSheetIndex(
  sheets: SheetRow[],
  path: string,
  instanceId = "",
  root = "",
  nameHint = "",
  names?: readonly string[],
): number {
  if (sheets.length === 0) return -1;
  if (!path) return 0;
  if (instanceId && names) {
    // Sibling names are unique within a parent. Follow the full chain because
    // repeated parents can have identically named children in the same file.
    const trail: string[] = [];
    let count = 0, only = -1, sameNameAtId = -1;
    for (const [i, row] of sheets.entries()) {
      trail.length = row.depth;
      trail.push(row.name);
      if (row.cycle || (row.file !== path && !sheetFileMatches(row.file, path, root))) continue;
      if (trail.length === names.length && names.every((name, j) => name === trail[j])) return i;
      count++;
      only = i;
      if (row.id === instanceId && row.name === nameHint) sameNameAtId = i;
    }
    // Rename. Never fall through to the first of several possibilities.
    return count === 1 ? only : sameNameAtId;
  }
  if (instanceId) {
    const exact = sheets.findIndex((s) => s.id === instanceId && sheetFileMatches(s.file, path, root));
    if (exact >= 0) return exact;
  }
  if (nameHint) {
    const named = sheets.findIndex((s) => !s.cycle && s.name === nameHint && sheetFileMatches(s.file, path, root));
    if (named >= 0) return named;
  }
  const nonCycle = sheets.findIndex((s) => !s.cycle && sheetFileMatches(s.file, path, root));
  if (nonCycle >= 0) return nonCycle;
  const any = sheets.findIndex((s) => sheetFileMatches(s.file, path, root));
  return any >= 0 ? any : 0;
}

export function parentSheetIndex(sheets: SheetRow[], curIdx: number): number {
  if (curIdx <= 0 || curIdx >= sheets.length) return -1;
  const d = sheets[curIdx].depth;
  if (d <= 0) return -1;
  for (let j = curIdx - 1; j >= 0; j--) {
    if (sheets[j].depth < d) return j;
  }
  return -1;
}

export function ancestorIndices(sheets: SheetRow[], curIdx: number): number[] {
  if (curIdx < 0 || curIdx >= sheets.length) return [];
  const trail = [curIdx];
  let i = curIdx;
  while (true) {
    const p = parentSheetIndex(sheets, i);
    if (p < 0) break;
    trail.push(p);
    i = p;
  }
  trail.reverse();
  return trail;
}

export function childSheetsOf(sheets: SheetRow[], curIdx: number): SheetRow[] {
  if (curIdx < 0 || curIdx >= sheets.length) return [];
  const depth = sheets[curIdx].depth;
  const out: SheetRow[] = [];
  for (let i = curIdx + 1; i < sheets.length; i++) {
    const row = sheets[i];
    if (row.depth <= depth) break;
    if (row.depth === depth + 1 && !row.cycle) out.push(row);
  }
  return out;
}

export function isLiveSchematicKey(key: string): boolean {
  return !key.includes("|git\t") && !key.includes("|diff\n");
}

export function sheetHitsFor(sheets: SheetRow[], curIdx: number): SheetHit[] {
  const out: SheetHit[] = [];
  for (const child of childSheetsOf(sheets, curIdx)) {
    if (child.boxUm) out.push({ id: child.id, boxUm: child.boxUm });
  }
  return out;
}

export function pickSheetHit(hits: SheetHit[], xUm: number, yUm: number): string | null {
  if (!Number.isFinite(xUm) || !Number.isFinite(yUm)) return null;
  let bestId: string | null = null;
  let bestArea = Infinity;
  for (const h of hits) {
    const [x0, y0, x1, y1] = h.boxUm;
    if (xUm >= x0 && xUm <= x1 && yUm >= y0 && yUm <= y1) {
      const area = Math.max(0, x1 - x0) * Math.max(0, y1 - y0);
      if (area < bestArea) {
        bestArea = area;
        bestId = h.id;
      }
    }
  }
  return bestId;
}

export function shouldEnterSheetOnClick(isDoubleClick: boolean, pickedLayer: number | null): boolean {
  return isDoubleClick || pickedLayer === null || !SCHEMATIC_NET_LAYERS.has(pickedLayer);
}

/** Resolve an "Open sheet" target from a picked schematic `viewer.info` string (`sheet;name=...;file=...`). */
export function sheetTargetFromInfo(
  info: string,
  sheets: SheetRow[],
  curIdx: number,
  currentFile: string,
  root = "",
): SheetTarget | null {
  const parts = info.split("\0")[0].split(";").map((s) => s.trim()).filter(Boolean);
  const kind = parts.find((p) => !p.includes("=")) ?? "";
  if (kind.toLowerCase() !== "sheet") return null;
  let rawFile = "";
  let name = "";
  for (const p of parts) {
    const eq = p.indexOf("=");
    if (eq <= 0) continue;
    const k = p.slice(0, eq).trim();
    const v = p.slice(eq + 1).trim();
    if (k === "file" && !rawFile) rawFile = v;
    if (k === "name" && !name) name = v;
  }
  if (!rawFile) return null;
  const curPath = (curIdx >= 0 && sheets[curIdx]?.file) ? sheets[curIdx].file : currentFile;
  const resolved = resolveProjectSheetPath(rawFile, curPath, root);
  if (!resolved) return null;
  const children = childSheetsOf(sheets, curIdx);
  const matched = children.find((c) => name && c.name === name && sheetFileMatches(c.file, resolved, root))
    ?? children.find((c) => sheetFileMatches(c.file, resolved, root))
    ?? (children.length === 0
      ? (sheets.find((s) => !s.cycle && name && s.name === name && sheetFileMatches(s.file, resolved, root))
        ?? sheets.find((s) => !s.cycle && sheetFileMatches(s.file, resolved, root)))
      : undefined);
  if (matched) {
    return { idOrPath: matched.id, name: matched.name || name || matched.file.split("/").pop() || matched.file };
  }
  return { idOrPath: resolved, name: name || resolved.split("/").pop() || resolved };
}
