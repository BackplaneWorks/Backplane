import { describe, expect, test } from "bun:test";
import { dedupeLaunchedThreads, launchedThreadLabel } from "../src/launched";

describe("launched thread pills", () => {
  test("deduplicates by threadId and preserves order with clean fallbacks", () => {
    const out = dedupeLaunchedThreads([
      {
        threadId: "t1",
        title: "Fix rail",
        projectName: "Board",
        label: "%Board · Fix rail",
        url: "backplane://thread/t1",
      },
      {
        threadId: "t1",
        title: "Duplicate",
        label: "%Board · Duplicate",
        url: "backplane://thread/t1",
      },
      {
        threadId: "L1~t2",
        title: "Remote build",
        projectName: "Backplane",
        machine: "mac-mini",
      },
      {
        threadId: "",
        title: "Ignored",
      },
    ]);

    expect(out).toHaveLength(2);
    expect(out[0]).toMatchObject({
      threadId: "t1",
      label: "%Board · Fix rail",
      url: "backplane://thread/t1",
    });
    expect(out[1]).toMatchObject({
      threadId: "L1~t2",
      label: "%Backplane · Remote build · ~mac-mini",
      url: "backplane://thread/L1~t2",
    });
  });

  test("formats fallback labels cleanly when project or title is missing", () => {
    expect(launchedThreadLabel({ threadId: "t9", title: "Only title" })).toBe("Only title");
    expect(launchedThreadLabel({ threadId: "t9", title: "", projectName: "Core" })).toBe("%Core · t9");
    expect(launchedThreadLabel({ threadId: "t9", title: "" })).toBe("t9");
  });
});
