// bun web/test/keyboard-e2e.mjs after installing tools/browser dependencies and building web.
import assert from "node:assert/strict";
import { createRequire } from "node:module";
import { resolve } from "node:path";

const root = resolve(import.meta.dir, "../..");
const { chromium } = createRequire(resolve(root, "tools/browser/package.json"))("playwright-core");
const built = await Bun.build({
  entrypoints: ["chat", "rail", "sidebar", "palette", "addproject"].map((name) => resolve(root, `web/src/${name}.ts`)),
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
      : { contentType: "text/html", body: '<!doctype html><div id="root"><textarea></textarea></div>' });
  });
  await page.goto("http://127.0.0.1:39928/");
  await page.addStyleTag({ path: resolve(root, "web/dist/assets/style.css") });
  const press = (key) => page.keyboard.press(key);
  await page.evaluate(async () => {
    const { AddProjectDialog } = await import("/addproject.js");
    const message = document.querySelector("textarea");
    message.focus();
    window.add = new AddProjectDialog(document.querySelector("#root"), {
      hub: { hasFeature: () => false, rpc: async () => ({ path: "/projects", dirs: ["Radio"] }) },
    });
    add.open();
  });
  await page.keyboard.type("folder");
  assert.equal(await page.locator("textarea").inputValue(), "", "typing in New project reached the message box");
  assert.equal(await page.getByRole("dialog", { name: "New project" }).count(), 1);
  assert.equal(await page.getByRole("textbox", { name: "Path" }).count(), 1);
  await page.locator("textarea").focus();
  assert.equal(await page.locator("textarea:focus").count(), 0);
  await press("Escape");
  assert.equal(await page.locator("textarea:focus").count(), 1);
  assert.equal(await page.evaluate(async () => {
    add.open();
    const dialog = document.querySelector("dialog[open]");
    const closed = new Promise(resolve => dialog.addEventListener("close", resolve, { once: true }));
    dialog.close();
    await closed;
    return add.isOpen();
  }), false);
  await page.evaluate(() => { add.open(); add.close(); add.open(); });
  await page.evaluate(() => new Promise(requestAnimationFrame));
  assert.ok(await page.evaluate(() => add.isOpen()));
  await press("Escape");
  console.log("New project keeps the message box out of reach until it closes");

  await page.evaluate(async () => {
    const { CommandPalette } = await import("/palette.js");
    window.palette = new CommandPalette(document.querySelector("#root"), {
      getState: () => ({ projects: [], threads: [], bots: [], railItems: [], commands: [], selectedThreadId: "" }),
    });
    palette.open();
  });
  const input = page.getByTestId("palette-input");
  for (const key of ["Shift+Tab", "Tab", "ArrowDown", "ArrowUp"]) {
    await press(key);
    assert.ok(await input.evaluate(e => document.activeElement === e), key);
    const selected = await page.getByRole("option", { selected: true }).getAttribute("id");
    assert.ok(selected);
    assert.equal(await input.getAttribute("aria-activedescendant"), selected);
  }
  await input.fill("a query");
  assert.equal(await input.getAttribute("aria-activedescendant"), null);
  await press("Escape");
  assert.equal(await page.locator("textarea:focus").count(), 1);
  assert.equal(await page.evaluate(async () => {
    palette.open();
    const dialog = document.querySelector("dialog[open]");
    const closed = new Promise(resolve => dialog.addEventListener("close", resolve, { once: true }));
    dialog.close();
    await closed;
    return palette.isOpen();
  }), false);
  await page.evaluate(() => { palette.open(); palette.close(); palette.open(); });
  await page.evaluate(() => new Promise(requestAnimationFrame));
  assert.ok(await page.evaluate(() => palette.isOpen()));
  await press("Escape");
  console.log("Commands holds focus and identifies the selected option");

  await page.evaluate(async () => {
    const { SidebarView } = await import("/sidebar.js");
    window.presses = []; window.redraw = true;
    const host = document.createElement("div");
    host.className = "bp-sidebar";
    document.body.appendChild(host);
    const sidebar = new SidebarView(host, { onSelectThread: id => { presses.push(id); if (redraw) sidebar.setSelected(id); } });
    sidebar.setActiveTab("projects");
    sidebar.setData([{ id: "p", title: "Radio" }], ["Filter", "Motor", ...Array.from({ length: 216 }, (_, i) => "Radio " + i)].map(title =>
      ({ id: title, title, project: "p", state: "idle", updatedAt: Date.now() })), [], []);
  });
  const create = page.getByTestId("new-thread-p");
  await create.focus();
  await press("Tab");
  assert.equal(await page.locator('.bp-thread-title[tabindex="0"]').count(), 1);
  await press("Enter");
  await press("ArrowDown");
  await press("Space");
  await press("ArrowUp");
  assert.equal(await page.locator(".bp-thread-title:focus").textContent({ timeout: 1000 }), "Filter");
  assert.deepEqual(await page.evaluate(() => presses), ["Filter", "Motor"]);
  assert.equal(await page.getByRole("button", { name: "New thread in Radio" }).count(), 1);
  await page.evaluate(() => { redraw = false; });
  await page.getByTestId("thread-row-Filter").locator(".bp-thread-title").click();
  assert.equal(await page.locator(".bp-thread-title:focus:not(:focus-visible)").count(), 0);
  console.log("Both thread titles take a key and New thread names its project");

  await page.evaluate(async () => {
    const { RailView } = await import("/rail.js");
    const host = document.createElement("div");
    host.className = "bp-rail";
    document.body.appendChild(host);
    window.presses = [];
    const rail = new RailView(host, id => { presses.push(id); rail.setActive(id); }, id => presses.push("split " + id));
    rail.setItems([{ id: "review", label: "Review", icon: "review" }, { id: "files", label: "Files", icon: "files" }]);
  });
  await page.getByTestId("rail-review").focus();
  await press("Enter");
  assert.equal(await page.locator(":focus").getAttribute("data-rail-id", { timeout: 1000 }), "review");
  await press("Tab");
  await press("Tab");
  assert.equal(await page.locator(":focus").getAttribute("data-testid", { timeout: 1000 }), "rail-split-files");
  assert.equal(await page.getByRole("button", { name: "Split Files" }).count(), 1);
  await press("Space");
  await press("Enter");
  assert.deepEqual(await page.evaluate(() => presses), ["review", "split files", "split files"]);
  console.log("Review keeps focus and the split action is independent");

  await page.addStyleTag({ path: resolve(root, "web/dist/assets/wasm.css") });
  await page.evaluate(() => {
    document.body.innerHTML = '<div class="bp-ap-bar indeterminate"><div class="bp-ap-bar-fill"></div></div>' +
      '<button class="bp-btn-busy"></button><div class="bp-mp-spin"></div><div class="bpw-progress-bar"></div>';
  });
  const animations = () => page.evaluate(() => document.getAnimations().map(a => a.animationName).sort());
  const ordinary = ["bp-ap-slide", "bp-btn-spin", "bp-mp-spin", "bpw-indeterminate"];
  await page.emulateMedia({ reducedMotion: "no-preference" });
  assert.deepEqual(await animations(), ordinary);
  await page.emulateMedia({ reducedMotion: "reduce" });
  assert.deepEqual(await animations(), []);
  console.log("The four progress indicators move only with ordinary motion");

  await page.evaluate(async () => {
    const { ChatView } = await import("/chat.js");
    document.body.innerHTML = '<div class="bp-center"></div>';
    window.chat = new ChatView(document.querySelector(".bp-center"), {});
    window.th = { id: "t", title: "Filter", project: "p", state: "working", status: "active" };
    chat.setThread(th, [], false, null, null);
  });
  const notice = page.getByRole("status");
  assert.equal(await notice.count(), 1);
  assert.equal(await notice.getAttribute("aria-live"), "polite");
  assert.deepEqual(await notice.evaluate(el => {
    const mutations = new MutationObserver(() => {});
    mutations.observe(el, { childList: true, subtree: true, characterData: true });
    const changes = [];
    const record = () => { if (mutations.takeRecords().length) changes.push(el.textContent); };
    const push = t => { chat.updateThreadMeta(t, true); record(); };
    const asking = { ...th, state: "asking", status: "blocked" };
    const done = { ...th, state: "idle", status: "finished" };
    chat.setParas([{ id: "one", text: "A moving" }]);
    chat.applyParas({ id: "one", append: " answer", ids: ["one"] });
    record();
    chat.updateThreadMeta(done); // sidebar copy, not the open subscription
    record();
    push({ ...done, id: "elsewhere" });
    push(asking);
    push(asking);
    push(th);
    push({ ...th, state: "failed", status: "failed" });
    push(th);
    push(done);
    push({ ...done, title: "Renamed" });
    mutations.disconnect();
    return changes;
  }), ["The agent asks", "", "Finished"]);
  await notice.evaluate(() => {
    chat.connected();
    chat.updateThreadMeta(th, true);
    chat.updateThreadMeta({ ...th, state: "asking" }, true);
    chat.setThread({ ...th, state: "asking" }, [], false, null, null);
    chat.updateThreadMeta({ ...th, state: "asking" }, true);
  });
  assert.equal(await notice.textContent(), "");
  console.log("Only changes on the open thread announce a question or finish");

  await page.mouse.move(1200, 700);
  await page.evaluate(async () => {
    const { ChatView } = await import("/chat.js");
    document.body.innerHTML = '<div class="bp-center"></div>';
    window.deletes = [];
    const view = new ChatView(document.querySelector(".bp-center"), { onDeleteEntry: e => deletes.push(e.id) });
    view.setThread(th, [{ id: "a", kind: "assistant", text: "Hello" }], false, null, null);
  });
  const trash = page.getByTestId("entry-delete-a");
  assert.equal(await trash.count(), 1);
  await page.getByRole("button", { name: "Reply", exact: true }).focus();
  await press("Tab");
  assert.ok(await trash.evaluate(el => el.matches(":focus-visible") && getComputedStyle(el).opacity === "1"));
  await press("Enter");
  assert.equal(await page.getByTestId("entry-delete-ask-a").count(), 1);
  assert.deepEqual(await page.evaluate(() => deletes), []);
  assert.equal(await page.locator(".bp-entry-del-ask button:last-child:focus").count(), 1);
  await press("Shift+Tab");
  await press("Space");
  assert.deepEqual(await page.evaluate(() => deletes), ["a"]);
  console.log("Tab reaches Delete and Enter still asks first");

  await page.evaluate(async () => {
    const { SidebarView } = await import("/sidebar.js");
    document.body.innerHTML = '<div class="bp-sidebar"></div>';
    const side = new SidebarView(document.querySelector(".bp-sidebar"), { onSelectThread() {} });
    side.setActiveTab("focus");
    side.setSections([{ id: "running", kind: "threads", title: "Running", count: 1,
      rows: [{ id: "t", title: "Filter", word: "running", say: "Tracing", detail: "Audio" }] }], [], []);
  });
  const compact = page.getByRole("button", { name: "Filter", exact: true });
  assert.equal(await compact.count(), 1);
  await compact.focus();
  const cdp = await page.context().newCDPSession(page);
  const ax = (await cdp.send("Accessibility.getFullAXTree")).nodes;
  const filter = ax.find(n => n.role?.value === "button" && n.name?.value === "Filter");
  assert.match(filter.description.value, /Working.*Tracing.*Audio/);
  console.log("A focused compact thread describes its status and keeps its detail");
} finally {
  await browser.close();
}
