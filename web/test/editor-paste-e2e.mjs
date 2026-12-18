// bun web/test/editor-paste-e2e.mjs after installing tools/browser dependencies and building web.
import assert from "node:assert/strict";
import { createRequire } from "node:module";
import { resolve } from "node:path";

const root = resolve(import.meta.dir, "../..");
const { chromium } = createRequire(resolve(root, "tools/browser/package.json"))("playwright-core");
const built = await Bun.build({
  entrypoints: ["chat", "composer", "drafts", "viewers/panes"].map((name) => resolve(root, `web/src/${name}.ts`)),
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
const browser = await chromium.launch({ ...(process.env.CHROME ? {executablePath: process.env.CHROME} : {channel: "chrome"}), headless: true });
try {
  const page = await browser.newPage();
  const modules = new Map(await Promise.all(built.outputs.map(async (o) => [o.path.split("/").pop(), await o.text()])));
  await page.route("**/*", (r) => {
    const js = modules.get(r.request().url().split("/").pop());
    return r.fulfill(js ? { contentType: "text/javascript", body: js }
      : { contentType: "text/html", body: '<div id="chat"></div><div id="setup"></div><div id="reports"></div>' });
  });
  await page.goto("http://127.0.0.1:39928/");
  await page.addStyleTag({ path: resolve(root, "web/dist/assets/style.css") });
  await page.evaluate(async () => {
    const { ChatView } = await import("/chat.js");
    const { ComposerView } = await import("/composer.js");
    const pane = document.querySelector("#chat");
    pane.className = "bp-center";
    pane.style.height = "100vh";
    const chat = new ChatView(pane, {});
    const c = window.composer = new ComposerView(pane, {});
    c.setState(true, false);
    c.setDraft("Check the overshoot at 12 µs against the capture on channel 2. ");
    const { DraftStore } = await import("/drafts.js");
    const drafts = new DraftStore(null);
    window.switchDraft = (a,b) => {
      const next = drafts.switchThread(a,b,c.getDraft(),c.getAttachments());
      c.setAttachments(next.attachments);
      c.setDraft(next.text);
    };
    const { mountDiffPane } = await import("/panes.js");
    const stage = document.createElement("section");
    stage.style.height = "230px";
    pane.prepend(stage);
    window.requests = [];
    mountDiffPane(stage,{hub:{rpc:async(method, params) => {
      if(method === "viewer.diff") return {diff:"diff --git a/src/capture.rs b/src/capture.rs\n@@ -42,2 +42,2 @@\n let dwell = 12;\n-gain = 1;\n+gain = 2;"};
      window.requests.push(params);
      return {};
    }}}, "thread-a");
  });
  await page.evaluate(pasteCaptures);
  const shot = async name => { if(process.env.SHOTS) await page.screenshot({path:process.env.SHOTS+"/"+name+".png"}); };
  const pics = page.locator(".bp-image-preview");
  await page.waitForFunction(()=>window.composer.getAttachments().length===3 && window.composer.getAttachments().every(a=>a.data));
  assert.equal(await pics.count(),3);
  await pics.first().hover();
  await shot("composer");
  for (const i of [0,1]) {
    await pics.nth(i).click();
    await page.locator("dialog img").evaluate(e=>e.decode());
    await shot("preview-"+i);
    await page.keyboard.press("Escape");
  }
  await pics.first().click();
  await page.keyboard.press("ArrowRight");
  assert.equal(await page.locator("dialog img").getAttribute("alt"),"1170x2532.png");
  await page.getByRole("button",{name:"Actual size"}).click();
  assert.equal(await page.locator("dialog img").evaluate(i=>i.classList.contains("actual")), true);
  await page.getByRole("button",{name:"Close preview"}).click();
  await page.evaluate(()=>window.switchDraft("a","b"));
  assert.equal(await pics.count(),0);
  await page.evaluate(()=>window.switchDraft("b","a"));
  assert.equal(await pics.count(),3);
  await shot("draft-restored");
  await page.locator(".bp-diff-file-head .bp-open-editor").click();
  assert.deepEqual(await page.evaluate(()=>window.requests[0]),{thread:"thread-a",path:"src/capture.rs",how:"editor",line:43,col:1});
  await shot("open");
  await page.locator(".bp-attach-rm").nth(1).click();
  assert.equal(await pics.count(),2);
  await page.evaluate(() => {
    for (let i=0;i<2;++i) document.querySelector('[data-testid="composer-input"]').dispatchEvent(new ClipboardEvent("paste",{clipboardData:window.clip,bubbles:true,cancelable:true}));
  });
  assert.equal(await pics.count(),8);
  await page.evaluate(() => Promise.all([...document.querySelectorAll(".bp-image-preview img")].map(i=>i.decode())));
  await shot("eight");
  console.log("PASS paste, preview, draft restore, diff editor location, removal");
} finally { await browser.close(); }

import { pasteCaptures } from "../../test/web/editor-shots.mjs";
