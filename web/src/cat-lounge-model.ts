// The cat lounge's simulation: where each cat sits, strolls and naps, and what strokes, treats, fish, catnip and the ball of yarn do. Pure, and the
// same as the desktop's (native/gpui/src/screens/catlounge.rs `Room`): a number changed here is changed there. Room units are 960 x 540, a cat's `y` its feet.

export const ROOM_W = 960, ROOM_H = 540;
export const BED: Spot = [770, 420], SUN: Spot = [300, 420];
export const FLOOR_Y0 = 328, FLOOR_Y1 = 524, YARN_R = 12, YARN_HOME: Spot = [348, 512];
export const MAX_GOODIES = 24, NIP_LIFE = 7.0, CRUMB_S = 0.65;
export const HAPPY = 0.12, PURR = 0.7;
export const GLOW = 0.8, FADE = 0.3;
export const GAP_S = 0.4, GAP_D = 260;
export const HEART_S = 1.5, HEARTS = 48;

export type Spot = readonly [number, number];
export interface Who { id: string; name: string; look: number; color: string }
export type Act = { is: "sit" } | { is: "nap" } | { is: "walk"; to: Spot };
export type Tool = "pet" | "treat" | "fish" | "catnip" | "yarn";
export type GoodieKind = "treat" | "fish" | "catnip";
export type LastAct = "pet" | "treat" | "fish" | "catnip" | "yarn";
export interface Goodie { kind: GoodieKind; x: number; y: number; z: number; vz: number; born: number; eat: number; by: number }
export interface Crumb { x: number; y: number; vx: number; vy: number; born: number; kind: GoodieKind }
export interface Yarn { x: number; y: number; z: number; vx: number; vy: number; vz: number; angle: number; held: boolean; activeAt: number; batCd: number; trail: [number, number][] }
export interface Cat {
  who: Who; x: number; y: number; home: Spot; act: Act; fast: boolean; until: number;
  joy: number; stroked: number; pets: number; treats: number; last: number; lastAct: LastAct;
  eat: number; nip: number; pounce: number;
  lean: number; perk: number; gaze: [number, number]; loaf: number; phase: number;
}
export interface Heart { x: number; y: number; born: number; sway: number; spark: boolean }
export interface Fx { dx: number; dy: number; sx: number; sy: number; lean: number; tail: number; gaze: [number, number]; smile: boolean }

const { abs, hypot, max, min, sin } = Math;
const clamp = (v: number, a: number, b: number) => min(b, max(a, v));
const floorXY = (x: number, y: number): [number, number] => [clamp(x, 44, ROOM_W - 44), clamp(y, FLOOR_Y0, FLOOR_Y1)];
const catXY = (x: number, y: number): Spot => [clamp(x, 62, ROOM_W - 62), clamp(y, 352, 526)];
const OWN: Spot[] = [[480, 492], BED, SUN, [170, 505], [660, 512], [590, 370], [150, 376], [872, 514]];

function stepZ(o: { z: number; vz: number }, dt: number, g: number, bounce: number, cut: number): void {
  if (!o.z && !o.vz) return;
  o.z += o.vz * dt; o.vz -= g * dt;
  if (o.z <= 0) { o.z = 0; o.vz = abs(o.vz) > cut ? -o.vz * bounce : 0; }
}
function pullTrail(y: Yarn): void {
  y.trail[0] = [y.x, clamp(y.y + 4 - y.z * 0.35, FLOOR_Y0 - 6, ROOM_H - 4)];
  for (let k = 1; k < y.trail.length; k++) {
    const [px, py] = y.trail[k - 1], dx = y.trail[k][0] - px, dy = y.trail[k][1] - py, d = hypot(dx, dy);
    if (d > 8.5) y.trail[k] = [px + (dx / d) * 8.5, clamp(py + (dy / d) * 8.5, FLOOR_Y0 - 6, ROOM_H - 4)];
  }
}

export function spots(n: number): { size: number; at: Spot[] } {
  if (n <= OWN.length) return { size: n <= 1 ? 156 : n <= 3 ? 128 : 106, at: OWN.slice(0, n) };
  const rows = n <= 21 ? 3 : n <= 44 ? 4 : n <= 90 ? 5 : 6, cols = Math.ceil(n / rows), pitch = (ROOM_W - 60) / (cols + 0.5), at: Spot[] = [];
  for (let r = 0; r < rows; r++) {
    const m = min(cols, n - at.length), shift = r % 2 ? pitch / 2 : 0;
    for (let i = 0; i < m; i++) at.push([ROOM_W / 2 - pitch / 4 + shift + (i - (m - 1) / 2) * pitch, 516 - (r * 156) / (rows - 1)]);
  }
  const far = (p: Spot) => abs(p[0] - ROOM_W / 2) + (516 - p[1]) * 4;
  at.sort((a, b) => far(a) - far(b));
  return { size: clamp(pitch * 0.96, 22, 100), at };
}

