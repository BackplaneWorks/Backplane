// The Diff page's model: what the hub sends (`viewer.review`, native/host/src/files/codeview.rs) and the few pure
// functions a client lays it out with. The hub reads the diff, colours the lines, marks the changed words, says what
// is staged and where each comment sits; nothing here reads a diff or compares text.

/** One row: k 0 context, 1 added, 2 removed, 3 a note ("\ No newline at end of file"), 4 a hunk's header. */
export interface DiffRow {
  k: number;
  t: string;
  o: string;
  n: string;
  /** index in its hunk's body (what `viewer.hunk` takes as `lines`) */
  i?: number;
  /** runs of one colour: [class, text]; class 0..6 a kind of word, +8 when the word changed */
  g?: [number, string][];
  /** staged already (since the thread began) */
  s?: boolean;
  /** ids of the comments whose last line this is */
  c?: string[];
  /** a header's hunk id, the actions it offers, and how much of it is staged */
  h?: string;
  a?: string[];
  st?: string;
}
export interface DiffFile {
  name: string;
  from: string;
  status: string;
  add: number;
  del: number;
  binary: boolean;
  big?: boolean;
  acts: string[];
  st?: string;
  lines: DiffRow[];
}
export interface DiffReply { id: string; text: string; by: string; at: number }
export interface DiffComment {
  id: string;
  file: string;
  side: string;
  l0: number;
  l1: number;
  place: string;
  text: string;
  by: string;
  at: number;
  /** held: in the review being written; open: sent to the agent; resolved */
  state: "held" | "open" | "resolved";
  placed: boolean;
  hunk: string;
  snip: string;
  replies: DiffReply[];
}
export interface DiffScope { id: string; label: string; n: number | null }
export interface ReviewPage {
  summary: string;
  scope: string;
  scopes: DiffScope[];
  context: number;
  files: DiffFile[];
  comments: DiffComment[];
  held: number;
  open: number;
  undo: string;
  more?: number;
}

/** A row of the two-column layout: a removed line beside the line that replaced it, or a row across both. */
export interface SplitRow {
  left: DiffRow | null;
  right: DiffRow | null;
  full: DiffRow | null;
  /** the rows' indices in the file's lines (-1 for an empty side) */
  li: number;
  ri: number;
}

/** Two columns from the rows: context on both sides, the i-th of a run of removals beside the i-th of the additions after it. */
export function splitRows(lines: DiffRow[]): SplitRow[] {
  const out: SplitRow[] = [];
  let i = 0;
  while (i < lines.length) {
    const r = lines[i];
    if (r.k === 0) { out.push({ left: r, right: r, full: null, li: i, ri: i }); i++; continue; }
    if (r.k !== 1 && r.k !== 2) { out.push({ left: null, right: null, full: r, li: i, ri: i }); i++; continue; }
    const dels: number[] = [];
    const adds: number[] = [];
    const notes: number[] = [];
    while (i < lines.length && (lines[i].k === 2 || (lines[i].k === 3 && dels.length > 0 && adds.length === 0))) { (lines[i].k === 2 ? dels : notes).push(i); i++; }
    while (i < lines.length && (lines[i].k === 1 || (lines[i].k === 3 && adds.length > 0))) { (lines[i].k === 1 ? adds : notes).push(i); i++; }
    const n = Math.max(dels.length, adds.length);
    for (let j = 0; j < n; j++) {
      const l = j < dels.length ? dels[j] : -1;
      const a = j < adds.length ? adds[j] : -1;
      out.push({ left: l < 0 ? null : lines[l], right: a < 0 ? null : lines[a], full: null, li: l, ri: a });
    }
    for (const x of notes) out.push({ left: null, right: null, full: lines[x], li: x, ri: x });
  }
  return out;
}

/** A stretch of unchanged lines put away: rows `from..to` (inclusive) of the file's lines. */
export interface Fold { from: number; to: number }

