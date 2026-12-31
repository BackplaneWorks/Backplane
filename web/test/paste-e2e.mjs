// bun web/test/paste-e2e.mjs after installing tools/browser dependencies and building web: what is pasted into a box and what goes out of it,
// in Chrome and, when there is one (FIREFOX=<its program>), in Firefox.
import assert from "node:assert/strict";
import { createRequire } from "node:module";
import { resolve } from "node:path";

const root = resolve(import.meta.dir, "../..");
const { chromium, firefox } = createRequire(resolve(root, "tools/browser/package.json"))("playwright-core");
const built = await Bun.build({
  entrypoints: ["chat", "composer", "swarm", "viewers/diff-pane"].map((name) => resolve(root, `web/src/${name}.ts`)),
  target: "browser",
  naming: "[name].js",
  plugins: [{
    name: "test-locale",
    setup(build) {
      build.onResolve({ filter: /^virtual:/ }, (a) => ({ path: a.path, namespace: "fixture" }));
      build.onLoad({ filter: /.*/, namespace: "fixture" }, () => ({ contents: "export const PROVIDER_MARKS={}; export const CATALOGS={en:{}}" }));
    },
  }],
});
const modules = new Map(await Promise.all(built.outputs.map(async (o) => [o.path.split("/").pop(), await o.text()])));
const browsers = [["Chrome", () => chromium.launch({ channel: "chrome", headless: true })]];
if (process.env.FIREFOX) browsers.push(["Firefox", () => firefox.launch({ channel: "moz-firefox", executablePath: process.env.FIREFOX, headless: true })]);
else console.log("FIREFOX is not set: Chrome only");

const ANSWER = "Before it\nsecond line\n\n```python\n    if ready:\n        go()\n```\n\n| Part | Value |\n|---|---|\n| R1 | 10k |\n| `R2 a` | 22k |\n\n- one\n- two\n  - inner\n\nAfter **the** end";
const CODE = "    if ready:\n        go()\n";

