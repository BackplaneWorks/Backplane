// Usage over time (data/1 `accounts.usage`, feature `accounts.usage`): what the hub's charts say, and the geometry of a line. The hub decides which lines go
// together, their colour slots, the ticks, the curve's slopes, the resets, the pace and its words (native/host/src/settings/usage_history.rs `view`); the
// desktop draws the same answer (native/gpui/src/screens/usage_chart.rs). Pure: usage-chart.ts draws it.

/** A reading: when (epoch seconds), how much, the curve's slope there (an hour), and how much of it the hour (a day for a long window) before it added. */
export interface Pt { t: number; y: number; m: number; d: number }
export interface Seg { reset: number; pts: Pt[] }
export interface Series {
  ids: string[]; provider: string; name: string; who: string; window: string; slot: number; main: boolean;
  text: string; tone: string; resets: string; pace: string; note: string; runsOut: boolean; reset: number;
  segs: Seg[]; resetsAt: number[]; proj: [number, number][];
}
export interface Group {
  id: string; label: string; tokens: boolean; step: number; max: number; yticks: [number, string][];
  from: number; to: number; xticks: [number, string][]; series: Series[];
}
export interface Chart { now: number; frame: string; frames: string[]; tz: [number, number][]; groups: Group[]; hint: string; filling: boolean }
/** What a line says at a moment. */
export interface Said { y: number; d: number; reset: number; ahead: boolean }

const str = (v: unknown): string => (typeof v === "string" ? v : "");
const num = (v: unknown, d = 0): number => (typeof v === "number" && Number.isFinite(v) ? v : d);
const obj = (v: unknown): Record<string, unknown> => (v && typeof v === "object" && !Array.isArray(v) ? (v as Record<string, unknown>) : {});
const arr = (v: unknown): unknown[] => (Array.isArray(v) ? v : []);
const words = (v: unknown): [number, string][] => arr(v).map((p) => [num(arr(p)[0]), str(arr(p)[1])]);
const nums = (v: unknown): [number, number][] => arr(v).map((p) => [num(arr(p)[0]), num(arr(p)[1])]);

/** The charts of a hub's answer; null from one that has none. */
export function parseUsage(raw: unknown): Chart | null {
  const v = obj(raw);
  if (!Array.isArray(v.groups) || !num(v.now)) return null;
  return {
    now: num(v.now), frame: str(v.frame), frames: arr(v.frames).map(str).filter(Boolean), tz: nums(v.tz), hint: str(v.hint), filling: v.filling === true,
    groups: v.groups.map((x): Group => {
      const g = obj(x), from = num(g.from);
      return {
        id: str(g.id), label: str(g.label), tokens: g.unit === "tokens", step: num(g.step), max: num(g.max) || 100, yticks: words(g.yticks), from, to: Math.max(num(g.to), from + 1), xticks: words(g.xticks),
        series: arr(g.series).map((y): Series => {
          const s = obj(y);
          return {
            ids: arr(s.ids).map(str).filter(Boolean), provider: str(s.provider), name: str(s.name), who: str(s.who), window: str(s.window), slot: num(s.slot, 255), main: s.main === true,
            text: str(s.text), tone: str(s.tone), resets: str(s.resets), pace: str(s.pace), note: str(s.note), runsOut: num(s.out_at) > 0, reset: num(s.reset),
            segs: arr(s.segs).map((z) => { const q = obj(z); return { reset: num(q.reset), pts: arr(q.pts).map((p) => { const a = arr(p); return { t: from + num(a[0]), y: num(a[1]), m: num(a[2]), d: num(a[3]) }; }) }; }).filter((q) => q.pts.length > 0),
            resetsAt: arr(s.resets_at).map((t) => num(t)), proj: nums(s.proj),
          };
        }).filter((s) => s.ids.length > 0),
      };
    }).filter((g) => g.series.length > 0),
  };
}

/** A moment's place across a chart, 0..1 inside it. */
export const across = (g: Group, t: number): number => (t - g.from) / (g.to - g.from);
/** The colour of a line: its slot's token, or the neutral one of an account past the last. */
export const colorOf = (slot: number): string => (slot < 6 ? `var(--series-${slot + 1})` : "var(--dim)");

/** The curve of one stretch in a box `w` by `h`: a cubic Bézier between each two readings, its handles a third of the way along on their slopes. `close` is the
    wash under it, down to the box's foot. */
export function curve(g: Group, seg: Seg, w: number, h: number, close = false): string {
  const at = (t: number, y: number): string => `${+(across(g, t) * w).toFixed(2)} ${+((1 - Math.min(Math.max(y / g.max, 0), 1)) * h).toFixed(2)}`;
  const p = seg.pts;
  let d = `M${at(p[0].t, p[0].y)}`;
  for (let i = 1; i < p.length; i++) {
    const a = p[i - 1], b = p[i], third = (b.t - a.t) / 3;
    d += `C${at(a.t + third, a.y + (a.m * third) / 3600)} ${at(b.t - third, b.y - (b.m * third) / 3600)} ${at(b.t, b.y)}`;
  }
  return close ? `${d}L${at(p[p.length - 1].t, 0)}L${at(p[0].t, 0)}Z` : d;
}

/** How near a line's end or a lone reading a pointer has to be to read it: ten minutes, or the two hundredth of a long chart (a pixel or two). In the middle of a
    gap nothing is read. */
export const nearOf = (g: Group): number => Math.max((g.to - g.from) / 200, 600);

/** The line's value at `t`: the curve's between two readings, the projection's after the last one, null in a gap. A lone reading or a line's end answers from
    `near` seconds away. */
