// Usage over time at the top of the Accounts page: a smooth line for each account in each limit window and each provider's tokens, with a pointer (or a finger, or
// the arrow keys) that reads every line at one moment, and a row for each line that shows or hides it. usage-chart-model.ts says what the hub's answer means.
// The lines are drawn in a box that stretches (strokes keep their width), so a narrower window draws nothing again; only the axis's words are chosen anew.
// Its own lazy chunk (/assets/usage-chart.js), loaded the first time the page opens, so app.js does not grow. The page gives it its words and the providers' marks
// (`make`): importing them here would ship a second copy of the catalogs.
import type * as I18n from "./i18n";
import { isImeEvent } from "./dom";
import type * as Marks from "./provider-mark";
import {
  across, colorOf, curve, headOf, human, momentOf, nearOf, parseUsage, percent, readAt, stepFrom, spanOf, ticksFor,
  type Chart, type Group, type Said, type Series,
} from "./usage-chart-model";

export type Host = Pick<typeof I18n, "t" | "trs"> & Pick<typeof Marks, "makeProviderMarkSvg" | "providerBadge">;
let t: Host["t"], trs: Host["trs"], makeProviderMarkSvg: Host["makeProviderMarkSvg"], providerBadge: Host["providerBadge"];
/** The chart, with the page's words and marks. `ask` and `drawn`: see the class. */
export function make(host: Host, ask: (frame: string) => Promise<unknown>, drawn: () => void): UsageChart { ({ t, trs, makeProviderMarkSvg, providerBadge } = host); return new UsageChart(ask, drawn); }

/** The hub's readings are five minutes apart; the page asks for them again this often while it is up. */
const EVERY_MS = 60_000;
const W = 1000, H = 100;
const NS = "http://www.w3.org/2000/svg";
let made = 0;

function el(cls: string, text = "", tag = "div"): HTMLElement { const e = document.createElement(tag); e.className = cls; if (text) e.textContent = text; return e; }
/** `look`: its own CSS, set through the DOM: the page's policy (style-src) refuses a `style` attribute. */
function svg(tag: string, attrs: Record<string, string | number>, look: Record<string, string> = {}): SVGElement {
  const e = document.createElementNS(NS, tag) as SVGElement; for (const [k, v] of Object.entries(attrs)) e.setAttribute(k, String(v)); for (const [k, v] of Object.entries(look)) e.style.setProperty(k, v); return e;
}
const pc = (f: number): string => `${+(f * 100).toFixed(3)}%`;
const ypc = (g: Group, y: number): string => pc(1 - Math.min(Math.max(y / g.max, 0), 1));

/** A line's stretches, the wash under them, and what is still ahead of it (dashed), in a `W` by `H` box. */
function lineOf(g: Group, s: Series, wash: string): SVGElement[] {
  const out: SVGElement[] = [], color = colorOf(s.slot);
  for (const seg of s.segs) {
    if (seg.pts.length < 2) continue;
    out.push(svg("path", { d: curve(g, seg, W, H, true), fill: `url(#${wash})`, class: "bp-usage-wash" }));
    out.push(svg("path", { d: curve(g, seg, W, H), class: "bp-usage-curve" }, { stroke: color }));
  }
  if (s.proj.length > 1) out.push(svg("path", { d: s.proj.map(([x, y], i) => `${i ? "L" : "M"}${across(g, x) * W} ${(1 - Math.min(y / g.max, 1)) * H}`).join(""), class: "bp-usage-ahead" }, { stroke: color }));
  return out;
}
/** The fade of a line's wash, by height over the whole chart: a low stretch is as faint as the foot of a high one. */
function fade(id: string, slot: number): SVGElement {
  const g = svg("linearGradient", { id, gradientUnits: "userSpaceOnUse", x1: 0, y1: 0, x2: 0, y2: H });
  g.append(svg("stop", { offset: 0 }, { "stop-color": colorOf(slot) }), svg("stop", { offset: 1 }, { "stop-color": colorOf(slot), "stop-opacity": "0" }));
  return g;
}
function box(): SVGElement { return svg("svg", { viewBox: `0 0 ${W} ${H}`, preserveAspectRatio: "none", "aria-hidden": "true" }); }
function dot(cls: string, g: Group, x: number, y: number, slot: number): HTMLElement { const d = el(`bp-usage-dot ${cls}`); d.style.left = pc(across(g, x)); d.style.top = ypc(g, y); d.style.background = colorOf(slot); return d; }

