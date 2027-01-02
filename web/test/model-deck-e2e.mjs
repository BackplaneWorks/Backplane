// bun web/test/model-deck-e2e.mjs [pictures folder] after installing tools/browser dependencies and building web.
// The phone's full model picker on a touch screen: looking at other agents, choosing and starring ask the hub for nothing but lists and the star; Cancel, a tap
// outside and Escape leave the thread as it is; Set sends the whole draft once. At a phone's size, both of a folding phone's, and not on a desktop.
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
const js = await built.outputs[0].text(), chunk = readFileSync(resolve(root, "web/dist/assets/model-deck-sheet.js"), "utf8");
const levels = (...v) => ["", ...v].map((value) => ({ value, label: value || "auto" })), speed = [{ value: "", label: "Normal" }, { value: "fast", label: "Fast" }];
const model = (value, note, efforts, speeds = []) => ({ value, note, ok: true, why: "", efforts, speeds });
const E5 = ["", "low", "medium", "high", "max"], agents = {
  claude: { ok: true, why: "", efforts: levels("low", "medium", "high", "xhigh", "max"), models: [model("", "", E5), model("opus", "Opus 5.5 · claude-opus-5-5", ["", "low", "medium", "high", "xhigh", "max"], speed), model("sonnet", "Sonnet 5.5 · claude-sonnet-5-5", E5), model("haiku", "Haiku 4.5 · claude-haiku-4-5", [])] },
  codex: { ok: true, why: "", efforts: levels("low", "medium", "high", "xhigh"), models: [model("", "", ["", "low", "medium", "high"]), model("gpt-6.1-sol", "GPT-6.1-Sol · Latest frontier agentic coding model.", ["", "low", "medium", "high", "xhigh"], speed), model("gpt-6.1-mini", "GPT-6.1-Mini · Small and fast.", ["", "low", "medium"])] },
  grok: { ok: false, why: "not installed on this machine", efforts: [], models: [] },
};
const star = (provider, value, note) => ({ key: `${provider}/${value}`, provider, model: value, label: value, note, ok: true, why: "" });
const picker = { chip: "claude / opus", provider: "claude", model: "opus", agents, favorites: [star("claude", "opus", "Opus 5.5 · claude-opus-5-5"), star("claude", "haiku", "Haiku 4.5 · claude-haiku-4-5")], favoriteKeys: ["claude/opus", "claude/haiku"], sections: [
  { title: "Agent", action: "provider", choices: Object.keys(agents).map((v) => ({ value: v, label: v, on: v === "claude", ok: agents[v].ok, why: agents[v].why })) },
  { title: "Model", action: "model", choices: agents.claude.models.map((m) => ({ value: m.value, label: m.value || "default", note: m.note, on: m.value === "opus", ok: true })) },
  { title: "Effort", action: "effort", choices: agents.claude.efforts.map((e) => ({ ...e, on: e.value === "high", ok: true })) },
  { title: "Speed", action: "speed", choices: speed.map((e) => ({ ...e, on: !e.value, ok: true })) },
  { title: "Permissions", action: "runtime", choices: [["full-access", "Full access"], ["approval-required", "Approval required"]].map(([value, label], i) => ({ value, label, on: !i, ok: true })) },
] };

const browser = await chromium.launch({ channel: "chrome", headless: true });
async function open(width, height, { touch = true, deck = chunk } = {}) {
  const context = await browser.newContext({ viewport: { width, height }, hasTouch: touch, isMobile: touch, deviceScaleFactor: 2 }), page = await context.newPage();
  await page.route("**/*", (r) => {
    const url = r.request().url();
    if (url.includes("model-deck-sheet.js")) return deck ? r.fulfill({ contentType: "text/javascript", body: deck }) : r.abort();
    return r.fulfill(url.endsWith("composer.js") ? { contentType: "text/javascript", body: js } : { contentType: "text/html", body: '<!doctype html><meta name="viewport" content="width=device-width, initial-scale=1"><div id="chat"></div>' });
  });
  await page.goto("http://127.0.0.1:39930/");
  await page.addStyleTag({ path: resolve(root, "web/dist/assets/style.css") });
  await page.evaluate(async (picker) => {
    const { ComposerView } = await import("/composer.js"), pane = document.querySelector("#chat");
    pane.className = "bp-center";
    pane.style.cssText = "height:100vh;display:flex;flex-direction:column;justify-content:flex-end";
    window.did = [];
    const view = new ComposerView(pane, {
      getFavoriteModels: () => picker.favoriteKeys,
      onLoadModelPicker: async () => ({ picker }),
      onSelectModel: (p, m) => { window.did.push(["model", p, m]); },
      onSelectEffort: (e) => { window.did.push(["effort", e]); },
      onToggleFavorite: async (p, m, on) => { window.did.push(["star", p, m, on]); return null; },
      onSetModel: async (deck, to) => { if (window.refuse) throw new Error("The hub said no"); await window.held; window.did.push(["set", deck.request(to)]); },
      isRunning: () => !!window.turn,
    });
    view.setPickerContext("t1");
    view.setState(true, false);
  }, picker);
  const id = (x) => page.locator(`[data-testid="${x}"]:not([inert] *)`); // (only what is on show)
  return { page, id, tap: (x) => id(x)[touch ? "tap" : "click"](), did: () => page.evaluate(() => window.did), up: () => id("model-deck").count(),
    shot: (name) => shots ? page.screenshot({ path: resolve(shots, `web-deck-${name}.png`) }) : undefined, close: () => context.close() };
}

