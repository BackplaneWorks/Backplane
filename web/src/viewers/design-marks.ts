// What a finger does in a design viewer, and the marks it draws: the same rules as the phone apps' (mobile/ios/Backplane/DesignMarks.swift, DesignMarks.kt).
// Pure: no page (test/design-marks.test.ts).

export type Pt = [number, number];
export type Vec3 = [number, number, number];
export type MarkTool = "Pen" | "Arrow" | "Pin" | "Box" | "Polygon" | "Text";
/** What one finger does. Two fingers move and zoom the view in every one of them. */
export type HandMode = "move" | "select" | MarkTool;
export const MORE_TOOLS: readonly MarkTool[] = ["Pen", "Pin", "Polygon"];
export function mainModes(selects: boolean, marks: boolean): HandMode[] {
  return ["move", ...(selects ? ["select" as const] : []), ...(marks ? (["Text", "Box", "Arrow"] as const) : [])];
}

/** One mark in design mm. On a model it has an `anchor` (mm), the place it is about, and its points are mm from there in the plane of the screen. */
export interface DesignMark {
  tool: MarkTool;
  points: Pt[];
  label: string;
  /** A text box's letters, mm high. */
  letter: number;
  anchor?: Vec3;
}
export interface MarkRect { l: number; t: number; r: number; b: number }
/** The camera: px = mm * scale + offset. */
export interface MarkView { w: number; h: number; x: number; y: number; scale: number }

export const toMm = (v: MarkView, p: Pt): Pt => [(p[0] - v.x) / v.scale, (p[1] - v.y) / v.scale];
export const toPx = (v: MarkView, p: Pt): Pt => [p[0] * v.scale + v.x, p[1] * v.scale + v.y];

const far = (p: Pt, q: Pt) => Math.hypot(p[0] - q[0], p[1] - q[1]);
const inside = (r: MarkRect, p: Pt, by = 0) => p[0] >= r.l - by && p[0] <= r.r + by && p[1] >= r.t - by && p[1] <= r.b + by;
function bounds(points: readonly Pt[]): MarkRect {
  const xs = points.map((p) => p[0]), ys = points.map((p) => p[1]);
  return { l: Math.min(...xs), t: Math.min(...ys), r: Math.max(...xs), b: Math.max(...ys) };
}
/** Where the small bar of a mark stands: over it, else under it, else inside the view's end. Never on its handles, nor on the page's own buttons (`top` and `bottom`). */
export const barY = (r: MarkRect, h: number, top: number, bottom: number): number =>
  r.t - h - 22 >= top ? r.t - h - 22 : r.b + 22 + h <= bottom ? r.b + 22 : Math.max(top, bottom - h);
export function rectOf(m: DesignMark, v: MarkView): MarkRect {
  const b = bounds(m.points), p = toPx(v, [b.l, b.t]), q = toPx(v, [b.r, b.b]);
  return { l: p[0], t: p[1], r: q[0], b: q[1] };
}

/** A whole mark: a drag along a diagonal makes a keepout's rectangle. Null for one too small to be meant. */
export function completed(m: DesignMark): DesignMark | null {
  const a = m.points[0], b = m.points[m.points.length - 1];
  if (!a) return null;
  if (m.tool === "Arrow") return a[0] === b[0] && a[1] === b[1] ? null : m;
  if (m.tool === "Box" || m.tool === "Text") return a[0] !== b[0] && a[1] !== b[1] ? m : null;
  if (m.tool !== "Polygon") return m;
  const dx = b[0] - a[0], dy = b[1] - a[1], tolerance = (dx * dx + dy * dy) * 0.04;
  if (m.points.some((p) => Math.abs((p[0] - a[0]) * dy - (p[1] - a[1]) * dx) > tolerance) || (dx === 0 && dy === 0 && m.points.length > 3)) return m;
  return dx === 0 || dy === 0 ? null : { ...m, points: [a, [b[0], a[1]], b, [a[0], b[1]]] };
}
export const markColor = (m: DesignMark) => (m.tool === "Polygon" ? 0xffaa22 : 0xff465a);

/** What a finger took hold of: a mark, or one of its handles. */
export interface MarkGrip { mark: number; handle: number }
export const HANDLE = 26, LINE = 16, SLOP = 8, LETTERS = 17;

