// bun web/test/ask-wrap-e2e.mjs after installing tools/browser dependencies and building web.
import assert from "node:assert/strict";
import { createRequire } from "node:module";
import { resolve } from "node:path";

const root = resolve(import.meta.dir, "../..");
const { chromium } = createRequire(resolve(root, "tools/browser/package.json"))("playwright-core");
const built = await Bun.build({
  entrypoints: ["chat", "composer", "onboard", "proposal-card"].map((name) => resolve(root, `web/src/${name}.ts`)),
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
    new ComposerView(pane, {});
    const ask = {
      id: "q", kind: "input", state: "open", head: "The agent asks", question: "x".repeat(260),
      options: [
        { id: "a", label: "Wait for both changes ".repeat(12), description: "Build all packages ".repeat(18) },
        { id: "b", label: "x".repeat(180), description: "9".repeat(220) },
        { id: "c", label: "y".repeat(180) },
      ],
    };
    const token = "x".repeat(260);
    const { renderOnboardTour } = await import("/onboard.js");
    renderOnboardTour(document.querySelector("#setup"), {
      id: "bots", title: "Bots", body: "Sign in",
      bots: [{ id: "orders", title: token, body: token }],
      extras: [{ label: token, note: token, buttons: [{ label: "Connect to this account ".repeat(4), action: "x", value: "" }] }],
    }, {});
    document.querySelector("#setup details").open = true;
    const failed = { kind: "user", text: "aaa", localState: "failed" };
    chat.setThread({ id: "t" }, [
      { ...failed, id: "local-1", localWhy: "No AI provider connected yet. Open Settings → Accounts to connect Claude, Codex, Antigravity, or another provider." },
      { ...failed, id: "local-2", localWhy: token, text: token, attachments: [{ name: token + ".txt" }] },
      { id: "a", kind: "assistant", text: token },
      { id: "p", kind: "ask", ask: { id: "p", kind: "approval", state: "open", question: "Suggested settings", proposal: { items: [{ key: "theme", label: token, page: token, proposed: token, effect: token }] } } },
      { id: "q", kind: "ask", ask },
    ], false, null, null);
    chat.showProposalError("p", token);
    new ChatView(document.querySelector("#reports"), {}).setThread({ id: "r" }, [
      { id: "report", at: 1700000000000, kind: "assistant", text: "Landed", push: { items: [{
        kind: "landed", badge: "LANDED", title: "Fixed and landed", body: token,
        project: { id: "p", title: token, icon: "cpu", css: "#5b9cf5" }, source: token, checks: "passed", links: ["PR #2567", "Open thread", token].map(label => ({ label, url: "https://example.org" })),
      }] } },
    ], false, null, null);
    chat.setNoProvider({ head: "No provider", text: token, button: "Accounts" });
  });
  // The chat draws the rows near the view, and again once their heights are known: what is measured is the end of that, not a step of it.
  const settled = () => page.locator("#chat").evaluate(async (pane) => {
    const scroll = pane.querySelector(".bp-timeline-scroll");
    const now = () => [scroll.scrollTop, scroll.scrollHeight, scroll.clientHeight, scroll.clientWidth, scroll.querySelectorAll("*").length].join();
    for (let same = 0, frames = 0, last = ""; same < 5; frames++) {
      if (frames > 600) throw Error("the chat never came to rest: " + last);
      await new Promise(requestAnimationFrame);
      same = now() === last ? same + 1 : 0;
      last = now();
    }
  });
  // A split chat stays narrow even when the window is wide.
  await page.setViewportSize({ width: 1320, height: 900 });
  for (const width of [240, 350, 930]) {
    await page.locator("#reports").evaluate((el, w) => { el.style.width = w + "px"; }, width);
    const report = await page.getByTestId("push-report").evaluate((card) => {
      const box = card.getBoundingClientRect();
      const buttons = [...card.querySelectorAll(".bp-push-pill .bp-push-link-word")];
      const leaks = [...card.querySelectorAll(".bp-push-head > *, .bp-push-actions > *, .bp-push-body")]
        .filter(n => n.getBoundingClientRect().left < box.left - 1 || n.getBoundingClientRect().right > box.right + 1);
      const owner = card.querySelector(".bp-push-project-name");
      const source = card.querySelector(".bp-push-src");
      const icon = card.querySelector('[data-project-icon="cpu"] svg');
      const kind = card.querySelector(".bp-push-kind");
      const fits = icon.getBoundingClientRect().width === 14 && kind.scrollWidth <= kind.clientWidth &&
        [owner, source].every(n => n.clientWidth > 0 && n.scrollWidth > n.clientWidth && getComputedStyle(n).textOverflow === "ellipsis");
      return { fits, leaks: leaks.length, single: buttons.filter(n => {
        const range = document.createRange();
        range.selectNodeContents(n);
        return n.clientWidth > 0 && new Set([...range.getClientRects()].map(r => r.top)).size === 1;
      }).length, wrapped: getComputedStyle(card.querySelector(".bp-push-head")).flexWrap };
    });
    assert.deepEqual(report, { fits: true, leaks: 0, single: 3, wrapped: width < 560 ? "wrap" : "nowrap" }, `report at ${width}`);
  }
  for (const width of [930, 280, 420]) {
    // high enough that every row is near the view, so every row is drawn and checked
    await page.setViewportSize({ width, height: 6000 });
    await page.locator("#chat").evaluate((el, w) => { el.style.width = w + "px"; }, width);
    await settled();
    // Check both edges of each painted text fragment. scrollWidth alone misses
    // overflow to the left of a right-aligned flex row.
    const bounds = await page.evaluate(() => {
      const leaks = [];
      const cards = document.querySelectorAll(".bp-entry-user, .bp-entry-assistant, .bp-no-provider, .bp-ask-card, .bp-proposal, .bp-ob-bot, .bp-ob-extras");
      for (const card of cards) {
        const box = card.getBoundingClientRect();
        const walker = document.createTreeWalker(card, NodeFilter.SHOW_TEXT);
        const range = document.createRange();
        while (walker.nextNode()) {
          range.selectNodeContents(walker.currentNode);
          for (const rect of range.getClientRects()) {
            if (rect.left < box.left - 1 || rect.right > box.right + 1) {
              leaks.push([card.className, walker.currentNode.parentElement.className, rect.left, rect.right]);
              break;
            }
          }
        }
      }
      const failures = [...document.querySelectorAll(".bp-entry-time.is-failed")];
      const wrapped = failures.filter((el) => {
        const range = document.createRange();
        range.selectNodeContents(el);
        return range.getClientRects().length > 1;
      });
      return { cards: cards.length, wrapped: wrapped.length, actions: document.querySelectorAll(".bp-entry-user .bp-entry-act").length, leaks };
    });
    assert.deepEqual(bounds, { cards: 8, wrapped: 2, actions: 8, leaks: [] }, `text bounds at ${width}`);
    await page.setViewportSize({ width, height: 900 });
    await settled();
    await page.locator("#chat .bp-timeline-scroll").evaluate((scroll) => { scroll.scrollTop = scroll.scrollHeight; });
    await settled();
    const dock = await page.locator("#chat").evaluate((pane) => {
      const composer = pane.querySelector(".bp-composer").getBoundingClientRect();
      const card = pane.querySelector(`[data-testid="ask-q"]`).getBoundingClientRect();
      const send = pane.querySelector('[data-testid="composer-send"]').getBoundingClientRect();
      return {
        bottom: Math.round(pane.getBoundingClientRect().bottom - composer.bottom),
        padding: Math.round(composer.bottom - send.bottom),
        gap: Math.round(composer.top - card.bottom),
      };
    });
    assert.equal(dock.bottom, 0, `composer at ${width}`);
    assert.ok(dock.padding >= 0 && dock.padding <= 16, `Send padding ${dock.padding} at ${width}`);
    assert.ok(dock.gap >= 0 && dock.gap <= 32, `ask gap ${dock.gap} at ${width}`);
    const card = page.getByTestId("ask-q");
    const result = await card.evaluate((el) => {
      const fields = [...el.querySelectorAll(".bp-ask-opt-label, .bp-ask-opt-desc")];
      return {
        overflow: [el, ...el.querySelectorAll(".bp-ask-opts, button"), ...fields]
          .filter((node) => node.scrollWidth > node.clientWidth).map((node) => node.className),
        wrapped: fields.filter((node) => {
          const range = document.createRange();
          range.selectNodeContents(node);
          return range.getClientRects().length > 1;
        }).length,
      };
    });
    assert.deepEqual(result, { overflow: [], wrapped: 5 }, `chat width ${width}`);
  }

  // A page the question is about is open and not on show: the card has the way there, an approval's has not.
  await page.reload();
  await page.addStyleTag({ path: resolve(root, "web/dist/assets/style.css") });
  await page.evaluate(async () => {
    const { ChatView } = await import("/chat.js");
    window.opened = 0;
    window.chat = new ChatView(document.querySelector("#chat"), { onOpenBrowser: () => { window.opened++; } });
    const ask = (id, kind, state) => ({ id, kind: "ask", ask: { id, kind, state, question: "Signed in?", options: [{ id: "y", label: "Yes" }, { id: "n", label: "No" }], multi: true, allowOther: true } });
    window.chat.setThread({ id: "t" }, [ask("old", "input", "answered"), ask("may", "approval", "open"), ask("q", "input", "open")], false, null, null);
  });
  const offers = page.locator(".bp-ask-browser:visible");
  const other = page.locator('[data-testid="ask-q"] .bp-ask-other input'), yes = page.locator('[data-testid="ask-q"] .bp-ask-opt-btn').first();
  await other.fill("half an answer");
  await yes.click();
  assert.equal(await offers.count(), 0);
  await page.evaluate(() => window.chat.setBrowserOffered(true));
  assert.deepEqual(await offers.evaluateAll((all) => all.map((el) => el.dataset.testid)), ["ask-browser-q"]);
  assert.equal(await offers.textContent(), "Open Browser");
  await offers.click();
  assert.equal(await page.evaluate(() => window.opened), 1);
  await page.evaluate(() => window.chat.setBrowserOffered(false));
  assert.equal(await offers.count(), 0);
  assert.equal(await other.inputValue(), "half an answer");
  assert.ok(await yes.evaluate((el) => el.classList.contains("selected")));

  // Hit the indicator, row padding and description in a narrow scrolling chat.
  await page.reload();
  await page.addStyleTag({ path: resolve(root, "web/dist/assets/style.css") });
  await page.setViewportSize({ width: 310, height: 380 });
  await page.evaluate(async () => {
    const { ChatView } = await import("/chat.js");
    const pane = document.querySelector("#chat");
    pane.className = "bp-center";
    pane.style.height = "100vh";
    window.answers = [];
    const chat = new ChatView(pane, { onAnswerAsk: (...args) => window.answers.push(args) });
    const ask = {
      id: "multi", kind: "input", state: "open", question: "Which items?", multi: true, allowOther: true,
      options: Array.from("ABCDEFG", label => ({ id: label, label, description: "Include in the review" })),
    };
    window.view = chat;
    chat.setThread({ id: "t" }, [{ id: "q", kind: "ask", ask }], false, null, null);
  });
  const card = page.getByTestId("ask-multi");
  const options = card.locator(".bp-ask-opt-btn");
  const first = options.first();
  const mark = first.locator(".bp-ask-opt-label");
  await mark.click({ position: { x: 5, y: 8 } });
  assert.equal(await first.getAttribute("aria-pressed"), "true");
  assert.equal(await mark.textContent(), "✓ A");
  await first.click({ position: { x: 5, y: 8 } });
  assert.equal(await mark.textContent(), "○ A");
  await options.last().locator(".bp-ask-opt-desc").click();
  await mark.click({ position: { x: 5, y: 8 } });
  await card.locator("input").fill("  extra  ");
  assert.deepEqual(await page.evaluate(() => window.answers), []);
  await card.locator(".bp-ask-other button.primary").click();
  assert.deepEqual(await page.evaluate(() => window.answers), [["multi", "A, G, extra"]]);
  // The × in the card's corner is the empty answer; Escape in the card is the same, unless something is typed there.
  const x = card.getByRole("button", { name: "Dismiss", exact: true });
  assert.equal(await x.textContent(), "×");
  assert.deepEqual(await x.evaluate((el) => {
    const b = el.getBoundingClientRect(), c = el.closest(".bp-ask-card").getBoundingClientRect();
    return { square: b.width === b.height && b.width >= 24, corner: c.right - b.right < 16 && b.top - c.top < 16 };
  }), { square: true, corner: true });
  await x.click();
  assert.deepEqual(await page.evaluate(() => window.answers.splice(0)), [["multi", "A, G, extra"], ["multi", ""]]);
  await card.locator("input").press("Escape");
  assert.deepEqual(await page.evaluate(() => window.answers), [], "typed words are kept");
  assert.equal(await page.evaluate(() => document.activeElement === document.body), true, "and the keyboard is given back");
  await card.locator("input").fill("");
  await card.locator("input").press("Escape");
  assert.deepEqual(await page.evaluate(() => window.answers.splice(0)), [["multi", ""]]);
  // A question and a settings proposal are cards in the thread: nothing lies over the page and nothing takes the keyboard.
  await page.setViewportSize({ width: 900, height: 620 });
  await page.evaluate(() => {
    const item = { key: "theme", label: "Theme", page: "Appearance", current: "Light", proposed: "Dark", effect: "Exposes the Web UI on your tailnet via Tailscale HTTPS. Only paired browsers get in.", reason: "Easier at night" };
    window.view.setThread({ id: "t2" }, [
      { id: "u", kind: "user", text: "Pick a connector and carry on." },
      { id: "old", kind: "ask", ask: { id: "old", kind: "input", state: "answered", question: "Which LDO?", answered: "" } },
      { id: "s", kind: "ask", ask: { id: "s", kind: "approval", state: "open", question: "Suggested settings", proposal: { reason: "The screen is bright at night.", from: "Fix the build", items: [item, { ...item, key: "quiet", label: "Quiet hours", current: "", proposed: "22:00-07:00", reason: "" }] } } },
      { id: "q2", kind: "ask", ask: { id: "q2", kind: "input", state: "open", head: "The agent asks · Connector", question: "Which connector should the board use?", allowOther: true, options: [{ id: "usb-c", label: "USB-C", description: "Fits the case as drawn", primary: true }, { id: "jst", label: "JST" }] } },
    ], false, null, null);
  });
  await settled();
  assert.deepEqual(await page.evaluate(() => ({
    focus: document.activeElement === document.body,
    modal: document.querySelectorAll("[aria-modal], [role=dialog]").length,
    outside: [...document.querySelectorAll(".bp-ask-card")].filter((el) => !el.closest("#chat .bp-timeline-scroll") && !el.closest("#reports")).length,
    dismissed: document.querySelector('[data-testid="ask-old"] .bp-ask-answered').textContent,
    // only an open question has the ×: a dismissed one stays dismissed, and a proposal (as an approval) is accepted or declined by name
    crosses: [...document.querySelectorAll("#chat .bp-ask-dismiss")].map((el) => el.dataset.testid),
  })), { focus: true, modal: 0, outside: 0, dismissed: "Dismissed", crosses: ["ask-dismiss-q2"] });
  if (process.env.SHOT) await page.locator("#chat").screenshot({ path: process.env.SHOT });
  await page.getByTestId("proposal-item-1").click();
  await page.getByTestId("proposal-accept").click();
  await page.getByTestId("proposal-decline").click();
  assert.deepEqual(await page.evaluate(() => window.answers), [["s", "accept:theme"], ["s", "decline"]]);
} finally {
  await browser.close();
}