/**
 * The unchanged stretches worth putting away: a run of context longer than `2 * keep + min` keeps `keep` lines at each
 * end (at one end only when it touches a hunk's header or the file's end). A row with a comment is never put away.
 */
export function foldContext(lines: DiffRow[], keep = 3, min = 4): Fold[] {
  const out: Fold[] = [];
  let i = 0;
  while (i < lines.length) {
    if (lines[i].k !== 0) { i++; continue; }
    let j = i;
    while (j < lines.length && lines[j].k === 0) j++;
    // [i, j) is a run of context
    const top = i > 0 && lines[i - 1].k === 4 ? 0 : keep;
    const bottom = j >= lines.length || lines[j].k === 4 ? 0 : keep;
    let from = i + top;
    const to = j - 1 - bottom;
    // cut around commented rows: fold only stretches free of them
    for (let x = from; x <= to + 1; x++) {
      const stop = x > to || (lines[x].c?.length ?? 0) > 0;
      if (!stop) continue;
      if (x - from >= min) out.push({ from, to: x - 1 });
      from = x + 1;
    }
    i = j;
  }
  return out;
}

/** The hunk a row belongs to: the index of its header row, -1 before the first. */
export function hunkOf(lines: DiffRow[], row: number): number {
  for (let i = Math.min(row, lines.length - 1); i >= 0; i--) if (lines[i].k === 4) return i;
  return -1;
}

/** The lines a comment written on rows a..b (any order) is about: the new side's, or the old side's when only removed lines were picked. */
export function commentAnchor(lines: DiffRow[], a: number, b: number): { side: "new" | "old"; l0: number; l1: number } | null {
  const [lo, hi] = a <= b ? [a, b] : [b, a];
  const rows = lines.slice(lo, hi + 1).filter((r) => r.k === 0 || r.k === 1 || r.k === 2);
  if (rows.length === 0) return null;
  const side: "new" | "old" = rows.every((r) => r.k === 2) ? "old" : "new";
  const nums = rows.map((r) => Number(side === "old" ? r.o : r.n)).filter((n) => n > 0);
  if (nums.length === 0) return null;
  return { side, l0: Math.min(...nums), l1: Math.max(...nums) };
}

/** Snapshot of the lines a comment composer was opened on, so a diff reload can relocate them or detect that they are gone. */
export interface AnchorSnapshot {
  side: "new" | "old";
  l0: number;
  l1: number;
  lines: string[];
}

function sideLineNo(r: DiffRow, side: "new" | "old"): number {
  if (side === "old") return r.k === 2 ? Number(r.o) || 0 : 0;
  return r.k === 0 || r.k === 1 ? Number(r.n) || 0 : 0;
}

export function snapshotAnchor(rows: DiffRow[], a: number, b: number): AnchorSnapshot | null {
  const at = commentAnchor(rows, a, b);
  if (!at) return null;
  const [lo, hi] = a <= b ? [a, b] : [b, a];
  const texts: string[] = [];
  for (let i = lo; i <= hi && i < rows.length; i++) {
    const n = sideLineNo(rows[i], at.side);
    if (n >= at.l0 && n <= at.l1) texts.push(rows[i].t);
  }
  return texts.length > 0 ? { ...at, lines: texts } : null;
}