export class Room {
  cats: Cat[] = [];
  hearts: Heart[] = [];
  goodies: Goodie[] = [];
  crumbs: Crumb[] = [];
  yarn: Yarn = { x: YARN_HOME[0], y: YARN_HOME[1], z: 0, vx: 0, vy: 0, vz: 0, angle: 0, held: false, activeAt: -99, batCd: -9, trail: Array.from({ length: 10 }, (_, k): [number, number] => [YARN_HOME[0] + k * 6.5, YARN_HOME[1] + 4 + sin(k * 0.45) * 3.5]) };
  tool: Tool = "pet";
  size: number;
  t = 0; pets = 0; treats = 0; bats = 0;
  hand: Spot | null = null;
  private handAt = -9;
  private dragVel: [number, number] = [0, 0];
  private rng = 0x2545f491;

  constructor(who: Who[], readonly still = false) {
    const s = spots(who.length); this.size = s.size;
    who.forEach((w, i) => {
      const [x, y] = s.at[i], until = 5 + 9 * this.random(), nap = i > 0 && (s.at[i] === BED || this.random() < 0.1);
      this.cats.push({ who: w, x, y, home: [x, y], act: { is: nap ? "nap" : "sit" }, fast: false, until: until + (nap ? 12 : 0), joy: 0, stroked: 0, pets: 0, treats: 0, last: -9, lastAct: "pet", eat: 0, nip: 0, pounce: 0, lean: 0, perk: 0, gaze: [0, 0], loaf: nap ? 1 : 0, phase: i * 1.7 });
    });
  }
  private random(): number { let x = this.rng; x ^= x << 13; x ^= x >>> 17; x ^= x << 5; this.rng = x >>> 0; return (this.rng >>> 8) / (1 << 24); }
  sizeAt(y: number): number { return this.size * (0.86 + 0.14 * clamp((y - 350) / 166, 0, 1)); }
  hit(x: number, y: number): number {
    let best = -1;
    this.cats.forEach((c, i) => { const s = this.sizeAt(c.y); if (abs(x - c.x) <= s * 0.4 && y <= c.y + s * 0.03 && y >= c.y - s * 0.9 && (best < 0 || c.y >= this.cats[best].y)) best = i; });
    return best;
  }
  hitYarn(x: number, y: number): boolean { return hypot(x - this.yarn.x, y - (this.yarn.y - this.yarn.z - 6)) <= YARN_R + 12; }
  setTool(tool: Tool): void { if (tool === "yarn" && this.tool === "yarn") this.kickYarnToward(480, 472); this.tool = tool; }
  dropGoodie(kind: GoodieKind, x: number, y: number): void {
    const [gx, gy] = floorXY(x, y), [z, vz] = this.still ? [0, 0] : y < FLOOR_Y0 ? [max(52, gy - y), 45] : [38, 145];
    if (this.goodies.length >= MAX_GOODIES) this.goodies.shift();
    this.goodies.push({ kind, x: gx, y: gy, z, vz, born: this.t, eat: 0, by: -1 });
  }
  kickYarnToward(x: number, y: number): void {
    const [tx, ty] = floorXY(x, y), q = this.yarn; q.held = false; q.activeAt = this.t;
    if (this.still) { q.x = tx; q.y = ty; q.z = q.vx = q.vy = q.vz = 0; pullTrail(q); return; }
    const dx = tx - q.x, dy = ty - q.y, d = hypot(dx, dy);
    if (d > 8) { const spd = clamp(d * 1.9, 180, 520); q.vx = (dx / d) * spd; q.vy = (dy / d) * spd; q.vz = min(180, 95 + d * 0.18); }
    else { q.vx = (this.random() - 0.5) * 220; q.vy = -90; q.vz = 155; }
  }
  stroke(x: number, y: number, held: boolean): boolean {
    const from = this.t - this.handAt <= GAP_S ? this.hand : null;
    this.hand = [x, y]; this.handAt = this.t;
    if (!from) return false;
    const d = hypot(x - from[0], y - from[1]);
    if (d < 0.4 || d > GAP_D) return false;
    const n = Math.ceil(d / 6); let felt = false;
    for (let k = 0; k < n; k++) { const u = (k + 0.5) / n, i = this.hit(from[0] + (x - from[0]) * u, from[1] + (y - from[1]) * u); if (i >= 0) { this.pet(i, (d / n) * (held ? 1.4 : 1)); felt = true; } }
    return felt;
  }
  pat(x: number, y: number): boolean {
    this.hand = [x, y]; this.handAt = this.t;
    const i = this.hit(x, y); if (i >= 0) this.pet(i, this.size * 0.56); return i >= 0;
  }
  down(x: number, y: number): boolean {
    this.hand = [x, y]; this.handAt = this.t;
    const ci = this.hit(x, y), q = this.yarn;
    if (this.hitYarn(x, y) && (this.tool === "yarn" || (this.tool === "pet" && (ci < 0 || this.cats[ci].y <= q.y + 6)))) {
      q.held = true; q.vx = q.vy = q.vz = 0; q.activeAt = this.t; this.dragVel = [0, 0]; return true;
    }
    if (this.tool === "pet") return this.pat(x, y);
    if (this.tool === "yarn") { this.kickYarnToward(x, y); return true; }
    this.dropGoodie(this.tool, x, y); return true;
  }
  moveTo(x: number, y: number, held: boolean): boolean {
    const q = this.yarn;
    if (q.held) {
      if (!held) { this.release(); return false; }
      const dt = clamp(this.t - this.handAt, 0.008, 0.08);
      if (this.hand) {
        this.dragVel = [this.dragVel[0] * 0.45 + clamp((x - this.hand[0]) / dt, -650, 650) * 0.55, this.dragVel[1] * 0.45 + clamp((y - this.hand[1]) / dt, -650, 650) * 0.55];
        q.angle += (x - this.hand[0]) / YARN_R;
      }
      [q.x, q.y] = floorXY(x, y); q.z = this.still ? 0 : 6; q.activeAt = this.t; pullTrail(q);
      this.hand = [x, y]; this.handAt = this.t; return true;
    }
    if (this.tool === "pet") return this.stroke(x, y, held);
    this.hand = [x, y]; this.handAt = this.t; return false;
  }
  release(): void {
    const q = this.yarn; if (!q.held) return;
    q.held = false; q.activeAt = this.t;
    if (this.still) { q.z = q.vx = q.vy = q.vz = 0; this.dragVel = [0, 0]; return; }
    const spd = hypot(...this.dragVel);
    if (spd < 40) {
      const dx = 480 - q.x + (this.random() - 0.5) * 260, dy = 435 - q.y + (this.random() - 0.5) * 110, d = max(1, hypot(dx, dy));
      q.vx = (dx / d) * 260; q.vy = (dy / d) * 260; q.vz = 140;
    } else { const cap = min(620, spd) / spd; q.vx = this.dragVel[0] * cap; q.vy = this.dragVel[1] * cap; q.vz = clamp(spd * 0.25, 50, 165); }
    this.dragVel = [0, 0];
  }
  leave(): void { this.release(); this.hand = null; }

