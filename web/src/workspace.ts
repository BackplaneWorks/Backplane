import type { ConnState } from "./ws";

// A hello only opens the transport. Empty lists become authoritative on a
// successful shell sync. An unannounced outage keeps the last workspace.
export function workspacePhase(state: ConnState, loaded: boolean, restart: string, failed: boolean) {
  if (state === "revoked") return "revoked";
  if (restart) return "restarting";
  if (!loaded) return failed ? "unavailable" : "starting";
  return state === "connected" ? "loaded" : "disconnected";
}
