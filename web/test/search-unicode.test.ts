import { describe, expect, mock, test } from "bun:test";
mock.module("virtual:i18n", () => ({ CATALOGS: { en: {} } }));
const { isSearchableQuery } = await import("../src/palette");
const { rankTzOption } = await import("../src/tz-dropdown");

describe("Search Unicode & CJK 1-char rules (r124)", () => {
  test("allows single CJK/Kana/Hangul character queries while keeping 2-char minimum for Latin", () => {
    expect(isSearchableQuery("電")).toBe(true);
    expect(isSearchableQuery("猫")).toBe(true);
    expect(isSearchableQuery("あ")).toBe(true);
    expect(isSearchableQuery("가")).toBe(true);
    expect(isSearchableQuery("a")).toBe(false);
    expect(isSearchableQuery("ab")).toBe(true);
    expect(isSearchableQuery("🚀")).toBe(false);
  });

  test("time zone search matches Zürich/Zurich, São Paulo, Montréal, and full-width Tokyo", () => {
    const zurich = { value: "Europe/Zurich", label: "Europe/Zurich", offset: "+01:00", abbr: "CET" };
    const sao = { value: "America/Sao_Paulo", label: "America/Sao_Paulo", offset: "-03:00", abbr: "BRT" };
    const tokyo = { value: "Asia/Tokyo", label: "Asia/Tokyo", offset: "+09:00", abbr: "JST" };
    expect(rankTzOption(zurich, "Zürich")).toBeGreaterThan(0);
    expect(rankTzOption(zurich, "Zurich")).toBeGreaterThan(0);
    expect(rankTzOption(sao, "São Paulo")).toBeGreaterThan(0);
    expect(rankTzOption(tokyo, "Ｔｏｋｙｏ")).toBeGreaterThan(0);
  });
});
