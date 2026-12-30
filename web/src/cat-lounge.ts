// The cat lounge: a secret room at the end of Settings, Agents (a faint paw) where every bot is a cat and the pointer pets them, tosses treats,
// fish and catnip, and rolls a ball of yarn. The desktop has it under a bot's Settings (native/gpui/src/screens/catlounge.rs).
// @ts-ignore virtual module injected by web/build.ts
import { CATALOGS } from "virtual:i18n";
import { interpolate } from "./i18n-format";
import sheet from "./cat-lounge.css" with { type: "text" };
import { BED, CRUMB_S, HAPPY, HEART_S, NIP_LIFE, PURR, ROOM_H, ROOM_W, YARN_R, Room, type Cat, type Fx, type GoodieKind, type Tool, type Who } from "./cat-lounge-model";

const HORIZON = 300, TAU = Math.PI * 2;
interface Anim { k: string; from: number; to: number; px: number; py: number; per: number; delay: number; ease: string }
export interface RigPart { name: string; d: string; fill?: number | null; stroke?: number | null; sw?: number; alpha?: number; anims?: Anim[] }
interface Part { name: string; path: Path2D; fill: string; stroke: string; sw: number; alpha: number; anims: Anim[]; eye: number }
interface Rig { parts: Part[]; outline: string }
export interface LoungeDeps { locale: () => string; rig: (look: number, color: string, mood: "idle" | "sleep") => Promise<RigPart[]>; onClose: () => void }

const css = (n: number | null | undefined) => (n == null ? "" : `#${(n & 0xffffff).toString(16).padStart(6, "0")}`);
const readRig = (parts: RigPart[]): Rig => ({
  parts: parts.map((p) => ({ name: p.name, path: new Path2D(p.d), fill: css(p.fill), stroke: css(p.stroke), sw: p.sw ?? 1, alpha: (p.alpha ?? 255) / 255, anims: p.anims ?? [], eye: p.name.startsWith("left eye") ? 24.5 : p.name.startsWith("right eye") ? 39.5 : 0 })),
  outline: css(parts.find((p) => p.name === "head line")?.stroke) || "#17141f",
});
function value(a: Anim, ms: number): number {
  const per = Math.max(1, a.per), u = ((((ms - a.delay) % per) + per) % per) / per, w = (x: number) => (1 - Math.cos(TAU * x)) / 2;
  return a.from + (a.to - a.from) * (a.ease === "blink" ? (u < 0.94 ? 0 : w((u - 0.94) / 0.06)) : a.ease === "saw" ? u : w(u));
}
function turn(g: CanvasRenderingContext2D, deg: number, x: number, y: number): void { if (deg) { g.translate(x, y); g.rotate((deg * Math.PI) / 180); g.translate(-x, -y); } }
function drawCat(g: CanvasRenderingContext2D, rig: Rig, ms: number, fx: Fx): void {
  g.save(); g.translate(fx.dx, fx.dy); turn(g, fx.lean, 32, 62); g.translate(32, 62); g.scale(fx.sx, fx.sy); g.translate(-32, -62); g.lineCap = g.lineJoin = "round";
  for (const p of rig.parts) {
    const smile = fx.smile && p.eye > 0; if (smile && !p.name.endsWith(" eye")) continue;
    let alpha = p.alpha; g.save();
    if (p.name.endsWith("pupil") || p.name.endsWith("shine")) g.translate(fx.gaze[0], fx.gaze[1]);
    if (p.name.startsWith("tail")) turn(g, fx.tail, 42.5, 60);
    for (const a of p.anims) {
      const v = value(a, ms);
      if (a.k === "rot") turn(g, v, a.px, a.py);
      else if (a.k === "tx") g.translate(v, 0);
      else if (a.k === "ty") g.translate(0, v);
      else if (a.k === "sx") { g.translate(a.px, 0); g.scale(v, 1); g.translate(-a.px, 0); }
      else if (a.k === "sy") { if (!smile) { g.translate(0, a.py); g.scale(1, v); g.translate(0, -a.py); } }
      else alpha *= v;
    }
    g.globalAlpha = alpha;
    if (smile) { g.beginPath(); g.moveTo(p.eye - 3.7, 29.9); g.quadraticCurveTo(p.eye, 24.3, p.eye + 3.7, 29.9); g.strokeStyle = rig.outline; g.lineWidth = 1.7; g.stroke(); }
    else { if (p.fill) { g.fillStyle = p.fill; g.fill(p.path, "evenodd"); } if (p.stroke) { g.strokeStyle = p.stroke; g.lineWidth = p.sw; g.stroke(p.path); } }
    g.restore();
  }
  g.restore();
}

