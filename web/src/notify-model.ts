// Pure model for Settings → Notifications (Web):
// Parses `push.status` & `push.test` responses from the hub, maps the closed
// `status` and `raw_code` sets to i18n keys (so non-English locales never leak
// raw English hub hints), and defines the canonical 6 categories + timeout presets.

export type PushCategoryKey =
  | "notify.needs"
  | "notify.mailroom"
  | "notify.turns"
  | "notify.swarm"
  | "notify.system"
  | "notify.reminders";

export interface PushCategoryDef {
  key: PushCategoryKey;
  titleKey: string;
  titleFallback: string;
  noteKey: string;
  noteFallback: string;
  defaultOn: boolean;
}

export const PUSH_CATEGORIES: readonly PushCategoryDef[] = [
  {
    key: "notify.needs",
    titleKey: "push.ui.cat.needs.title",
    titleFallback: "Approvals & questions",
    noteKey: "push.ui.cat.needs.note",
    noteFallback: "An agent asks a question or needs approval before continuing.",
    defaultOn: true,
  },
  {
    key: "notify.mailroom",
    titleKey: "push.ui.cat.mailroom.title",
    titleFallback: "Bot & mailroom alerts",
    noteKey: "push.ui.cat.mailroom.note",
    noteFallback: "A bot or mailroom agent sends you a direct alert.",
    defaultOn: true,
  },
  {
    key: "notify.turns",
    titleKey: "push.ui.cat.turns.title",
    titleFallback: "Thread & agent turns finished",
    noteKey: "push.ui.cat.turns.note",
    noteFallback: "A thread finishes a turn, fails, or completes a run.",
    defaultOn: false,
  },
  {
    key: "notify.swarm",
    titleKey: "push.ui.cat.swarm.title",
    titleFallback: "Swarms finished or paused",
    noteKey: "push.ui.cat.swarm.note",
    noteFallback: "A swarm completes its goal, stalls, or asks for your input.",
    defaultOn: true,
  },
  {
    key: "notify.system",
    titleKey: "push.ui.cat.system.title",
    titleFallback: "System & connection errors",
    noteKey: "push.ui.cat.system.note",
    noteFallback: "Sign-in expired, always-on disconnected, or hub errors.",
    defaultOn: true,
  },
  {
    key: "notify.reminders",
    titleKey: "push.ui.cat.reminders.title",
    titleFallback: "Reminders & digests",
    noteKey: "push.ui.cat.reminders.note",
    noteFallback: "Scheduled reminders and periodic summaries.",
    defaultOn: true,
  },
];

export interface TimeoutPreset {
  value: string;
  seconds: number;
  labelKey: string;
  labelFallback: string;
}

export const TIMEOUT_PRESETS: readonly TimeoutPreset[] = [
  { value: "30", seconds: 30, labelKey: "push.ui.timeout.s30", labelFallback: "30s" },
  { value: "60", seconds: 60, labelKey: "push.ui.timeout.s60", labelFallback: "1m" },
  { value: "120", seconds: 120, labelKey: "push.ui.timeout.s120", labelFallback: "2m" },
  { value: "300", seconds: 300, labelKey: "push.ui.timeout.s300", labelFallback: "5m" },
  { value: "0", seconds: 0, labelKey: "push.ui.timeout.s0", labelFallback: "Off" },
];

export interface ActiveSessionStatus {
  kind: "desktop" | "web" | string;
  focused: boolean;
  thread: string;
  active: boolean;
  idle_s: number;
}

export interface PushDeviceStatus {
  handle: string;
  name: string;
  platform: "ios" | "android" | string;
  env: "production" | "sandbox" | "fcm" | string;
  bundle: string;
  mute: boolean;
  registered_at: number;
  last_status: string;
  last_error: string;
  last_error_hint: string;
  last_raw_code: string;
  last_at: number;
}

export interface PushDeliverySummary {
  at: number;
  status: string;
  sent: number;
  failed: number;
  reason: string;
  reason_code: string;
  hint: string;
  raw_code: string;
  suppressed: boolean;
  deferred: boolean;
  fires_in_s: number | null;
}

