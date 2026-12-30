// Lightweight theme, locale, and cloud-setup progress helpers shared by app.ts, onboard.ts, and settings-model.ts.
// Keeping these apart lets settings-model.ts (search index, page catalog, validators) live in the lazy settings chunk.

export type WebThemePref = "auto" | "dark" | "light";
export type WebLocalePref = "auto" | "en" | "es" | "ja";

export function parseThemePref(raw: string | null | undefined): WebThemePref {
  if (raw === "dark" || raw === "light" || raw === "auto") return raw;
  return "auto";
}

export function parseLocalePref(raw: string | null | undefined): WebLocalePref {
  if (raw === "en" || raw === "es" || raw === "ja" || raw === "auto") return raw;
  return "auto";
}

export function resolveTheme(pref: WebThemePref, hubTheme?: string | null): "dark" | "light" {
  if (pref === "dark" || pref === "light") return pref;
  return hubTheme === "light" ? "light" : "dark";
}

export interface CloudProgressInput {
  phase?: string;
  step?: number;
  failedStep?: number;
  elapsedMs?: number;
  error?: string;
  action?: string;
  actionValue?: string;
}

export interface CloudProgressStepView {
  id: string;
  label: string;
  state: "done" | "active" | "todo" | "failed";
}

export interface CloudProgressView {
  phase: string;
  steps: CloudProgressStepView[];
  elapsedLabel: string;
  error: string;
  canRetry: boolean;
  retryAction: string;
  retryValue: string;
  isReady: boolean;
  isFailed: boolean;
}

const CLOUD_STEPS: ReadonlyArray<readonly [string, string]> = [
  ["signing_in", "Signing in"],
  ["creating", "Creating Cloud Hub"],
  ["booting", "Booting"],
  ["pairing", "Pairing this device"],
  ["ready", "Ready"],
];

export function isSafeAuthUrl(url: string): boolean {
  if (!url || url.length > 8000 || /[\s\x00-\x1f\x7f]/.test(url)) return false;
  const https = url.startsWith("https://");
  if (!https && !url.startsWith("http://")) return false;
  const auth = url.slice(https ? 8 : 7).split(/[/?#]/, 1)[0] ?? "";
  if (!auth || auth.includes("@")) return false;
  if (https) return true;
  const host = auth.startsWith("[") ? auth.slice(1).split("]", 1)[0] : auth.split(":", 1)[0];
  return host === "127.0.0.1" || host === "localhost" || host === "::1";
}

export function formatCloudProgress(cp: CloudProgressInput | null | undefined): CloudProgressView | null {
  const phase = cp?.phase?.trim() ?? "";
  if (!phase) return null;
  const isFailed = phase === "failed";
  const isReady = phase === "ready";
  const idx = isFailed
    ? Math.max(0, Math.min(4, cp?.failedStep ?? 1))
    : Math.max(0, Math.min(4, cp?.step ?? CLOUD_STEPS.findIndex(([id]) => id === phase)));
  const steps: CloudProgressStepView[] = CLOUD_STEPS.map(([id, label], i) => ({
    id,
    label,
    state: isReady || i < idx ? "done" : i === idx ? (isFailed ? "failed" : "active") : "todo",
  }));
  const ms = cp?.elapsedMs;
  const secs = typeof ms === "number" && ms >= 0 ? Math.floor(ms / 1000) : -1;
  const elapsedLabel = secs < 0 ? "" : secs < 60 ? `${secs}s` : `${Math.floor(secs / 60)}m ${String(secs % 60).padStart(2, "0")}s`;
  const act = (cp?.action ?? "").trim();
  const err = (cp?.error ?? "").trim();
  return {
    phase,
    steps,
    elapsedLabel,
    error: /boat/i.test(err) ? "" : err,
    canRetry: act.length > 0 && (isFailed || !isReady),
    retryAction: act,
    retryValue: (cp?.actionValue ?? "").trim(),
    isReady,
    isFailed,
  };
}