type Rgb = [number, number, number];
const hex = (s: string): Rgb => { const n = parseInt(s.trim().replace("#", ""), 16) || 0; return [n >> 16, (n >> 8) & 255, n & 255]; };
const rgba = (c: Rgb, a = 1) => `rgba(${c.map(Math.round).join(",")},${a})`;
const mix = (a: Rgb, b: Rgb, k: number): Rgb => [0, 1, 2].map((i) => a[i] + (b[i] - a[i]) * k) as Rgb;
function paints(from: HTMLElement) {
  const st = getComputedStyle(from), c = (n: string) => hex(st.getPropertyValue(`--${n}`));
  const raise = c("raise"), panel = c("panel"), text = c("text"), light = panel[0] + panel[1] + panel[2] > 384, k = light ? 1 : 0.8;
  const floor = mix(raise, hex("b98352"), 0.3 * k), pot = mix(raise, hex("c27250"), 0.7 * k);
  return {
    light, text, floor, pot, wall: mix(panel, hex("d8a46c"), 0.09), seam: mix(floor, text, 0.07), base: mix(floor, text, 0.16), wood: mix(raise, hex("9a6a40"), 0.6 * k),
    rug: mix(floor, hex("c4635a"), 0.5 * k), rugIn: mix(floor, hex("e9b08a"), 0.5 * k), bed: mix(raise, hex("5f86a8"), 0.55 * k), bedIn: mix(raise, hex("f0e2cb"), 0.6 * k),
    cloth: mix(panel, hex("c98a6a"), 0.5 * k), leaf: mix(raise, hex("4f9a68"), 0.75 * k), love: hex("ef6f91"), spark: hex(light ? "e0a52e" : "f3cc6a"),
  };
}
type Paints = ReturnType<typeof paints>;