export interface PushStatusSnapshot {
  transport: string;
  transport_source: string;
  timeout_s: number;
  all_off: boolean;
  deferred_count: number;
  next_deferred_in_s: number | null;
  any_active: boolean;
  active_sessions: ActiveSessionStatus[];
  settings: Record<string, string>;
  devices: PushDeviceStatus[];
  last_delivery: PushDeliverySummary | null;
}

export interface PushTestDeviceResult {
  handle: string;
  name: string;
  platform: string;
  env: string;
  status: string;
  raw_code: string;
  reason_code: string;
  reason: string;
  hint: string;
}

export interface PushTestResponse {
  ok: boolean;
  status: string;
  suppressed: boolean;
  transport: string;
  sent: number;
  failed: number;
  raw_code: string;
  reason_code: string;
  reason: string;
  hint: string;
  results: PushTestDeviceResult[];
}

export function normalizeTimeoutValue(raw: string | number | undefined): string {
  const n = typeof raw === "number" ? raw : Number.parseInt(String(raw ?? "60"), 10);
  if (!Number.isFinite(n) || n <= 0) return "0";
  if (n <= 30) return "30";
  if (n <= 60) return "60";
  if (n <= 120) return "120";
  return "300";
}

export function isCategoryOn(settings: Record<string, string>, def: PushCategoryDef): boolean {
  const v = settings[def.key];
  if (v === "on") return true;
  if (v === "off") return false;
  return def.defaultOn;
}

export function areAllCategoriesOff(settings: Record<string, string>): boolean {
  return PUSH_CATEGORIES.every((c) => !isCategoryOn(settings, c));
}

export function parsePushStatus(raw: unknown): PushStatusSnapshot {
  const o = (raw && typeof raw === "object" ? raw : {}) as Record<string, unknown>;
  const settingsObj = (o.settings && typeof o.settings === "object" ? o.settings : {}) as Record<string, unknown>;
  const settings: Record<string, string> = {};
  for (const [k, v] of Object.entries(settingsObj)) {
    if (typeof v === "string") settings[k] = v;
    else if (typeof v === "number" || typeof v === "boolean") settings[k] = String(v);
  }
  const timeout_s = typeof o.timeout_s === "number"
    ? Math.max(0, Math.floor(o.timeout_s))
    : Number.parseInt(settings["notify.desk.timeout.s"] ?? "60", 10) || 0;
  const active_sessions: ActiveSessionStatus[] = Array.isArray(o.active_sessions)
    ? o.active_sessions
        .filter((x): x is Record<string, unknown> => Boolean(x && typeof x === "object"))
        .map((s) => ({
          kind: String(s.kind ?? "desktop"),
          focused: Boolean(s.focused),
          thread: String(s.thread ?? ""),
          active: Boolean(s.active),
          idle_s: typeof s.idle_s === "number" ? s.idle_s : 0,
        }))
    : [];
  const devices: PushDeviceStatus[] = Array.isArray(o.devices)
    ? o.devices
        .filter((x): x is Record<string, unknown> => Boolean(x && typeof x === "object"))
        .map((d) => ({
          handle: String(d.handle ?? ""),
          name: String(d.name ?? ""),
          platform: String(d.platform ?? "ios"),
          env: String(d.env ?? "production"),
          bundle: String(d.bundle ?? ""),
          mute: Boolean(d.mute),
          registered_at: typeof d.registered_at === "number" ? d.registered_at : 0,
          last_status: String(d.last_status ?? "none"),
          last_error: String(d.last_error ?? ""),
          last_error_hint: String(d.last_error_hint ?? ""),
          last_raw_code: String(d.last_raw_code ?? ""),
          last_at: typeof d.last_at === "number" ? d.last_at : 0,
        }))
    : [];
  let last_delivery: PushDeliverySummary | null = null;
  if (o.last_delivery && typeof o.last_delivery === "object") {
    const ld = o.last_delivery as Record<string, unknown>;
    last_delivery = {
      at: typeof ld.at === "number" ? ld.at : 0,
      status: String(ld.status ?? "none"),
      sent: typeof ld.sent === "number" ? ld.sent : 0,
      failed: typeof ld.failed === "number" ? ld.failed : 0,
      reason: String(ld.reason ?? ""),
      reason_code: String(ld.reason_code ?? ""),
      hint: String(ld.hint ?? ""),
      raw_code: String(ld.raw_code ?? ""),
      suppressed: Boolean(ld.suppressed),
      deferred: Boolean(ld.deferred),
      fires_in_s: typeof ld.fires_in_s === "number" ? Math.max(0, Math.floor(ld.fires_in_s)) : null,
    };
  }
  const all_off = typeof o.all_off === "boolean" ? o.all_off : areAllCategoriesOff(settings);
  const next_deferred_in_s =
    typeof o.next_deferred_in_s === "number"
      ? Math.max(0, Math.floor(o.next_deferred_in_s))
      : last_delivery?.fires_in_s ?? null;
  return {
    transport: String(o.transport ?? "unconfigured"),
    transport_source: String(o.transport_source ?? ""),
    timeout_s,
    all_off,
    deferred_count: typeof o.deferred_count === "number" ? o.deferred_count : 0,
    next_deferred_in_s,
    any_active: Boolean(o.any_active),
    active_sessions,
    settings,
    devices,
    last_delivery,
  };
}

