import { expect, mock, test } from "bun:test";
mock.module("virtual:i18n", () => ({ CATALOGS: {} }));
const { addWords, setLocale, t } = await import("../src/i18n");
const { labels } = await import("../src/viewers/labels");

test("labels follow the language while their view is open, and no longer after it", () => {
  addWords({ en: { "labels.test": "Top" }, ja: { "labels.test": "上" } });
  setLocale("en");
  let text = "", seen = "";
  const words = labels(() => { seen = text; });
  words.set(() => { text = t("labels.test"); });
  expect(text).toBe("Top");
  setLocale("ja");
  expect(text).toBe("上");
  expect(seen).toBe("上");
  words.stop();
  setLocale("en");
  expect(text).toBe("上");
});