const oval = (g: CanvasRenderingContext2D, c: string, x: number, y: number, rx: number, ry: number) => { g.beginPath(); g.ellipse(x, y, rx, ry, 0, 0, TAU); g.fillStyle = c; g.fill(); };
const arc = (g: CanvasRenderingContext2D, c: string, w: number, x: number, y: number, rx: number, ry: number, a: number, b: number, rot = 0) => { g.beginPath(); g.ellipse(x, y, rx, ry, rot, a * TAU, b * TAU); g.strokeStyle = c; g.lineWidth = w; g.stroke(); };
const shape = (g: CanvasRenderingContext2D, c: string, pts: number[][]) => { g.beginPath(); pts.forEach(([x, y], i) => (i ? g.lineTo(x, y) : g.moveTo(x, y))); g.closePath(); g.fillStyle = c; g.fill(); };
function paw(g: CanvasRenderingContext2D, c: string, x: number, y: number, r: number): void {
  g.save(); g.translate(x, y); g.scale(r / 24, r / 24);
  shape(g, c, [[0, -0.5], [2.6, 0.3], [5.2, 3.4], [6.4, 6.6], [5, 9], [2.4, 9.2], [0, 8.4], [-2.4, 9.2], [-5, 9], [-6.4, 6.6], [-5.2, 3.4], [-2.6, 0.3]]);
  for (const [px, py] of [[-7.8, -1.2], [-3, -6.2], [3, -6.2], [7.8, -1.2]]) oval(g, c, px, py, 2.1, 2.9);
  g.restore();
}
function drawGoodie(g: CanvasRenderingContext2D, k: Paints, kind: GoodieKind, x: number, y: number, sc: number, al: number, t: number, still: boolean): void {
  if (kind === "treat") {
    const b = rgba(mix(k.spark, k.pot, 0.48), al);
    oval(g, b, x - sc, y, 6.8 * sc, 4.2 * sc); shape(g, b, [[x + 4.2 * sc, y], [x + 8.6 * sc, y - 3.6 * sc], [x + 8.6 * sc, y + 3.6 * sc]]);
    oval(g, rgba(mix(k.spark, k.bedIn, 0.65), al), x - 2.5 * sc, y - 1.2 * sc, 1.7 * sc, 1.1 * sc);
  } else if (kind === "fish") {
    const b = rgba(mix(k.love, k.spark, 0.32), al);
    shape(g, b, [[x + 7.5 * sc, y], [x + 14.5 * sc, y - 5.2 * sc], [x + 12.6 * sc, y], [x + 14.5 * sc, y + 5.2 * sc]]);
    oval(g, b, x, y, 10.5 * sc, 5.4 * sc); oval(g, rgba(k.bedIn, al * 0.72), x - 0.5 * sc, y + 1.8 * sc, 6.2 * sc, 2.2 * sc); oval(g, `rgba(31,27,36,${al})`, x - 5.8 * sc, y - sc, 1.3 * sc, 1.3 * sc);
  } else {
    const l1 = rgba(k.leaf, al), l2 = mix(k.leaf, k.spark, 0.28);
    oval(g, l1, x - 5 * sc, y + 0.5 * sc, 5.5 * sc, 3.2 * sc); oval(g, rgba(l2, al), x + 4.5 * sc, y + 0.8 * sc, 5.2 * sc, 3 * sc); oval(g, l1, x, y - 3 * sc, 4.4 * sc, 5.2 * sc);
    if (!still) for (const j of [0, 0.5]) { const u = (t * 0.9 + j) % 1; oval(g, rgba(l2, al * 0.45 * (1 - u)), x + Math.sin(t * 2 + j * 5) * 4.5 * sc, y - (6 + u * 16) * sc, (2.5 + u * 2.2) * sc, (1.8 + u * 1.6) * sc); }
  }
}
function drawRoom(g: CanvasRenderingContext2D, k: Paints, x0: number, y0: number, x1: number, y1: number): void {
  const q = (c: Rgb | string, x: number, y: number, w: number, h: number) => { g.fillStyle = typeof c === "string" ? c : rgba(c); g.fillRect(x, y, w, h); };
  const band = (c: Rgb, a: number, b: number) => { if (b > a) q(c, x0, a, x1 - x0, b - a); };
  const shade = (a: number) => `rgba(0,0,0,${a})`;
  band(k.wall, y0, HORIZON + 1); band(k.floor, HORIZON, y1); band(k.base, HORIZON - 9, HORIZON);
  for (const y of [330, 372, 428, 500, 590, 700]) band(k.seam, y, y + 1.6);
  q(k.wood, 208, 58, 184, 164);
  const sky = g.createLinearGradient(0, 66, 0, 214);
  sky.addColorStop(0, k.light ? "#aed8f2" : "#16213c"); sky.addColorStop(1, k.light ? "#f3f1df" : "#35466e");
  g.fillStyle = sky; g.fillRect(216, 66, 168, 148);
  if (k.light) { oval(g, "#fff4c9", 342, 104, 17, 17); for (const [x, y, r] of [[246, 124, 13], [264, 116, 17], [284, 125, 12]]) oval(g, "rgba(255,255,255,.82)", x, y, r, r * 0.66); }
  else { oval(g, "#f0ead2", 342, 104, 15, 15); oval(g, "#1c2844", 349, 99, 12.5, 12.5); for (const [x, y] of [[240, 92], [268, 134], [304, 84], [356, 158], [232, 170]]) q("rgba(255,255,255,.69)", x, y, 2.6, 2.6); }
  q(k.wood, 297, 66, 6, 148); q(k.wood, 216, 137, 168, 5); q(k.wood, 198, 222, 204, 10);
  for (const x of [190, 382]) { q(k.cloth, x, 48, 28, 182); q(rgba(k.text, 0.08), x + 8, 48, 2, 182); q(rgba(k.text, 0.08), x + 18, 48, 2, 182); }
  q(k.base, 180, 44, 240, 6); shape(g, k.light ? "rgba(255,227,160,.42)" : "rgba(159,184,234,.1)", [[214, HORIZON], [386, HORIZON], [420, 462], [170, 462]]);
  q(k.wood, 470, 92, 76, 76); q(k.bedIn, 476, 98, 64, 64); paw(g, rgba(mix(k.bedIn, k.pot, 0.8)), 508, 129, 46);
  q(k.wood, 610, 168, 190, 8); q(k.base, 628, 176, 5, 14); q(k.base, 777, 176, 5, 14);
  for (const [x, h, w, c] of [[626, 46, 12, k.rug], [640, 54, 10, k.bed], [652, 40, 14, k.leaf], [668, 50, 9, k.cloth], [679, 44, 12, k.pot]] as [number, number, number, Rgb][]) { q(c, x, 168 - h, w, h); q(rgba(k.text, 0.16), x, 175 - h, w, 2); }
  shape(g, rgba(k.pot), [[742, 146], [772, 146], [768, 168], [746, 168]]);
  for (const [x, y, rx, ry] of [[757, 134, 6, 15], [745, 139, 12, 6], [770, 139, 12, 6], [778, 156, 5, 12]]) oval(g, rgba(k.leaf), x, y, rx, ry);
  oval(g, shade(0.14), 66, 366, 48, 12); oval(g, rgba(k.wood), 66, 362, 44, 11); q(k.bedIn, 55, 196, 22, 166);
  for (let i = 0; i < 15; i++) q(rgba(k.pot, 0.55), 55, 201 + i * 10.6, 22, 2);
  q(k.wood, 30, 186, 72, 11); q(k.base, 92, 197, 1.6, 26); oval(g, rgba(k.love), 92.8, 228, 6, 6);
  oval(g, shade(0.14), 905, 352, 36, 8);
  for (const [a, len] of [[-62, 88], [-34, 112], [-8, 124], [20, 116], [50, 92]]) {
    const s = Math.sin((a * Math.PI) / 180), c = Math.cos((a * Math.PI) / 180), nx = c * 22, ny = s * 22, mx = 905 + s * len * 0.55, my = 306 - c * len * 0.55;
    g.beginPath(); g.moveTo(905, 306); g.quadraticCurveTo(mx + nx, my + ny, 905 + s * len, 306 - c * len); g.quadraticCurveTo(mx - nx, my - ny, 905, 306);
    g.fillStyle = rgba(mix(k.leaf, k.wall, (Math.abs(a) / 62) * 0.22)); g.fill();
  }
  shape(g, rgba(k.pot), [[877, 304], [933, 304], [925, 350], [885, 350]]); q(mix(k.pot, k.text, 0.1), 873, 300, 64, 10);
  oval(g, rgba(k.rug), 480, 486, 252, 47); arc(g, rgba(k.rugIn), 3, 480, 486, 232, 40, 0, 1); oval(g, rgba(mix(k.rug, k.rugIn, 0.35)), 480, 486, 160, 26);
  oval(g, shade(0.16), BED[0], BED[1] + 9, 90, 21); oval(g, rgba(k.bed), BED[0], BED[1], 84, 23); oval(g, rgba(k.bedIn), BED[0], BED[1] - 3, 69, 15);
}

