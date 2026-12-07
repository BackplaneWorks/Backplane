import { describe, expect, test } from "bun:test";
import {
  areAllCategoriesOff,
  displayDeviceName,
  envKeyFor,
  errorKeyForRawCode,
  formatCountdown,
  formatRelativeTime,
  isCategoryOn,
  normalizeTimeoutValue,
  parsePushStatus,
  parsePushTest,
  PUSH_CATEGORIES,
  reasonKeyFor,
  statusKeyFor,
} from "../src/notify-model";

describe("notify-model", () => {
  test("category defaults match locked hub contract (notify.turns OFF, others ON)", () => {
    const empty: Record<string, string> = {};
    const byKey = Object.fromEntries(PUSH_CATEGORIES.map((c) => [c.key, isCategoryOn(empty, c)]));
    expect(byKey).toEqual({
      "notify.needs": true,
      "notify.mailroom": true,
      "notify.turns": false,
      "notify.swarm": true,
      "notify.system": true,
      "notify.reminders": true,
    });
    expect(areAllCategoriesOff(empty)).toBe(false);
    expect(
      areAllCategoriesOff({
        "notify.needs": "off",
        "notify.mailroom": "off",
        "notify.turns": "off",
        "notify.swarm": "off",
        "notify.system": "off",
        "notify.reminders": "off",
      }),
    ).toBe(true);
  });

  test("maps all closed raw_code values to i18n keys", () => {
    const codes = [
      "BadDeviceToken",
      "Unregistered",
      "DeviceTokenNotForTopic",
      "InvalidProviderToken",
      "ExpiredProviderToken",
      "TopicDisallowed",
      "BadTopic",
      "ApnsUnconfigured",
      "TooManyRequests",
      "BadCollapseId",
      "EnterpriseAuthExpired",
      "EnterpriseRateLimited",
      "EnterpriseDeliveryFailed",
      "NetworkError",
    ];
    for (const c of codes) {
      const [key, fallback] = errorKeyForRawCode(c);
      expect(key).toStartWith("push.ui.err.");
      expect(key).not.toBe("push.ui.err.unknown");
      expect(fallback.length).toBeGreaterThan(10);
    }
    expect(errorKeyForRawCode("SomethingNew")[0]).toBe("push.ui.err.unknown");
  });

  test("parses push.status and push.test payloads cleanly", () => {
    const snap = parsePushStatus({
      transport: "enterprise",
      timeout_s: 120,
      all_off: false,
      deferred_count: 2,
      next_deferred_in_s: 42,
      any_active: true,
      active_sessions: [{ kind: "desktop", focused: true, thread: "t1", active: true, idle_s: 5 }],
      settings: { "notify.needs": "on", "notify.turns": "off", "notify.desk.timeout.s": "120" },
      devices: [
        {
          handle: "a1b2c3d4e5f6",
          name: "Alex's Very Long iPhone 16 Pro Max Development Test Device Name",
          platform: "ios",
          env: "sandbox",
          mute: false,
          registered_at: 1000,
          last_status: "error",
          last_raw_code: "BadDeviceToken",
          last_at: 1050,
        },
      ],
    });
    expect(snap.transport).toBe("enterprise");
    expect(snap.timeout_s).toBe(120);
    expect(snap.deferred_count).toBe(2);
    expect(snap.next_deferred_in_s).toBe(42);
    expect(snap.devices).toHaveLength(1);
    expect(snap.devices[0].env).toBe("sandbox");
    expect(envKeyFor("sandbox")[0]).toBe("push.ui.env.sandbox");
    expect(statusKeyFor("suppressed")[0]).toBe("push.ui.status.suppressed");
    expect(reasonKeyFor("suppressed_active_session")?.[0]).toBe("push.ui.reason.active");
    expect(reasonKeyFor("suppressed_viewing_thread")?.[0]).toBe("push.ui.reason.viewing");
    expect(reasonKeyFor("suppressed_category_off")?.[0]).toBe("push.ui.reason.catoff");
    expect(reasonKeyFor("deferred_active_session")?.[0]).toBe("push.ui.reason.deferred");

    const res = parsePushTest({
      ok: true,
      status: "suppressed",
      suppressed: true,
      reason_code: "suppressed_active_session",
      sent: 0,
      failed: 0,
      results: [],
    });
    expect(res.suppressed).toBe(true);
    expect(res.status).toBe("suppressed");
    expect(res.reason_code).toBe("suppressed_active_session");
  });

  test("normalizes timeout presets and formats relative times", () => {
    expect(normalizeTimeoutValue(0)).toBe("0");
    expect(normalizeTimeoutValue("30")).toBe("30");
    expect(normalizeTimeoutValue("60")).toBe("60");
    expect(normalizeTimeoutValue("120")).toBe("120");
    expect(normalizeTimeoutValue("300")).toBe("300");

    const tr = (_k: string, fb: string, v?: Record<string, string | number>) =>
      v ? fb.replace("{n}", String(v.n)) : fb;
    const now = 1_000_000;
    expect(formatRelativeTime(0, now, tr)).toBe("never");
    expect(formatRelativeTime(now - 20, now, tr)).toBe("just now");
    expect(formatRelativeTime(now - 300, now, tr)).toBe("5m ago");
    expect(formatRelativeTime(now - 7200, now, tr)).toBe("2h ago");
    expect(formatRelativeTime(now - 3 * 86400, now, tr)).toBe("3d ago");
    expect(formatCountdown(40, tr)).toBe("40s");
    expect(formatCountdown(90, tr)).toBe("2m");
    expect(displayDeviceName("", tr)).toBe("Mobile device");
    expect(displayDeviceName("  ", tr)).toBe("Mobile device");
    expect(displayDeviceName("Alex's iPhone", tr)).toBe("Alex's iPhone");
  });
});
