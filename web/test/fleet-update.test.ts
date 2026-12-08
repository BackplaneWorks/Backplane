import { describe, expect, test } from "bun:test";
import { fleetStateBadge, formatFleetSummary, type FleetUpdateSnapshot } from "../src/fleet-update";

describe("fleet-update", () => {
  test("maps all fleet item states to clear badges and tones", () => {
    expect(fleetStateBadge("updated")).toEqual({ label: "Updated", tone: "ok" });
    expect(fleetStateBadge("up_to_date")).toEqual({ label: "Up to date", tone: "ok" });
    expect(fleetStateBadge("updating")).toEqual({ label: "Updating…", tone: "accent" });
    expect(fleetStateBadge("waiting_idle")).toEqual({ label: "Waiting for idle", tone: "warn" });
    expect(fleetStateBadge("offline")).toEqual({ label: "Offline", tone: "warn" });
    expect(fleetStateBadge("failed")).toEqual({ label: "Failed", tone: "bad" });
  });

  test("formats idle, optimistic, running, and mixed finished summaries", () => {
    expect(formatFleetSummary(null, false)).toContain("Update Backplane and all installed AI provider CLIs");
    expect(formatFleetSummary(null, true)).toContain("Checking machines & providers");

    const snap: FleetUpdateSnapshot = {
      runId: "fleet-1",
      running: false,
      cancelled: false,
      startedAt: 100,
      finishedAt: 120,
      summary: {
        totalMachines: 3,
        onlineMachines: 2,
        offlineMachines: 1,
        updated: 2,
        upToDate: 3,
        managedElsewhere: 1,
        manual: 1,
        waitingIdle: 1,
        failed: 1,
        inProgress: 0,
        doneItems: 7,
        totalItems: 7,
      },
      machines: [],
      silent: {
        appEnabled: true,
        providersEnabled: true,
        peersEnabled: true,
        lastCheckedAt: 120,
        lastUpdatedAt: 120,
        deferredReason: "",
        summaryLine: "Last checked just now · Updated Claude Code v2.1.320 → v2.1.322 on desktop.",
        history: [],
      },
    };
    const line = formatFleetSummary(snap, false).replaceAll("\u00A0", " ");
    expect(line).toBe("Finished · took 20 s · 2 updated · 3 up to date · 1 waiting for idle · 1 offline · 1 failed · 1 managed elsewhere · 1 manual");
  });
});