for (const [name, launch] of browsers) {
  const browser = await launch();
  try {
    const page = await browser.newPage({ viewport: { width: 900, height: 700 } });
    await page.route("**/*", (r) => {
      const js = modules.get(r.request().url().split("/").pop());
      return r.fulfill(js ? { contentType: "text/javascript", body: js } : { contentType: "text/html",
        body: '<!doctype html><textarea id="from"></textarea><div id="box" class="bp-center"></div><div id="chat" class="bp-center" style="height:600px"></div><div id="room"></div><div id="diff" style="position:relative;height:300px"></div>' });
    });
    page.setDefaultTimeout(15000);
    await page.goto("http://127.0.0.1:39928/");
    await page.addStyleTag({ path: resolve(root, "web/dist/assets/style.css") });
    await page.evaluate(async () => {
      const [{ ChatView }, { ComposerView }, { SwarmView }, { mountDiffPane }] = await Promise.all(["chat", "composer", "swarm", "diff-pane"].map((m) => import(`/${m}.js`)));
      window.sent = [];
      window.chat = new ChatView(document.querySelector("#chat"), {});
      window.view = new ComposerView(document.querySelector("#box"), { onSend: (t) => sent.push(t), onRunCommand: (t) => sent.push(["command", t]) });
      view.setState(true, false);
      view.setCommands([{ word: "/btw" }]);
      const room = new SwarmView(document.querySelector("#room"), { onLoad: () => new Promise(() => {}), onPost: async (_room, t) => { sent.push(t); } });
      room.open("r1");
      const lines = [{ k: 4, t: "@@ -1 +1,2 @@", o: "", n: "" }, { k: 1, t: "new", o: "", n: "2" }];
      const review = { summary: "", scope: "thread", scopes: [], context: 3, comments: [], held: 0, open: 0, undo: "",
        files: [{ name: "a.py", from: "", status: "modified", add: 1, del: 0, binary: false, acts: [], lines }] };
      mountDiffPane(document.querySelector("#diff"), { hub: { rpc: async (m, p) => { if (m === "review.code") sent.push(p.text); return { review }; } } }, "t1");
    });
    const sent = () => page.evaluate(() => sent.splice(0));
    /** `text` as another program copied it, with the keys. */
    const copy = async (text) => {
      await page.locator("#from").fill(text);
      await page.locator("#from").press("ControlOrMeta+a");
      await page.keyboard.press("ControlOrMeta+c");
    };
    const box = page.getByTestId("composer-input");
    const paste = async (into) => { await into.click(); await page.keyboard.press("ControlOrMeta+v"); };

    // code keeps the indentation of its first line and its last line break
    await copy(CODE);
    await paste(box);
    assert.equal(await box.inputValue(), CODE);
    await page.keyboard.press("Enter");
    assert.deepEqual(await sent(), [CODE], "message");
    assert.equal(await box.inputValue(), "");

    const post = page.locator("#room textarea");
    await paste(post);
    await page.keyboard.press("Enter");
    assert.deepEqual(await sent(), [CODE], "room post");

    await page.locator(".bp-diff-plus").first().click({ force: true });
    const comment = page.locator(".bp-dc-input");
    await paste(comment);
    await page.keyboard.press("ControlOrMeta+Enter");
    await page.waitForFunction(() => sent.length > 0);
    assert.deepEqual(await sent(), [CODE], "diff comment");

    // spaces alone are no message, and a command starts with its slash, the agent's own ones too
    for (const [typed, out] of [["  \n ", []], [" /compact now ", ["/compact now"]], ["  /* a */\n", ["  /* a */\n"]], [" /btw why ", [["command", "/btw why"]]]]) {
      await box.fill(typed);
      await box.press("Enter");
      assert.deepEqual(await sent(), out, JSON.stringify(typed));
      await box.fill("");
    }
    // a selection over prose, code and a table copies as lines, rows and cells; partly selected blocks as far as they are selected
    await page.evaluate((texts) => chat.setThread({ id: "t" }, texts.map((text, i) => (
      { id: `e${i}`, kind: i === 1 ? "user" : "assistant", at: 1700000000000, text })), false, null, null), [ANSWER, "Thanks,\nall good", "Second `make all` answer"]);
    /** What the clipboard holds after the text from `from` to the end of `to` is selected and copied, in the box it is pasted into. */
    const copied = async (from, to) => {
      await page.evaluate(([from, to]) => {
        const at = (word) => {
          const w = document.createTreeWalker(document.querySelector("#chat"), NodeFilter.SHOW_TEXT);
          while (w.nextNode()) { const i = w.currentNode.data.indexOf(word); if (i >= 0) return [w.currentNode, i]; }
          throw Error(`no ${word}`);
        };
        const [a, i] = at(from), [b, j] = at(to), sel = getSelection();
        document.activeElement?.blur();
        sel.removeAllRanges();
        const r = document.createRange();
        r.setStart(a, i); r.setEnd(b, j + to.length);
        sel.addRange(r);
      }, [from, to]);
      await page.keyboard.press("ControlOrMeta+c");
      await page.locator("#from").fill("");
      await paste(page.locator("#from"));
      return page.locator("#from").inputValue();
    };
    const table = "Part\tValue\nR1\t10k\nR2 a\t22k";
    assert.equal(await copied("Before", "After"), `Before it\nsecond line\n\n    if ready:\n        go()\n\n${table}\n\none\ntwo\ninner\n\nAfter`);
    assert.equal(await copied("line", "10k"), "line\n\n    if ready:\n        go()\n\nPart\tValue\nR1\t10k");
    assert.match(await copied("go()", "10k"), /^go\(\)\n+Part\tValue\nR1\t10k$/, "the browser's own");
    assert.equal(await copied("alue", "2k"), "alue\nR1\t10k\nR2 a\t22k");
    assert.equal(await copied("Before", "line"), "Before it\nsecond line");
    assert.equal(await copied("Second", "answer"), "Second make all answer", "a button inside a paragraph");
    const over = await copied("Before", "all good");
    assert.ok(over.startsWith("Before it\n") && over.endsWith("\nThanks,\nall good") && !/Copy|Reply|python/.test(over), over);
    // line breaks typed after a message make no empty tail in its bubble
    const tall = await page.evaluate(() => ["ok", "ok\n\n\n"].map((text) => {
      chat.setThread({ id: "u" }, [{ id: "u", kind: "user", at: 1700000000000, text }], false, null, null);
      return document.querySelector("#chat .bp-entry-user .bp-entry-body").getBoundingClientRect().height;
    }));
    assert.equal(tall[1], tall[0], "an empty tail under a message");
    console.log(`${name}: ok`);
  } finally {
    await browser.close();
  }
}
