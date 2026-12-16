import { expect, test } from "bun:test";
import { workspacePhase } from "../src/workspace";

test("a socket, reconnect or hello without a list snapshot is still startup", () => {
  for (const s of ["connecting", "connected", "reconnecting"] as const)
    expect(workspacePhase(s, false, "", false)).toBe("starting");
  expect(workspacePhase("connected", false, "", true)).toBe("unavailable");
  expect(workspacePhase("revoked", false, "", false)).toBe("revoked");
});

test("an empty snapshot permits onboarding, a planned restart masks it, and an outage keeps data", () => {
  expect(workspacePhase("connected", true, "", false)).toBe("loaded");
  for (const s of ["connected", "reconnecting"] as const)
    expect(workspacePhase(s, true, "Restarting", false)).toBe("restarting");
  expect(workspacePhase("reconnecting", true, "", false)).toBe("disconnected");
});
