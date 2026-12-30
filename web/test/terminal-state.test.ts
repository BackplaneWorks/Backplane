import { describe, expect, test } from "bun:test";
import { shellOver, TerminalSwitchState } from "../src/viewers/terminal-state";
import { rowBesideCursor } from "../src/viewers/terminal-line";

describe("TerminalSwitchState", () => {
  test("gates input while switching until selected shell snapshot resolves", () => {
    const st = new TerminalSwitchState();
    const g1 = st.beginSelect("t1");
    expect(st.canSendInput()).toBe(false);
    expect(st.resolveWatch(g1, "t1")).toBe(true);
    expect(st.canSendInput()).toBe(true);

    // Switching to s2 immediately gates input before s2's snapshot arrives.
    const g2 = st.beginSelect("s2");
    expect(st.activeKey).toBe("s2");
    expect(st.canSendInput()).toBe(false);

    // A stale watch reply for t1 is rejected and does not unlock input.
    expect(st.resolveWatch(g1, "t1")).toBe(false);
    expect(st.canSendInput()).toBe(false);

    // Once s2's snapshot resolves, input unlocks for s2.
    expect(st.resolveWatch(g2, "s2")).toBe(true);
    expect(st.canSendInput()).toBe(true);
  });

  test("delayed + New reply does not override a subsequent explicit shell selection", () => {
    const st = new TerminalSwitchState();
    const g1 = st.beginSelect("t1");
    st.resolveWatch(g1, "t1");
    const g2 = st.beginSelect("s2");
    st.resolveWatch(g2, "s2");

    // User clicks + New (in-flight term.new)
    const gNew = st.beginSelect();
    expect(st.canSendInput()).toBe(false);

    // Before + New resolves, user explicitly selects t1 from the dropdown.
    const gPick = st.beginSelect("t1");
    expect(st.resolveWatch(gPick, "t1")).toBe(true);
    expect(st.activeKey).toBe("t1");
    expect(st.canSendInput()).toBe(true);

    // Delayed + New reply arrives with s3: must be remembered in picker,
    // must NOT override activeKey ("t1"), and must NOT disrupt inputReady.
    expect(st.resolveNew(gNew, "s3")).toEqual({ applied: false, prevKey: "" });
    expect(st.activeKey).toBe("t1");
    expect(st.canSendInput()).toBe(true);
    expect(st.knownKeys).toContain("s3");
  });

  test("preserves prior key for unwatch on + New and recovers prior shell when + New fails", () => {
    const st = new TerminalSwitchState();
    const g1 = st.beginSelect("t1");
    st.resolveWatch(g1, "t1");

    // + New succeeds -> returns prevKey "t1" so caller unwatches it.
    const gNewOk = st.beginSelect();
    expect(st.resolveNew(gNewOk, "s2")).toEqual({ applied: true, prevKey: "t1" });
    expect(st.resolveWatch(gNewOk, "s2")).toBe(true);
    expect(st.canSendInput()).toBe(true);

    // + New fails -> caller re-attaches prior key "s2" under same generation and restores input.
    const priorKey = st.activeKey;
    const gNewFail = st.beginSelect();
    expect(st.canSendInput()).toBe(false);
    expect(st.isCurrent(gNewFail)).toBe(true);
    expect(st.resolveWatch(gNewFail, priorKey)).toBe(true);
    expect(st.activeKey).toBe("s2");
    expect(st.canSendInput()).toBe(true);
  });
});

import { machineSession, startMachineSession } from "../src/viewers/terminal-state";
test("paired terminal requires a remote session for the requested owner", () => {
  for (const reply of [{}, {key:"desk"}, {on:"desk", key:"desk~local"}, {on:"other", key:"desk~rterm:1"}, {on:"desk", key:"other~rterm:1"}])
    expect(machineSession("desk",reply)).toBe("");
  expect(machineSession("desk",{on:"desk",key:"desk~rterm:1"})).toBe("desk~rterm:1");
});

test("unavailable or refused transport cannot create a local shell or attach a mismatched session", async () => {
  const methods: string[] = [];
  const refused = async (method: string) => { methods.push(method); throw Error("unknown method"); };
  for (const [link, supported] of [["desk", false], ["", true], ["desk~other", true]] as const) {
    await expect(startMachineSession(link, supported, 80, 24, refused)).rejects.toThrow("unavailable");
  }
  expect(methods).toEqual([]);
  await expect(startMachineSession("desk", true, 80, 24, refused)).rejects.toThrow("unknown method");
  await expect(startMachineSession("desk", true, 80, 24, async (m) => {
    methods.push(m);
    return {on:"desk", key:"other~rterm:2"};
  })).rejects.toThrow("destination mismatch");
  expect(methods).toEqual(["machine.term.new","machine.term.new"]);
});

describe("a terminal whose page loses the connection", () => {
  test("takes nothing until the same shell has answered, and an answer from before is for nobody", () => {
    const st = new TerminalSwitchState();
    const g1 = st.beginSelect("s:p:1");
    st.rememberKey("t1");
    st.resolveWatch(g1, "s:p:1");
    const under_way = st.beginSelect("s:p:1");
    st.lineLost();
    expect([st.canSendInput(), st.activeKey]).toEqual([false, "s:p:1"]);
    expect(st.resolveWatch(under_way, "s:p:1")).toBe(false);
    expect(st.canSendInput()).toBe(false);
    const g2 = st.beginSelect(st.activeKey);
    expect(st.resolveWatch(g2, "s:p:1")).toBe(true);
    expect([st.canSendInput(), st.knownKeys]).toEqual([true, ["s:p:1", "t1"]]);
    st.forgetKey("s:p:1");
    expect(st.knownKeys).toEqual(["t1"]);
  });

  test("a shell is over when the hub does not know it or says how it ended, not when the hub is not ready", () => {
    expect([{}, { state: "running" }, { state: "done 1" }].map(shellOver)).toEqual([false, false, false]);
    expect([{ state: "exited 0" }, { state: "stopped" }, new Error("no such terminal")].map(shellOver)).toEqual([true, true, true]);
    expect([new Error("terminals are not available"), new Error("Connection closed")].map(shellOver)).toEqual([false, false]);
  });

  test("the notice stands beside the cursor's row and on the screen", () => {
    expect([[24, 0], [24, 10], [24, 23], [24, 90], [24, -3], [1, 0]].map(([rows, at]) => rowBesideCursor(rows, at))).toEqual([1, 11, 22, 22, 1, 0]);
  });
});
