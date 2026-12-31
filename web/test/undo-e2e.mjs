// bun web/test/undo-e2e.mjs after installing tools/browser dependencies and building web: undo and redo in the message box with real keys,
// in Chrome and, when there is one (FIREFOX=<its program>), in Firefox.
import assert from "node:assert/strict";
import { createRequire } from "node:module";
import { resolve } from "node:path";

const root = resolve(import.meta.dir, "../..");
const { chromium, firefox } = createRequire(resolve(root, "tools/browser/package.json"))("playwright-core");
const built = await Bun.build({
  entrypoints: [resolve(root, "web/src/composer.ts")],
  target: "browser",
  plugins: [{
    name: "test-locale",
    setup(build) {
      build.onResolve({ filter: /^virtual:/ }, (a) => ({ path: a.path, namespace: "fixture" }));
      build.onLoad({ filter: /.*/, namespace: "fixture" }, () => ({ contents: "export const PROVIDER_MARKS={}; export const CATALOGS={en:{}}" }));
    },
  }],
});
const js = await built.outputs[0].text();
const browsers = [["Chrome", () => chromium.launch({ channel: "chrome", headless: true })]];
if (process.env.FIREFOX) browsers.push(["Firefox", () => firefox.launch({ channel: "moz-firefox", executablePath: process.env.FIREFOX, headless: true })]);
else console.log("FIREFOX is not set: Chrome only");

for (const [name, launch] of browsers) {
  const browser = await launch();
  try {
    const page = await browser.newPage({ viewport: { width: 900, height: 700 } });
    page.setDefaultTimeout(15000);
    await page.route("**/*", (r) => r.fulfill(r.request().url().endsWith("composer.js") ? { contentType: "text/javascript", body: js }
      : { contentType: "text/html", body: '<!doctype html><textarea id="from"></textarea><div id="box" class="bp-center"></div>' }));
    await page.goto("http://127.0.0.1:39929/");
    await page.addStyleTag({ path: resolve(root, "web/dist/assets/style.css") });
    await page.evaluate(async () => {
      const { ComposerView } = await import("/composer.js");
      window.view = new ComposerView(document.querySelector("#box"), { onSend() {}, onDraftChange: (t) => { window.draft = t; }, onQueryMentions: async (_q, s) => [{ sigil: s, id: "bub", label: "Bub", word: `${s}bub` }] });
      view.setState(true, false);
    });
    const box = page.getByTestId("composer-input"), type = (t) => page.keyboard.type(t);
    const is = async (text, caret = text.length) => assert.deepEqual(await box.evaluate((t) => [t.value, t.selectionStart]), [text, caret], name);
    const undo = async (...texts) => { for (const t of texts) { await page.keyboard.press("Control+z"); await is(...[t].flat()); } };
    const redo = async (...texts) => { for (const t of texts) { await page.keyboard.press("Control+Shift+z"); await is(...[t].flat()); } };
    const thread = async (text = "") => { await page.evaluate((t) => view.setDraft(t, false, false), text); await box.focus(); await page.keyboard.press("Control+End"); };

    // typing goes back word by word, a paste and a deletion in one step each
    await page.locator("#from").fill("PASTED\ntext");
    await page.locator("#from").press("Control+a");
    await page.keyboard.press("Control+c");
    await thread();
    await type("one two ");
    await page.keyboard.press("Control+v");
    await type(" three");
    for (let i = 0; i < 3; i++) await page.keyboard.press("Backspace");
    await undo("one two PASTED\ntext three", "one two PASTED\ntext ", "one two PASTED\ntext", "one two ", "one ", "", "");
    assert.equal(await page.evaluate(() => draft), "", "the kept draft follows");
    await redo("one ", "one two ", "one two PASTED\ntext");
    await page.keyboard.press("Control+y");
    await is("one two PASTED\ntext ");
    await type("new");
    await redo("one two PASTED\ntext new"); // nothing to redo after typing
    await page.keyboard.press("Control+Home");
    await type("At");
    await undo(["one two PASTED\ntext new", 0], "one two PASTED\ntext ");

    // a picked mention
    await thread();
    await type("ask @bu");
    await page.locator("[data-testid=slash-item-bub], .bp-popup-row").first().waitFor();
    await page.keyboard.press("Enter");
    await is("ask @bub ");
    await type("now");
    await undo("ask @bub ", "ask @bu", "ask ", "");
    await redo("ask ", "ask @bu", "ask @bub ", "ask @bub now");

    // words said into the middle: the caret stays after them, all of them are one step
    await thread();
    await type("start end");
    for (let i = 0; i < 3; i++) await page.keyboard.press("ArrowLeft");
    await page.evaluate(() => { view.dictate("start one end", 9); view.dictate("start one two end", 13); });
    await is("start one two end", 13);
    await undo(["start end", 6], ["start ", 6]);

    // an edited message put back after what was being typed
    await thread();
    await type("half");
    await page.evaluate(() => view.setDraft("half\n\nthe edited one"));
    await undo("half", "");
    await redo("half", "half\n\nthe edited one");

    // a sent message and another thread's words never come back
    await type(" sent");
    await page.keyboard.press("Enter");
    await undo("");
    await redo("");
    await type("text of A");
    await thread("draft of B");
    await undo("draft of B");
    await redo("draft of B");
    await type("!");
    await undo("draft of B", "draft of B");

    // a mark never comes back without its picture
    await thread();
    await type("see ");
    await page.evaluate(() => {
      const d = new DataTransfer();
      d.items.add(new File([new Uint8Array(9)], "a.png", { type: "image/png" }));
      document.querySelector("#box > *").dispatchEvent(new DragEvent("drop", { dataTransfer: d, bubbles: true, cancelable: true }));
    });
    await is("see [Image 1] ");
    await type("it");
    await undo("see [Image 1] ", "see [Image 1] ");
    await page.keyboard.press("Backspace");
    await page.keyboard.press("Backspace");
    assert.equal(await page.evaluate(() => view.getAttachments().length), 0);
    const left = await box.inputValue();
    await undo(left);

    // a long draft: a step back is no slower than a key, and the caret is in view
    const long = Array.from({ length: 5000 }, (_, i) => `line ${i} of a long message with a few more words`).join("\n");
    await thread(long);
    await type(" end");
    await undo(long + " ");
    const ms = await box.evaluate((t) => { const a = performance.now(); for (const shift of [true, false]) t.dispatchEvent(new KeyboardEvent("keydown", { key: "z", code: "KeyZ", ctrlKey: true, shiftKey: shift, bubbles: true, cancelable: true })); return performance.now() - a; });
    assert.ok(ms < 1500, `${name}: ${ms} ms`);
    assert.ok(await box.evaluate((t) => t.scrollHeight - t.clientHeight - t.scrollTop < 40), "the end is in view");
    await page.keyboard.press("Control+Home");
    await page.waitForTimeout(100);
    await undo(long);
    await page.waitForTimeout(100);
    assert.ok(await box.evaluate((t) => t.scrollHeight - t.clientHeight - t.scrollTop < 40), `${name}: undo shows the place it changed`);
    console.log(`${name}: ok (${Math.round(ms / 2)} ms a step at 5,000 lines)`);
  } finally { await browser.close(); }
}
