// bun web/test/a11y-e2e.mjs after installing tools/browser dependencies and building web.
import assert from "node:assert/strict";
import { createRequire } from "node:module";
import { resolve } from "node:path";

const root = resolve(import.meta.dir, "../..");
const { chromium } = createRequire(resolve(root, "tools/browser/package.json"))("playwright-core");

const built = await Bun.build({
  entrypoints: ["sidebar", "chat", "composer", "rail", "focus", "dom"].map((name) => resolve(root, `web/src/${name}.ts`)),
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
      : { contentType: "text/html", body: '<!doctype html><html><body><div class="bp-app"><div class="bp-body"><div id="side" class="bp-sidebar"></div><div id="chat" class="bp-center"></div><div id="rail" class="bp-rail"></div></div></div></body></html>' });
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

  // 4. web-dialogs: opening FocusView moves focus in, Tab stays inside, Escape restores focus to opener
  await page.evaluate(async () => {
    const { FocusView } = await import("/focus.js");
    const opener = document.createElement("button");
    opener.id = "focus-opener";
    opener.textContent = "Open Focus";
    document.body.append(opener);
    opener.focus();
    let n = 0;
    const mkSnap = () => ({ enabled: true, soloCalendar: false, rhythm: "adaptive", pendingCount: n++, mode: "morning", brief: { summary: `Summary ${n}` }, commitments: [{ id: `c${n}`, title: `Item ${n}`, state: "open" }] });
    const hub = { rpc: async () => mkSnap(), rpcHeld: async () => mkSnap() };
    const fv = new FocusView(hub, () => {});
    window.__fv = fv;
    await fv.open("morning");
  });
  await page.waitForSelector('[data-testid="focus-modal"]');
  const dialogAx = (await cdp.send("Accessibility.getFullAXTree")).nodes.find((n) => n.role?.value === "dialog" && !n.ignored);
  assert.ok(dialogAx, "Focus modal must expose role='dialog' in Chrome AXTree");
  const modalProp = dialogAx.properties?.find((p) => p.name === "modal")?.value?.value;
  assert.equal(modalProp, true, "Focus modal must expose aria-modal='true' in Chrome AXTree");
  const focusInDialog = await page.evaluate(() => Boolean(document.querySelector('[data-testid="focus-modal"]')?.contains(document.activeElement)));
  assert.equal(focusInDialog, true, "Opening Focus modal must move focus inside the dialog");
  for (let i = 0; i < 8; i++) await page.keyboard.press("Tab");
  const stillInDialog = await page.evaluate(() => Boolean(document.querySelector('[data-testid="focus-modal"]')?.contains(document.activeElement)));
  assert.equal(stillInDialog, true, "Tab must stay trapped inside Focus modal");
  // Redraw inside Focus modal drops the focused button; Tab must still stay inside the dialog
  await page.evaluate(async () => {
    const btn = document.querySelector('[data-testid="focus-modal"] button');
    btn?.focus();
    await window.__fv.refresh();
  });
  await page.keyboard.press("Tab");
  const afterRedrawInDialog = await page.evaluate(() => Boolean(document.querySelector('[data-testid="focus-modal"]')?.contains(document.activeElement)));
  assert.equal(afterRedrawInDialog, true, "Tab after Focus modal redraw must stay inside the dialog");
  await page.keyboard.press("Escape");
  assert.equal(await page.locator('[data-testid="focus-modal"]').count(), 0, "Escape must close Focus modal");
  const restoredId = await page.evaluate(() => document.activeElement?.id || "");
  assert.equal(restoredId, "focus-opener", "Closing Focus modal must restore focus to its opener");

  // On a coarse pointer (phone), trapDialog without keepTextFocus must focus the box rather than popping the keyboard on a text input
  const coarseTarget = await page.evaluate(async () => {
    const { trapDialog } = await import("/dom.js");
    const orig = window.matchMedia;
    window.matchMedia = (q) => ({ matches: q.includes("coarse"), media: q, onchange: null, addListener() {}, removeListener() {}, addEventListener() {}, removeEventListener() {}, dispatchEvent() { return false; } });
    const dlg = document.createElement("div");
    dlg.id = "coarse-dlg";
    const inp = document.createElement("input");
    inp.type = "text";
    inp.id = "coarse-inp";
    dlg.append(inp);
    document.body.append(dlg);
    const rel = trapDialog(dlg, { label: "Test" });
    await Promise.resolve();
    const got = document.activeElement?.id || "";
    rel();
    dlg.remove();
    window.matchMedia = orig;
    return got;
  });
  assert.equal(coarseTarget, "coarse-dlg", `Coarse pointer must focus dialog box, not text input (got ${coarseTarget})`);
  console.log("web-dialogs AXTree & focus-trap checks passed");

  // 5. web-zoom-motion: 200% (640x360) and 400% (320x180) zoom keep composer & Send reachable; reduced-motion stops spinners
  await page.evaluate(() => {
    document.querySelector("#focus-opener")?.remove();
    document.querySelector(".bp-thread-banners")?.replaceChildren();
    document.querySelector(".bp-attach-rm")?.closest(".bp-attach-strip, .bp-attachments, .bp-composer-attachments")?.replaceChildren();
  });
  for (const [label, w, h, text] of [["200%", 640, 360, ""], ["400%", 320, 180, ""], ["200%, long draft", 640, 360, "words ".repeat(300)], ["400%, long draft", 320, 180, "words ".repeat(300)]]) {
    await page.setViewportSize({ width: w, height: h });
    await page.locator("textarea").first().fill(text);
    const box = await page.evaluate(() => {
      const ta = document.querySelector("textarea")?.getBoundingClientRect();
      const send = document.querySelector(".bp-send-btn")?.getBoundingClientRect();
      return {
        vw: window.innerWidth, vh: window.innerHeight,
        ta: ta ? { top: Math.round(ta.top), bottom: Math.round(ta.bottom), right: Math.round(ta.right) } : null,
        send: send ? { top: Math.round(send.top), bottom: Math.round(send.bottom), right: Math.round(send.right) } : null,
      };
    });
    assert.ok(box.ta && box.ta.bottom <= box.vh && box.ta.right <= box.vw, `${label} zoom: textarea out of viewport: ${JSON.stringify(box)}`);
    assert.ok(box.send && box.send.bottom <= box.vh && box.send.right <= box.vw, `${label} zoom: Send button out of viewport: ${JSON.stringify(box)}`);
  }
  await page.emulateMedia({ reducedMotion: "reduce" });
  const anims = await page.evaluate(() => {
    const check = (tag, cls, pseudo) => {
      const el = document.createElement(tag);
      el.className = cls;
      document.body.append(el);
      const a = getComputedStyle(el, pseudo).animationName;
      el.remove();
      return a;
    };
    return {
      busy: check("button", "bp-btn-busy", "::before"),
      dotRun: check("span", "dot run"),
      micLive: check("button", "mic live"),
    };
  });
  for (const [k, v] of Object.entries(anims)) {
    assert.equal(v, "none", `${k} must not animate under prefers-reduced-motion: reduce, got ${v}`);
  }
  console.log("web-zoom-motion checks passed");
} finally {
  await browser.close();
}
