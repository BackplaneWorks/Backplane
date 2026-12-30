// The viewer pane's own words come with its chunk (build.ts `viewerWord`): `t` and `trs` know them once it is loaded, in the page's language.
import { expect, mock, test } from "bun:test";
mock.module("virtual:i18n", () => ({ CATALOGS: { en: { "a.close": "Close" }, es: { "a.close": "Cerrar" } } }));
const { addWords, setLocale, t, trs } = await import("../src/i18n");

test("a chunk's words join the page's", () => {
  setLocale("es");
  expect(t("zz.words.reload", "Reload it")).toBe("Reload it");
  addWords({ en: { "zz.words.reload": "Reload it" }, es: { "zz.words.reload": "Recárgalo" } });
  expect(t("zz.words.reload", "Reload it")).toBe("Recárgalo");
  expect(trs("Reload it")).toBe("Recárgalo");
  setLocale("en");
  expect(t("zz.words.reload")).toBe("Reload it");
});
