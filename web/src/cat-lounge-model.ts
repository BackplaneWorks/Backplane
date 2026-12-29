// The cat lounge's simulation: where each cat sits, strolls and naps, and what a stroke does. Pure, and the same as the desktop's
// (native/gpui/src/screens/catlounge.rs `Room`): a number changed here is changed there. Room units are 960 x 540, a cat's `y` its feet.

export const ROOM_W = 960, ROOM_H = 540;
/** The cushion a cat may nap in, and the light on the floor under the window. */
export const BED: Spot = [770, 420], SUN: Spot = [300, 420];
/** Joy (0..1) from which a cat's eyes smile, and from which it purrs. */
export const HAPPY = 0.12, PURR = 0.7;
/** Seconds a cat stays as glad as it is after a stroke, then how much joy it loses a second. */
export const GLOW = 0.8, FADE = 0.3;
/** A pointer that was silent this long, or that is this far from where it was, came from elsewhere: it did not stroke its way here. */
export const GAP_S = 0.4, GAP_D = 260;
export const HEART_S = 1.5, HEARTS = 48;

export type Spot = readonly [number, number];
export interface Who { id: string; name: string; look: number; color: string }
export type Act = { is: "sit" } | { is: "nap" } | { is: "walk"; to: Spot };
export interface Cat {
  who: Who; x: number; y: number; act: Act; until: number;
  /** 0..1: raised by strokes, faded by time */
  joy: number;
  stroked: number; pets: number; last: number;
  /** eased: degrees toward the hand, 0..1 how much it has noticed the hand, and where its pupils look */
  lean: number; perk: number; gaze: [number, number];
  /** eased: 0 sitting up, 1 flopped down for a nap */
  loaf: number;
  phase: number;
}
export interface Heart { x: number; y: number; born: number; sway: number; spark: boolean }
/** What is done to a cat's rig on top of its own breathing, blinks and ear flicks (the desktop's art.rs `Fx`). */
export interface Fx { dx: number; dy: number; sx: number; sy: number; lean: number; tail: number; gaze: [number, number]; smile: boolean }

const clamp = (v: number, a: number, b: number) => Math.min(b, Math.max(a, v));
const OWN: Spot[] = [[480, 492], BED, SUN, [170, 505], [660, 512], [590, 370], [150, 376], [872, 514]];

/** Where `n` cats sit and how big they are, the first spot the one on the rug. Up to eight have a place of their own in the room; more sit in rows. */
export function spots(n: number): { size: number; at: Spot[] } {
  if (n <= OWN.length) return { size: n <= 1 ? 156 : n <= 3 ? 128 : 106, at: OWN.slice(0, n) };
  const rows = n <= 21 ? 3 : n <= 44 ? 4 : n <= 90 ? 5 : 6;
  const cols = Math.ceil(n / rows), pitch = (ROOM_W - 60) / (cols + 0.5);
  const at: Spot[] = [];
  for (let r = 0; r < rows; r++) { // from the front row back, every other row half a cat over
    const m = Math.min(cols, n - at.length), shift = r % 2 === 1 ? pitch / 2 : 0;
    for (let i = 0; i < m; i++) at.push([ROOM_W / 2 - pitch / 4 + shift + (i - (m - 1) / 2) * pitch, 516 - (r * 156) / (rows - 1)]);
  }
  const far = (p: Spot) => Math.abs(p[0] - ROOM_W / 2) + (516 - p[1]) * 4;
  at.sort((a, b) => far(a) - far(b));
  return { size: clamp(pitch * 0.96, 22, 100), at };
}

export class Room {
  cats: Cat[] = [];
  hearts: Heart[] = [];
  /** a cat's side at the front of the room */
  size: number;
  t = 0;
  pets = 0;
  hand: Spot | null = null;
  private handAt = -9;
  private rng = 0x2545f491;