/** A line's name: "Claude", and the account it is of with the window when it is not its group's own. */
function names(g: Group, s: Series): [string, string] {
  const more = s.who ? [s.who] : [];
  if (s.window && !g.tokens && (!s.main || g.series.filter((x) => x.main && x.provider === s.provider && x.who === s.who && x.name === s.name).length > 1)) more.push(trs(s.window));
  return [trs(s.name), more.join(" · ")];
}

/** A group's word. The keys are named here so the page's catalog has them. */
function labelOf(g: Group): string {
  switch (g.label) {
    case "5-hour": return t("gpui.acct.hour5", g.label);
    case "Weekly": return t("gpui.weekly", g.label);
    case "Daily": return t("gpui.usage.daily", g.label);
    case "Monthly": return t("gpui.usage.monthly", g.label);
    case "Billing period": return t("gpui.usage.billing", g.label);
    case "Tokens": return t("gpui.e.tok.tokens.label", g.label);
    default: return trs(g.label);
  }
}

export type { UsageChart };
class UsageChart {
  readonly root = el("bp-usage-chart bp-hidden");
  private chart: Chart | null = null;
  private frame = "";
  private group = "";
  /** lines shown or hidden against what they start as (a model's extra window starts hidden) */
  private flipped = new Set<string>();
  private timer: ReturnType<typeof setTimeout> | null = null;
  private asked = 0;
  private seen: ResizeObserver | null = null;
  private readonly key = `bp-usage-${++made}`;

  /** `ask` reads the hub's charts for a range; `drawn` is told when there are new ones (the rows under the chart draw their own lines from them). */
  constructor(private readonly ask: (frame: string) => Promise<unknown>, private readonly drawn: () => void) { this.root.setAttribute("data-testid", "usage-chart"); }

  async load(): Promise<void> {
    const n = ++this.asked, frame = this.frame || "24h";
    this.root.classList.toggle("waiting", !!this.chart && this.chart.frame !== frame);
    let c = this.chart;
    try { c = parseUsage(await this.ask(frame)); } catch { /* a hub without charts, or one that is away: the last ones stay, and so does the range they are of */ }
    if (n !== this.asked) return; // the person has picked another range since, or left the page
    const same = c === this.chart && this.frame === (c?.frame ?? "");
    this.chart = c; this.frame = c?.frame ?? ""; this.root.classList.remove("waiting");
    if (!same) { this.draw(); this.drawn(); }
    this.again();
  }
  private again(): void {
    if (this.timer) clearTimeout(this.timer);
    this.timer = setTimeout(() => { this.timer = null; if (!this.root.isConnected) return; if (document.hidden) this.again(); else void this.load(); }, this.chart?.filling ? 2000 : EVERY_MS); // a hub that has just started is still reading its history
  }
  /** The page is left: nothing more is asked, and an answer on its way is dropped. `load` starts it again. */
  dispose(): void { this.asked++; if (this.timer) clearTimeout(this.timer); this.timer = null; this.seen?.disconnect(); this.seen = null; }

  /** The hub's words for a window, a pace or a reset, in the page's language. */
  said(text: string): string { return said(text); }

  /** The small line of one window, by the id its account's row makes; null when the hub has no line for it. */
  spark(id: string): HTMLElement | null {
    for (const g of this.chart?.groups ?? []) for (const s of g.series) if (s.ids.includes(id) && s.segs.length) {
      const e = el("bp-usage-spark"), v = box(), wash = `${this.key}-spark-${++made}`;
      v.append(fade(wash, s.slot), ...lineOf(g, s, wash));
      const at = s.segs[s.segs.length - 1].pts.at(-1)!;
      e.append(v, dot("small", g, at.t, at.y, s.slot));
      return e;
    }
    return null;
  }

  private on(s: Series): boolean { return s.main !== this.flipped.has(s.ids[0]); }

  private choices(testid: string, items: [string, string][], lit: string, pick: (id: string) => void): HTMLElement {
    const w = el("bp-chip-group");
    for (const [id, label] of items) {
      const b = el(`bp-chip${id === lit ? " active" : ""}`, label, "button") as HTMLButtonElement;
      b.type = "button"; b.setAttribute("aria-pressed", String(id === lit)); b.setAttribute("data-testid", `${testid}-${id}`); b.addEventListener("click", () => pick(id)); w.append(b);
    }
    return w;
  }

