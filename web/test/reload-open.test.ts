import { describe, expect, test } from "bun:test";
import { beginEarlyOpen, EarlyPushBuffer, pickEarlyOpenThread, settleEarlyOpen } from "../src/reload-open";

describe("reload-open: speculative thread.open(bp.lastThread) beside shell.sync", () => {
  const baseGuard = {
    hasOpen: true,
    selectedThreadId: "",
    homeProjectId: "",
    selectedSwarmId: "",
    urlHash: "",
    urlSearch: "",
    savedLastThread: "t1",
  };

  test("speculates only when nothing else is asked for (blocks hash, pop-out, swarm, project home, thread query, already-selected)", () => {
    expect(pickEarlyOpenThread(baseGuard)).toBe("t1");
    expect(pickEarlyOpenThread({ ...baseGuard, hasOpen: false })).toBe("");
    expect(pickEarlyOpenThread({ ...baseGuard, savedLastThread: "" })).toBe("");
    expect(pickEarlyOpenThread({ ...baseGuard, selectedThreadId: "t2" })).toBe("");
    expect(pickEarlyOpenThread({ ...baseGuard, homeProjectId: "p1" })).toBe("");
    expect(pickEarlyOpenThread({ ...baseGuard, selectedSwarmId: "r1" })).toBe("");
    expect(pickEarlyOpenThread({ ...baseGuard, urlHash: "#viewer=abc" })).toBe("");
    expect(pickEarlyOpenThread({ ...baseGuard, urlHash: "#thread=t2" })).toBe("");
    expect(pickEarlyOpenThread({ ...baseGuard, urlSearch: "?thread=t2" })).toBe("");
    expect(pickEarlyOpenThread({ ...baseGuard, urlSearch: "?mode=wasm" })).toBe("");
  });

  test("reuses the single in-flight thread.open when shell.sync confirms the saved thread (1 RPC, never 2)", async () => {
    let openCalls = 0;
    const unsubs: unknown[] = [];
    const pushes = new EarlyPushBuffer();
    const early = beginEarlyOpen(
      "t1",
      (async () => {
        openCalls++;
        return { sub: 42, thread: "t1" };
      })(),
      pushes,
    );
    const reused = settleEarlyOpen(early, "t1", true, (sub) => unsubs.push(sub), pushes);
    expect(reused).toBe(early.promise);
    const res = await reused;
    expect(res).toEqual({ sub: 42, thread: "t1" });
    expect(openCalls).toBe(1);
    expect(unsubs).toEqual([]);
  });

  test("buffers entry + turn + paras pushes that arrive after early thread.open and before shell.sync, then replays them in order", async () => {
    const pushes = new EarlyPushBuffer();
    let resolveOpen!: (v: { sub: number; entries: string[] }) => void;
    const early = beginEarlyOpen(
      "t1",
      new Promise<{ sub: number; entries: string[] }>((r) => { resolveOpen = r; }),
      pushes,
    );

    // 1. thread.open answers BEFORE shell.sync finishes (selectedThreadId is still "")
    resolveOpen({ sub: 7, entries: ["m1"] });
    await early.promise;

    // 2. Hub pushes entry, turn, paras for t1 while shell.sync is still in flight
    expect(pushes.capture("entry", { thread: "t1", entry: { id: "m2", text: "streamed final" } })).toBe(true);
    expect(pushes.capture("turn", { thread: "t1", state: "idle" })).toBe(true);
    expect(pushes.capture("paras", { thread: "t1", sub: 7, paras: [{ id: "p1", text: "para" }] })).toBe(true);
    // Unrelated thread or non-thread event is ignored
    expect(pushes.capture("entry", { thread: "t2", entry: { id: "other" } })).toBe(false);
    expect(pushes.capture("theme", { thread: "t1" })).toBe(false);

    // 3. shell.sync finishes, openThread applies res, then replays buffered pushes
    const unsubs: unknown[] = [];
    const reused = settleEarlyOpen(early, "t1", true, (s) => unsubs.push(s), pushes);
    expect(reused).toBe(early.promise);
    const replayed = pushes.take("t1");
    expect(replayed.map((x) => x.event)).toEqual(["entry", "turn", "paras"]);
    expect((replayed[0].payload.entry as { id: string }).id).toBe("m2");
    expect(replayed[1].payload.state).toBe("idle");
    expect(replayed[2].payload.sub).toBe(7);
    // Buffer is empty after take
    expect(pushes.take("t1")).toEqual([]);
    expect(unsubs).toEqual([]);
  });

  test("discards buffered pushes and ends subscription when shell.sync picks another thread or project home/swarm is active", async () => {
    const pushes = new EarlyPushBuffer();
    const unsubs: unknown[] = [];
    const early = beginEarlyOpen("t1", Promise.resolve({ sub: 99 }), pushes);
    expect(pushes.capture("entry", { thread: "t1", entry: { id: "m2" } })).toBe(true);

    const reused = settleEarlyOpen(early, "t2", true, (sub) => unsubs.push(sub), pushes);
    expect(reused).toBeNull();
    expect(pushes.take("t1")).toEqual([]);
    await Promise.resolve();
    expect(unsubs).toEqual([99]);
  });

  test("attaches catch at creation so an older hub rejecting unknown thread before shell.sync never causes unhandledrejection", async () => {
    let unhandled = 0;
    const onUnhandled = () => { unhandled++; };
    process.on("unhandledRejection", onUnhandled);
    try {
      const pushes = new EarlyPushBuffer();
      const early = beginEarlyOpen<{ sub?: number }>("gone-thread", Promise.reject(new Error("unknown thread")), pushes);
      // Delay before settleEarlyOpen (simulating slow shell.sync)
      await new Promise((r) => setTimeout(r, 15));
      const unsubs: unknown[] = [];
      expect(settleEarlyOpen(early, "t2", true, (s) => unsubs.push(s), pushes)).toBeNull();
      await new Promise((r) => setTimeout(r, 10));
      expect(unhandled).toBe(0);
      expect(unsubs).toEqual([]);
    } finally {
      process.off("unhandledRejection", onUnhandled);
    }
  });
});