export function parsePushTest(raw: unknown): PushTestResponse {
  const o = (raw && typeof raw === "object" ? raw : {}) as Record<string, unknown>;
  const results: PushTestDeviceResult[] = Array.isArray(o.results)
    ? o.results
        .filter((x): x is Record<string, unknown> => Boolean(x && typeof x === "object"))
        .map((r) => ({
          handle: String(r.handle ?? ""),
          name: String(r.name ?? ""),
          platform: String(r.platform ?? "ios"),
          env: String(r.env ?? "production"),
          status: String(r.status ?? "error"),
          raw_code: String(r.raw_code ?? ""),
          reason_code: String(r.reason_code ?? ""),
          reason: String(r.reason ?? ""),
          hint: String(r.hint ?? ""),
        }))
    : [];
  return {
    ok: o.ok !== false,
    status: String(o.status ?? "error"),
    suppressed: Boolean(o.suppressed),
    transport: String(o.transport ?? "unconfigured"),
    sent: typeof o.sent === "number" ? o.sent : 0,
    failed: typeof o.failed === "number" ? o.failed : 0,
    raw_code: String(o.raw_code ?? ""),
    reason_code: String(o.reason_code ?? ""),
    reason: String(o.reason ?? ""),
    hint: String(o.hint ?? ""),
    results,
  };
}

const RAW_CODE_I18N: Readonly<Record<string, [string, string]>> = {
  BadDeviceToken: [
    "push.ui.err.baddevicetoken",
    "This phone's push token is invalid or from another build. Re-open the Backplane app on this phone to re-register.",
  ],
  Unregistered: [
    "push.ui.err.unregistered",
    "Notifications were turned off or the app was reinstalled on this phone. Re-open the app and allow notifications.",
  ],
  DeviceTokenNotForTopic: [
    "push.ui.err.devicetokennotfortopic",
    "Push token does not match the app bundle ID. Re-open the app to re-register or check the hub APNs bundle setting.",
  ],
  InvalidProviderToken: [
    "push.ui.err.invalidprovidertoken",
    "The hub's APNs signing key was rejected by Apple. Ask the hub administrator to check the APNs key and team ID.",
  ],
  ExpiredProviderToken: [
    "push.ui.err.expiredprovidertoken",
    "The hub's APNs authentication token expired. Check the hub machine's clock or restart the hub.",
  ],
  TopicDisallowed: [
    "push.ui.err.topicdisallowed",
    "The APNs key is not permitted to push to this app bundle. Check the APNs key permissions on the hub.",
  ],
  BadTopic: [
    "push.ui.err.badtopic",
    "The hub sent an invalid APNs topic. Check the configured app bundle identifier.",
  ],
  ApnsUnconfigured: [
    "push.ui.err.apnsunconfigured",
    "Push delivery is not configured on this hub. Sign in to Backplane Enterprise or configure an APNs key on the hub.",
  ],
  TooManyRequests: [
    "push.ui.err.toomanyrequests",
    "Apple rate-limited push requests for this device. Wait a minute and try again.",
  ],
  BadCollapseId: [
    "push.ui.err.badcollapseid",
    "Push collapse ID was rejected by APNs. Update the hub and try again.",
  ],
  EnterpriseAuthExpired: [
    "push.ui.err.enterpriseauthexpired",
    "Enterprise push sign-in expired. Re-link this hub in Settings.",
  ],
  EnterpriseRateLimited: [
    "push.ui.err.enterpriseratelimited",
    "The Enterprise push gateway rate-limited this hub. Wait a moment and try again.",
  ],
  EnterpriseDeliveryFailed: [
    "push.ui.err.enterprisedeliveryfailed",
    "The Enterprise push gateway could not deliver to this device. Re-open the app on the phone or retry.",
  ],
  NetworkError: [
    "push.ui.err.networkerror",
    "Could not reach the push gateway. Check this hub's internet connection and try again.",
  ],
};

