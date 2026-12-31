import { describe, expect, mock, test } from "bun:test";

mock.module("virtual:i18n", () => ({ CATALOGS: { en: {} } }));

const { formatArgValue } = await import("../src/bot-tasks");

describe("formatArgValue datetime year across New Year seam", () => {
  test("includes the year only when different from now in the viewer's local zone (en, es, ja)", () => {
    const jan3_2026 = new Date(2026, 0, 3, 14, 5, 0).getTime();
    const jan3_2027 = new Date(2027, 0, 3, 14, 5, 0).getTime();
    const dec31_2026 = new Date(2026, 11, 31, 23, 30, 0).getTime();
    const jan1_2027 = new Date(2027, 0, 1, 0, 30, 0).getTime();

    for (const locale of ["en", "es", "ja"]) {
      const oldIn2027 = String(formatArgValue({ k: "at", v: jan3_2026, as: "datetime" }, locale, jan3_2027));
      const curIn2027 = String(formatArgValue({ k: "at", v: jan3_2027, as: "datetime" }, locale, jan3_2027));
      expect(oldIn2027).toContain("2026");
      expect(curIn2027).not.toContain("2027");
      expect(oldIn2027).not.toBe(curIn2027);

      const nextYearOnEve = String(formatArgValue({ k: "at", v: jan1_2027, as: "datetime" }, locale, dec31_2026));
      const sameYearOnEve = String(formatArgValue({ k: "at", v: dec31_2026, as: "datetime" }, locale, dec31_2026));
      expect(nextYearOnEve).toContain("2027");
      expect(sameYearOnEve).not.toContain("2026");
    }
  });

  test("uses local zone rather than UTC at 31 Dec 2026 23:30 America/New_York (already 2027 in UTC)", () => {
    // 2026-12-31 23:30 EST == 2027-01-01 04:30 UTC
    const nowInstant = Date.UTC(2027, 0, 1, 4, 30, 0);
    const dec30_2026 = Date.UTC(2026, 11, 30, 19, 5, 0); // 2026-12-30 14:05 EST / 19:05 UTC
    const nowYear = new Date(nowInstant).getFullYear();
    const out = String(formatArgValue({ k: "at", v: dec30_2026, as: "datetime" }, "en", nowInstant));
    if (nowYear === 2026) {
      // Viewer in Americas (e.g. America/New_York): still 2026 locally -> no year shown.
      expect(out).not.toContain("2026");
    } else {
      // Viewer in UTC or east of UTC: already 2027 locally -> 2026 shown.
      expect(out).toContain("2026");
    }
  });
});
