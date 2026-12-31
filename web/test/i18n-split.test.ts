import { beforeEach, describe, expect, mock, test } from "bun:test";
import { readFileSync } from "node:fs";
import { join } from "node:path";

const WORDS: Record<string, Record<string, string>> = { en: { "common.reload": "Reload" } };
mock.module("virtual:i18n", () => ({ CATALOGS: WORDS }));
beforeEach(() => { delete WORDS.es; delete WORDS.ja; }); // (one object for every import of i18n.ts here)

describe("split non-English i18n catalogs (i18n-es.js, i18n-ja.js)", () => {
  test("built app.js carries only English; i18n-es.js and i18n-ja.js populate globalThis.__bpI18n synchronously", () => {
    const dist = join(import.meta.dir, "../dist/assets");
    const app = readFileSync(join(dist, "app.js"), "utf8");
    const es = readFileSync(join(dist, "i18n-es.js"), "utf8");
    const ja = readFileSync(join(dist, "i18n-ja.js"), "utf8");

    expect(app).not.toMatch(/Object\.entries\(\{en:\[.*\],es:\[/);
    expect(app).not.toMatch(/Object\.entries\(\{en:\[.*\],ja:\[/);

    const prev = (globalThis as Record<string, unknown>).__bpI18n;
    try {
      delete (globalThis as Record<string, unknown>).__bpI18n;
      new Function(es)();
      new Function(ja)();
      const bag = (globalThis as Record<string, unknown>).__bpI18n as Record<string, Record<string, string>>;
      expect(Object.keys(bag.es).length).toBeGreaterThan(200);
      expect(Object.keys(bag.ja).length).toBeGreaterThan(200);
      expect(bag.ja["common.reload"]).toBeTruthy();
      expect(bag.es["common.reload"]).toBeTruthy();
    } finally {
      if (prev === undefined) delete (globalThis as Record<string, unknown>).__bpI18n;
      else (globalThis as Record<string, unknown>).__bpI18n = prev;
    }
  });

  test("Japanese is fetched although the viewer pane has brought its own Japanese words", async () => {
    const jaCode = readFileSync(join(import.meta.dir, "../dist/assets/i18n-ja.js"), "utf8");
    const own = globalThis as Record<string, unknown>;
    const prevDoc = own.document;
    const prevI18n = own.__bpI18n;
    let scriptLoads = 0;
    try {
      delete own.__bpI18n;
      const head = {
        appendChild(el: { onload?: () => void }) {
          scriptLoads++;
          new Function(jaCode)();
          queueMicrotask(() => el.onload?.());
        },
      };
      own.document = { head, documentElement: { lang: "en" }, createElement: () => ({ src: "" }) };
      const mod = await import(`../src/i18n.ts?pane-words-test=${Date.now()}`) as typeof import("../src/i18n");
      mod.addWords({ ja: { "viewer.pane.only": "\u7a93" } });
      mod.setLocale("ja");
      await mod.ensureLocale("ja");
      expect(scriptLoads).toBe(1);
      expect(mod.t("common.reload", "Reload")).not.toBe("Reload");
      expect(mod.t("viewer.pane.only", "Pane")).toBe("\u7a93");
      await mod.ensureLocale("ja");
      expect(scriptLoads).toBe(1);
    } finally {
      if (prevDoc === undefined) delete own.document; else own.document = prevDoc;
      if (prevI18n === undefined) delete own.__bpI18n; else own.__bpI18n = prevI18n;
    }
  });

  test("switching to Japanese, cutting the connection, and switching back works from memory and recovers if offline on first try", async () => {
    const dist = join(import.meta.dir, "../dist/assets");
    const jaCode = readFileSync(join(dist, "i18n-ja.js"), "utf8");
    const own = globalThis as Record<string, unknown>;
    const prevDoc = own.document;
    const prevI18n = own.__bpI18n;
    let online = false;
    let scriptLoads = 0;
    let notified = 0;
    try {
      delete own.__bpI18n;
      const head = {
        appendChild(el: { src: string; onload?: () => void; onerror?: () => void }) {
          scriptLoads++;
          if (!online) {
            queueMicrotask(() => el.onerror?.());
          } else {
            new Function(jaCode)();
            queueMicrotask(() => el.onload?.());
          }
        },
      };
      own.document = { head, documentElement: { lang: "en" }, createElement: () => ({ src: "" }) };

      const mod = await import(`../src/i18n.ts?offline-test=${Date.now()}`) as typeof import("../src/i18n");
      mod.onLocaleChange(() => { notified++; });

      // 1. Switch to Japanese while offline: script fails cleanly, falls back to English without throwing
      mod.setLocale("ja");
      await mod.ensureLocale("ja");
      expect(scriptLoads).toBe(1);

      // 2. Connection returns: ensureLocale("ja") retries, loads Japanese, and notifies listeners
      online = true;
      await mod.ensureLocale("ja");
      expect(scriptLoads).toBe(2);
      const jaReload = mod.t("common.reload", "Reload");
      expect(jaReload).not.toBe("Reload");
      expect(notified).toBeGreaterThanOrEqual(2);

      // 3. Switch to English, cut connection again, switch back to Japanese: served from memory with 0 new fetches
      mod.setLocale("en");
      expect(mod.t("common.reload", "Reload")).toBe("Reload");
      online = false;
      mod.setLocale("ja");
      await mod.ensureLocale("ja");
      expect(scriptLoads).toBe(2);
      expect(mod.t("common.reload", "Reload")).toBe(jaReload);
    } finally {
      if (prevDoc === undefined) delete own.document; else own.document = prevDoc;
      if (prevI18n === undefined) delete own.__bpI18n; else own.__bpI18n = prevI18n;
    }
  });
});
