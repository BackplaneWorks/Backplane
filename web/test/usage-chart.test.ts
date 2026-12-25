import { describe, expect, test } from "bun:test";
import { clockOf, curve, headOf, human, momentOf, nearOf, parseUsage, percent, readAt, spanOf, stepFrom, ticksFor } from "../src/usage-chart-model";
import { parseAccountsPage } from "../src/accounts-model";

// An answer shaped as the hub's (native/host/src/settings/usage_history.rs `view`); the desktop's tests read the same one (screens/usage_chart.rs).
const WIRE = {
  now: 18_000, frame: "5h", frames: ["5h", "24h", "7d"], tz: [[0, -18_000]], hint: "",
  groups: [
    { id: "300", label: "5-hour", unit: "%", max: 100, yticks: [[0, "0%"], [100, "100%"]], from: 0, to: 20_000, xticks: [[3600, "20:00"], [7200, "21:00"], [10_800, "22:00"]], series: [
      { id: "a/300", ids: ["a/300", "b/300"], provider: "claude", name: "Claude", who: "a@example.com", slot: 1, main: true, text: "40%", tone: "ok", reset: 19_000, resets: "resets in 17m", pace: "", note: "", out_at: 0,
        segs: [{ reset: 7200, pts: [[0, 10, 0, 0], [3600, 30, 20, 20], [7200, 50, 20, 40]] }, { reset: 19_000, pts: [[9000, 40, 0, 40]] }], resets_at: [7200], proj: [[9000, 40], [19_000, 60]] },
    ] },
    { id: "tokens", label: "Tokens", unit: "tokens", step: 900, max: 4000, yticks: [], from: 0, to: 18_500, xticks: [], series: [
      { id: "claude:/tokens", ids: ["claude:/tokens"], provider: "claude", name: "Claude", slot: 1, main: true, segs: [{ reset: 0, pts: [[15_750, 1000, 0, 2], [16_650, 3000, 0, 4]] }], proj: [[16_650, 3000], [18_000, 500]] },
    ] },
  ],
};
const c = parseUsage(WIRE)!, five = c.groups[0], tokens = c.groups[1], a = five.series[0];

