// bun web/test/a11y-e2e.mjs after installing tools/browser dependencies and building web.
import assert from "node:assert/strict";
import { createRequire } from "node:module";
import { resolve } from "node:path";

const root = resolve(import.meta.dir, "../..");
const { chromium } = createRequire(resolve(root, "tools/browser/package.json"))("playwright-core");

const built = await Bun.build({
  entrypoints: ["sidebar", "chat", "composer", "rail"].map((name) => resolve(root, `web/src/${name}.ts`)),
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
  const page = await browser.newPage({ viewport: { width: 1280, height: 720 } });
  const modules = new Map(await Promise.all(built.outputs.map(async (o) => [o.path.split("/").pop(), await o.text()])));
  await page.route("**/*", (r) => {
    const js = modules.get(r.request().url().split("/").pop());
    return r.fulfill(js ? { contentType: "text/javascript", body: js }
      : { contentType: "text/html", body: '<!doctype html><html><body><div class="bp-shell"><div id="side" class="bp-sidebar"></div><div id="chat" class="bp-center"></div><div id="rail" class="bp-rail"></div></div></body></html>' });
  });
  await page.goto("http://127.0.0.1:39931/");
  await page.addStyleTag({ path: resolve(root, "web/dist/assets/style.css") });

  await page.evaluate(async () => {
    const { SidebarView } = await import("/sidebar.js");
    const { ChatView } = await import("/chat.js");
    const { ComposerView } = await import("/composer.js");

    const side = new SidebarView(document.querySelector("#side"), {
      onSelectThread: () => {},
      onNewThread: () => {},
      onFolderAct: () => {},
    });
    side.setSections([
      {
        id: "recent",
        kind: "threads",
        title: "Recent",
        count: 3,
        rows: [
          { id: "t1", title: "Active unread thread", unread: true, word: "done", ago: "1m" },
          { id: "t2", title: "Working thread", word: "running", ago: "2m" },
          { id: "t3", title: "Blocked thread", word: "needs", ago: "3m" },
        ],
      },
    ], [], []);
    side.setSelected("t1");

    const chatEl = document.querySelector("#chat");
    const chat = new ChatView(chatEl, {});
    chat.showBtw("?", "Quick note from agent");

    const composer = new ComposerView(chatEl, {});
    // Render one attachment chip to expose its remove button
    composer.attachments = [{ name: "schematic.png", mime: "image/png", size: 1200, dataUrl: "data:image/png;base64,iVBORw0KGgo=" }];
    composer.renderAttachments?.();
  });

  const cdp = await page.context().newCDPSession(page);
  const { nodes } = await cdp.send("Accessibility.getFullAXTree");
  const btns = nodes.filter((n) => n.role?.value === "button" && !n.ignored);

  const axProp = (n, name) => n.properties?.find((p) => p.name === name)?.value?.value;

  // 1. Active thread must exist as a button in Chrome's AXTree and carry aria-current="page"
  const activeBtn = btns.find((n) => n.name?.value === "Active unread thread");
  assert.ok(activeBtn, "Active unread thread button must exist in AXTree");
  assert.equal(await page.locator('#side [role="button"][aria-current="page"]').textContent(), "Active unread thread");

  // 2. Unread, working, needs/asks, and finished rows must expose their status words in AXTree
  const activeDesc = activeBtn.description?.value || "";
  assert.match(activeDesc, /Unread/i, `Unread thread must announce Unread in AXTree description, got: ${JSON.stringify(activeDesc)}`);

  const workingBtn = btns.find((n) => n.name?.value === "Working thread");
  assert.ok(workingBtn, "Working thread button must exist in AXTree");
  assert.match(workingBtn.description?.value || "", /working|running/i, `Working thread must announce status, got: ${JSON.stringify(workingBtn.description?.value)}`);

  const blockedBtn = btns.find((n) => n.name?.value === "Blocked thread");
  assert.ok(blockedBtn, "Blocked thread button must exist in AXTree");
  assert.match(blockedBtn.description?.value || "", /needs|ask|waiting|input|approve/i, `Needs-answer thread must announce status, got: ${JSON.stringify(blockedBtn.description?.value)}`);

  // 3. No symbol-only button names ("×", "+", "✎") in Chrome's AXTree
  const badSymbolBtns = btns.filter((n) => /^[×✕+\-<>↑▶⏸✎]$/.test((n.name?.value || "").trim()));
  assert.equal(badSymbolBtns.length, 0, `Symbol-only buttons in AXTree: ${JSON.stringify(badSymbolBtns.map((b) => b.name?.value))}`);

  console.log("web-names AXTree checks passed");
} finally {
  await browser.close();
}
