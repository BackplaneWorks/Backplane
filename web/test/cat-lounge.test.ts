import { describe, expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import * as m from "../src/cat-lounge-model";

const cats = (n: number): m.Who[] => Array.from({ length: n }, (_, i) => ({ id: `b${i}`, name: `Cat ${i}`, look: (i * 7) % 72, color: "" }));
/** A hand going to and fro over a cat's back for `s` seconds, 60 steps a second. */
function rub(r: m.Room, i: number, s: number): void {
  for (let k = 0; k < s * 60; k++) { const c = r.cats[i]; r.stroke(c.x + Math.sin(k * 0.12) * r.size * 0.3, c.y - r.size * 0.45, false); r.tick(1 / 60); }
}

describe("the cat lounge", () => {
  test("every number of bots has its own place inside the room, this one's in front", () => {
    for (let n = 1; n <= 120; n++) {
      const { size, at } = m.spots(n);
      expect(at.length).toBe(n);
      expect(Math.abs(at[0][0] - 480)).toBeLessThan(90);
      at.forEach((a, i) => {
        expect(a[0] - size * 0.4 >= 0 && a[0] + size * 0.4 <= m.ROOM_W && a[1] <= m.ROOM_H && a[1] >= 300).toBe(true);
        for (const b of at.slice(i + 1)) expect(Math.abs(a[0] - b[0]) > size * 0.4 || Math.abs(a[1] - b[1]) > size * 0.25).toBe(true);
      });
    }
    expect(new m.Room([]).cats).toEqual([]);
  });

  test("a stroke makes a cat happy, then purr, and it fades", () => {
    const r = new m.Room(cats(3));
    rub(r, 0, 0.5);
    expect(r.cats[0].joy).toBeGreaterThan(m.HAPPY);
    expect(r.fx(r.cats[0]).smile).toBe(true);
    rub(r, 0, 2.5);
    expect(r.cats[0].joy).toBeGreaterThan(m.PURR);
    expect(r.hearts.length).toBeGreaterThan(0);
    expect([r.cats[1].pets, r.pets === r.cats[0].pets, r.gladdest()?.who.id]).toEqual([0, true, "b0"]);
    r.leave();
    for (let i = 0; i < 360; i++) r.tick(1 / 60);
    expect([r.cats[0].joy, r.hearts.length, r.fx(r.cats[0]).smile, r.gladdest()]).toEqual([0, 0, false, null]);
  });

  test("only movement over a cat is a stroke", () => {
    let r = new m.Room(cats(1));
    const x = r.cats[0].x, y = r.cats[0].y - 60;
    for (let i = 0; i < 120; i++) { r.stroke(x, y, false); r.tick(1 / 60); }
    for (let i = 0; i < 60; i++) { r.stroke(60 + i, 120, false); r.tick(1 / 60); }
    expect(r.cats[0].joy).toBe(0); // a hand at rest, then the wall
    r.leave(); r.stroke(x - 40, y, false);
    for (let i = 0; i < 60; i++) r.tick(1 / 60);
    expect(r.stroke(x + 40, y, false)).toBe(false); // after a silence it came from elsewhere
    expect(r.stroke(x, y, false)).toBe(true);
    // one fast sweep across the cat counts for the part that lay on it
    r = new m.Room(cats(1)); r.stroke(x - 120, y, false); r.stroke(x + 120, y, false);
    const on = r.cats[0].joy * r.size * 2.2;
    expect(on > r.size * 0.7 && on < r.size * 0.95).toBe(true);
  });

  test("a press pats, and a held stroke counts for more", () => {
    const r = new m.Room(cats(2)), { x } = r.cats[0], y = r.cats[0].y - 60;
    expect([r.pat(x, y), r.pets, r.hearts.length, r.pat(20, 20)]).toEqual([true, 1, 1, false]);
    const joy = (held: boolean) => { const q = new m.Room(cats(1)); q.stroke(x - 20, y, held); q.stroke(x + 20, y, held); return q.cats[0].joy; };
    expect(joy(true)).toBeGreaterThan(joy(false));
  });

  test("a napping cat wakes when petted; alone they stroll and nap inside the room", () => {
    const r = new m.Room(cats(5));
    expect(r.cats[1].act.is).toBe("nap");
    rub(r, 1, 2);
    expect(r.cats[1].act.is).toBe("sit");
    r.leave();
    const did = new Set<string>();
    for (let i = 0; i < 60 * 240; i++) { r.tick(1 / 60); for (const c of r.cats) { did.add(c.act.is); if (c.x < 60 || c.x > 900 || c.y < 350 || c.y > 530) throw Error(`${c.who.id} left the room`); } }
    expect([...did].sort()).toEqual(["nap", "sit", "walk"]);
    const still = new m.Room(cats(5), true), at = still.cats.map((c) => c.x);
    for (let i = 0; i < 60 * 120; i++) still.tick(1 / 60);
    expect(still.cats.map((c) => c.x)).toEqual(at); // less motion: nobody strolls
  });

  test("treats, fish and catnip are chased and enjoyed", () => {
    const r = new m.Room(cats(3));
    r.setTool("treat"); expect(r.down(400, 470)).toBe(true);
    for (let i = 0; i < 60 * 4; i++) r.tick(1 / 60);
    expect(r.treats).toBeGreaterThanOrEqual(1);
    expect(r.goodies.length).toBe(0);
    expect(r.cats.some((c) => c.treats >= 1 && c.lastAct === "treat")).toBe(true);

    const f = new m.Room(cats(2));
    expect(f.cats[1].act.is).toBe("nap");
    f.setTool("fish"); f.down(m.BED[0] - 40, m.BED[1] + 10);
    for (let i = 0; i < 60 * 3; i++) f.tick(1 / 60);
    expect(f.cats[1].act.is).not.toBe("nap");
    expect(f.cats[1].joy).toBeGreaterThan(m.PURR);

    const n = new m.Room(cats(2));
    n.setTool("catnip"); n.down(480, 490);
    for (let i = 0; i < 60 * 2; i++) n.tick(1 / 60);
    expect(n.cats[0].nip).toBeGreaterThan(0);
    for (let i = 0; i < 60 * 8; i++) n.tick(1 / 60);
    expect(n.goodies.length).toBe(0);
  });

  test("the ball of yarn can be flung and cats bat it", () => {
    const r = new m.Room(cats(3)), x0 = r.yarn.x, y0 = r.yarn.y;
    expect(r.down(x0, y0 - 6)).toBe(true);
    expect(r.yarn.held).toBe(true);
    r.tick(0.02); r.moveTo(x0 + 30, y0 - 12, true);
    r.tick(0.02); r.moveTo(x0 + 60, y0 - 18, true);
    r.release();
    expect(r.yarn.held).toBe(false);
    expect(Math.hypot(r.yarn.vx, r.yarn.vy)).toBeGreaterThan(50);
    for (let i = 0; i < 60 * 5; i++) r.tick(1 / 60);
    expect(r.bats).toBeGreaterThanOrEqual(1);
    expect(r.yarn.x >= 44 && r.yarn.x <= m.ROOM_W - 44 && r.yarn.y >= m.FLOOR_Y0 && r.yarn.y <= m.FLOOR_Y1).toBe(true);
    r.setTool("yarn"); r.down(700, 450);
    expect(Math.hypot(r.yarn.vx, r.yarn.vy)).toBeGreaterThan(50);
  });

  test("the cats are the bots, the one the person was with first", () => {
    const bots = [{ id: "b1", name: "Bub", look: 3 }, { id: "b2", name: "Moss", look: 9, color: "#6fd3a0" }];
    expect(m.whoOf(bots, "b2").map((w) => w.name)).toEqual(["Moss", "Bub"]);
    expect(m.whoOf(bots, null).map((w) => w.name)).toEqual(["Bub", "Moss"]);
    expect(m.whoOf(bots, "b2")[0].color).toBe("#6fd3a0");
  });

  test("the desktop's room has the same numbers", () => {
    const rust = readFileSync(new URL("../../native/gpui/src/screens/catlounge.rs", import.meta.url), "utf8");
    for (const name of ["ROOM_W", "ROOM_H", "FLOOR_Y0", "FLOOR_Y1", "YARN_R", "MAX_GOODIES", "NIP_LIFE", "CRUMB_S", "HAPPY", "PURR", "GLOW", "FADE", "GAP_S", "GAP_D", "HEART_S", "HEARTS"] as const) {
      expect([name, Number(new RegExp(`const ${name}: \\w+ = ([\\d.]+)`).exec(rust)?.[1])]).toEqual([name, m[name]]);
    }
    for (const name of ["BED", "SUN", "YARN_HOME"] as const) expect(rust).toContain(`const ${name}: (f32, f32) = (${m[name][0]}., ${m[name][1]}.)`);
  });
});