try {
  await Promise.all([[390, 760, "phone"], [466, 678, "folded"], [626, 890, "unfolded"], [890, 626, "unfolded-wide"], [760, 390, "phone-wide"], [320, 480, "small"]].map(async ([w, h, name]) => {
    const t = await open(w, h), rest = () => t.page.waitForTimeout(700);
    await t.tap("composer-model-chip");
    await t.id("deck-model-claude/sonnet").waitFor();
    await rest();
    await t.shot(`${name}-open`);
    assert.equal(await t.id("deck-set").isDisabled(), true, `${name}: nothing to set yet`);
    await t.tap("deck-agent-codex");
    await rest();
    const tile = await t.id("deck-model-codex/gpt-6.1-sol").boundingBox();
    assert.ok(tile.x >= 0 && tile.x + tile.width <= w, `${name}: the agent's page is the one on show`);
    await t.shot(`${name}-a-browsing`);
    await t.tap("deck-star-codex/gpt-6.1-sol");
    await t.page.waitForTimeout(50);
    assert.deepEqual(await t.did(), [["star", "codex", "gpt-6.1-sol", true]], `${name}: a star is only a star`);
    assert.equal(await t.id("deck-set").isDisabled(), true, `${name}: and no draft`);
    await t.shot(`${name}-c-starred`);
    await t.tap("deck-model-codex/gpt-6.1-sol");
    const ramp = await t.id("deck-effort").boundingBox();
    await t.page.mouse.move(ramp.x + 4, ramp.y + 20);
    await t.page.mouse.down();
    await t.page.mouse.move(ramp.x + ramp.width * 0.72, ramp.y + 20, { steps: 5 });
    await t.page.mouse.up();
    await t.tap("deck-speed-fast");
    assert.match(await t.id("deck-next").innerText(), /GPT-6\.1-Sol[\s\S]*High · Fast/, name);
    assert.match(await t.id("deck-now").innerText(), /Opus 5\.5/, name);
    const dock = await t.id("deck-set").boundingBox();
    assert.ok(dock.y + dock.height <= h && dock.x + dock.width <= w, `${name}: Set is on the page`);
    await t.shot(`${name}-b-chosen`);
    assert.equal((await t.did()).length, 1, `${name}: a draft is only a draft`);
    // three ways out that change nothing
    await t.tap("deck-cancel");
    assert.equal(await t.up(), 0);
    for (const out of [() => t.page.keyboard.press("Escape"), () => h < 480 && w > 600 ? t.tap("deck-cancel") : t.page.touchscreen.tap(w / 2, 6)]) { // (a phone on its side: the sheet is the whole page)
      await t.tap("composer-model-chip");
      await t.tap("deck-agent-codex");
      await rest();
      await t.tap("deck-model-codex/gpt-6.1-mini");
      await out();
      assert.equal(await t.up(), 0, `${name}: put away`);
    }
    assert.equal((await t.did()).length, 1, `${name}: nothing was sent`);
    // the pages turned by hand, as far as the agent that is not installed; then Set
    await t.tap("composer-model-chip");
    await t.tap("deck-agent-grok");
    await rest();
    assert.match(await t.page.locator('.bp-deck-page[data-id="grok"]').innerText(), /Not installed on this machine/, name);
    await t.page.locator(".bp-deck-pages").evaluate((n) => { n.dispatchEvent(new Event("touchstart")); n.scrollTo({ left: n.clientWidth * 2, behavior: "instant" }); });
    await rest();
    assert.equal(await t.id("deck-agent-codex").getAttribute("aria-selected"), "true", `${name}: the wheel follows the page`);
    await t.tap("deck-model-codex/gpt-6.1-mini");
    await t.id("deck-effort").focus();
    await t.page.keyboard.press("End");
    await t.page.evaluate(() => { window.refuse = true; });
    await t.tap("deck-set");
    await t.page.getByText("The hub said no").waitFor();
    await t.page.evaluate(() => { window.refuse = false; window.held = new Promise((ok) => { window.letGo = ok; }); });
    await t.tap("deck-set");
    // on its way: nothing closes it, so no message is written before the hub has taken it all
    await t.tap("deck-cancel");
    await t.page.keyboard.press("Escape");
    await t.page.evaluate(() => document.querySelector('[data-testid="model-deck"]').parentElement.click());
    await rest();
    assert.equal(await t.up(), 1, `${name}: it stays until the hub has answered`);
    await t.page.evaluate(() => window.letGo());
    await t.id("model-deck").waitFor({ state: "detached" });
    assert.deepEqual((await t.did()).slice(1), [["set", { provider: "codex", model: "gpt-6.1-mini", effort: "medium", speed: "" }]], `${name}: one request with all of it`);
    await t.close();
  }).concat([(async () => {
    const t = await open(390, 760);
    await t.page.evaluate(() => { window.turn = true; });
    await t.tap("composer-model-chip");
    await t.tap("deck-find");
    await t.id("deck-search").fill("sol");
    assert.equal(await t.page.locator(".bp-deck-tile").count(), 1, "the search goes over every agent");
    await t.tap("deck-model-codex/gpt-6.1-sol");
    assert.equal(await t.id("deck-set").isDisabled(), true, "no other agent while a turn runs");
    await t.shot("phone-search");
    await t.close();
  })(), (async () => {
    const t = await open(390, 760, { deck: "" });
    await t.tap("composer-model-chip");
    await t.id("model-picker").waitFor();
    await t.close();
  })(), (async () => {
    const t = await open(1280, 800, { touch: false });
    await t.tap("composer-model-chip");
    await t.id("model-picker").waitFor();
    assert.equal(await t.up(), 0, "a desktop keeps its list");
    await t.close();
  })()]));
  console.log("the phone's model picker: all passed");
} finally { await browser.close(); }
