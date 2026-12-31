import { describe, expect, mock, test } from "bun:test";
import { readFileSync } from "node:fs";
import { join } from "node:path";

mock.module("virtual:i18n", () => ({ CATALOGS: {} }));
const {
  statusPillOf,
  isSwarmVisibleUnderProject,
  crewRooms,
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

  test("Quick chats: New chat in the New menu and the Chats head, Move to project on a chat row, own projects only", () => {
    expect(CHATS).toBe("chats");
    expect(appSrc).toContain('[chatItem, "create-chat"]');
    expect(sidebarSrc).toContain('"section-new-chat"');
    expect(sidebarSrc).toContain("`move-row-${row.id}`");
    const got = moveTargets([
      { id: "p2", title: "psu" }, { id: "chats", title: "Chats" }, { id: "scratch", title: "Scratch" }, { id: "L~p9", title: "far" }, { id: "p1", title: "Amp" },
    ]);
    expect(got.map((p) => p.id)).toEqual(["p1", "p2"]);
  });

  test("isSwarmVisibleUnderProject hides every swarm of a folded project, and settled or finished ones of an open one", () => {
    expect(isSwarmVisibleUnderProject({ id: "r1", title: "Web UI", state: "active", working: 0 }, true)).toBe(false);
    expect(isSwarmVisibleUnderProject({ id: "r1", title: "Web UI", state: "active", working: 0 }, false)).toBe(true);
    expect(isSwarmVisibleUnderProject({ id: "r2", title: "Active", state: "active", working: 2 }, true)).toBe(false);
    expect(isSwarmVisibleUnderProject({ id: "r2", title: "Active", state: "active", working: 2 }, false)).toBe(true);
    expect(isSwarmVisibleUnderProject({ id: "r3", title: "Mon", state: "active", working: 0, monitoring: true }, true)).toBe(false);
    expect(isSwarmVisibleUnderProject({ id: "r3", title: "Mon", state: "active", working: 0, monitoring: true }, false)).toBe(true);
    expect(isSwarmVisibleUnderProject({ id: "r4", title: "Paused", state: "paused", working: 1 }, true)).toBe(false);
    expect(isSwarmVisibleUnderProject({ id: "r5", title: "Needs", state: "paused", working: 0, need: { line: "Paused" } }, true)).toBe(false);
    expect(isSwarmVisibleUnderProject({ id: "r5", title: "Needs", state: "paused", working: 0, need: { line: "Paused" } }, false)).toBe(true);
    expect(isSwarmVisibleUnderProject({ id: "r6", title: "WordNeeds", state: "active", word: "needs", working: 0 }, true)).toBe(false);
    expect(isSwarmVisibleUnderProject({ id: "r6", title: "WordNeeds", state: "active", word: "needs", working: 0 }, false)).toBe(true);
    expect(isSwarmVisibleUnderProject({ id: "r7", title: "Settled", state: "active", working: 0, settled: true }, false)).toBe(false);
    expect(isSwarmVisibleUnderProject({ id: "r8", title: "Done", state: "done", working: 0 }, false)).toBe(false);
    expect(isSwarmVisibleUnderProject({ id: "r9", title: "Stopped", state: "stopped", working: 0 }, false)).toBe(false);
  });

  test("the Crew list has the rooms of no one project", () => {
    const rooms = [{ id: "r1", name: "Layout", project: "p1" }, { id: "r2", name: "Bots", project: "" }, { id: "r3", name: "Old hub" }];
    expect(crewRooms(rooms).map((r) => r.id)).toEqual(["r2", "r3"]);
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

  test("reconnecting over a project home keeps the drawer and picker open too", () => {
    const home = appSrc.slice(appSrc.indexOf("function openProjectHome("), appSrc.indexOf("const quickDesign ="));
    expect(appSrc).toContain("if (homeProjectId) openProjectHome(homeProjectId, true)");
    expect(home).toContain("byPage = false");
    expect(home).toContain("if (!byPage) composer.closeModelPicker()");
    expect(home).toContain('if (!byPage) sidebarEl.classList.remove("bp-sidebar-open")');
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
});
