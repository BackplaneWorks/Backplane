import { describe, expect, test } from "bun:test";
import { parsePauseNotice } from "../src/budget-notice";
import {
  FOLD_DETAIL_MAX,
  formatFoldDetail,
  formatFoldLabel,
  isFoldableEntry,
  isSteerEntry,
  steerBody,
  type EntryItem,
} from "../src/chat";
import { botTagLabel, botTagTip } from "../src/sidebar";
import {
  compactUnpricedNote,
  sparkBarHeight,
  sparkHeights,
  USAGE_W,
  USAGE_W_THREE,
  usageActOf,
  usageMeterTone,
  usageModelColor,
  usagePanelWidth,
  usagePartTone,
  usageTotalsGap,
} from "../src/usage-popover";

describe("usage-popover pure helpers (GPUI usage.rs parity)", () => {
  test("panel width and totals gap scale for 1-3 columns and clamp to viewport", () => {
    expect(usagePanelWidth(1, 1200)).toBe(USAGE_W);
    expect(usagePanelWidth(2, 1200)).toBe(USAGE_W);
    expect(usagePanelWidth(3, 1200)).toBe(USAGE_W_THREE);
    expect(usagePanelWidth(3, 400)).toBe(376);
    expect(usagePanelWidth(2, 16)).toBe(0);
    expect(usageTotalsGap(1)).toBe(14);
    expect(usageTotalsGap(2)).toBe(14);
    expect(usageTotalsGap(3)).toBe(10);
  });

  test("part tones, meter tones, model colors, spark heights, unpriced note, and act ids", () => {
    expect(usagePartTone("input")).toBe("input");
    expect(usagePartTone("cread")).toBe("accent");
    expect(usagePartTone("cwrite")).toBe("queued");
    expect(usagePartTone("output")).toBe("ok");

    expect(usageMeterTone("")).toBe("accent");
    expect(usageMeterTone("warn")).toBe("warn");
    expect(usageMeterTone("bad")).toBe("bad");

    expect(usageModelColor(0)).toBe("accent");
    expect(usageModelColor(1)).toBe("input");
    expect(usageModelColor(6)).toBe("accent");

    expect(sparkBarHeight(0, 26)).toBe(1);
    expect(sparkBarHeight(0.01, 26)).toBe(2);
    expect(sparkHeights([0, 0.05, 0.5, 1, 2], 10)).toEqual([1, 2, 5, 10, 10]);

    expect(compactUnpricedNote({ unpricedNote: "2 models have no published rate: a, b" })).toBe(
      "2 models have no published rate: a, b",
    );
    expect(compactUnpricedNote({ unpriced: ["No cost data for x", "No cost data for y"] })).toBe(
      "2 models have no published rate: x, y",
    );
    expect(compactUnpricedNote({})).toBe("");

    expect(usageActOf("compact")).toBe("compact");
    expect(usageActOf("model")).toBe("model");
    expect(usageActOf("accounts")).toBe("accounts");
    expect(usageActOf("unknown")).toBeNull();
  });
});

describe("budget-notice parser (GPUI budget.rs parity)", () => {
  test("parses budget and quota pause notices and ignores null/blank", () => {
    const budget = parsePauseNotice({
      head: "Task budget of $5 reached",
      text: "Estimated spend is $5.12.",
      buttons: [
        { label: "Raise budget to $10", action: "budget-raise", value: "10", primary: true },
        { label: "Continue unlimited", action: "budget-unlimited", value: "", primary: false },
        { label: "Stop", action: "budget-stop", value: "", primary: false },
      ],
    });
    expect(budget?.head).toBe("Task budget of $5 reached");
    expect(budget?.buttons.length).toBe(3);
    expect(budget?.buttons[0]).toEqual({
      label: "Raise budget to $10",
      action: "budget-raise",
      value: "10",
      primary: true,
    });

    const quota = parsePauseNotice({
      head: "Paused at 80% of 5-hour usage limit",
      text: "Account 5-hour usage is at 82%.",
      buttons: [
        { label: "Continue anyway", action: "quota-continue", value: "", primary: true },
        { label: "Stop", action: "quota-stop", value: "", primary: false },
      ],
    });
    expect(quota?.buttons.length).toBe(2);
    expect(parsePauseNotice(null)).toBeNull();
    expect(parsePauseNotice({ head: "   " })).toBeNull();
  });
});