  /** The room with these cats, the first one (the bot the person was with) on the rug. `still`: the system asks for less motion. */
  constructor(who: Who[], readonly still = false) {
    const s = spots(who.length);
    this.size = s.size;
    who.forEach((w, i) => {
      const [x, y] = s.at[i], until = 5 + 9 * this.random();
      const nap = i > 0 && (s.at[i] === BED || this.random() < 0.1);
      this.cats.push({ who: w, x, y, act: { is: nap ? "nap" : "sit" }, until: nap ? until + 12 : until, joy: 0, stroked: 0, pets: 0, last: -9, lean: 0, perk: 0, gaze: [0, 0], loaf: nap ? 1 : 0, phase: i * 1.7 });
    });
  }
  /** xorshift: the same room every time it opens. */
  private random(): number {
    let x = this.rng;
    x ^= x << 13; x ^= x >>> 17; x ^= x << 5;
    this.rng = x >>> 0;
    return (this.rng >>> 8) / (1 << 24);
  }
  /** A cat's side where it stands: a little smaller at the back. */
  sizeAt(y: number): number { return this.size * (0.86 + 0.14 * clamp((y - 350) / 166, 0, 1)); }
  /** The cat under a point, the nearest one to the viewer when two overlap; -1 for none. */
  hit(x: number, y: number): number {
    let best = -1;
    this.cats.forEach((c, i) => {
      const s = this.sizeAt(c.y);
      if (Math.abs(x - c.x) <= s * 0.4 && y <= c.y + s * 0.03 && y >= c.y - s * 0.9 && (best < 0 || c.y >= this.cats[best].y)) best = i;
    });
    return best;
  }
  /** The hand moved to a point, a button `held` or not. What of its way lies on a cat strokes that cat; a hand that rests, or that turns up
   *  somewhere (it left the window, the events stopped), strokes nothing. Returns whether a cat felt it. */
  stroke(x: number, y: number, held: boolean): boolean {
    const from = this.t - this.handAt <= GAP_S ? this.hand : null;
    this.hand = [x, y]; this.handAt = this.t;
    if (!from) return false;
    const d = Math.hypot(x - from[0], y - from[1]);
    if (d < 0.4 || d > GAP_D) return false;
    const n = Math.ceil(d / 6);
    let felt = false;
    for (let k = 0; k < n; k++) {
      const u = (k + 0.5) / n, i = this.hit(from[0] + (x - from[0]) * u, from[1] + (y - from[1]) * u);
      if (i >= 0) { this.pet(i, (d / n) * (held ? 1.4 : 1)); felt = true; }
    }
    return felt;
  }
  /** A press on a cat: one pat, worth a short stroke. Returns whether there was a cat. */
  pat(x: number, y: number): boolean {
    this.hand = [x, y]; this.handAt = this.t;
    const i = this.hit(x, y);
    if (i >= 0) this.pet(i, this.size * 0.56);
    return i >= 0;
  }
  /** The hand left the room. */
  leave(): void { this.hand = null; }

