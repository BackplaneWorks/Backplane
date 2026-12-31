// Real headless Chrome test: ticked multi-select choices on an open ask card survive live redraws and clear once answered.
import assert from "node:assert/strict";
import { createRequire } from "node:module";
import { resolve } from "node:path";

const root = resolve(import.meta.dir, "../..");
const { chromium } = createRequire(resolve(root, "tools/browser/package.json"))("playwright-core");

const built = await Bun.build({
  entrypoints: [resolve(root, "web/src/chat.ts")],
  target: "browser",
  plugins: [{
    name: "test-locale",
    setup(build) {
      build.onResolve({ filter: /^virtual:provider-marks$/ }, () => ({ path: "marks", namespace: "marks" }));
      build.onLoad({ filter: /.*/, namespace: "marks" }, () => ({ contents: "export const PROVIDER_MARKS={}" }));
      build.onResolve({ filter: /^virtual:i18n$/ }, () => ({ path: "locale", namespace: "fixture" }));
      build.onLoad({ filter: /.*/, namespace: "fixture" }, () => ({ contents: "export const CATALOGS={en:{}}" }));
    },
  }],
});

const browser = await chromium.launch({ channel: "chrome", headless: true });
try {
  const page = await browser.newPage();
  const js = await built.outputs[0].text();
  await page.route("**/*", (r) => r.fulfill(
    r.request().url().endsWith(".js")
      ? { contentType: "text/javascript", body: js }
      : { contentType: "text/html", body: '<div id="chat" style="height:600px;overflow:auto"></div>' },
  ));
  await page.goto("http://127.0.0.1:39931/");
  const res = await page.evaluate(async () => {
    const { ChatView } = await import("/chat.js");
    const words = new Map();
    const answers = [];
    const cv = new ChatView(document.querySelector("#chat"), {
      onAnswerAsk: (id, ans) => answers.push({ id, ans }),
      askWords: { get: (id) => words.get(id) ?? "", set: (id, v) => words.set(id, v) },
    });
    const askEntry = {
      id: "e2", kind: "ask", text: "Pick checks", at: 2000,
      ask: {
        id: "a1", kind: "input", state: "open", multi: true, allowOther: true,
        question: "Pick checks",
        options: [{ id: "drc", label: "Run DRC" }, { id: "erc", label: "Run ERC" }],
      },
    };
    cv.setThread({ id: "t1", title: "Alpha", project: "p1", updatedAt: 2000 }, [
      { id: "e1", kind: "assistant", text: "Working...", at: 1000 },
      askEntry,
    ]);
    const optBtn = [...document.querySelectorAll("#chat .bp-ask-opts button")].find((b) => b.textContent?.includes("Run DRC"));
    optBtn.click();
    const inp = document.querySelector("#chat .bp-ask-other input");
    inp.value = "Check silkscreen";
    inp.dispatchEvent(new Event("input", { bubbles: true }));

    // Trigger a live redraw of the ask entry itself (e.g., status/stream update)
    cv.upsertEntry({ ...askEntry, text: "Pick checks (updated)" });

    const optAfter = [...document.querySelectorAll("#chat .bp-ask-opts button")].find((b) => b.textContent?.includes("Run DRC"));
    const pressedAfter = optAfter?.getAttribute("aria-pressed");
    const textAfter = optAfter?.textContent?.trim();
    const inpAfter = document.querySelector("#chat .bp-ask-other input")?.value;

    // Submit should include both the surviving ticked option and the typed text
    document.querySelector("#chat .bp-ask-other button.primary").click();

    // Mark answered -> clears stored selection
    cv.upsertEntry({ ...askEntry, ask: { ...askEntry.ask, state: "answered", answered: "drc, Check silkscreen" } });
    return { pressedAfter, textAfter, inpAfter, answers };
  });
  assert.equal(res.pressedAfter, "true", "ticked choice must remain pressed after live redraw");
  assert.ok(res.textAfter?.startsWith("✓"), "ticked choice must keep checkmark after live redraw");
  assert.equal(res.inpAfter, "Check silkscreen", "typed text must survive live redraw");
  assert.deepEqual(res.answers, [{ id: "a1", ans: "drc, Check silkscreen" }]);
  console.log("ASK_MULTI_PERSIST_OK:", JSON.stringify(res));
} finally {
  await browser.close();
}