describe("chat tool/steer fold drawers (PR #1807 parity)", () => {
  const mkTool = (id: string, name: string, text: string): EntryItem => ({
    id,
    kind: "tool",
    text,
    at: 1000,
    tool: { name, summary: text, state: "done" },
  });
  const mkSteer = (id: string, said: string): EntryItem => ({
    id,
    kind: "note",
    label: "steer",
    tone: "info",
    text: `Steered: ${said}`,
    at: 1001,
  });
  const mkStep = (id: string, label: string): EntryItem => ({
    id,
    kind: "step",
    label,
    text: "{}",
    at: 1002,
  });

  test("identifies steers and foldable entries accurately", () => {
    const s = mkSteer("s1", "stop that");
    const t = mkTool("t1", "shell", "git status");
    const st = mkStep("d1", "Moved R1");
    const otherNote: EntryItem = { id: "n1", kind: "note", label: "antigravity", text: "auth failed", at: 1003 };
    const userMsg: EntryItem = { id: "u1", kind: "user", text: "Steered: hello", at: 1004 };

    expect(isSteerEntry(s)).toBe(true);
    expect(isSteerEntry(otherNote)).toBe(false);
    expect(isSteerEntry(userMsg)).toBe(false);
    expect(isFoldableEntry(s)).toBe(true);
    expect(isFoldableEntry(t)).toBe(true);
    expect(isFoldableEntry(st)).toBe(true);
    expect(isFoldableEntry(otherNote)).toBe(false);
    expect(isFoldableEntry(userMsg)).toBe(false);
    expect(steerBody("Steered: [Backplane] lane cut")).toBe("[Backplane] lane cut");
  });

  test("formats fold labels matching present/thread.rs", () => {
    expect(formatFoldLabel([mkSteer("s1", "a"), mkSteer("s2", "b"), mkTool("t1", "shell", "ls")])).toBe(
      "1 tool call · shell · 2 steers",
    );
    expect(formatFoldLabel([mkSteer("s1", "a")])).toBe("1 steer");
    expect(formatFoldLabel([mkSteer("s1", "a"), mkSteer("s2", "b")])).toBe("2 steers");
    expect(formatFoldLabel([mkStep("d1", "R1"), mkSteer("s1", "a")])).toBe("1 design change · 1 steer");
    expect(
      formatFoldLabel([
        mkTool("t1", "Bash", "ls"),
        mkTool("t2", "Read", "a"),
        mkTool("t3", "Edit", "b"),
        mkTool("t4", "Grep", "c"),
      ]),
    ).toBe("4 tool calls · Bash, Read, Edit, …");
  });

  test("bounds fold detail to 4000 code points", () => {
    expect(formatFoldDetail("short")).toBe("short");
    const exact = "é".repeat(FOLD_DETAIL_MAX);
    expect(formatFoldDetail(exact)).toBe(exact);
    const big = "x".repeat(FOLD_DETAIL_MAX) + "é".repeat(500);
    expect(formatFoldDetail(big)).toBe(`${"x".repeat(FOLD_DETAIL_MAX)}\n… (500 more characters)`);
  });
});

describe("sidebar crew band cat name-tag chips (PR #1837 parity)", () => {
  test("drops shared leading word prefix only when 2+ bots share it", () => {
    const all = ["Backplane-Chuddy", "Backplane-Bouncer", "Email-Whipper", "Calendar", "Backplane-"];
    expect(botTagLabel("Backplane-Chuddy", all)).toBe("Chuddy");
    expect(botTagLabel("Backplane-Bouncer", all)).toBe("Bouncer");
    expect(botTagLabel("Email-Whipper", all)).toBe("Email-Whipper");
    expect(botTagLabel("Calendar", all)).toBe("Calendar");
    expect(botTagLabel("Backplane-", all)).toBe("Backplane-");
    expect(botTagLabel("Backplane-Chuddy", ["Backplane-Chuddy"])).toBe("Backplane-Chuddy");
  });

  test("formats hover tooltip with note and purpose on its own line", () => {
    expect(botTagTip("Pebble")).toBe("Pebble");
    expect(botTagTip("Pebble", "ready")).toBe("Pebble · ready");
    expect(botTagTip("Pebble", "ready", "  Sorts the inbox.  ")).toBe("Pebble · ready\nSorts the inbox.");
    expect(botTagTip("Pebble", "", "Sorts the inbox.")).toBe("Pebble\nSorts the inbox.");
  });
});