  private draw(): void {
    const r = this.root, c = this.chart;
    const g = c?.groups.find((x) => x.id === this.group) ?? c?.groups[0];
    r.classList.toggle("bp-hidden", !g);
    // the chart is drawn again every minute: the keyboard stays on what it was on
    const held = (document.activeElement && r.contains(document.activeElement) ? document.activeElement.getAttribute("data-testid") : "") ?? "";
    r.textContent = ""; this.seen?.disconnect();
    if (!c || !g) return;
    const head = el("bp-usage-head");
    head.append(
      this.choices("usage-group", c.groups.map((x) => [x.id, labelOf(x)]), g.id, (id) => { this.group = id; this.draw(); }),
      this.choices("usage-frame", c.frames.map((f) => [f, trs(f)]), this.frame || c.frame, (id) => { this.frame = id; this.draw(); void this.load(); }),
    );
    const shown = g.series.filter((s) => this.on(s));
    const plot = el("bp-usage-plot"), v = box();
    plot.tabIndex = 0; plot.setAttribute("role", "img"); plot.setAttribute("data-testid", "usage-plot");
    plot.setAttribute("aria-label", `${labelOf(g)}: ${g.series.map((s) => `${names(g, s).filter(Boolean).join(" ")} ${s.text}`).join(", ")}`);
    plot.classList.toggle("one", shown.length === 1); plot.classList.toggle("lots", shown.length > 3); plot.classList.toggle("wide", g.tokens);
    const ahead = el("bp-usage-future"); ahead.style.left = pc(across(g, c.now)); plot.append(ahead);
    for (const [y, words] of g.yticks) {
      const grid = el(`bp-usage-grid${y === 0 ? " foot" : ""}`); grid.style.top = ypc(g, y); plot.append(grid);
      const label = el("bp-usage-y", words); label.style.top = ypc(g, y); plot.append(label);
    }
    shown.forEach((s) => {
      const layer = svg("g", { "data-line": s.ids[0], class: s.main ? "" : "extra" }), wash = `${this.key}-${made++}`;
      // a reset is a dashed line in the account's colour while they are few, a mark on the time axis when they would hatch the chart
      const many = s.resetsAt.length > 8 || shown.length > 2;
      for (const at of [...s.resetsAt, ...(s.reset > 0 && s.reset <= g.to ? [s.reset] : [])]) { const x = across(g, at) * W; layer.append(svg("path", { d: `M${x} ${many ? H - 3 : 0}V${H}`, class: many ? "bp-usage-mark" : "bp-usage-reset" }, { stroke: colorOf(s.slot) })); }
      layer.append(fade(wash, s.slot), ...lineOf(g, s, wash)); v.append(layer);
    });
    plot.append(v);
    for (const s of shown) {
      for (const seg of s.segs) if (seg.pts.length === 1) { const d = dot("lone", g, seg.pts[0].t, seg.pts[0].y, s.slot); d.dataset.line = s.ids[0]; plot.append(d); }
      const end = s.segs.at(-1)?.pts.at(-1); if (end) { const d = dot("", g, end.t, end.y, s.slot); d.dataset.line = s.ids[0]; plot.append(d); }
    }
    const cross = el("bp-usage-cross bp-hidden"), tip = el("bp-usage-tip bp-hidden"); tip.setAttribute("role", "status"); plot.append(cross, tip);
    const xs = el("bp-usage-xs");
    const words = (): void => {
      xs.textContent = ""; const w = plot.clientWidth;
      for (const [at, label] of ticksFor(g, c.now, w)) { const e = el("bp-usage-x", label); e.style.left = pc(across(g, at)); xs.append(e); }
      const e = el("bp-usage-x now", t("gpui.acct.now", "now")); e.style.left = pc(across(g, c.now)); xs.append(e);
    };
    xs.classList.toggle("wide", g.tokens);
    const rows = el("bp-usage-rows"), byLine = new Map<string, HTMLElement>(); for (const s of g.series) { const row = this.rowOf(g, s, plot); byLine.set(s.ids[0], row); rows.append(row); }
    this.follow(plot, cross, tip, c, g, shown, byLine);
    r.append(head, plot, xs, rows); if (c.hint) r.append(el("bp-usage-hint", t("gpui.usage.first", c.hint)));
    words(); this.seen = new ResizeObserver(words); this.seen.observe(plot);
    if (held) (r.querySelector(`[data-testid="${CSS.escape(held)}"]`) as HTMLElement | null)?.focus({ preventScroll: true });
  }