describe("usage over time", () => {
  test("a hub from before the charts answers with its accounts: nothing is drawn", () => {
    expect(parseUsage({ profiles: [], people: [] })).toBeNull();
    expect(parseUsage({ now: 1, groups: [] })!.groups).toEqual([]);
    expect(parseUsage(null)).toBeNull();
  });
  test("a line is read between its readings, at a lone one and ahead, never in a gap", () => {
    expect(readAt(a, 3600, 1)).toEqual({ y: 30, d: 20, reset: 7200, ahead: false });
    expect(readAt(a, 5400, 1)!.y).toBeCloseTo(40, 6);
    const eased = readAt(a, 1800, 1)!.y; expect(eased > 10 && eased < 20).toBe(true);
    expect(readAt(a, 8100, 60)).toBeNull();
    expect(readAt(a, 8950, 60)!.y).toBe(40);
    expect(readAt(a, 14_000, 60)).toEqual({ y: 50, d: 0, reset: 19_000, ahead: true });
    expect(readAt(a, 19_500, 60)).toBeNull();
  });
  test("the middle of a gap reads nothing on a long chart too", () => {
    const day = 86_400, week = parseUsage({ now: 7 * day, frame: "7d", groups: [{ id: "300", from: 0, to: 7 * day, series: [{ ids: ["a"], segs: [{ reset: 0, pts: [[0, 1, 0, 0], [7200, 2, 0, 0]] }, { reset: 0, pts: [[14_400, 3, 0, 0], [21_600, 3, 0, 0]] }] }] }] })!.groups[0];
    expect([nearOf(five), nearOf(week)]).toEqual([600, 3024]);
    expect(readAt(week.series[0], 10_800, nearOf(week))).toBeNull(); expect(readAt(week.series[0], 8000, nearOf(week))).not.toBeNull();
  });
  test("the curve passes each reading with handles a third of the way along, and its wash closes at the foot", () => {
    expect(curve(five, a.segs[0], 200, 100)).toBe("M0 90C12 90 24 76.67 36 70C48 63.33 60 56.67 72 50");
    expect(curve(five, a.segs[0], 200, 100, true)).toEndWith("L72 100L0 100Z");
  });
  test("tokens are read a whole step at a time", () => {
    expect(momentOf(tokens, 16_000, c.now)).toBe(15_750); expect(momentOf(tokens, 17_900, c.now)).toBe(18_000); expect(momentOf(five, 123, c.now)).toBe(123);
    expect(headOf(c, tokens, 15_750, "now")).toBe("Dec 31 23:15 – 23:30"); expect(headOf(c, tokens, 18_000, "now")).toBe("Jan 1 00:00 – now");
  });
  test("the step a clock change falls in is named by its own ends", () => {
    // New York, 6 hours by the clock: seven from midnight on the first of November, five on the eighth of March
    const at = (now: number, tz: number[][]) => ({ ...c, now, tz: tz as [number, number][] }), six = { ...tokens, step: 21_600 };
    const autumn = [[0, -14_400], [1_793_512_800, -18_000]], spring = [[0, -18_000], [1_772_953_200, -14_400]];
    expect(headOf(at(1_793_600_000, autumn), six, 1_793_518_200, "now")).toBe("Nov 1 00:00 – 06:00"); expect(headOf(at(1_793_527_200, autumn), six, 1_793_527_200, "now")).toBe("Nov 1 00:00 – now");
    expect(headOf(at(1_773_000_000, spring), six, 1_772_955_000, "now")).toBe("Mar 8 00:00 – 06:00"); expect(headOf(at(1_772_960_400, spring), six, 1_772_960_400, "now")).toBe("Mar 8 00:00 – now");
  });
  test("an arrow key stops at a reading that stands alone between two of its steps", () => {
    const day = 86_400, now = 7 * day, lone = now - 5400;
    const week = parseUsage({ now, frame: "7d", groups: [{ id: "300", from: 0, to: 7.4 * day, series: [{ ids: ["a"], segs: [{ reset: 0, pts: [[0, 1, 0, 0], [6 * day, 2, 0, 0]] }, { reset: 0, pts: [[lone, 3, 0, 0]] }] }] }] })!.groups[0];
    const at = (t: number): number => t / (7.4 * day), end = at(now), one = stepFrom(week, week.series, end, -1);
    expect(one).toBeCloseTo(at(lone), 9); expect(readAt(week.series[0], one * 7.4 * day, nearOf(week))!.y).toBe(3);
    expect(stepFrom(week, week.series, one, -1)).toBeCloseTo(one - 1 / 60, 9); expect(stepFrom(week, week.series, one - 1 / 90, 1)).toBeCloseTo(one, 9); expect(stepFrom(week, week.series, 0.5, 1)).toBeCloseTo(0.5 + 1 / 60, 9);
  });
  test("moments are in the hub's zone", () => { expect(clockOf(c, 5400)).toBe("Dec 31 20:30"); });
  test("ticks thin out as the chart narrows and leave now its room", () => {
    expect(ticksFor(five, c.now, 800).length).toBe(3); expect(ticksFor(five, c.now, 200).length).toBe(2); expect(ticksFor(five, c.now, 0)).toEqual([]);
  });
  test("numbers read short", () => { expect([percent(7.25), percent(62.4), percent(100), human(1_234_567), human(940), spanOf(7980), spanOf(200_000), spanOf(20)]).toEqual(["7.3%", "62%", "100%", "1.2M", "940", "2h 13m", "2d 7h", "1m"]); });
  test("an account's row knows its windows' lines, and an older hub's row has none", () => {
    const row = (x: object) => parseAccountsPage({ own: [{ id: "", provider: "claude", bars: [{ name: "5h", text: "40% used", tone: "ok", window: "300" }], ...x }] }).own[0].bars[0].line;
    expect(row({ hist: "claude:ab" })).toBe("claude:ab/300"); expect(row({})).toBe("");
  });
});
