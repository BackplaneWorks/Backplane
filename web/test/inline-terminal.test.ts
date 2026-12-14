import { describe, expect, test } from "bun:test";
import {
  formatTermState,
  INLINE_TERM_COLLAPSED_ROWS,
  INLINE_TERM_EXPANDED_ROWS,
  inlineTermRows,
  isTermLive,
  TERM_FOCUS_EVENT,
  TerminalSwitchState,
  termStateTone,
} from "../src/viewers/terminal-state";

describe("inline terminal state helpers", () => {
  test("recognizes live vs ended terminal states", () => {
    expect(isTermLive("")).toBe(true);
    expect(isTermLive("running")).toBe(true);
    expect(isTermLive("done 0")).toBe(true);
    expect(isTermLive("stopped")).toBe(false);
    expect(isTermLive("exited 0")).toBe(false);
    expect(isTermLive("exited 1")).toBe(false);
    expect(isTermLive("failed to start")).toBe(false);
  });

  test("maps terminal states to status tones and readable labels", () => {
    expect(termStateTone("running")).toBe("ok");
    expect(termStateTone("done 0")).toBe("ok");
    expect(termStateTone("exited 0")).toBe("dim");
    expect(termStateTone("exited 1")).toBe("bad");
    expect(termStateTone("stopped")).toBe("bad");
    expect(termStateTone("failed to start")).toBe("bad");

    expect(formatTermState("")).toBe("Running");
    expect(formatTermState("running")).toBe("Running");
    expect(formatTermState("stopped")).toBe("Stopped");
    expect(formatTermState("failed to start")).toBe("Failed");
    expect(formatTermState("done 0")).toBe("Done (0)");
    expect(formatTermState("exited 2")).toBe("Exited (2)");
  });

  test("computes collapsed and expanded inline terminal row heights", () => {
    expect(inlineTermRows(false)).toBe(INLINE_TERM_COLLAPSED_ROWS);
    expect(inlineTermRows(false, 24)).toBe(INLINE_TERM_COLLAPSED_ROWS);
    expect(inlineTermRows(false, 6)).toBe(6);
    expect(inlineTermRows(false, 2)).toBe(4);

    expect(inlineTermRows(true)).toBe(INLINE_TERM_EXPANDED_ROWS);
    expect(inlineTermRows(true, 12)).toBe(INLINE_TERM_EXPANDED_ROWS);
    expect(inlineTermRows(true, 30)).toBe(30);
    expect(inlineTermRows(true, 99)).toBe(40);
  });

  test("remembers handed-off session titles in TerminalSwitchState", () => {
    const sw = new TerminalSwitchState();
    sw.rememberKey("t1");
    sw.rememberKey("card-1", "Build & test");
    sw.rememberKey("s2");

    expect(sw.labelFor("t1", "t1", 0)).toBe("Primary");
    expect(sw.labelFor("card-1", "t1", 1)).toBe("Build & test");
    expect(sw.labelFor("s2", "t1", 2)).toBe("Shell 3");
    expect(TERM_FOCUS_EVENT).toBe("bp-term-focus-key");
  });
});