let dressed: CSSStyleSheet | null = null;
const el = <K extends keyof HTMLElementTagNameMap>(tag: K, cls = "") => { const e = document.createElement(tag); if (cls) e.className = cls; return e; };

export class CatLounge {
  private readonly t = (key: string, vars?: Record<string, string | number>): string => interpolate(CATALOGS[this.deps.locale()]?.[key] ?? CATALOGS.en?.[key] ?? key, vars);
  readonly root = el("div", "bp-cat-lounge");
  readonly room: Room;
  private readonly canvas = el("canvas");
  private readonly says = el("span", "bp-cat-lounge-says");
  private readonly count = el("span");
  private readonly stage = el("div", "bp-cat-lounge-stage");
  private readonly tags: HTMLElement[];
  private readonly toolBtns = new Map<Tool, HTMLButtonElement>();
  private readonly rigs = new Map<string, Rig>();
  private readonly back = el("canvas");
  private readonly sizes: ResizeObserver;
  private readonly theme: MutationObserver;
  private frame = 0; private last = 0; private stale = true;
  private view = { x: 0, y: 0, s: 1, w: 1, h: 1, dpr: 1 };
  private k!: Paints;

  constructor(private readonly deps: LoungeDeps, who: Who[]) {
    this.room = new Room(who, window.matchMedia?.("(prefers-reduced-motion: reduce)").matches ?? false);
    const { t } = this, head = el("div", "bp-cat-lounge-head"), out = el("button"), title = el("strong"), tools = el("div", "bp-cat-lounge-tools");
    this.root.dataset.testid = "cat-lounge";
    out.type = "button"; out.textContent = `‹ ${t("tour.back")}`; out.dataset.testid = "cat-lounge-back"; out.onclick = () => this.deps.onClose();
    title.textContent = t("cat.lounge.title");
    for (const [id, label] of [
      ["pet", t("cat.lounge.tool.pet")], ["treat", t("cat.lounge.tool.treat")], ["fish", t("cat.lounge.tool.fish")], ["catnip", t("cat.lounge.tool.catnip")], ["yarn", t("cat.lounge.tool.yarn")],
    ] as const) {
      const b = el("button"); b.type = "button"; b.textContent = label; b.dataset.testid = `cat-lounge-tool-${id}`; b.classList.toggle("bp-on", id === this.room.tool);
      b.onclick = () => { this.room.setTool(id); this.toolBtns.forEach((btn, k) => btn.classList.toggle("bp-on", k === this.room.tool)); };
      this.toolBtns.set(id, b); tools.append(b);
    }
    this.says.setAttribute("role", "status"); this.count.dataset.testid = "cat-lounge-pets";
    head.append(out, title, tools, this.says, this.count);
    this.canvas.setAttribute("aria-hidden", "true");
    this.tags = who.map((w) => { const e = el("span", "bp-cat-lounge-name"); e.textContent = w.name; return e; });
    this.stage.append(this.canvas, ...this.tags); this.root.append(head, this.stage);
    const at = (e: PointerEvent) => { const b = this.stage.getBoundingClientRect(), v = this.view; return [(e.clientX - b.left - v.x) / v.s, (e.clientY - b.top - v.y) / v.s] as const; };
    this.stage.onpointermove = (e) => { const [x, y] = at(e); this.room.moveTo(x, y, (e.buttons & 1) === 1); };
    this.stage.onpointerdown = (e) => { if (e.button === 0) { const [x, y] = at(e); this.room.down(x, y); } };
    this.stage.onpointerup = this.stage.onpointercancel = () => this.room.release();
    this.stage.onpointerleave = () => this.room.leave();
    this.sizes = new ResizeObserver(() => { this.stale = true; });
    this.theme = new MutationObserver(() => { this.stale = true; });
  }
  start(host: HTMLElement): void {
    if (!dressed) { dressed = new CSSStyleSheet(); dressed.replaceSync(sheet); document.adoptedStyleSheets = [...document.adoptedStyleSheets, dressed]; }
    host.append(this.root);
    this.sizes.observe(this.stage); this.theme.observe(document.documentElement, { attributes: true, attributeFilter: ["class", "data-theme", "style"] });
    this.root.tabIndex = -1; this.root.focus({ preventScroll: true });
    const asked = new Set<string>();
    for (const c of this.room.cats) for (const mood of ["idle", "sleep"] as const) {
      const key = this.key(c.who, mood); if (asked.has(key)) continue; asked.add(key);
      this.deps.rig(c.who.look, c.who.color, mood).then((p) => { this.rigs.set(key, readRig(p)); }, () => {});
    }
    const step = (ms: number) => { this.frame = requestAnimationFrame(step); this.room.tick(this.last ? (ms - this.last) / 1000 : 0); this.last = ms; this.draw(); };
    this.frame = requestAnimationFrame(step);
  }
  stop(): void { cancelAnimationFrame(this.frame); this.frame = 0; this.sizes.disconnect(); this.theme.disconnect(); this.root.remove(); }
  get running(): boolean { return this.frame !== 0; }

