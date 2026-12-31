// bun web/test/paste-e2e.mjs after installing tools/browser dependencies and building web: what is pasted into a box and what goes out of it,
// in Chrome and, when there is one (FIREFOX=<its program>), in Firefox.
import assert from "node:assert/strict";
import { createRequire } from "node:module";
import { resolve } from "node:path";

const root = resolve(import.meta.dir, "../..");
const { chromium, firefox } = createRequire(resolve(root, "tools/browser/package.json"))("playwright-core");
const built = await Bun.build({
  entrypoints: ["accounts", "chat", "composer", "swarm", "viewers/diff-pane"].map((name) => resolve(root, `web/src/${name}.ts`)),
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
    // files that come with a paste go in as dropped ones do: what the box takes is attached, the others are named with their kind
    const give = (type, files, text = "") => page.evaluate(([type, files, text]) => {
      const data = new DataTransfer();
      if (text) data.setData("text/plain", text);
      for (const [name, mime] of files) data.items.add(new File(["x"], name, { type: mime }));
      const e = type === "paste" ? Object.defineProperty(new Event(type, { bubbles: true, cancelable: true }), "clipboardData", { value: data }) // Firefox takes none
        : new DragEvent(type, { dataTransfer: data, bubbles: true, cancelable: true });
      const own = document.querySelector("#box textarea").dispatchEvent(e); // true: left to the browser
      const box = document.querySelector("#box"), said = box.querySelector(".bp-composer-err:not(.bp-hidden)")?.textContent ?? "";
      const kept = view.getAttachments().map((a) => a.name);
      view.setAttachments([]); view.setDraft(""); view.clearError();
      return { own, kept, said };
    }, [type, files, text]);
    const png = ["a.png", "image/png"], pdf = ["c.pdf", "application/pdf"], csv = ["b.csv", "text/csv"], zip = ["d.zip", "application/zip"], bare = ["folder", ""];
    const says = "Unsupported media type: ";
    for (const type of ["paste", "drop"]) {
      assert.deepEqual(await give(type, [csv, png, zip, pdf]), { own: false, kept: ["a.png", "c.pdf"], said: `${says}b.csv (text/csv), d.zip (application/zip)` }, type);
      assert.deepEqual(await give(type, [csv, bare]), { own: false, kept: [], said: `${says}b.csv (text/csv), folder` }, type);
    }
    assert.deepEqual(await give("paste", [png], "words"), { own: false, kept: ["a.png"], said: "" }, "text and a picture, as ever");
    assert.deepEqual(await give("paste", [["x.svg", "image/svg+xml"]], "words"), { own: true, kept: [], said: "" }, "text is not lost to a file");
    assert.deepEqual(await give("paste", [], "words"), { own: true, kept: [], said: "" });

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
    // a clipboard that refuses, or is not there (a page without https): no button says "Copied", the page says "Not copied"
    const refusals = await page.evaluate(async () => {
      const { AccountsPanel } = await import("/accounts.js");
      chat.setThread({ id: "c" }, [{ id: "c", kind: "assistant", at: 1700000000000, text: "Run `make all` or\n\n```\nx = 1\n```" }], false, null, null);
      const row = { id: "p1", provider: "codex", title: "Codex", label: "Mine", state: "none", line: "", tone: "", message: "", limits: [], hold: "", actions: [],
        signin: { attempt: "a1", state: "waiting", url: "https://sign.test/device", code: "ABCD", paste: false, text: "", error: "", busy: true, done: false } };
      const list = { providers: [{ provider: "codex", title: "Codex", add: "", note: "", accounts: [row] }], own: [], error: "", note: "" };
      const panel = new AccountsPanel({ page: async () => list, view: async () => ({ account: row }), act: async () => ({}) });
      const dialog = document.createElement("dialog"), wait = () => new Promise((ok) => setTimeout(ok, 30));
      dialog.append(panel.root); document.body.append(dialog);
      await panel.load();
      await panel.show("p1");
      const out = {};
      for (const [kind, clip] of [["refused", { writeText: async () => { throw new DOMException("no", "NotAllowedError"); } }], ["absent", undefined], ["taken", { writeText: async () => {} }]]) {
        Object.defineProperty(navigator, "clipboard", { value: clip, configurable: true });
        const seen = [];
        for (const find of ["#chat .bp-entry-act", "#chat .bp-inline-copy", "#chat .bp-code-copy", "[data-testid=account-copy-code]"]) {
          if (find.includes("account")) dialog.showModal();
          document.querySelector(find).click();
          await wait();
          const b = document.querySelector(find), note = document.querySelector(".bp-editor-notice");
          seen.push([/✓|Copied/.test(b.textContent + b.title), note?.getAttribute("role") === "alert" ? note.textContent : "", Boolean(note?.closest("dialog"))]);
          note?.remove();
        }
        dialog.close();
        out[kind] = seen;
      }
      return out;
    });
    const no = [false, "Not copied", false], yes = [true, "", false];
    assert.deepEqual(refusals, { refused: [no, no, no, [false, "Not copied", true]], absent: [no, no, no, [false, "Not copied", true]], taken: [yes, yes, yes, yes] });
    console.log(`${name}: ok`);
  } finally {
    await browser.close();
  }
}
