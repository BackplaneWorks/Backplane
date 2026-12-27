import { describe, expect, test } from "bun:test";
import { areAllCategoriesOff, delayLabel, errorKeyForRawCode, isCategoryOn, PUSH_CATEGORIES } from "../src/notify-model";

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

  test("the phone delay is told as the hub has it, not as the nearest preset", () => {
    expect([0, 30, 60, 300].map((s) => delayLabel(s)[1])).toEqual(["Off", "30s", "1m", "5m"]);
    expect(delayLabel(60)[0]).toBe("push.ui.timeout.s60");
    expect(delayLabel(90)).toEqual(["", "90s"]);
  });
});