/** Maps a closed `raw_code` to an i18n key + English fallback so other locales never leak raw hub text. */
export function errorKeyForRawCode(rawCode: string, fallbackHint = ""): [string, string] {
  const hit = RAW_CODE_I18N[rawCode];
  if (hit) return hit;
  return [
    "push.ui.err.unknown",
    fallbackHint || "Push delivery failed. Check the error code below and retry.",
  ];
}

export function statusKeyFor(status: string): [string, string] {
  switch (status) {
    case "ok": return ["push.ui.status.ok", "Delivered"];
    case "error": return ["push.ui.status.error", "Failed"];
    case "dead": return ["push.ui.status.dead", "Token expired"];
    case "suppressed": return ["push.ui.status.suppressed", "Suppressed (active session)"];
    case "deferred": return ["push.ui.status.deferred", "Deferred"];
    case "no_devices": return ["push.ui.status.no.devices", "No devices"];
    default: return ["push.ui.status.none", "None"];
  }
}

export function envKeyFor(env: string): [string, string] {
  switch (env) {
    case "production": return ["push.ui.env.production", "APNs Production"];
    case "sandbox": return ["push.ui.env.sandbox", "APNs Sandbox"];
    case "fcm": return ["push.ui.env.fcm", "FCM"];
    default: return ["push.ui.env.production", env || "APNs"];
  }
}

export function transportKeyFor(transport: string): [string, string] {
  switch (transport) {
    case "apns": return ["push.ui.transport.apns", "Direct APNs"];
    case "enterprise": return ["push.ui.transport.enterprise", "Enterprise Gateway"];
    case "sink": return ["push.ui.transport.sink", "Test Sink"];
    default: return ["push.ui.transport.unconfigured", "Not configured"];
  }
}

export function reasonKeyFor(code: string): [string, string] | null {
  switch (code) {
    case "suppressed_active_session":
      return ["push.ui.reason.active", "Suppressed while you are active on desktop or web."];
    case "suppressed_viewing_thread":
      return ["push.ui.reason.viewing", "Suppressed because you are viewing this thread."];
    case "suppressed_category_off":
      return ["push.ui.reason.catoff", "Suppressed because this alert category is turned off."];
    case "deferred_active_session":
      return ["push.ui.reason.deferred", "Holding while you are active on desktop or web."];
    default:
      return null;
  }
}

export function formatCountdown(
  secs: number,
  tr: (key: string, fallback: string, vars?: Record<string, string | number>) => string,
): string {
  const s = Math.max(0, Math.floor(secs));
  if (s < 60) return tr("push.ui.in.secs", "{n}s", { n: s });
  return tr("push.ui.in.mins", "{n}m", { n: Math.ceil(s / 60) });
}

export function displayDeviceName(
  name: string,
  tr: (key: string, fallback: string, vars?: Record<string, string | number>) => string,
): string {
  const trimmed = name.trim();
  return trimmed ? trimmed : tr("push.ui.device.unnamed", "Mobile device");
}

export function formatRelativeTime(
  epochSec: number,
  nowSec: number,
  tr: (key: string, fallback: string, vars?: Record<string, string | number>) => string,
): string {
  if (!epochSec || epochSec <= 0) return tr("push.ui.time.never", "never");
  const diff = Math.max(0, Math.floor(nowSec - epochSec));
  if (diff < 60) return tr("push.ui.time.justnow", "just now");
  const mins = Math.floor(diff / 60);
  if (mins < 60) return tr("push.ui.time.mins", "{n}m ago", { n: mins });
  const hrs = Math.floor(mins / 60);
  if (hrs < 48) return tr("push.ui.time.hours", "{n}h ago", { n: hrs });
  const days = Math.floor(hrs / 24);
  return tr("push.ui.time.days", "{n}d ago", { n: days });
}