  private popHeart(x: number, y: number, spark: boolean): void {
    const a = this.random(), b = this.random();
    if (this.hearts.length >= HEARTS) this.hearts.shift();
    this.hearts.push({ x: x + (a - 0.5) * this.size * 0.6, y: y - this.size * (0.72 + 0.2 * b), born: this.t, sway: a * 6.3, spark });
  }
  private popCrumb(x: number, y: number, kind: GoodieKind): void {
    if (this.crumbs.length >= 40) this.crumbs.shift();
    this.crumbs.push({ x, y, vx: (this.random() - 0.5) * 95, vy: -35 - this.random() * 55, born: this.t, kind });
  }
  private pet(i: number, d: number): void {
    const c = this.cats[i], s = this.size;
    c.joy = min(1, c.joy + d / (s * 2.2)); c.stroked += d; c.last = this.t; c.lastAct = "pet";
    if (c.act.is === "walk" || (c.act.is === "nap" && c.joy > 0.45)) { c.act = { is: "sit" }; c.fast = false; }
    c.until = max(c.until, this.t + 5);
    while (c.stroked >= s * 0.55) { c.stroked -= s * 0.55; c.pets++; this.pets++; this.popHeart(c.x, c.y, c.pets % 4 === 0); }
  }
  tick(dt: number): void {
    dt = clamp(dt, 0, 0.1); this.t += dt;
    const now = this.t, ease = (k: number) => 1 - Math.exp(-dt * k), pull = (d: number, r: number) => clamp(d / r, -1, 1);
    const { cats, goodies, yarn: q } = this;
    const free = (ci: number) => !goodies.some((o) => o.by === ci);
    this.hearts = this.hearts.filter((h) => now - h.born < HEART_S);
    this.crumbs = this.crumbs.filter((p) => now - p.born < CRUMB_S);
    for (const p of this.crumbs) { p.x += p.vx * dt; p.y += p.vy * dt; p.vy += 170 * dt; }

    if (!this.still && !q.held) {
      q.x += q.vx * dt; q.y += q.vy * dt; stepZ(q, dt, 540, 0.55, 45);
      if (q.x < 44 || q.x > ROOM_W - 44) { q.x = clamp(q.x, 44, ROOM_W - 44); q.vx = -q.vx * 0.72; }
      if (q.y < FLOOR_Y0 || q.y > FLOOR_Y1) { q.y = clamp(q.y, FLOOR_Y0, FLOOR_Y1); q.vy = -q.vy * 0.72; }
      const drag = Math.exp(-dt * (q.z > 0.5 ? 0.35 : 1.55)); q.vx *= drag; q.vy *= drag;
      if (hypot(q.vx, q.vy) < 4) q.vx = q.vy = 0; else { q.angle += (q.vx * dt + q.vy * dt * 0.35) / YARN_R; pullTrail(q); }
      if (q.z > 0) pullTrail(q);
    }

    for (const g of goodies) {
      stepZ(g, dt, 560, 0.35, 55);
      if (g.eat > 0) {
        const p = Math.floor(g.eat * 5); g.eat += dt / (g.kind === "fish" ? 1.35 : 0.9);
        if (Math.floor(g.eat * 5) > p && !this.still) this.popCrumb(g.x, g.y - 4, g.kind);
      }
    }
    this.goodies = goodies.filter((g) => g.eat < 1 && !(g.kind === "catnip" && now - g.born >= NIP_LIFE));

    for (const g of this.goodies) {
      if (g.eat > 0) continue;
      if (g.kind === "catnip") {
        if (g.z > 8) continue;
        let seek = 0;
        cats.forEach((c, ci) => {
          const d = hypot(c.x - g.x, c.y - g.y);
          if (d <= 44 && c.nip <= 0.5 && c.eat <= 0) {
            c.nip = 6.5; c.joy = min(1, c.joy + 0.8); c.last = now; c.lastAct = "catnip"; c.act = { is: "sit" }; c.fast = false; c.until = now + 0.8; c.treats++; this.treats++;
            for (let k = 0; k < 3; k++) { this.popHeart(c.x, c.y, true); if (!this.still) this.popCrumb(g.x, g.y - 4, "catnip"); }
          } else if (!this.still && seek < 2 && c.nip <= 0.5 && c.eat <= 0 && d < 340 && (c.act.is !== "nap" || d < 260) && free(ci)) {
            c.act = { is: "walk", to: catXY(g.x + (seek++ ? 16 : -16), g.y) }; c.fast = true;
          }
        });
        continue;
      }
      if (g.by < 0 || g.by >= cats.length || cats[g.by].eat > 0) {
        const wake = g.kind === "fish" ? 420 : 260; let best = -1, bestD = 1e9;
        cats.forEach((c, ci) => {
          if (c.eat > 0 || !free(ci)) return;
          const d = hypot(c.x - g.x, c.y - g.y);
          if ((this.still ? d <= this.size * 0.9 : c.act.is !== "nap" || d <= wake) && d < bestD) { best = ci; bestD = d; }
        });
        g.by = best;
      }
      if (g.by >= 0) {
        const c = cats[g.by], fish = g.kind === "fish";
        if (hypot(c.x - g.x, c.y - g.y) <= (this.still ? this.size * 0.9 : 30) && g.z <= 8) {
          g.eat = 0.001; const dur = fish ? 1.35 : 0.9;
          c.act = { is: "sit" }; c.fast = false; c.eat = dur; c.until = now + dur + 3.5;
          c.joy = min(1, c.joy + (fish ? 1 : 0.55)); c.last = now; c.treats++; this.treats++; c.lastAct = fish ? "fish" : "treat";
          for (let k = 0; k < (fish ? 4 : 2); k++) this.popHeart(c.x, c.y, fish || k === 1);
        } else if (!this.still) { c.act = { is: "walk", to: catXY(g.x, g.y - 4) }; c.fast = true; }
      }
    }

    const yarnSpd = hypot(q.vx, q.vy), yarnLive = !this.still && !q.held && (yarnSpd > 25 || now - q.activeAt < 3.5);
    if (!this.still && !q.held && cats.length) {
      if (yarnLive) {
        cats.map((c, ci): [number, number] => [ci, hypot(c.x - q.x, c.y - q.y)])
          .filter(([ci, d]) => cats[ci].eat <= 0 && (cats[ci].act.is !== "nap" || d < 180) && free(ci))
          .sort((a, b) => a[1] - b[1]).slice(0, 2)
          .forEach(([ci]) => { cats[ci].act = { is: "walk", to: catXY(q.x, q.y) }; cats[ci].fast = true; });
      }
      if (q.z < 24 && now >= q.batCd) {
        const ci = cats.findIndex((c) => c.act.is !== "nap" && c.eat <= 0 && (yarnLive || c.nip > 0) && hypot(c.x - q.x, c.y - q.y) <= this.sizeAt(c.y) * 0.44);
        if (ci >= 0) {
          const r1 = this.random(), r2 = this.random(), r3 = this.random();
          let tx = 480 + (r1 - 0.5) * 440, ty = 430 + (r2 - 0.5) * 140;
          if (cats.length > 1 && r3 < 0.65) { const o = (ci + 1 + Math.floor(r1 * (cats.length - 1))) % cats.length; tx = cats[o].x; ty = cats[o].y; }
          const dx = tx - q.x, dy = ty - q.y, d = max(1, hypot(dx, dy)), spd = 210 + r2 * 120;
          q.vx = (dx / d) * spd; q.vy = (dy / d) * spd; q.vz = 75 + r3 * 65; q.batCd = now + 0.42; q.activeAt = now; this.bats++;
          const c = cats[ci]; c.pounce = 0.35; c.joy = min(1, c.joy + 0.34); c.last = now; c.lastAct = "yarn"; c.until = now + 2.5;
          this.popHeart(c.x, c.y, r3 > 0.5);
        }
      }
    }

    const yarnWatch = q.held || yarnSpd > 18 || now - q.activeAt < 2;
    cats.forEach((c, i) => {
      const size = this.sizeAt(c.y);
      let focus: Spot | null = null, bestD = size * 3.8;
      for (const g of this.goodies) { const d = hypot(g.x - c.x, g.y - c.y); if (d < bestD) { bestD = d; focus = [g.x, g.y - g.z - 4]; } }
      if (!focus && yarnWatch && hypot(q.x - c.x, q.y - c.y) < size * 4.2) focus = [q.x, q.y - q.z - 6];
      c.eat = max(0, c.eat - dt); c.pounce = max(0, c.pounce - dt);
      if (c.eat > 0) c.last = now;
      if (c.nip > 0) { c.nip = max(0, c.nip - dt); if (c.act.is === "nap") c.act = { is: "sit" }; c.joy = max(c.joy, 0.65); c.last = now; }
      else if (now - c.last > GLOW) c.joy = max(0, c.joy - FADE * dt);
      const awake = c.act.is !== "nap";
      let lean = 0, perk = 0, gx = 0, gy = 0;
      if (focus && awake) { const dx = focus[0] - c.x, dy = focus[1] - (c.y - size * 0.55); gx = 1.15 * pull(dx, size); gy = 0.95 * pull(dy, size); perk = 0.8; lean = 2.2 * pull(dx, size); }
      else if (this.hand) {
        const dx = this.hand[0] - c.x, dy = this.hand[1] - (c.y - size * 0.55), far = hypot(dx, dy) / size;
        if (awake && far < 3.2) { gx = 1.1 * pull(dx, size); gy = 0.9 * pull(dy, size); }
        if (awake && far < 1.5) { perk = 1; lean = 2.5 * pull(dx, size); }
        lean += 7 * c.joy * pull(dx, size * 0.4);
      }
      c.lean += (lean - c.lean) * ease(9); c.perk += (perk - c.perk) * ease(7); c.loaf += ((awake ? 0 : 1) - c.loaf) * ease(5);
      c.gaze[0] += (gx - c.gaze[0]) * ease(12); c.gaze[1] += (gy - c.gaze[1]) * ease(12);
      if (c.act.is === "walk") {
        const to = c.act.to, dx = to[0] - c.x, dy = to[1] - c.y, d = hypot(dx, dy), step = (c.nip > 0 ? 150 : c.fast ? 122 : 74) * dt;
        if (d <= step) {
          const nap = c.nip <= 0 && (to === BED || to === SUN), r = this.random();
          c.x = to[0]; c.y = to[1]; c.fast = false; c.act = { is: nap ? "nap" : "sit" };
          c.until = now + (c.nip > 0 ? 0.4 + 0.5 * r : nap ? 14 + 10 * r : 6 + 8 * r);
        } else { c.x += (dx / d) * step; c.y += (dy / d) * step; }
      } else if (c.nip > 0 && !this.still && now >= c.until) {
        c.act = { is: "walk", to: [90 + this.random() * 780, 360 + this.random() * 158] }; c.fast = true; c.until = now + 0.6 + 0.8 * this.random();
        this.popHeart(c.x, c.y, true);
      } else if (now >= c.until && c.joy <= HAPPY && c.eat <= 0) {
        if (cats.length > 8 && !this.still && hypot(c.x - c.home[0], c.y - c.home[1]) > 12) { c.act = { is: "walk", to: c.home }; c.fast = false; }
        else this.next(i);
      }
    });
  }
  private next(i: number): void {
    const c = this.cats[i], r = this.random(), was = c.act.is;
    c.until = this.t + 6 + 8 * this.random(); c.act = { is: "sit" }; c.fast = false;
    if (was !== "nap" && r > 0.75) { c.act = { is: "nap" }; c.until += 8; return; }
    if (this.still || this.cats.length > 8 || r > 0.55) return;
    const to = OWN[min(OWN.length - 1, Math.floor(this.random() * OWN.length))];
    const taken = this.cats.some((o, j) => { const [x, y] = o.act.is === "walk" ? o.act.to : [o.x, o.y]; return j !== i && hypot(x - to[0], (y - to[1]) * 1.4) < this.size * 0.95; });
    if (!taken && (c.x !== to[0] || c.y !== to[1])) c.act = { is: "walk", to };
  }
  gladdest(): Cat | null {
    let best: Cat | null = null;
    for (const c of this.cats) if (c.joy > HAPPY && (!best || c.last > best.last || (c.last === best.last && c.joy >= best.joy))) best = c;
    return best;
  }
  fx(c: Cat): Fx {
    const t = this.t + c.phase, f: Fx = { dx: 0, dy: 0, sx: 1 + 0.08 * c.loaf, sy: 1 + 0.045 * c.perk * (1 - c.joy) - 0.15 * c.loaf, lean: c.lean, tail: 0, gaze: c.gaze, smile: c.joy > HAPPY || c.eat > 0 };
    if (this.still) return f;
    f.sy += c.act.is === "nap" ? 0.022 * sin(t * 1.4) : 0.01 * sin(t * 2.1);
    f.dx = 0.38 * c.joy * sin(t * 41); f.tail = 9 * c.joy * sin(t * 3.4);
    if (c.eat > 0) { const ch = abs(sin(t * 14)); f.dy += 2.4 * ch; f.sy -= 0.045 * ch; f.tail += 7 * sin(t * 6); }
    if (c.nip > 0) { f.tail += 14 * sin(t * 9); f.lean += 5 * sin(t * 11); f.dy -= 4.2 * abs(sin(t * 9.5)); }
    if (c.pounce > 0) { const h = sin((c.pounce / 0.35) * Math.PI); f.dy -= 13 * h; f.sy += 0.08 * h; }
    if (c.act.is === "walk") { const s = sin(t * (c.fast ? 12.5 : 8.5)); f.dy -= (c.fast ? 4.2 : 3.2) * abs(s); f.lean += 2.5 * s + (c.act.to[0] > c.x ? 2 : -2); }
    return f;
  }
}

export function whoOf(bots: readonly { id: string; name: string; look?: number; color?: string }[], first?: string | null): Who[] {
  const all = bots.map((b) => ({ id: b.id, name: b.name, look: b.look ?? 0, color: b.color ?? "" }));
  const i = all.findIndex((b) => b.id === first);
  if (i > 0) all.unshift(...all.splice(i, 1));
  return all;
}