export function readAt(s: Series, t: number, near: number): Said | null {
  const last = s.segs.at(-1)?.pts.at(-1)?.t;
  if (last === undefined || t > last) {
    for (let i = 1; i < s.proj.length; i++) {
      const [a, ya] = s.proj[i - 1], [b, yb] = s.proj[i];
      if (t >= a && t <= b) return { y: ya + (yb - ya) * (b > a ? (t - a) / (b - a) : 1), d: 0, reset: s.reset, ahead: true };
    }
  }
  let best: { said: Said; off: number } | null = null;
  for (const seg of s.segs) {
    const i = seg.pts.findIndex((p) => p.t > t);
    if (i > 0) {
      const a = seg.pts[i - 1], b = seg.pts[i], h = (b.t - a.t) / 3600, u = (t - a.t) / (b.t - a.t), v = 1 - u;
      const y = v * v * v * a.y + 3 * v * v * u * (a.y + (a.m * h) / 3) + 3 * v * u * u * (b.y - (b.m * h) / 3) + u * u * u * b.y;
      return { y, d: u < 0.5 ? a.d : b.d, reset: seg.reset, ahead: false };
    }
    for (const p of [seg.pts[0], seg.pts[seg.pts.length - 1]]) {
      const off = Math.abs(p.t - t);
      if (off <= near && (!best || off < best.off)) best = { off, said: { y: p.y, d: p.d, reset: seg.reset, ahead: false } };
    }
  }
  return best?.said ?? null;
}

/** The moment a pointer at `t` reads: tokens are counts of whole steps, so the nearest step's (or the one still running). */
export function momentOf(g: Group, t: number, now: number): number {
  if (!g.tokens) return t;
  let best = now;
  for (const s of g.series) for (const q of s.segs) for (const p of q.pts) if (Math.abs(p.t - t) < Math.abs(best - t)) best = p.t;
  return best;
}

const zone = (c: Chart, t: number): number => ([...c.tz].reverse().find((z) => t >= z[0]) ?? c.tz[0] ?? [0, 0])[1];
const two = (n: number): string => String(n).padStart(2, "0");
/** "14:35" in the hub's zone, the one its ticks are in. */
export function hourOf(c: Chart, t: number): string { const d = new Date((t + zone(c, t)) * 1000); return `${two(d.getUTCHours())}:${two(d.getUTCMinutes())}`; }
/** "Dec 24 14:35". */
export function clockOf(c: Chart, t: number): string {
  const d = new Date((t + zone(c, t)) * 1000);
  return `${["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"][d.getUTCMonth()]} ${d.getUTCDate()} ${hourOf(c, t)}`;
}
/** The end of a step near `t`: steps are even by the hub's clock, so the one a clock change falls in is an hour longer or shorter than the others. */
const edge = (c: Chart, g: Group, t: number): number => { const l = t + zone(c, t), step = g.step || 1; return t + Math.round(l / step) * step - l; };
/** What a pointer's box is headed: the moment, or for a count of tokens the whole step it is of ("Dec 24 14:00 – 15:00"); `now` the word for the step still running. */
export function headOf(c: Chart, g: Group, t: number, now: string): string {
  if (!g.tokens) return clockOf(c, t);
  if (t < c.now) return `${clockOf(c, edge(c, g, t - g.step / 2))} – ${hourOf(c, edge(c, g, t + g.step / 2))}`;
  const l = c.now + zone(c, c.now);
  return `${clockOf(c, edge(c, g, c.now - (l % (g.step || 1))))} – ${now}`;
}
/** Where an arrow key moves the crosshair from `f` (0..1): a sixtieth of the chart on, or to a stretch in between that is too short to be met otherwise. */
export function stepFrom(g: Group, shown: readonly Series[], f: number, dir: 1 | -1): number {
  const to = f + dir / 60, stops = shown.flatMap((s) => s.segs).map((q) => [across(g, q.pts[0].t), across(g, q.pts[q.pts.length - 1].t)])
    .filter(([a, b]) => b - a < 1 / 60 && (b - f) * dir > 1e-6 && (to - b) * dir > 0).map((x) => x[1] * dir);
  return stops.length ? Math.min(...stops) * dir : to;
}
const r1 = (n: number): number => Math.round(n * 10) / 10;
export const human = (n: number): string => (n >= 1e9 ? `${r1(n / 1e9)}B` : n >= 1e6 ? `${r1(n / 1e6)}M` : n >= 1e3 ? `${r1(n / 1e3)}k` : String(Math.round(n)));
export const percent = (n: number): string => { const r = r1(n); return r % 1 === 0 || r >= 10 ? `${Math.round(r)}%` : `${r.toFixed(1)}%`; };
/** "2d 3h", "4h 5m", "12m" until `at`. */
export function spanOf(sec: number): string { const m = Math.max(Math.ceil(sec / 60), 1); return m >= 1440 ? `${Math.floor(m / 1440)}d ${Math.floor((m % 1440) / 60)}h` : m >= 60 ? `${Math.floor(m / 60)}h ${m % 60}m` : `${m}m`; }
/** Which ticks have room at `width` pixels, counted back from the newest, clear of the word at `now`. */
export function ticksFor(g: Group, now: number, width: number): [number, string][] {
  const n = g.xticks.length; if (!n || width <= 0) return [];
  const wide = Math.max(...g.xticks.map((x) => x[1].length)) * 6.4 + 14, gap = n > 1 ? (across(g, g.xticks[1][0]) - across(g, g.xticks[0][0])) * width : width;
  const every = Math.max(Math.ceil(wide / Math.max(gap, 1)), 1);
  return g.xticks.filter(([t], i) => (n - 1 - i) % every === 0 && Math.abs(across(g, t) - across(g, now)) * width > (wide + 30) / 2 && across(g, t) * width + wide / 2 < width + 16);
}