/** Relocate a previously snapshotted anchor in a (possibly reloaded) diff by side + line text, preferring the match closest to `l0`. */
export function relocateAnchor(
  rows: DiffRow[],
  snap: AnchorSnapshot,
): { side: "new" | "old"; l0: number; l1: number; a: number; b: number } | null {
  const cand: Array<{ ri: number; ln: number; t: string }> = [];
  for (let ri = 0; ri < rows.length; ri++) {
    const ln = sideLineNo(rows[ri], snap.side);
    if (ln > 0) cand.push({ ri, ln, t: rows[ri].t });
  }
  const len = snap.lines.length;
  if (len === 0 || cand.length < len) return null;

  let best: { side: "new" | "old"; l0: number; l1: number; a: number; b: number; dist: number } | null = null;
  for (let i = 0; i <= cand.length - len; i++) {
    let ok = true;
    for (let j = 0; j < len; j++) {
      if (cand[i + j].t !== snap.lines[j]) { ok = false; break; }
      if (j > 0 && cand[i + j].ln !== cand[i + j - 1].ln + 1) { ok = false; break; }
    }
    if (!ok) continue;
    const l0 = cand[i].ln;
    const l1 = cand[i + len - 1].ln;
    const dist = Math.abs(l0 - snap.l0);
    if (!best || dist < best.dist) {
      best = { side: snap.side, l0, l1, a: cand[i].ri, b: cand[i + len - 1].ri, dist };
    }
  }
  return best ? { side: best.side, l0: best.l0, l1: best.l1, a: best.a, b: best.b } : null;
}

/**
 * What Stage, Unstage or Discard of rows a..b names: the hunk and the indices of the changed lines picked in it.
 * Null when the rows hold no change or reach into another hunk (one patch is one hunk).
 */
export function lineTarget(lines: DiffRow[], a: number, b: number): { hunk: string; acts: string[]; lines: number[] } | null {
  const [lo, hi] = a <= b ? [a, b] : [b, a];
  const h = hunkOf(lines, lo);
  if (h < 0 || hunkOf(lines, hi) !== h) return null;
  const picked = lines.slice(lo, hi + 1).filter((r) => (r.k === 1 || r.k === 2) && typeof r.i === "number").map((r) => r.i as number);
  const head = lines[h];
  if (picked.length === 0 || !head.h || !head.a || head.a.length === 0) return null;
  return { hunk: head.h, acts: head.a, lines: picked };
}

/** The header rows of a page in order, for "next change" and "previous change": [file index, row index]. */
export function hunkStops(files: DiffFile[]): [number, number][] {
  const out: [number, number][] = [];
  files.forEach((f, fi) => f.lines.forEach((r, ri) => { if (r.k === 4) out.push([fi, ri]); }));
  return out;
}

/** "@@ -12,3 +14,4 @@ fn main()" as its range and what follows it. */
export function headerParts(t: string): { range: string; context: string } {
  const m = /^(@@ [^@]* @@) ?(.*)$/.exec(t);
  return m ? { range: m[1], context: m[2] } : { range: t, context: "" };
}

/** One letter for a file's status, and its tone. */
export function statusBadge(status: string): { letter: string; tone: "add" | "del" | "mod" } {
  switch (status) {
    case "added": return { letter: "A", tone: "add" };
    case "deleted": return { letter: "D", tone: "del" };
    case "renamed": return { letter: "R", tone: "mod" };
    case "copied": return { letter: "C", tone: "mod" };
    default: return { letter: "M", tone: "mod" };
  }
}

/** The button's words for an action in a scope: Discard since the thread began is a Revert of those lines. */
export function actLabel(act: string, _scope: string, what: "hunk" | "lines" | "file" = "hunk"): string {
  const noun = what === "lines" ? " lines" : what === "file" ? " file" : "";
  switch (act) {
    case "stage": return `Stage${noun}`;
    case "unstage": return `Unstage${noun}`;
    // one word for the one that loses work, in every scope and on every client (what it goes back to is said when it asks)
    case "discard": return `Discard${noun}`;
    default: return act;
  }
}

/** The comments of a file that sit on none of its rows (their lines left the diff), and those of files not in it. */
export function unplaced(page: ReviewPage, file: string | null): DiffComment[] {
  const names = new Set(page.files.map((f) => f.name));
  return page.comments.filter((c) => !c.placed && (file === null ? !names.has(c.file) : c.file === file));
}

/** Whether two columns fit: under this width a split page is drawn in one column. */
export const SPLIT_MIN_WIDTH = 720;
export function effectiveMode(pref: string, width: number): "split" | "unified" {
  return pref === "split" && width >= SPLIT_MIN_WIDTH ? "split" : "unified";
}
