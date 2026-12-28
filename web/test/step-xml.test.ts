// Bun has no XML DOM. Exercise the staging function in Chromium without loading SolidCraft.
import { afterAll, beforeAll, expect, test } from "bun:test";
import { existsSync, readFileSync } from "node:fs";
import type { Browser, Page } from "../../tools/browser/node_modules/playwright-core";

// As in the browser E2Es, install tools/browser and either Chrome or Playwright Chromium.
const pw = new URL("../../tools/browser/node_modules/playwright-core/index.mjs", import.meta.url);
const chromium = existsSync(pw) && (await import(pw.href)).chromium;
const chrome = Bun.which("google-chrome") || Bun.which("chromium") || chromium?.executablePath?.();
const enabled = Boolean(chromium && chrome && existsSync(chrome));
const browserTest = test.skipIf(!enabled);
let browser: Browser;
let page: Page;

beforeAll(async () => {
  if (!enabled) return;
  browser = await chromium.launch({ executablePath: chrome });
  page = await browser.newPage();
  const source = readFileSync(new URL("../src/browser-mode/step-xml.js", import.meta.url), "utf8");
  await page.evaluate(async code => {
    const url = URL.createObjectURL(new Blob([code], { type: "text/javascript" }));
    (window as any).stageStepXml = (await import(url)).stageStepXml;
    URL.revokeObjectURL(url);
  }, source);
});
afterAll(async () => { await browser?.close(); });

function stage(body: string) {
  return page.evaluate(async xml => {
    const staged: string[][] = [];
    const warnings: string[] = [];
    const input = new TextEncoder().encode(xml);
    const result = await (window as any).stageStepXml(input, "mech/a.stpx", "tmp-",
      async (temp: string, file: string) => {
        if (file === "mech/missing.step") throw new DOMException(file, "NotFoundError");
        if (file === "mech/failed.step") throw new Error("Disk full");
        staged.push([temp, file]);
      }, (message: string) => warnings.push(message));
    return { staged, warnings, xml: new TextDecoder().decode(result) };
  }, `<Assembly xmlns="urn:test">${body}</Assembly>`);
}

const part = (file: string) => `<ExternalItem><Id>${file}</Id></ExternalItem>`;

browserTest("stageStepXml renames file references once and preserves display names", async () => {
  const result = await stage(part("./gear.STP") +
    '<FileLocationIdentification><Identifier id="gear.STP"/></FileLocationIdentification>' +
    '<Product><Id>gear.STP</Id></Product>');
  expect(result.staged).toEqual([["tmp-0.step", "mech/gear.STP"]]);
  expect(result.xml).toContain("<Id>tmp-0.step</Id>");
  expect(result.xml).toContain('id="tmp-0.step"');
  expect(result.xml).toContain("<Product><Id>gear.STP</Id></Product>");
});

browserTest("stageStepXml warns once for a missing part and stages the rest", async () => {
  const result = await stage(part("missing.step").repeat(2) + part("gear.step"));
  expect(result.warnings).toHaveLength(1);
  expect(result.warnings[0]).toContain("mech/missing.step");
  expect(result.staged).toEqual([["tmp-1.step", "mech/gear.step"]]);
  expect(result.xml).not.toContain("missing.step");
  expect(result.xml).toContain("<Id>tmp-1.step</Id>");
});

browserTest("stageStepXml propagates storage failures", async () => {
  await expect(stage(part("failed.step"))).rejects.toThrow("Disk full");
});

browserTest("stageStepXml allows 200 distinct siblings and counts missing files", async () => {
  const full = Array.from({ length: 200 }, (_, i) => part(i + ".step")).join("");
  expect((await stage(full + part("0.step"))).staged).toHaveLength(200);
  await expect(stage(part("missing.step") + full)).rejects.toThrow("over 200");
});

browserTest("stageStepXml rejects nested, absolute and traversal paths", async () => {
  const files = ["sub/a.step", "/a.step", "../a.step", "..\\a.stp", "C:a.step"];
  await Promise.all(files.map(file => expect(stage(part(file))).rejects.toThrow("nested part paths")));
}, 15000);
