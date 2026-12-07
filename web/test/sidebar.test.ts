import { describe, expect, mock, test } from "bun:test";
import { readFileSync } from "node:fs";
import { join } from "node:path";

mock.module("virtual:i18n", () => ({ CATALOGS: {} }));
const {
  statusPillOf,
  isSwarmVisibleUnderProject,
  moveTargets,
  homeBannerState,
  inboxMetaParts,
  agendaMetaText,
  sectionTabOf,
  deriveSideTabs,
  defaultPaneSize,
  formatPaneSizes,
  resizePanePair,
  botMoodWord,
  botEffectiveMood,
  botNeedsAttention,
  crewDockSummary,
  crewTopPlan,
  CHATS,
  SIDEBAR_CACHE_KEY,
  loadSidebarCache,
  saveSidebarCache,
  clearSidebarCache,
} = await import("../src/sidebar");

const root = join(import.meta.dir, "..");
const sidebarSrc = readFileSync(join(root, "src/sidebar.ts"), "utf8");
const appSrc = readFileSync(join(root, "src/app.ts"), "utf8");
const shellCss = readFileSync(join(root, "src/shell.css"), "utf8");

describe("SidebarView Crew / Inbox / Bench + Status Pills + Snooze", () => {
  test("statusPillOf produces unmistakable icon+word pills from hub label/tone and word/want", () => {
    expect(statusPillOf({ label: "Approve", tone: "bad" })).toEqual({ icon: "!", label: "Approve", tone: "bad" });
    expect(statusPillOf({ label: "Input", tone: "bad" })).toEqual({ icon: "?", label: "Input", tone: "bad" });
    expect(statusPillOf({ label: "Failed", tone: "bad" })).toEqual({ icon: "×", label: "Failed", tone: "bad-out" });
    expect(statusPillOf({ label: "Working", tone: "run" })).toEqual({ icon: "▸", label: "Working", tone: "run" });
    expect(statusPillOf({ label: "Waiting", tone: "wait" })).toEqual({ icon: "◌", label: "Waiting", tone: "wait" });
    expect(statusPillOf({ label: "Done", tone: "ok" })).toEqual({ icon: "✓", label: "Done", tone: "ok" });
    expect(statusPillOf({ wake: "t1|off" })).toEqual({ icon: "◷", label: "Snoozed", tone: "dim" });
    // Fallback without hub label/tone
    expect(statusPillOf({ word: "needs", want: "question" })).toEqual({ icon: "?", label: "Input", tone: "bad" });
    expect(statusPillOf({ word: "running" })).toEqual({ icon: "▸", label: "Working", tone: "run" });
    expect(statusPillOf({ word: "done" })).toEqual({ icon: "✓", label: "Done", tone: "ok" });
    expect(statusPillOf({ word: "idle" })).toBeNull();
  });

  test("Quick chats: New chat in the header and the Chats head, Move to project on a chat row, own projects only", () => {
    expect(CHATS).toBe("chats");
    expect(sidebarSrc).toContain('"sidebar-new-chat"');
    expect(sidebarSrc).toContain('"section-new-chat"');
    expect(sidebarSrc).toContain("`move-row-${row.id}`");
    const got = moveTargets([
      { id: "p2", title: "psu" }, { id: "chats", title: "Chats" }, { id: "scratch", title: "Scratch" }, { id: "L~p9", title: "far" }, { id: "p1", title: "Amp" },
    ]);
    expect(got.map((p) => p.id)).toEqual(["p1", "p2"]);
  });

  test("The crew lives in the top bar (not the sidebar's foot) and stacked panes sit directly under search", () => {
    expect(sidebarSrc).toContain('this.crewEl.className = "bp-crew-top bp-hidden"');
    expect(sidebarSrc).toContain("this.el.append(hostRow, head, this.homeBanner, this.fleetBanner, this.listEl, footer)");
    expect(sidebarSrc).not.toContain("bp-crew-dock");
    expect(sidebarSrc).not.toContain("bp-bots-group");
    // app.ts hands SidebarView the top bar's slot, first in the right group, and can unfold the sidebar for "Crew ›"
    expect(appSrc).toContain("topRight.append(crewHost, focusBtn, impBtn, cmdBox, settingsBtn)");
    expect(appSrc).toContain("}, crewHost);");
    expect(appSrc).toContain("onShowSidebar:");
  });

  test("The top bar's crew pill shows whoever asks, then whoever works, and counts the rest (GPUI crewbar.rs top_plan)", () => {
    expect(crewTopPlan([])).toEqual({ faces: [], more: 0, hiddenAsks: false });
    expect(crewTopPlan(["idle", "work"])).toEqual({ faces: [1, 0], more: 0, hiddenAsks: false });
    expect(crewTopPlan(["idle", "sleep", "wait", "work", "idle", "idle"])).toEqual({ faces: [2, 3, 0], more: 3, hiddenAsks: false });
    expect(crewTopPlan(["wait", "error", "wait", "wait", "idle"])).toEqual({ faces: [0, 1, 2], more: 2, hiddenAsks: true });
    expect(crewTopPlan(["wait", "idle"], 1)).toEqual({ faces: [0], more: 1, hiddenAsks: false });
  });

  test("Mode tabs (Focus | Projects | Crew), sectionTabOf, and worded crew dock summary work cleanly", () => {
    expect(sectionTabOf({ id: "needs" })).toBe("focus");
    expect(sectionTabOf({ id: "running" })).toBe("focus");
    expect(sectionTabOf({ id: "waiting" })).toBe("focus");
    expect(sectionTabOf({ id: "recent" })).toBe("focus");
    expect(sectionTabOf({ id: "agenda" })).toBe("focus");
    expect(sectionTabOf({ id: "stale" })).toBe("focus");
    expect(sectionTabOf({ id: "bub" })).toBe("");
    expect(sectionTabOf({ id: "pinned" })).toBe("projects");
    expect(sectionTabOf({ id: "active" })).toBe("projects");
    expect(sectionTabOf({ id: "custom", tab: "focus" })).toBe("focus");

    const derived = deriveSideTabs(
      [
        { id: "needs", kind: "threads", title: "Needs you", count: 7, rows: [] },
        { id: "running", kind: "threads", title: "Running", count: 4, rows: [] },
        { id: "active", kind: "projects", title: "Recent", count: 10, rows: [] },
        { id: "all", kind: "projects", title: "All projects", count: 31, rows: [] },
      ],
      [
        { id: "b0", name: "Bub", thread: "t0", uber: true, mood: "sleep" },
        { id: "b1", name: "ada", thread: "t1", mood: "wait" },
        { id: "b2", name: "mochi", thread: "t2", mood: "idle" },
      ],
    );
    expect(derived).toEqual([
      { id: "crew", title: "Crew", count: 1, tone: "bad", open: true, size: 20 },
      { id: "focus", title: "Focus", count: 7, tone: "bad", open: true, size: 40 },
      { id: "projects", title: "Projects", count: 41, tone: "", open: true, size: 40 },
    ]);

    expect(botMoodWord("wait")).toEqual({ word: "asks", tone: "bad" });
    expect(botMoodWord("work")).toEqual({ word: "working", tone: "run" });
    expect(botMoodWord("sleep")).toEqual({ word: "resting", tone: "dim" });
    expect(crewDockSummary([
      { id: "b0", name: "Bub", thread: "t0", uber: true, mood: "sleep" },
      { id: "b1", name: "ada", thread: "t1", mood: "wait" },
      { id: "b2", name: "mochi", thread: "t2", mood: "idle" },
    ])).toEqual({ text: "ada asks", tone: "bad" });
    expect(crewDockSummary([
      { id: "b0", name: "Bub", thread: "t0", uber: true, mood: "sleep" },
      { id: "b1", name: "ada", thread: "t1", mood: "idle" },
      { id: "b2", name: "mochi", thread: "t2", mood: "idle" },
      { id: "b3", name: "pcb-cat", thread: "t3", mood: "idle" },
    ])).toEqual({ text: "+3 bots", tone: "dim" });
  });

  test("Supports Running + foldable Snoozed sections, hover Snooze/Wake/Settle, and hardware icons", () => {
    expect(sidebarSrc).toContain('sec.id === "running"');
    expect(sidebarSrc).toContain("row.snooze");
    expect(sidebarSrc).toContain("row.wake");
    expect(sidebarSrc).toContain("this.cb.onSnoozeRow?.(opt.value)");
    expect(sidebarSrc).toContain("const hasSettle = Boolean(row.settle) && (!isSwarm || Boolean(this.cb.onSettleSwarm));");
    expect(sidebarSrc).toContain("isSwarmVisibleUnderProject");
    expect(sidebarSrc).toContain("proj.hasBoard || proj.hasSchematic");
    expect(sidebarSrc).toContain('data-testid", "all-projects-filter"');
    expect(sidebarSrc).toContain("bp-proj-done-toggle");
    expect(sidebarSrc).toContain("proj.doneToggle");
    expect(sidebarSrc).toContain('"Search…"');
  });

  test("isSwarmVisibleUnderProject hides idle/settled/finished swarms under collapsed projects", () => {
    expect(isSwarmVisibleUnderProject({ id: "r1", title: "Web UI", state: "active", working: 0 }, true)).toBe(false);
    expect(isSwarmVisibleUnderProject({ id: "r1", title: "Web UI", state: "active", working: 0 }, false)).toBe(true);
    expect(isSwarmVisibleUnderProject({ id: "r2", title: "Active", state: "active", working: 2 }, true)).toBe(true);
    expect(isSwarmVisibleUnderProject({ id: "r3", title: "Mon", state: "active", working: 0, monitoring: true }, true)).toBe(true);
    expect(isSwarmVisibleUnderProject({ id: "r4", title: "Paused", state: "paused", working: 1 }, true)).toBe(false);
    expect(isSwarmVisibleUnderProject({ id: "r5", title: "Needs", state: "paused", working: 0, need: { line: "Paused" } }, true)).toBe(true);
    expect(isSwarmVisibleUnderProject({ id: "r6", title: "WordNeeds", state: "active", word: "needs", working: 0 }, true)).toBe(true);
    expect(isSwarmVisibleUnderProject({ id: "r7", title: "Settled", state: "active", working: 0, settled: true }, false)).toBe(false);
    expect(isSwarmVisibleUnderProject({ id: "r8", title: "Done", state: "done", working: 0 }, false)).toBe(false);
    expect(isSwarmVisibleUnderProject({ id: "r9", title: "Stopped", state: "stopped", working: 0 }, false)).toBe(false);
  });

  test("Quick-open hardware buttons stay hidden at rest and reveal on hover", () => {
    expect(shellCss).toContain("button.bp-proj-quick {\n  display: none;");
    expect(shellCss).toContain(".bp-proj-head:hover button.bp-proj-quick");
    expect(sidebarSrc).not.toContain('className = "icon bp-proj-quick"');
  });

  test("homeBannerState marks only failed home moves as dismissible and wires dismiss RPC", () => {
    expect(homeBannerState(null)).toBeNull();
    expect(homeBannerState({ kind: "local", id: "m1", name: "desk", online: true, queuedCount: 0, canMoveHere: false })).toBeNull();
    expect(homeBannerState({
      kind: "peer", id: "m2", name: "boat", online: true, queuedCount: 0, canMoveHere: false,
      moving: { to: "boat", state: "moving", step: "copying" },
    })).toEqual({ text: "Moving Uberbot to boat: copying", isError: false, dismissible: false });
    expect(homeBannerState({
      kind: "peer", id: "m2", name: "boat", online: true, queuedCount: 0, canMoveHere: true,
      moving: { to: "boat", state: "failed", note: "that machine is away" },
    })).toEqual({ text: "Uberbot did not move: that machine is away", isError: true, dismissible: true });
    expect(homeBannerState({
      kind: "peer", id: "m2", name: "boat", online: true, queuedCount: 0, canMoveHere: true,
      moving: { to: "boat", state: "failed" },
    })).toEqual({ text: "Uberbot did not move", isError: true, dismissible: true });
    expect(homeBannerState({
      kind: "peer", id: "m2", name: "boat", online: false, queuedCount: 2, canMoveHere: false,
    })).toEqual({ text: "Uberbot is on boat, which does not answer · 2 queued", isError: false, dismissible: false });
    expect(sidebarSrc).toContain('"home-move-dismiss"');
    expect(sidebarSrc).toContain("this.cb.onDismissHomeMove?.()");
    expect(appSrc).toContain('"home.move.dismiss"');
  });

  test("Sidebar cache round-trips, rejects empty/invalid entries, and clears on logout", () => {
    const store = new Map<string, string>();
    const storage = {
      getItem: (k: string) => store.get(k) ?? null,
      setItem: (k: string, v: string) => { store.set(k, v); },
      removeItem: (k: string) => { store.delete(k); },
    };
    expect(loadSidebarCache(storage)).toBeNull();
    store.set(SIDEBAR_CACHE_KEY, "{bad json");
    expect(loadSidebarCache(storage)).toBeNull();
    store.set(SIDEBAR_CACHE_KEY, JSON.stringify({ v: 1, projects: [], threads: [], sections: [] }));
    expect(loadSidebarCache(storage)).toBeNull();

    saveSidebarCache(storage, {
      hostName: "desk",
      sections: [{ id: "pinned", kind: "projects", title: "Pinned", rows: [] }],
      projects: [{ id: "p1", title: "Amp" }],
      threads: [{ id: "t1", project: "p1", title: "Bringup", state: "idle", updatedAt: 100 }],
      bots: [{ id: "b1", name: "Bub", thread: "tb1", uber: true }],
      rooms: [{ id: "r1", name: "lab" }],
      shellHashes: { "p:p1": "abc", "@sections": "def" },
      openSectionFolds: ["sec:quiet"],
    });
    const loaded = loadSidebarCache(storage);
    expect(loaded).not.toBeNull();
    expect(loaded?.hostName).toBe("desk");
    expect(loaded?.shellHashes).toEqual({ "p:p1": "abc", "@sections": "def" });
    expect(loaded?.openSectionFolds).toEqual(["sec:quiet"]);
    clearSidebarCache(storage);
    expect(loadSidebarCache(storage)).toBeNull();
    expect(appSrc).toContain("loadSidebarCache(");
    expect(appSrc).toContain("clearSidebarCache(");
  });

  test("Rich Inbox rows render detail, refs, checks, next, model/swarm meta, and agenda sections", () => {
    expect(inboxMetaParts({ id: "t1", title: "Fix USB", project: "Mainboard", model: "claude-sonnet-4" }))
      .toEqual(["Mainboard", "claude-sonnet-4"]);
    expect(inboxMetaParts({ id: "s1", title: "Inbox Swarm", kind: "swarm", project: "Backplane", members: 4, working: 2 }))
      .toEqual(["Backplane", "2/4"]);
    expect(inboxMetaParts({ id: "c1", title: "Quick chat", chat: true, project: "Chats" }))
      .toEqual([]);
    expect(agendaMetaText({ id: "r1", kind: "reminder", title: "Check quote", status: "upcoming", project: "Mainboard" }))
      .toEqual("upcoming · Mainboard");
    expect(agendaMetaText({ id: "k1", kind: "task", title: "Verify thermal", status: "open" }))
      .toEqual("open");

    expect(sidebarSrc).toContain("bp-inbox-detail");
    expect(sidebarSrc).toContain("bp-focus-proj-badge");
    expect(sidebarSrc).toContain("bp-proj-link");
    expect(sidebarSrc).not.toContain("bp-inbox-checks");
    expect(sidebarSrc).toContain("bp-inbox-ref");
    expect(sidebarSrc).toContain("bp-inbox-next");
    expect(sidebarSrc).toContain('sec.kind === "agenda"');
    expect(sidebarSrc).toContain("renderAgendaRow");
    expect(shellCss).toContain(".bp-inbox-detail");
    expect(shellCss).toContain(".bp-agenda-row");
  });

  test("Top-bar crew switcher and gentle needs-you cat bounce respect attention state and reduced motion", () => {
    const lifecycleCss = readFileSync(join(root, "src/sidebar-lifecycle.css"), "utf8");
    expect(botNeedsAttention({ thread: "t1", mood: "wait" })).toBe(true);
    expect(botNeedsAttention({ thread: "t1", mood: "error" })).toBe(true);
    expect(botNeedsAttention({ thread: "t1", mood: "work" })).toBe(false);
    expect(botNeedsAttention({ thread: "t1", mood: "idle" })).toBe(false);
    expect(botNeedsAttention({ thread: "t1", mood: "sleep" })).toBe(false);

    // Derives attention from matching thread waiting/failed or hub needs section
    expect(botNeedsAttention({ thread: "t2" }, [{ id: "t2", project: "", title: "Bub", state: "idle", updatedAt: 1, waiting: 1 }])).toBe(true);
    expect(botNeedsAttention({ thread: "t2" }, [{ id: "t2", project: "", title: "Bub", state: "failed", updatedAt: 1 }])).toBe(true);
    expect(botNeedsAttention({ thread: "t2" }, [{ id: "t2", project: "", title: "Bub", state: "working", updatedAt: 1 }])).toBe(false);
    expect(botEffectiveMood({ thread: "t2" }, [{ id: "t2", project: "", title: "Bub", state: "working", updatedAt: 1 }])).toBe("work");
    expect(botNeedsAttention({ thread: "t3", mood: "idle" }, [], [{ id: "needs", kind: "threads", title: "Needs you", rows: [{ id: "t3", title: "Bub" }] }])).toBe(true);

    // Pill toggle & switcher + reduced-motion bounce guard
    expect(sidebarSrc).toContain('data-testid", "crew-pill-toggle"');
    expect(sidebarSrc).toContain('data-testid", "crew-pop"');
    expect(sidebarSrc).toContain("bp-cat-bounce");
    expect(lifecycleCss).toContain("@keyframes bp-cat-needs-bounce");
    expect(lifecycleCss).toContain(".bp-crew-pop {");
    expect(lifecycleCss).not.toContain(".bp-crew-dock");
    expect(lifecycleCss).toContain("@media (prefers-reduced-motion: reduce)");
  });

  test("Stacked panes: defaultPaneSize, formatPaneSizes, resizePanePair, fold/size actions, and CSS", () => {
    const lifecycleCss = readFileSync(join(root, "src/sidebar-lifecycle.css"), "utf8");
    expect(defaultPaneSize("crew")).toBe(20);
    expect(defaultPaneSize("focus")).toBe(40);
    expect(defaultPaneSize("projects")).toBe(40);

    expect(formatPaneSizes({ crew: 20, focus: 40, projects: 40 }))
      .toBe("crew=200,focus=400,projects=400");
    expect(formatPaneSizes({ crew: 25, focus: 45, projects: 30 }, ["focus", "crew", "projects"]))
      .toBe("focus=450,crew=250,projects=300");

    const resized = resizePanePair(200, 400, 0.25);
    expect(resized).toEqual([350, 250]);

    // Clamping preserves minimum share for both panes and exact combined sum
    const clampedTop = resizePanePair(200, 400, -2);
    expect(clampedTop[0]).toBeGreaterThanOrEqual(72);
    expect(Math.round(clampedTop[0] + clampedTop[1])).toBe(600);
    const clampedBot = resizePanePair(200, 400, 2);
    expect(clampedBot[1]).toBeGreaterThanOrEqual(72);
    expect(Math.round(clampedBot[0] + clampedBot[1])).toBe(600);

    expect(sidebarSrc).toContain('"pane-fold"');
    expect(sidebarSrc).toContain('"pane-size"');
    expect(sidebarSrc).toContain('"tabs-order"');
    expect(sidebarSrc).toContain("bp-side-panes");
    expect(sidebarSrc).toContain("bp-pane-body");
    expect(sidebarSrc).toContain("bp-pane-sash");
    expect(lifecycleCss).toContain(".bp-side-list.bp-side-panes");
    expect(lifecycleCss).toContain(".bp-pane-body");
    expect(lifecycleCss).toContain(".bp-pane-sash");
  });
});