  private key(w: Who, mood: string): string { return `${w.look}|${w.color}|${mood}`; }
  private fit(): void {
    const w = Math.max(1, this.stage.clientWidth), h = Math.max(1, this.stage.clientHeight), dpr = Math.min(3, window.devicePixelRatio || 1), s = Math.min(w / ROOM_W, h / ROOM_H);
    this.view = { x: (w - ROOM_W * s) / 2, y: (h - ROOM_H * s) * 0.6, s, w, h, dpr };
    for (const c of [this.canvas, this.back]) { c.width = Math.round(w * dpr); c.height = Math.round(h * dpr); }
    this.k = paints(this.root);
    const g = this.back.getContext("2d")!; this.place(g);
    drawRoom(g, this.k, -this.view.x / s, -this.view.y / s, (w - this.view.x) / s, (h - this.view.y) / s);
    this.stale = false;
  }
  private place(g: CanvasRenderingContext2D): void { const { x, y, s, dpr } = this.view; g.setTransform(s * dpr, 0, 0, s * dpr, x * dpr, y * dpr); }
  private draw(): void {
    if (this.stale) this.fit();
    const g = this.canvas.getContext("2d")!, { room, k } = this;
    g.setTransform(1, 0, 0, 1, 0, 0); g.globalAlpha = 1; g.drawImage(this.back, 0, 0); this.place(g);
    const under = room.hand ? room.hit(room.hand[0], room.hand[1]) : -1, hoverY = !!room.hand && room.hitYarn(room.hand[0], room.hand[1]);
    const items: [number, () => void][] = [
      [BED[1] + 1, () => { g.beginPath(); g.ellipse(BED[0], BED[1], 84, 25, 0, 0, Math.PI); g.ellipse(BED[0], BED[1], 70, 10, 0, Math.PI, 0, true); g.closePath(); g.fillStyle = rgba(mix(k.bed, k.text, 0.06)); g.fill(); }],
      [room.yarn.y + 2, () => {
        const y = room.yarn, cy = y.y - y.z - 6;
        g.beginPath(); y.trail.forEach(([tx, ty], i) => (i ? g.lineTo(tx, ty) : g.moveTo(tx, ty))); g.strokeStyle = rgba(k.love); g.lineWidth = 2; g.lineCap = g.lineJoin = "round"; g.stroke();
        const shS = Math.max(0.65, Math.min(1, 1 - y.z / 260)); oval(g, `rgba(0,0,0,${0.16 * Math.max(0.3, 1 - y.z / 180)})`, y.x, y.y + 4, YARN_R * shS, 4.5 * shS);
        if (y.held || hoverY) arc(g, rgba(k.spark, 0.75), 1.6, y.x, cy, YARN_R + 3, YARN_R + 3, 0, 1);
        oval(g, rgba(k.love), y.x, cy, YARN_R, YARN_R);
        const dark = rgba(mix(k.love, k.text, 0.28));
        arc(g, dark, 1.3, y.x, cy, YARN_R * 0.92, 4.2, 0.05, 0.52, y.angle); arc(g, dark, 1.3, y.x, cy, YARN_R * 0.92, 8.2, 0.52, 0.98, y.angle + 0.9);
        arc(g, rgba(mix(k.love, k.bedIn, 0.4)), 1.2, y.x, cy, YARN_R * 0.78, 5.2, 0.12, 0.56, y.angle - 0.7);
      }],
      ...room.cats.map((c): [number, () => void] => [c.y, () => this.cat(g, c)]),
      ...room.goodies.map((d): [number, () => void] => [d.y, () => {
        const al = d.kind === "catnip" ? Math.max(0, Math.min(1, (NIP_LIFE - (room.t - d.born)) / 1.2)) : 1, sc = Math.max(0.25, 1 - d.eat * 0.72), sr = (d.kind === "fish" ? 11 : 7) * sc * Math.max(0.55, 1 - d.z / 260);
        oval(g, `rgba(0,0,0,${0.14 * al})`, d.x, d.y + 2, sr, sr * 0.32); drawGoodie(g, k, d.kind, d.x, d.y - d.z - 3, sc, al, room.t, room.still);
      }]),
    ];
    items.sort((a, b) => a[0] - b[0]); for (const [, fn] of items) fn();
    for (const p of room.crumbs) oval(g, rgba(p.kind === "treat" ? mix(k.spark, k.pot, 0.45) : p.kind === "fish" ? mix(k.love, k.spark, 0.35) : k.leaf, Math.max(0, 1 - (room.t - p.born) / CRUMB_S)), p.x, p.y, 2.4, 2.4);
    for (const h of room.hearts) {
      const u = (room.t - h.born) / HEART_S, x = room.still ? h.x : h.x + 7 * Math.sin(h.sway + u * 5), y = room.still ? h.y : h.y - 58 * u * (2 - u);
      const a = Math.max(0, Math.min(1, 1 - u, u * 8)), r = Math.min(10, Math.max(5, room.size * 0.075)) * (0.7 + 0.5 * Math.min(1, u * 4));
      if (h.spark) shape(g, rgba(k.spark, a), [[0, -1.3], [0.3, -0.3], [1.3, 0], [0.3, 0.3], [0, 1.3], [-0.3, 0.3], [-1.3, 0], [-0.3, -0.3]].map(([p, q]) => [x + p * r, y + q * r]));
      else { g.beginPath(); g.moveTo(x, y + 0.9 * r); g.bezierCurveTo(x - 1.5 * r, y - 0.1 * r, x - 0.75 * r, y - 1.25 * r, x, y - 0.35 * r); g.bezierCurveTo(x + 0.75 * r, y - 1.25 * r, x + 1.5 * r, y - 0.1 * r, x, y + 0.9 * r); g.fillStyle = rgba(k.love, a); g.fill(); }
    }
    if (room.hand && (room.tool === "treat" || room.tool === "fish" || room.tool === "catnip")) drawGoodie(g, k, room.tool, room.hand[0] + 14, room.hand[1] - 8, 0.9, 0.92, room.t, true);
    room.cats.forEach((c, i) => {
      const e = this.tags[i], hot = i === under || c.joy > HAPPY, v = this.view;
      e.classList.toggle("bp-on", hot); e.classList.toggle("bp-hidden", !hot && room.cats.length > 8);
      e.style.transform = `translate(${(v.x + c.x * v.s).toFixed(1)}px, ${Math.min(v.h - 17, v.y + (c.y + 5) * v.s).toFixed(1)}px) translateX(-50%)`;
    });
    const glad = room.gladdest(), { t } = this, nm = glad ? { name: glad.who.name } : undefined;
    const said = glad
      ? glad.nip > 0 ? t("cat.lounge.zoomies", nm)
      : glad.lastAct === "treat" && room.t - glad.last < 3 ? t("cat.lounge.ate.treat", nm)
      : glad.lastAct === "fish" && room.t - glad.last < 3.5 ? t("cat.lounge.ate.fish", nm)
      : glad.lastAct === "yarn" && room.t - glad.last < 2.5 ? t("cat.lounge.yarn", nm)
      : glad.joy > PURR ? t("cat.lounge.purrs", nm) : t("cat.lounge.likes", nm)
      : room.pets || room.treats ? "" : room.tool === "pet" ? t("cat.lounge.hint") : room.tool === "yarn" ? t("cat.lounge.hint.yarn") : t("cat.lounge.hint.treat");
    if (this.says.dataset.said !== said) { this.says.dataset.said = said; this.says.textContent = said; }
    const ps = room.pets ? t("cat.lounge.pets", { n: room.pets }) : "", ts = room.treats ? t("cat.lounge.treats", { n: room.treats }) : "", n = ps && ts ? `${ps} · ${ts}` : ps || ts;
    if (this.count.textContent !== n) this.count.textContent = n;
  }
  private cat(g: CanvasRenderingContext2D, c: Cat): void {
    const { room, k } = this, s = room.sizeAt(c.y);
    oval(g, "rgba(0,0,0,.15)", c.x + 1, c.y - 1, s * 0.3, s * 0.055);
    const rig = this.rigs.get(this.key(c.who, c.act.is === "nap" && c.joy <= HAPPY ? "sleep" : "idle"));
    if (!rig) return;
    g.save(); g.translate(c.x - s / 2, c.y - (s * 62) / 64); g.scale(s / 64, s / 64); drawCat(g, rig, room.still ? 0 : (room.t + c.phase) * 1000, room.fx(c)); g.restore();
    if (c.joy > PURR && !room.still) for (const j of [0, 0.5]) {
      const u = (room.t * 1.3 + j) % 1, r = s * (0.42 + 0.2 * u), col = rgba(k.love, 0.5 * (1 - u) * Math.min(1, (c.joy - PURR) / (1 - PURR)));
      arc(g, col, 2.2, c.x, c.y - s * 0.42, r, r, -0.07, 0.07); arc(g, col, 2.2, c.x, c.y - s * 0.42, r, r, 0.43, 0.57);
    }
  }
}
export { whoOf } from "./cat-lounge-model";
export const make = (deps: LoungeDeps, who: Who[]): CatLounge => new CatLounge(deps, who);
