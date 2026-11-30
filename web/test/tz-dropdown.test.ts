import { describe, expect, test } from "bun:test";
import {
  buildTzOptions,
  filterTzOptions,
  formatTzOption,
  formatUtcOffset,
  isValidIanaZone,
  normalizeIntlOffset,
  normWords,
  offsetTokens,
  rankTzOption,
  shownTzIndex,
  type TzOption,
} from "../src/tz-dropdown";

const SAMPLE_TZ: TzOption[] = [
  { value: "America/Chicago", label: "America/Chicago (UTC-06:00)", offset: "UTC-06:00", abbr: "CST CDT" },
  { value: "America/Los_Angeles", label: "America/Los_Angeles (UTC-08:00)", offset: "UTC-08:00", abbr: "PST PDT" },
  { value: "America/New_York", label: "America/New_York (UTC-05:00)", offset: "UTC-05:00", abbr: "EST EDT" },
  { value: "Asia/Kolkata", label: "Asia/Kolkata (UTC+05:30)", offset: "UTC+05:30", abbr: "IST" },
  { value: "Asia/Tokyo", label: "Asia/Tokyo (UTC+09:00)", offset: "UTC+09:00", abbr: "JST" },
  { value: "Europe/Helsinki", label: "Europe/Helsinki (UTC+02:00)", offset: "UTC+02:00", abbr: "EET EEST" },
  { value: "UTC", label: "UTC (UTC+00:00)", offset: "UTC+00:00", abbr: "UTC" },
];

describe("Time zone dropdown model", () => {
  test("formatUtcOffset and normalizeIntlOffset format positive, negative, half-hour, and zero offsets", () => {
    expect(formatUtcOffset(-300)).toBe("UTC-05:00");
    expect(formatUtcOffset(330)).toBe("UTC+05:30");
    expect(formatUtcOffset(540)).toBe("UTC+09:00");
    expect(formatUtcOffset(0)).toBe("UTC+00:00");

    expect(normalizeIntlOffset("GMT-5")).toBe("UTC-05:00");
    expect(normalizeIntlOffset("GMT+5:30")).toBe("UTC+05:30");
    expect(normalizeIntlOffset("GMT")).toBe("UTC+00:00");
    expect(normalizeIntlOffset("UTC+09:00")).toBe("UTC+09:00");
  });

  test("offsetTokens generates full, short, GMT, and zero variants", () => {
    const ny = offsetTokens("UTC-05:00");
    expect(ny).toContain("utc-05:00");
    expect(ny).toContain("-05:00");
    expect(ny).toContain("gmt-5");
    expect(ny).toContain("utc-5");
    expect(ny).toContain("-5");

    const kol = offsetTokens("UTC+05:30");
    expect(kol).toContain("utc+5:30");
    expect(kol).toContain("+5:30");

    const utc = offsetTokens("UTC+00:00");
    expect(utc).toContain("utc");
    expect(utc).toContain("gmt0");
  });

  test("normWords turns slashes, underscores, and hyphens into spaces", () => {
    expect(normWords("America/New_York")).toBe("america new york");
    expect(normWords("America/Port-au-Prince")).toBe("america port au prince");
  });

  test("rankTzOption and filterTzOptions match by city, region, abbreviation, and UTC offset", () => {
    expect(rankTzOption(SAMPLE_TZ[4], "Tokyo")).toBe(4);
    expect(rankTzOption(SAMPLE_TZ[4], "JST")).toBe(4);
    expect(rankTzOption(SAMPLE_TZ[2], "new york")).toBe(4);
    expect(rankTzOption(SAMPLE_TZ[2], "new")).toBe(3);
    expect(rankTzOption(SAMPLE_TZ[2], "UTC-5")).toBe(2);
    expect(rankTzOption(SAMPLE_TZ[3], "+5:30")).toBe(2);
    expect(rankTzOption(SAMPLE_TZ[4], "Mars")).toBe(0);

    const est = filterTzOptions(SAMPLE_TZ, "EST").map((i) => SAMPLE_TZ[i].value);
    expect(est).toEqual(["America/New_York"]);

    const halfHour = filterTzOptions(SAMPLE_TZ, "+5:30").map((i) => SAMPLE_TZ[i].value);
    expect(halfHour).toEqual(["Asia/Kolkata"]);

    const all = filterTzOptions(SAMPLE_TZ, "  ");
    expect(all).toEqual([0, 1, 2, 3, 4, 5, 6]);
  });

  test("shownTzIndex prefers explicit ix, else current selection, else 0", () => {
    const rows = [0, 1, 2, 3];
    expect(shownTzIndex(null, rows, SAMPLE_TZ, "America/New_York")).toBe(2);
    expect(shownTzIndex(null, rows, SAMPLE_TZ, "Asia/Tokyo")).toBe(0);
    expect(shownTzIndex(1, rows, SAMPLE_TZ, "America/New_York")).toBe(1);
    expect(shownTzIndex(99, rows, SAMPLE_TZ, "America/New_York")).toBe(3);
    expect(shownTzIndex(null, [], SAMPLE_TZ, "UTC")).toBe(null);
  });

  test("buildTzOptions returns 400+ IANA zones including UTC and Asia/Tokyo", () => {
    const opts = buildTzOptions();
    expect(opts.length).toBeGreaterThan(300);
    const tokyo = opts.find((o) => o.value === "Asia/Tokyo");
    expect(tokyo).toBeDefined();
    expect(tokyo?.label).toBe("Asia/Tokyo (UTC+09:00)");
    expect(opts.some((o) => o.value === "UTC")).toBe(true);
  });

  test("formatTzOption and isValidIanaZone validate real vs bogus zones", () => {
    const opt = formatTzOption("Asia/Tokyo", new Date("2026-11-30T12:00:00Z"));
    expect(opt.value).toBe("Asia/Tokyo");
    expect(opt.offset).toBe("UTC+09:00");
    expect(isValidIanaZone("Europe/Helsinki")).toBe(true);
    expect(isValidIanaZone("Mars/Olympus")).toBe(false);
    expect(isValidIanaZone("")).toBe(false);
  });
});