  /** The row of a line: its key and name, its pace and reset, its reading; a press shows or hides it, a pointer on it makes its line stand out. */
  private rowOf(g: Group, s: Series, plot: HTMLElement): HTMLElement {
    const on = this.on(s), b = el(`bp-usage-row${on ? "" : " off"}`, "", "button") as HTMLButtonElement;
    b.type = "button"; b.setAttribute("aria-pressed", String(on)); b.setAttribute("data-testid", `usage-line-${s.ids[0]}`);
    const key = el(`bp-usage-key${s.main ? "" : " extra"}`); if (on) key.style.background = colorOf(s.slot);
    const [name, more] = names(g, s), who = el("bp-usage-who"), badge = providerBadge(s.provider);
    const mark = badge.mark ? makeProviderMarkSvg(badge.mark) : null; if (mark) { const m = el("bp-usage-logo", "", "span"); m.style.color = badge.color; m.append(mark); who.append(m); }
    who.append(el("bp-usage-name", name, "span")); if (more) who.append(el("bp-usage-more", more, "span"));
    const facts = factsNow(s);
    b.append(key, who, el("bp-usage-facts", facts), el(`bp-usage-value ${s.runsOut || s.tone === "warn" || s.tone === "bad" ? s.tone : ""}`, s.text));
    if (s.note) b.append(el(`bp-usage-note${s.runsOut ? " warn" : ""}`, said(s.note)));
    b.addEventListener("click", () => { if (!this.flipped.delete(s.ids[0])) this.flipped.add(s.ids[0]); this.draw(); });
    const stand = (over: boolean): void => {
      if (!on) return; plot.classList.toggle("focused", over);
      plot.querySelectorAll<HTMLElement | SVGElement>("[data-line]").forEach((x) => { x.classList.toggle("lit", over && x.dataset.line === s.ids[0]); });
    };
    b.addEventListener("pointerenter", (e) => { if (e.pointerType !== "touch") stand(true); }); b.addEventListener("pointerleave", () => stand(false));
    b.addEventListener("focus", () => stand(true)); b.addEventListener("blur", () => stand(false));
    return b;
  }

  /** The pointer over the plot, a finger drawn along it, or the arrow keys on it: the crosshair and its box, moved without drawing the chart again. */
  private follow(plot: HTMLElement, cross: HTMLElement, tip: HTMLElement, c: Chart, g: Group, shown: Series[], rows: Map<string, HTMLElement>): void {
    let at = -1;
    // a chart too small for a box over it: the rows under it say what the moment was, as on a phone (the box is then the moment alone, shell.css)
    const readout = (said: readonly (readonly [Series, Said | null])[], when: number): void => {
      const small = getComputedStyle(plot).getPropertyValue("--read").trim() === "1";
      for (const [s, v] of said) {
        const row = rows.get(s.ids[0]); if (!row) continue; row.classList.toggle("read", small);
        row.querySelector(".bp-usage-facts")!.textContent = small ? (v ? factsOf(g, v, when) : "") || " " : factsNow(s);
        row.querySelector(".bp-usage-value")!.textContent = small ? (v ? valueOf(g, v) : "–") : s.text;
      }
    };
    const hide = (): void => { if (at >= 0) for (const s of shown) { const row = rows.get(s.ids[0]); if (!row) continue; row.classList.remove("read"); row.querySelector(".bp-usage-facts")!.textContent = factsNow(s); row.querySelector(".bp-usage-value")!.textContent = s.text; } at = -1; cross.classList.add("bp-hidden"); tip.classList.add("bp-hidden"); plot.querySelectorAll(".bp-usage-dot.on").forEach((d) => d.remove()); };
    const show = (f: number): void => {
      const when = momentOf(g, g.from + (g.to - g.from) * Math.min(Math.max(f, 0), 1), c.now); at = across(g, when);
      const all = shown.map((s) => [s, readAt(s, when, nearOf(g))] as const), said = all.filter((x): x is readonly [Series, Said] => x[1] !== null);
      readout(all, when);
      plot.querySelectorAll(".bp-usage-dot.on").forEach((d) => d.remove());
      cross.style.left = pc(at); cross.classList.remove("bp-hidden");
      tip.classList.toggle("bp-hidden", said.length === 0);
      for (const [s, v] of said) plot.append(dot("on", g, when, v.y, s.slot));
      tip.textContent = "";
      const head = el("bp-usage-when", headOf(c, g, when, t("gpui.acct.now", "now"))); if (when > c.now) head.append(el("", t("gpui.usage.at.pace", "at this pace"), "span")); tip.append(head);
      for (const [s, v] of said) {
        const row = el("bp-usage-said"), key = el("bp-usage-key"); key.style.background = colorOf(s.slot);
        row.append(key, el("bp-usage-val", valueOf(g, v), "b"), el("bp-usage-more", names(g, s).filter(Boolean).join(" · "), "span"));
        const facts = factsOf(g, v, when); if (facts) row.append(el("bp-usage-facts", facts)); tip.append(row);
      }
      // on the side of the line with room
      const left = at > 0.5; tip.style.left = left ? "" : `calc(${pc(at)} + 12px)`; tip.style.right = left ? `calc(${pc(1 - at)} + 12px)` : "";
      tip.style.maxWidth = `max(120px, calc(${pc(left ? at : 1 - at)} - 14px))`;
    };
    const from = (e: PointerEvent): void => { const b = plot.getBoundingClientRect(); if (b.width > 0) show((e.clientX - b.left) / b.width); };
    plot.addEventListener("pointermove", from); plot.addEventListener("pointerdown", from);
    plot.addEventListener("pointerleave", hide); plot.addEventListener("pointercancel", hide); plot.addEventListener("blur", hide);
    plot.addEventListener("keydown", (e) => {
      if (isImeEvent(e)) return;
      const step = e.key === "ArrowLeft" ? -1 : e.key === "ArrowRight" ? 1 : 0;
      if (e.key === "Escape" && at >= 0) { e.stopPropagation(); hide(); return; }
      if (!step) return; e.preventDefault();
      if (at < 0) { show(across(g, c.now)); return; }
      const was = at; let f = at; do { f = stepFrom(g, shown, f, step); show(f); } while (at === was && f > 0 && f < 1);
    });
  }
}

