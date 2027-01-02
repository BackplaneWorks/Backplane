// bun web/test/favorite-models-e2e.mjs [pictures folder] after installing tools/browser dependencies and building web.
// The composer's model held on a touch screen: one continuous touch brings the favorites up, lights a row and switches on letting go. At a phone's
// size, at both of a folding phone's, and as low as its keyboard leaves the page. A tap still opens the full picker.
import assert from "node:assert/strict";
import { mkdirSync, readdirSync, readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { resolve } from "node:path";

const root = resolve(import.meta.dir, "../.."), shots = process.argv[2];
if (shots) mkdirSync(shots, { recursive: true });
const MARKS = resolve(root, "assets/providers");
const { chromium } = createRequire(resolve(root, "tools/browser/package.json"))("playwright-core");
const marks = Object.fromEntries(readdirSync(MARKS).filter((f) => f.endsWith(".svg")).map((f) => {
  const svg = readFileSync(resolve(MARKS, f), "utf8");
  return [f.slice(0, -4), { viewBox: svg.match(/viewBox="([^"]+)"/)[1], d: svg.match(/ d="([^"]+)"/)[1] }];
}));
const built = await Bun.build({
  entrypoints: [resolve(root, "web/src/composer.ts")],
  target: "browser",
  plugins: [{
    name: "fixture",
    setup(build) {
      build.onResolve({ filter: /^virtual:provider-marks$/ }, () => ({ path: "marks", namespace: "marks" }));
      build.onLoad({ filter: /.*/, namespace: "marks" }, () => ({ contents: `export const PROVIDER_MARKS=${JSON.stringify(marks)}` }));
      build.onResolve({ filter: /^virtual:i18n$/ }, () => ({ path: "locale", namespace: "locale" }));
      build.onLoad({ filter: /.*/, namespace: "locale" }, () => ({ contents: "export const CATALOGS={en:{}}" }));
    },
  }],
});
const js = await built.outputs[0].text(), chunk = readFileSync(resolve(root, "web/dist/assets/favorite-models-menu.js"), "utf8");
const browser = await chromium.launch({ channel: "chrome", headless: true });
const fav = (provider, model, note, ok = true, why = "") => ({ key: `${provider}/${model}`, provider, model, label: model, note, on: model === "opus", ok, why });
const three = [fav("claude", "opus", "Opus 5.5 · claude-opus-5-5"), fav("codex", "gpt-6.1-sol", "GPT-6.1-Sol"), fav("grok", "grok-4.5", "", false, "not installed on this machine")];
const many = Array.from({ length: 14 }, (_, i) => fav("claude", `m${i}`, `Model ${i}`));

/** chunks: what the hub does with each request for the menu's own script, in turn ("fail", or how long it takes in ms); at once after that. */
async function open(width, height, favorites, chunks = []) {
  const context = await browser.newContext({ viewport: { width, height }, hasTouch: true, isMobile: true, deviceScaleFactor: 2 });
  const page = await context.newPage();
  await page.route("**/favorite-models-menu.js", async (r) => {
    const does = chunks.shift() ?? 0;
    if (does === "fail") return r.abort();
    await new Promise((done) => setTimeout(done, does));
    await r.fulfill({ contentType: "text/javascript", body: chunk });
  });
  await page.route(/^(?!.*favorite-models-menu).*$/, (r) => r.fulfill(r.request().url().endsWith("composer.js") ? { contentType: "text/javascript", body: js }
    : { contentType: "text/html", body: '<!doctype html><meta name="viewport" content="width=device-width, initial-scale=1"><div id="chat"></div>' }));
  await page.goto("http://127.0.0.1:39929/");
  await page.addStyleTag({ path: resolve(root, "web/dist/assets/style.css") });
  await page.evaluate(async (favorites) => {
    const { ComposerView } = await import("/composer.js");
    const pane = document.querySelector("#chat");
    pane.className = "bp-center";
    pane.style.cssText = "height:100vh;display:flex;flex-direction:column;justify-content:flex-end";
    window.picked = [];
    window.asked = 0;
    const sections = [
      { title: "Agent", action: "provider", choices: [{ value: "claude", label: "claude", on: true, ok: true }, { value: "codex", label: "codex", on: false, ok: true }] },
      { title: "Model", action: "model", choices: [{ value: "opus", label: "opus", on: true, ok: true }, { value: "sonnet", label: "sonnet", on: false, ok: true }] },
    ];
    window.view = new ComposerView(pane, {
      getFavoriteModels: () => favorites.map((f) => f.key),
      onLoadModelPicker: async () => { window.asked++; if (window.fail) throw new Error("The hub is away"); return { picker: { chip: "claude / opus", provider: "claude", model: "opus", sections, favorites, favoriteKeys: favorites.map((f) => f.key) } }; },
      onSelectModel: (provider, model) => { window.picked.push(`${provider}/${model}`); },
    });
    window.view.setPickerContext("t1");
    window.view.setState(true, false);
  }, favorites);
  const cdp = await context.newCDPSession(page);
  const finger = (type, at) => cdp.send("Input.dispatchTouchEvent", { type, touchPoints: at ? [{ x: at[0], y: at[1], id: 1 }] : [] });
  const middle = async (id) => { const b = await page.getByTestId(id).boundingBox(); assert.ok(b, `${id} is not on the page`); return [b.x + b.width / 2, b.y + b.height / 2]; };
  const chip = await middle("composer-model-chip");
  const menu = page.getByTestId("favorite-models");
  const hold = async () => { await finger("touchStart", chip); await menu.waitFor({ timeout: 2000 }); await page.waitForTimeout(170); };
  const slide = async (from, to) => { for (let i = 1; i <= 8; i++) await finger("touchMove", [from[0] + (to[0] - from[0]) * i / 8, from[1] + (to[1] - from[1]) * i / 8]); };
  const state = () => page.evaluate(() => ({ picked: window.picked, lit: [...document.querySelectorAll(".bp-fav-row.is-lit")].map((e) => e.dataset.testid), menu: !!document.querySelector(".bp-fav-menu"), full: !document.querySelector('[data-testid="model-picker"]').classList.contains("bp-hidden"), typing: document.activeElement?.tagName === "TEXTAREA" }));
  const shot = (name) => shots ? page.screenshot({ path: resolve(shots, `web-${name}.png`) }) : undefined;
  return { page, finger, middle, chip, menu, hold, slide, state, shot, close: () => context.close() };
}

try {
  await Promise.all([[390, 760, "phone"], [390, 430, "phone-keyboard"], [466, 678, "folded"], [466, 340, "folded-keyboard"], [890, 626, "unfolded"], [626, 480, "unfolded-keyboard"]].map(async ([w, h, name]) => {
    const t = await open(w, h, three);
    await t.page.locator("textarea").focus();
    // one touch: held, slid onto a row, let go
    await t.hold();
    const row = await t.middle("favorite-codex-gpt-6.1-sol"), box = await t.menu.boundingBox();
    assert.ok(box.x >= 0 && box.y >= 0 && box.x + box.width <= w && box.y + box.height < t.chip[1], `${name}: whole on the page, clear of the finger`);
    await t.slide(t.chip, row);
    assert.deepEqual((await t.state()).lit, ["favorite-codex-gpt-6.1-sol"], name);
    await t.shot(name);
    await t.finger("touchEnd");
    assert.deepEqual(await t.state(), { picked: ["codex/gpt-6.1-sol"], lit: [], menu: false, full: false, typing: true }, `${name}: switched, the keyboard stays`);
    // let go outside, on the unavailable one, on the current one: nothing changes
    for (const to of [[w - 4, 4], "favorite-grok-grok-4.5", "favorite-claude-opus"]) {
      await t.hold();
      await t.slide(t.chip, typeof to === "string" ? await t.middle(to) : to);
      await t.finger("touchEnd");
      const s = await t.state();
      assert.deepEqual([s.picked.length, s.menu, s.full], [1, false, false], `${name}: ${to}`);
    }
    // let go without moving: it stays for a tap
    await t.hold();
    await t.finger("touchEnd");
    assert.equal((await t.state()).menu, true, `${name}: stays open`);
    await t.page.touchscreen.tap(...await t.middle("favorite-codex-gpt-6.1-sol"));
    assert.deepEqual([(await t.state()).picked.length, (await t.state()).menu, (await t.state()).typing], [2, false, true], `${name}: tapped`);
    // and a tap is the full picker, opened and closed
    await t.page.touchscreen.tap(...t.chip);
    assert.deepEqual([(await t.state()).full, (await t.state()).menu], [true, false], `${name}: a tap opens the full picker`);
    await t.page.touchscreen.tap(...t.chip);
    assert.equal((await t.state()).full, false, `${name}: and closes it`);
    await t.close();
  }).concat([(async () => {
    const t = await open(390, 760, []);
    await t.hold();
    await t.slide(t.chip, await t.middle("favorite-none"));
    await t.shot("none");
    await t.finger("touchEnd");
    assert.deepEqual([(await t.state()).full, (await t.state()).menu], [true, false], "no favorites: the full picker");
    await t.close();
  })(), (async () => {
    // more than fit: a finger held at the top brings the rest
    const t = await open(466, 340, many);
    await t.hold();
    const box = await t.menu.boundingBox();
    await t.slide(t.chip, [t.chip[0], box.y + 4]);
    await t.page.waitForFunction(() => document.querySelector(".bp-fav-menu").scrollTop === 0, null, { timeout: 8000 });
    await t.finger("touchEnd");
    assert.deepEqual((await t.state()).picked, ["claude/m13"], "the last one, scrolled to");
    await t.close();
  })(), (async () => {
    // the menu key, arrows and Enter; a hub that does not answer
    const t = await open(890, 626, three);
    await t.page.waitForTimeout(600); // the script comes when the page is idle
    await t.page.getByTestId("composer-model-chip").focus();
    await t.page.getByTestId("composer-model-chip").dispatchEvent("contextmenu");
    await t.page.waitForTimeout(100);
    await t.page.keyboard.press("ArrowUp");
    await t.page.keyboard.press("Enter");
    assert.deepEqual((await t.state()).picked, ["codex/gpt-6.1-sol"], "by keyboard");
    await t.page.evaluate(() => { window.fail = true; window.view.invalidateModelPicker(); });
    await t.finger("touchStart", t.chip);
    await t.page.waitForTimeout(500);
    await t.finger("touchEnd");
    assert.equal((await t.state()).menu, false, "nothing listed: no empty menu that says there are no favorites");
    await t.close();
  })(), (async () => {
    // pressed before the menu's script is there: the same touch still gets it
    const t = await open(390, 760, three, [900]);
    await t.hold();
    await t.slide(t.chip, await t.middle("favorite-codex-gpt-6.1-sol"));
    await t.finger("touchEnd");
    assert.deepEqual((await t.state()).picked, ["codex/gpt-6.1-sol"], "a late script");
    await t.close();
  })(), (async () => {
    // the script did not come: a tap is the full picker as ever, and the next press gets it
    const t = await open(390, 760, three, ["fail"]);
    await t.page.waitForEvent("requestfailed", { timeout: 4000 }).catch(() => {});
    await t.page.touchscreen.tap(...t.chip);
    assert.equal((await t.state()).full, true, "a tap without the script");
    await t.page.touchscreen.tap(...t.chip);
    await t.hold();
    await t.slide(t.chip, await t.middle("favorite-codex-gpt-6.1-sol"));
    await t.finger("touchEnd");
    assert.deepEqual((await t.state()).picked, ["codex/gpt-6.1-sol"], "after a failed script");
    await t.close();
  })()]));
  console.log("favorite models: every touch passed");
} finally { await browser.close(); }