export function handles(m: DesignMark, v: MarkView): Pt[] {
  if (m.points.length < 2) return [];
  const a = toPx(v, m.points[0]), b = toPx(v, m.points[1]);
  if (m.tool === "Arrow") return [a, b];
  if (m.tool === "Box") return [a, [b[0], a[1]], b, [a[0], b[1]]];
  return m.tool === "Text" ? [[Math.max(a[0], b[0]), (a[1] + b[1]) / 2]] : [];
}
function fromLine(p: Pt, a: Pt, b: Pt): number {
  const dx = b[0] - a[0], dy = b[1] - a[1], l = dx * dx + dy * dy;
  const t = l === 0 ? 0 : Math.max(0, Math.min(1, ((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / l));
  return Math.hypot(p[0] - a[0] - t * dx, p[1] - a[1] - t * dy);
}
function touches(p: Pt, m: DesignMark, v: MarkView): boolean {
  if (m.tool === "Pin") return far(p, toPx(v, m.points[0])) <= 24;
  if (m.tool === "Box" || m.tool === "Text" || m.tool === "Polygon") return inside(rectOf(m, v), p, LINE);
  const s = m.points.map((q) => toPx(v, q));
  return s.length === 1 ? far(p, s[0]) <= LINE : s.some((q, i) => i > 0 && fromLine(p, s[i - 1], q) <= LINE);
}
type Lens = (m: DesignMark) => MarkView | null;
/** What is under a finger: the mark in hand first (its handles, then itself), then the smallest of the others. A small mark's handles give way in its middle. */
export function gripAt(p: Pt, marks: readonly DesignMark[], selected: number, only: boolean, lens: Lens): MarkGrip | null {
  const m = marks[selected], v = m && lens(m);
  if (m && v) {
    const hs = handles(m, v);
    if (hs.length) {
      let i = 0;
      hs.forEach((h, k) => { if (far(p, h) < far(p, hs[i])) i = k; });
      const r = rectOf(m, v), w = r.r - r.l, h = r.b - r.t;
      const size = m.tool === "Arrow" ? Math.hypot(w, h) : m.tool === "Text" ? w : Math.min(w, h);
      const within = m.tool === "Arrow" ? fromLine(p, hs[0], hs[1]) < LINE / 2 : inside(r, p);
      if (far(p, hs[i]) <= (within ? Math.min(HANDLE, size * 0.33) : HANDLE)) return { mark: selected, handle: i };
    }
    if (touches(p, m, v)) return { mark: selected, handle: -1 };
  }
  if (only) return null;
  let best: MarkGrip | null = null, area = Infinity;
  for (let i = marks.length - 1; i >= 0; i--) {
    const o = marks[i], view = i === selected ? null : lens(o);
    if (!view || !touches(p, o, view)) continue;
    const r = rectOf(o, view), size = (r.r - r.l) * (r.b - r.t);
    if (size < area) { area = size; best = { mark: i, handle: -1 }; }
  }
  return best;
}

export function dragged(m: DesignMark, g: MarkGrip, dx: number, dy: number, v: MarkView): DesignMark {
  const x = dx / v.scale, y = dy / v.scale, h = g.handle;
  if (h < 0) return { ...m, points: m.points.map((p): Pt => [p[0] + x, p[1] + y]) };
  const [a, b] = m.points;
  if (m.tool === "Arrow") return { ...m, points: h === 0 ? [[a[0] + x, a[1] + y], b] : [a, [b[0] + x, b[1] + y]] };
  if (m.tool === "Box") return { ...m, points: [[a[0] + (h === 0 || h === 3 ? x : 0), a[1] + (h < 2 ? y : 0)], [b[0] + (h === 1 || h === 2 ? x : 0), b[1] + (h > 1 ? y : 0)]] };
  return m.tool === "Text" ? { ...m, points: [a, [Math.max(a[0] + 48 / v.scale, b[0] + x), b[1]]] } : m;
}

/** A tap with a tool: a mark of a good size for a thumb, all of it in the view, then changed with its handles. */
export function placed(tool: MarkTool, p: Pt, v: MarkView): DesignMark {
  const mark = (x0: number, y0: number, w0: number, h0: number): DesignMark => {
    const w = Math.min(w0, v.w - 24), h = Math.min(h0, v.h - 24);
    const x = Math.min(Math.max(x0, 12), v.w - 12 - w), y = Math.min(Math.max(y0, 12), v.h - 12 - h);
    return { tool, points: [toMm(v, [x, y]), toMm(v, [x + w, y + h])], label: "", letter: 0 };
  };
  if (tool === "Pin" || tool === "Pen") return { tool, points: [toMm(v, p)], label: "", letter: 0 };
  if (tool === "Text") return { ...mark(p[0] - 20, p[1] - 18, 200, 36), letter: LETTERS / v.scale };
  if (tool === "Arrow") return { tool, points: [toMm(v, [p[0] + (p[0] < v.w / 2 ? 64 : -64), p[1] + (p[1] < v.h / 2 ? 64 : -64)]), toMm(v, p)], label: "", letter: 0 };
  const box = mark(p[0] - 60, p[1] - 40, 120, 80);
  return tool === "Polygon" ? (completed(box) ?? box) : box;
}
/** About another place now: the same picture on the screen, from there. */
export function anchored(m: DesignMark, old: MarkView, to: Vec3, now: MarkView): DesignMark {
  return { ...m, points: m.points.map((p) => toMm(now, toPx(old, p))), letter: (m.letter * old.scale) / now.scale, anchor: to };
}
/** The place a mark is about: an arrow's point, a box's middle. */
export function aboutPt(m: DesignMark, v: MarkView): Pt {
  if (m.tool === "Arrow" || m.tool === "Pin") return toPx(v, m.points[m.points.length - 1]);
  const r = rectOf(m, v);
  return [(r.l + r.r) / 2, (r.t + r.b) / 2];
}

/** The marks of one file, the one in hand (-1: none), and the steps back. */
export class MarkBook {
  static readonly MOST = 99;
  static readonly MOST_POINTS = 8192;
  marks: DesignMark[] = [];
  selected = -1;
  private past: DesignMark[][] = [];
  get canUndo(): boolean { return this.past.length > 0; }
  get used(): number { return this.marks.reduce((n, m) => n + m.points.length, 0); }
  get full(): boolean { return this.marks.length >= MarkBook.MOST || this.used >= MarkBook.MOST_POINTS; }
  private step(marks = this.marks): void { this.past = [...this.past, marks].slice(-100); }
  private with(i: number, m: DesignMark): DesignMark[] { return this.marks.map((old, k) => (k === i ? m : old)); }
  add(m: DesignMark): boolean {
    if (this.marks.length >= MarkBook.MOST || this.used + m.points.length > MarkBook.MOST_POINTS) return false;
    this.step(); this.marks = [...this.marks, m]; this.selected = this.marks.length - 1;
    return true;
  }
  set(i: number, m: DesignMark): void { if (this.marks[i] && this.marks[i] !== m) { this.step(); this.marks = this.with(i, m); } }
  /** While a finger drags: no step yet. */
  drag(i: number, m: DesignMark): void { if (this.marks[i]) this.marks = this.with(i, m); }
  /** All of the typing is one step back. */
  write(i: number, m: DesignMark, first: boolean): void { if (this.marks[i]) { if (first) this.step(); this.marks = this.with(i, m); } }
  remove(i: number): void { if (this.marks[i]) { this.step(); this.marks = this.marks.filter((_, k) => k !== i); this.selected = -1; } }
  /** A text box left without a word is taken away, and placing it was no step. */
  dropEmpty(i: number): void {
    const m = this.marks[i];
    if (!m || m.tool !== "Text" || m.label.trim()) return;
    const last = this.past[this.past.length - 1];
    this.marks = this.marks.filter((_, k) => k !== i); this.selected = -1;
    if (last && last.length === this.marks.length && last.every((o, k) => o === this.marks[k])) this.past = this.past.slice(0, -1);
  }
  clear(): void { if (this.marks.length) { this.step(); this.marks = []; this.selected = -1; } }
  undo(): void { const last = this.past.pop(); if (last) { this.marks = last; this.selected = -1; } }
}

const line = (s: string) => s.replace(/[\r\n\t]/g, " ").replace(/\[/g, "(").replace(/\]/g, ")");
const num = (v: number) => { const s = v.toFixed(2); return s === "-0.00" ? "0.00" : s; };
export function clipBytes(s: string, bytes: number): string {
  const enc = new TextEncoder();
  let n = 0, out = "";
  for (const c of s) { n += enc.encode(c).length; if (n > bytes) break; out += c; }
  return out;
}
/** What viewer.redline takes. An older hub knows no text box: it gets a box with the first words, and all of them in the note. */
export function wireMarks(marks: readonly DesignMark[], note: string, knowsText: boolean): { marks: Record<string, unknown>[]; labels: string[]; note: string } {
  const extra = knowsText ? [] : marks.flatMap((m, i) => (m.tool === "Text" ? [`${i + 1}. ${line(m.label)}`] : []));
  return {
    marks: marks.map((m) => ({
      tool: m.tool === "Text" && !knowsText ? "Box" : m.tool, intent: m.tool === "Polygon" ? "Keepout" : "Issue", color: markColor(m), stroke_px: 2.6, points: m.points,
      ...(m.tool === "Text" && knowsText ? { text_mm: m.letter } : {}),
    })),
    labels: marks.map((m) => (m.tool === "Text" && knowsText ? m.label : clipBytes(m.label, 200))),
    note: [note, ...extra].filter(Boolean).join("\n"),
  };
}
const NAMES: Record<MarkTool, string> = { Pen: "drawing", Arrow: "arrow", Pin: "pin", Box: "box", Polygon: "keepout area", Text: "text" };
/** What goes with a picture of the view, where the hub draws no marks. */
export function markBlock(marks: readonly DesignMark[], view: string, file: string): string {
  return [`[markup: ${view}${file ? " " + line(file) : ""}, in the picture]`, ...marks.map((m, i) => {
    const b = bounds(m.points), p = m.points[m.points.length - 1];
    const at = m.anchor ? `at model ${num(m.anchor[0])}, ${num(-m.anchor[1])}, ${num(m.anchor[2])} mm`
      : m.tool === "Arrow" || m.tool === "Pin" ? `at ${num(p[0])}, ${num(p[1])} mm` : `${num(b.l)},${num(b.t)} → ${num(b.r)},${num(b.b)} mm`;
    return `${i + 1}. ${NAMES[m.tool]} ${at}${m.label ? ": " + line(m.label) : ""}`;
  })].join("\n");
}
/** The lines an agent reads about a box in Select (the phone apps' DesignSelection.block). */
export function boxBlock(head: string, facts: ReadonlyArray<readonly [string, readonly string[] | undefined]>, tail: readonly string[] = []): string {
  const most = 60, has = facts.filter((f) => f[1]?.length);
  return [`[selection: ${line(head)}]`, ...has.map(([n, xs]) => `${n}: ${xs!.slice(0, most).map((x) => line(x).slice(0, 200)).join(", ")}${xs!.length > most ? ` (+${xs!.length - most} more)` : ""}`),
    ...tail, ...(has.length ? [] : ["nothing is in the box"])].join("\n");
}

/** Where a line of sight meets triangles (x y z a corner, three corners each). Null: nowhere. */
export function rayHit(pos: Float32Array, o: Vec3, d: Vec3): number | null {
  let best = Infinity;
  for (let k = 0; k + 8 < pos.length; k += 9) {
    const px = pos[k], py = pos[k + 1], pz = pos[k + 2];
    const ex = pos[k + 3] - px, ey = pos[k + 4] - py, ez = pos[k + 5] - pz, fx = pos[k + 6] - px, fy = pos[k + 7] - py, fz = pos[k + 8] - pz;
    const qx = d[1] * fz - d[2] * fy, qy = d[2] * fx - d[0] * fz, qz = d[0] * fy - d[1] * fx;
    const det = ex * qx + ey * qy + ez * qz;
    if (Math.abs(det) < 1e-12) continue;
    const sx = o[0] - px, sy = o[1] - py, sz = o[2] - pz, u = (sx * qx + sy * qy + sz * qz) / det;
    if (u < 0 || u > 1) continue;
    const rx = sy * ez - sz * ey, ry = sz * ex - sx * ez, rz = sx * ey - sy * ex, w = (d[0] * rx + d[1] * ry + d[2] * rz) / det;
    if (w < 0 || u + w > 1) continue;
    const t = (fx * rx + fy * ry + fz * rz) / det;
    if (t > 0 && t < best) best = t;
  }
  return best < Infinity ? best : null;
}