const factsNow = (s: Series): string => [s.pace, s.resets].filter(Boolean).map(said).join(" · ");
/** A line's value at a moment: "62%", "≈62%" ahead of now, "1.2M". */
const valueOf = (g: Group, v: Said): string => g.tokens ? human(v.y) : `${v.ahead ? "≈" : ""}${percent(v.y)}`;
/** The hub's words for a pace, a reset or a projection in the page's language (the hub writes them in English, their numbers inside). */
function said(text: string): string {
  const m = (re: RegExp): string[] => re.exec(text) ?? [];
  const [, when, span] = m(/^Runs out (.+), (.+) before the reset$/); if (when) return t("gpui.usage.runs.out", text, { when, span });
  const [, pct] = m(/^On pace for (.+)% at the reset$/); if (pct) return t("gpui.usage.pace", text, { pct });
  const [, until] = m(/^Out until (.+)$/); if (until) return t("gpui.usage.out.until", text, { when: until });
  const [, left] = m(/^resets in (.+)$/); if (left) return t("gpui.usage.resets.in", text, { span: left });
  const [, n, per] = m(/^\+(.+)%\/(h|day)$/); if (n) return per === "h" ? t("gpui.usage.per.hour", text, { n }) : t("gpui.usage.per.day", text, { n });
  if (text === "steady") return t("gpui.usage.steady", text);
  const [, used, reset, old] = m(/^(\d+)% used(?: · resets (.+?))?( \(last reading\))?$/);
  if (used) return [t("web.usage.used", "{pct}% used", { pct: used }), reset ? t("gpui.combo.resets", "resets {when}", { when: reset }) : "", old ? t("web.usage.last", "last reading") : ""].filter(Boolean).join(" · ");
  const [, turns] = m(/^(\d+) turns?$/); if (turns) return t("gpui.usage.turns", text, { n: Number(turns) });
  return trs(text);
}
/** What a moment adds to a line's value: how much the hour (or the day) before it added, and how long its window still had. */
function factsOf(g: Group, v: Said, when: number): string {
  if (g.tokens) return v.ahead || v.d < 1 ? "" : t("gpui.usage.turns", "{n, plural, one {# turn} other {# turns}}", { n: Math.round(v.d) });
  const out: string[] = [], minutes = Number(g.id);
  if (!v.ahead && Math.abs(v.d) >= 0.1) { const d = `${v.d > 0 ? "+" : "-"}${percent(Math.abs(v.d))}`; out.push(minutes > 0 && minutes <= 1440 ? t("gpui.usage.hour", "{d} in an hour", { d }) : t("gpui.usage.day", "{d} in a day", { d })); }
  if (v.reset > when) out.push(said(`resets in ${spanOf(v.reset - when)}`));
  return out.join(" · ");
}