  private pet(i: number, d: number): void {
    const c = this.cats[i], size = this.size;
    c.joy = Math.min(1, c.joy + d / (size * 2.2)); c.stroked += d; c.last = this.t;
    // a cat that is stroked stops where it is; a sleeping one wakes once it is glad enough
    if (c.act.is === "walk" || (c.act.is === "nap" && c.joy > 0.45)) c.act = { is: "sit" };
    c.until = Math.max(c.until, this.t + 5);
    while (c.stroked >= size * 0.55) {
      const a = this.random(), b = this.random();
      c.stroked -= size * 0.55; c.pets++; this.pets++;
      if (this.hearts.length >= HEARTS) this.hearts.shift();
      this.hearts.push({ x: c.x + (a - 0.5) * size * 0.6, y: c.y - size * (0.72 + 0.2 * b), born: this.t, sway: a * 6.3, spark: c.pets % 4 === 0 });
    }
  }
  /** `dt` seconds go by. */
  tick(dt: number): void {
    dt = clamp(dt, 0, 0.1); this.t += dt;
    const now = this.t, ease = (k: number) => 1 - Math.exp(-dt * k), pull = (d: number, reach: number) => clamp(d / reach, -1, 1);
    this.hearts = this.hearts.filter((h) => now - h.born < HEART_S);
    this.cats.forEach((c, i) => {
      const size = this.sizeAt(c.y), awake = c.act.is !== "nap";
      if (now - c.last > GLOW) c.joy = Math.max(0, c.joy - FADE * dt);
      let lean = 0, perk = 0, gx = 0, gy = 0;
      if (this.hand) {
        const dx = this.hand[0] - c.x, dy = this.hand[1] - (c.y - size * 0.55), far = Math.hypot(dx, dy) / size;
        if (awake && far < 3.2) { gx = 1.1 * pull(dx, size); gy = 0.9 * pull(dy, size); }
        if (awake && far < 1.5) { perk = 1; lean = 2.5 * pull(dx, size); }
        lean += 7 * c.joy * pull(dx, size * 0.4);
      }
      c.lean += (lean - c.lean) * ease(9); c.perk += (perk - c.perk) * ease(7); c.loaf += ((awake ? 0 : 1) - c.loaf) * ease(5);
      c.gaze[0] += (gx - c.gaze[0]) * ease(12); c.gaze[1] += (gy - c.gaze[1]) * ease(12);
      if (c.act.is === "walk") {
        const to = c.act.to, dx = to[0] - c.x, dy = to[1] - c.y, d = Math.hypot(dx, dy), step = 74 * dt;
        if (d <= step) {
          const nap = to === BED || to === SUN, r = this.random();
          c.x = to[0]; c.y = to[1]; c.act = { is: nap ? "nap" : "sit" }; c.until = now + (nap ? 14 + 10 * r : 6 + 8 * r);
        } else { c.x += (dx / d) * step; c.y += (dy / d) * step; }
      } else if (now >= c.until && c.joy <= HAPPY) this.next(i);
    });
  }
  /** What a cat does once it is done with what it did: a stroll to a free spot, a nap, or a while longer where it is. In a crowd nobody strolls. */
  private next(i: number): void {
    const c = this.cats[i], r = this.random(), was = c.act.is;
    c.until = this.t + 6 + 8 * this.random(); c.act = { is: "sit" };
    if (was !== "nap" && r > 0.75) { c.act = { is: "nap" }; c.until += 8; return; }
    if (this.still || this.cats.length > 8 || r > 0.55) return;
    const to = OWN[Math.min(OWN.length - 1, Math.floor(this.random() * OWN.length))];
    const taken = this.cats.some((o, j) => { const [x, y] = o.act.is === "walk" ? o.act.to : [o.x, o.y]; return j !== i && Math.hypot(x - to[0], (y - to[1]) * 1.4) < this.size * 0.95; });
    if (!taken && (c.x !== to[0] || c.y !== to[1])) c.act = { is: "walk", to };
  }
  /** The cat petted last, while it is happy. */
  gladdest(): Cat | null {
    let best: Cat | null = null;
    for (const c of this.cats) if (c.joy > HAPPY && (!best || c.last > best.last || (c.last === best.last && c.joy >= best.joy))) best = c;
    return best;
  }
  /** How a cat is drawn now. */
  fx(c: Cat): Fx {
    const t = this.t + c.phase, f: Fx = { dx: 0, dy: 0, sx: 1 + 0.08 * c.loaf, sy: 1 + 0.045 * c.perk * (1 - c.joy) - 0.15 * c.loaf, lean: c.lean, tail: 0, gaze: c.gaze, smile: c.joy > HAPPY };
    if (this.still) return f;
    f.sy += c.act.is === "nap" ? 0.022 * Math.sin(t * 1.4) : 0.01 * Math.sin(t * 2.1);
    f.dx = 0.38 * c.joy * Math.sin(t * 41); f.tail = 9 * c.joy * Math.sin(t * 3.4);
    if (c.act.is === "walk") { const s = Math.sin(t * 8.5); f.dy = -3.2 * Math.abs(s); f.lean += 2.5 * s + (c.act.to[0] > c.x ? 2 : -2); }
    return f;
  }
}

/** The room's cats: every bot, the one the person was with first. */
export function whoOf(bots: readonly { id: string; name: string; look?: number; color?: string }[], first?: string | null): Who[] {
  const all = bots.map((b) => ({ id: b.id, name: b.name, look: b.look ?? 0, color: b.color ?? "" }));
  const i = all.findIndex((b) => b.id === first);
  if (i > 0) all.unshift(...all.splice(i, 1));
  return all;
}
