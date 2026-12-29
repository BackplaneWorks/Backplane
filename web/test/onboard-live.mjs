// Setup in the web client against a real hub on a blank temporary home: bun web/test/onboard-live.mjs HUB_BIN OUT_DIR
// Stand-in agents only; nothing here reads or writes the person's own home or display. Prints PASS/FAIL lines; exit 1 on any FAIL.
// The page is this tree's web/dist behind a loopback port whose /ws carries the hub's token: the desktop's own web view, not a paired browser.
import { createRequire } from "node:module";
import { spawn } from "node:child_process";
import { createServer } from "node:net";
import { once } from "node:events";
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { extname, join, resolve, sep } from "node:path";

const root = resolve(import.meta.dir, "../..");
const [bin, outArg] = process.argv.slice(2);
if (!bin || !outArg) { console.error("usage: onboard-live.mjs HUB_BIN OUT_DIR"); process.exit(2); }
const out = resolve(outArg);
mkdirSync(out, { recursive: true });
const { chromium } = createRequire(resolve(process.env.BP_BROWSER_TOOLS || resolve(root, "tools/browser"), "package.json"))("playwright-core");
const base = process.env.BP_TMP || join(homedir(), ".cache/bp-tmp");
mkdirSync(base, { recursive: true });
const rig = mkdtempSync(join(base, "onboard-web-"));
let fails = 0;
const check = (ok, what, more = "") => { console.log(`${ok ? "PASS" : "FAIL"} ${what}${ok ? "" : ` ${more}`}`); if (!ok) fails++; };
const freePort = async () => { const s = createServer(); s.listen(0, "127.0.0.1"); await once(s, "listening"); const p = s.address().port; await new Promise((r) => s.close(r)); return p; };
const until = async (f, ms = 40000) => { const end = Date.now() + ms; for (;;) { const v = await f(); if (v) return v; if (Date.now() > end) return null; await Bun.sleep(150); } };

/** Each step number's distance from the middle of its box, in CSS pixels, read from the pixels drawn. */
const ink = (page) => page.locator(".bp-ob-step-mark").evaluateAll((n) => n.length).then(async (n) => {
  const out = [];
  for (let i = 0; i < n; i++) {
    // the digit itself, whatever the step's state: a passed step has a tick
    await page.locator(".bp-ob-step-mark").nth(i).evaluate((m, k) => { m.innerHTML = `<span>${k}</span>`; }, i + 1);
    const b64 = (await page.locator(".bp-ob-step-mark").nth(i).screenshot()).toString("base64");
    out.push(await page.evaluate(async (src) => {
      const img = new Image(); img.src = `data:image/png;base64,${src}`; await img.decode();
      const c = document.createElement("canvas"); c.width = img.width; c.height = img.height; const g = c.getContext("2d"); g.drawImage(img, 0, 0);
      const d = g.getImageData(0, 0, c.width, c.height).data; const px = c.width / 20; const at = (x, y) => (y * c.width + x) * 4;
      const bg = at(Math.round(3 * px), Math.round(3 * px)); let [l, r, t, b] = [1e9, -1, 1e9, -1];
      for (let y = Math.round(2 * px); y < c.height - 2 * px; y++) for (let x = Math.round(2 * px); x < c.width - 2 * px; x++) {
        const o = at(x, y); if (Math.abs(d[o] - d[bg]) + Math.abs(d[o + 1] - d[bg + 1]) + Math.abs(d[o + 2] - d[bg + 2]) > 90) { l = Math.min(l, x); r = Math.max(r, x); t = Math.min(t, y); b = Math.max(b, y); }
      }
      return { x: +(((l + r + 1) / 2 - c.width / 2) / px).toFixed(2), y: +(((t + b + 1) / 2 - c.height / 2) / px).toFixed(2) };
    }, b64));
  }
  return out;
});

const AGENTS = {
  claude: `case "$1 $2" in "--version "*) echo "2.1.300 (Claude Code)";; "auth status") if [ -e "$HOME/signed-in" ]; then echo '{"loggedIn":true,"email":"ann@example.com","authMethod":"claude.ai"}'; else echo '{"loggedIn":false}'; exit 1; fi;; esac`,
  codex: `case "$1 $2" in "--version "*) echo "codex-cli 0.200.0";; "login status") if [ -e "$HOME/signed-in" ]; then echo "Logged in using ChatGPT"; else echo "Not logged in"; exit 1; fi;; esac`,
  tsci: `echo "0.1.99"`,
  freecadcmd: `echo "FreeCAD 1.0.2 Revision: 39319 (Git)"`,
};
const home = join(rig, "home"); const hubHome = join(home, ".backplane/hub"); const agents = join(rig, "agents");
mkdirSync(hubHome, { recursive: true }); mkdirSync(agents);
for (const [name, body] of Object.entries(AGENTS)) { const f = join(agents, name); writeFileSync(f, `#!/bin/sh\n${body}\n`); chmodSync(f, 0o755); }

const port = await freePort();
const log = Bun.file(join(out, "hub.log")).writer();
const hub = spawn(resolve(bin), ["--home", hubHome, "--port", String(port), "--host", "127.0.0.1", "--no-tailscale", "--foreground"], {
  env: { HOME: home, TMPDIR: rig, PATH: `${agents}:/usr/bin:/bin`, LANG: "C.UTF-8", BACKPLANE_AGENTS: agents, BACKPLANE_NO_UPDATE: "1", BACKPLANE_NO_TAILSCALE: "1", BACKPLANE_PEERS: "",
    BACKPLANE_ORDER_SERVER: "http://127.0.0.1:9", BACKPLANE_FREECAD: join(agents, "freecadcmd"), BACKPLANE_KICAD_CLI: "/nonexistent/kicad-cli" },
});
for (const s of [hub.stdout, hub.stderr]) s.on("data", (d) => log.write(d));
let browser; let server;
try {
  if (!(await until(async () => { try { return (await fetch(`http://127.0.0.1:${port}/hello`)).ok && existsSync(join(hubHome, "token")); } catch { return false; } }))) throw new Error("the hub did not start: see hub.log");
  const token = readFileSync(join(hubHome, "token"), "utf8").trim();
  const dist = join(root, "web/dist");
  const MIME = { ".html": "text/html", ".js": "text/javascript", ".css": "text/css", ".svg": "image/svg+xml", ".wasm": "application/wasm" };
  server = Bun.serve({
    hostname: "127.0.0.1", port: 0,
    async fetch(req, srv) {
      const u = new URL(req.url);
      if (u.pathname === "/ws") return srv.upgrade(req, { data: { search: u.search } }) ? undefined : new Response("", { status: 400 });
      const full = join(dist, u.pathname === "/" ? "index.html" : u.pathname);
      const file = Bun.file(full);
      return full.startsWith(dist + sep) && (await file.exists()) ? new Response(file, { headers: { "Content-Type": MIME[extname(full)] || "application/octet-stream" } }) : new Response("", { status: 404 });
    },
    websocket: {
      open(c) {
        const up = new WebSocket(`ws://127.0.0.1:${port}/ws${c.data.search || "?data=1&enc=json"}`, { headers: { Authorization: `Bearer ${token}` } });
        up.binaryType = "arraybuffer"; c.data.up = up; c.data.q = [];
        up.onopen = () => { for (const m of c.data.q.splice(0)) up.send(m); };
        up.onmessage = (e) => { try { c.send(e.data); } catch {} };
        up.onclose = up.onerror = () => { try { c.close(); } catch {} };
      },
      message(c, m) { if (c.data.up?.readyState === WebSocket.OPEN) c.data.up.send(m); else c.data.q.push(m); },
      close(c) { try { c.data.up?.close(); } catch {} },
    },
  });
  const env = { ...process.env }; delete env.DISPLAY; delete env.WAYLAND_DISPLAY;
  browser = await chromium.launch({ channel: "chrome", headless: true, env, args: ["--no-proxy-server"] });
  const page = await (await browser.newContext({ viewport: { width: 1280, height: 800 }, deviceScaleFactor: 2, colorScheme: "dark" })).newPage();
  const errors = []; page.on("pageerror", (e) => errors.push(String(e)));
  const shot = async (name) => {
    await page.screenshot({ path: join(out, `${name}.png`) });
    const more = await page.evaluate(() => { const s = document.querySelector(".bp-ob-scroll"); return s ? s.scrollHeight - s.clientHeight : 0; });
    if (more > 0) { await page.setViewportSize({ width: 1280, height: 800 + more }); await page.screenshot({ path: join(out, `${name}-full.png`) }); await page.setViewportSize({ width: 1280, height: 800 }); }
  };
  const events = () => (existsSync(join(hubHome, "events.jsonl")) ? readFileSync(join(hubHome, "events.jsonl"), "utf8") : "").split("\n").flatMap((l) => { try { return [JSON.parse(l)]; } catch { return []; } });
  const setting = (k) => events().filter((e) => e.$ === "SettingSet" && e.key === k).at(-1)?.value ?? "";
  const step = () => page.locator(".bp-ob-shell").getAttribute("data-step").catch(() => null);
  const at = (id) => page.getByTestId(id);

  await page.goto(`http://127.0.0.1:${server.port}/`);
  await at("ob-agent-claude").waitFor({ timeout: 30000 });
  await until(async () => (await at("ob-tool-freecad").getAttribute("data-state")) === "ready");
  check((await step()) === "setup", "a blank home opens on step 1");
  const order = (g) => page.locator(`[data-testid="ob-tools-${g}"] [data-testid^="ob-tool-"]`).evaluateAll((n) => n.map((x) => x.dataset.testid.slice(8)).join());
  check((await order("electronics")) === "kicad,tscircuit,kicad-blood", "Electronics lists its three tools", await order("electronics"));
  check((await order("mechanical")) === "solidcraft,freecad", "Mechanical CAD has SolidCraft first", await order("mechanical"));
  check((await at("ob-tool-tscircuit").getAttribute("data-state")) === "ready", "tscircuit on the computer is found");
  check(await at("ob-next").isDisabled(), "no agent signed in: Continue is off");
  check((await at("ob-gate").textContent().catch(() => "")).length > 10, "and says why");
  await page.keyboard.press("Enter"); await Bun.sleep(600);
  check((await step()) === "setup", "Enter does not pass the gate");
  const agents = await page.locator('[data-testid="ob-agents-missing"] [data-testid^="ob-agent-"]').evaluateAll((n) => n.map((x) => [x.dataset.testid.slice(9), [...x.querySelectorAll("button, a")].map((b) => b.textContent).join()].join(":")));
  check(agents.length === 7 && agents.every((a) => a.endsWith(":Install")), "every agent that is missing has Install and nothing else", agents.join(" "));
  const logos = await page.locator(".bp-ob-tool .bp-tool-logo").evaluateAll((n) => n.map((x) => `${x.dataset.logo}:${x.complete && x.naturalWidth > 0}`).join());
  check(logos === "kicad:true,tscircuit:true,kicad-blood:true,solidcraft:true,freecad:true", "each tool has its own logo, and it draws", logos);
  check((await page.locator(".bp-ob-subhead").count()) === 0 && (await at("ob-add-account").count()) === 0, "step 1 has no line under its title and no box for more accounts");
  await shot("1-gated-dark");
  await page.setViewportSize({ width: 390, height: 844 }); await page.screenshot({ path: join(out, "1-gated-phone.png") });
  check(await page.evaluate(() => { const s = document.querySelector(".bp-ob-scroll"); return s.scrollWidth <= s.clientWidth; }), "nothing runs off a narrow window");
  await page.setViewportSize({ width: 1280, height: 800 });

  writeFileSync(join(home, "signed-in"), "");
  await at("ob-refresh").click();
  check(!!(await until(async () => !(await at("ob-next").isDisabled()))), "an agent signed in: Continue is on");
  const starBtns = page.locator('[data-testid^="ob-star-"]');
  check((await starBtns.count()) >= 2, "each signed-in account has a star", String(await starBtns.count()));
  const other = page.locator('[data-testid="ob-agent-codex"] [data-testid^="ob-star-"]').first();
  await other.click();
  check(!!(await until(async () => (await other.getAttribute("aria-pressed")) === "true", 8000)), "a star pressed is the default");
  check(setting("agent.provider") === "codex", "and the hub keeps it", setting("agent.provider"));
  check((await page.locator('[data-testid^="ob-star-"][aria-pressed="true"]').count()) === 1, "one default in all");
  await shot("2-configured-dark");
  await page.evaluate(() => document.documentElement.classList.add("light")); await shot("2-configured-light"); await page.evaluate(() => document.documentElement.classList.remove("light"));

  for (const lang of ["es", "ja"]) {
    const p2 = await (await browser.newContext({ viewport: { width: 1280, height: 800 }, deviceScaleFactor: 2, colorScheme: "dark" })).newPage();
    await p2.addInitScript((l) => localStorage.setItem("bp.locale", l), lang);
    await p2.goto(`http://127.0.0.1:${server.port}/`); await p2.getByTestId("ob-agent-claude").waitFor({ timeout: 30000 }); await Bun.sleep(500);
    await p2.setViewportSize({ width: 1280, height: 1250 }); await p2.screenshot({ path: join(out, `2-configured-${lang}.png`) });
    // the words of the page that are still English: names, versions, paths and addresses are left as they are
    const raw = await p2.evaluate(() => [...document.querySelectorAll(".bp-ob-shell *")].filter((n) => !n.children.length && !n.closest("svg, .bp-ob-more")).map((n) => n.textContent.trim()).filter(Boolean));
    const en = readFileSync(join(root, "i18n/en.msg"), "utf8").split("\n").filter((l) => l.startsWith("onboard.step.")).map((l) => l.slice(l.indexOf(" = ") + 3));
    const left = raw.filter((w) => en.includes(w) && w !== "Experimental");
    check(left.length === 0, `step 1 in ${lang} leaves no English`, left.join(" | "));
    await p2.context().close();
  }
  await page.getByTestId("ob-more").locator("summary").click();
  await page.getByTestId("ob-more").getByRole("button", { name: "Sign in" }).first().click();
  check(!!(await until(async () => (await at("ob-ef-google").count()) === 1, 10000)), "More options opens the Enterprise sign-in");
  await page.screenshot({ path: join(out, "2-enterprise-dark.png") });
  await page.evaluate(() => document.activeElement?.blur()); await page.keyboard.press("Escape");
  check(!!(await until(async () => (await at("ob-agent-claude").count()) === 1, 10000)), "and Esc comes back to step 1");
  await at("ob-skip").click();
  check(!!(await until(async () => (await page.locator(".bp-ob-shell").count()) === 0, 10000)), "Finish later closes setup");
  await at("ob-resume-banner").click();
  check(!!(await until(async () => (await step()) === "setup", 10000)), "Finish setup in the sidebar brings it back");

  await at("ob-next").click();
  check(!!(await until(async () => (await step()) === "project", 10000)), "Continue opens step 2", String(await step()));
  const name = page.locator('[data-field="obname"]'); const folder = page.locator('[data-field="obproject"]');
  await name.fill(""); await name.pressSequentially("Motor driver", { delay: 40 });
  check(!!(await until(async () => /Motor-driver$/i.test(await folder.inputValue()), 5000)), "the folder follows the name", await folder.inputValue());
  check((await name.inputValue()) === "Motor driver", "and the typing is kept", await name.inputValue());
  await shot("3-project-dark");
  await page.evaluate(() => document.documentElement.classList.add("light")); await shot("3-project-light"); await page.evaluate(() => document.documentElement.classList.remove("light"));
  const prompt = page.locator('[data-field="obprompt"]');
  await at("ob-example-motor").click();
  check(!!(await until(async () => (await at("ob-example-motor").getAttribute("aria-pressed")) === "true", 5000)), "a pressed example is the chosen one");
  check(/^Design a 24 V.*Simulation:.*Mechanical:/s.test(await prompt.inputValue()), "and its prompt is in the box", (await prompt.inputValue()).slice(0, 80));
  check((await name.inputValue()) === "Motor driver", "the name the person typed stays", await name.inputValue());
  await shot("3-project-example-dark");
  await page.setViewportSize({ width: 390, height: 844 }); await page.screenshot({ path: join(out, "3-project-phone.png") });
  check(await page.evaluate(() => { const s = document.querySelector(".bp-ob-scroll"); return s.scrollWidth <= s.clientWidth; }), "step 2 fits a narrow window");
  await page.setViewportSize({ width: 1280, height: 800 });
  await prompt.focus(); await page.keyboard.press("Control+End"); await page.keyboard.press("Enter"); await page.keyboard.type("Keep it under 60 mm wide.", { delay: 60 });
  check(!!(await until(async () => (await at("ob-example-motor").getAttribute("aria-pressed")) === "false", 5000)), "an edited example is the person's own");
  await Bun.sleep(1700);
  const brief = await prompt.inputValue();
  check(brief.endsWith("results.\nKeep it under 60 mm wide.") && (await step()) === "project", "Enter is a new line there, and the typing is kept", brief.slice(-60));
  const where = (await folder.inputValue()).replace(/^~/, home);
  await at("ob-next").click();
  check(!!(await until(async () => (await step()) === "bots", 20000)), "Create project opens step 3", String(await step()));
  check(events().some((e) => e.$ === "ProjectCreated"), "the project is in the hub");
  const first = events().find((e) => e.$ === "MessageSent" || e.$ === "TurnStarted" || JSON.stringify(e).includes("Keep it under 60 mm wide."));
  check(!!(await until(async () => events().some((e) => JSON.stringify(e).includes("Keep it under 60 mm wide.")), 8000)), "its first thread starts with the prompt", JSON.stringify(first ?? "").slice(0, 200));
  check(existsSync(where) && where.startsWith(rig), "and its folder is on disk", where);
  // a digit's ink against its box, on pixels eight times as fine
  const zoom = await (await browser.newContext({ viewport: { width: 1280, height: 800 }, deviceScaleFactor: 8, colorScheme: "dark" })).newPage();
  await zoom.goto(`http://127.0.0.1:${server.port}/`); await zoom.getByTestId("ob-rail-bots").waitFor({ timeout: 30000 }); await Bun.sleep(400);
  const off = await ink(zoom);
  check(off.length === 3 && off.every((o) => Math.abs(o.x) <= 0.6 && Math.abs(o.y) <= 0.25), "the step numbers stand in the middle of their boxes", JSON.stringify(off));
  console.log(`     ${JSON.stringify(off)}`);
  await zoom.locator(".bp-ob-stepper").screenshot({ path: join(out, "4-stepper-zoom.png") }); await zoom.context().close();
  const cat = at("ob-cat-preview");
  const fur = (hex) => cat.locator(`path[fill="${hex}"]`).count();
  check((await page.locator(".bp-ob-subhead").count()) === 0 && (await cat.locator("path").count()) > 12, "step 3 has the cat, and no line under its title");
  check((await at("ob-manage").count()) === 0, "and no bot to open before there is one");
  await at("ob-cat-color-6fd3a0").click();
  check((await fur("#6fd3a0")) > 0, "a colour pressed is on the cat");
  await Bun.sleep(1800);
  check((await fur("#6fd3a0")) > 0 && (await at("ob-cat-color-6fd3a0").getAttribute("aria-pressed")) === "true", "and stays when the hub answers");
  await shot("4-bots-dark");
  await page.evaluate(() => document.documentElement.classList.add("light")); await shot("4-bots-light"); await page.evaluate(() => document.documentElement.classList.remove("light"));
  await page.setViewportSize({ width: 390, height: 844 }); await page.screenshot({ path: join(out, "4-bots-phone.png") });
  check(await page.evaluate(() => { const s = document.querySelector(".bp-ob-scroll"); return s.scrollWidth <= s.clientWidth; }), "step 3 fits a narrow window");
  await page.setViewportSize({ width: 1280, height: 800 });
  await at("ob-skip").click();
  check(!!(await until(async () => (await page.locator(".bp-ob-shell").count()) === 0, 20000)), "Skip for now closes setup");
  check(setting("onboard.done") === "1", "setup is finished", setting("onboard.done"));
  const composer = at("composer-input");
  await composer.waitFor({ timeout: 10000 }).catch(() => {});
  check(await composer.isVisible() && (await at("crumb-project").innerText()).includes("Motor driver"), "and the new project's thread is open to type in");
  check(!events().some((e) => e.$ === "BotSet"), "with no bot made");
  await Bun.sleep(1500); await shot("5-workspace-dark");

  // no uberbot: the app offers one, in the top bar and in the sidebar's Crew
  const pill = at("crew-pill-create-uber");
  check(await pill.isVisible(), "the app offers Create Uberbot");
  const crew = page.locator('[data-pane-id="crew"] .bp-pane-head').first();
  if ((await crew.getAttribute("aria-expanded")) !== "true") await crew.click();
  check(!!(await until(async () => await at("crew-create-uber").isVisible(), 5000)), "in the sidebar's Crew too");
  await shot("5-create-uberbot-button-dark");
  await pill.click();
  await at("uberbot-modal").waitFor({ timeout: 10000 });
  await page.locator('[data-testid="uberbot-modal"] [data-field="name"]').fill("not a name!");
  await at("uberbot-create").click();
  check(!!(await until(async () => (await page.locator(".bp-move-err").textContent()).length > 10, 5000)), "a name the hub refuses keeps the window open and says why");
  await page.locator('[data-testid="uberbot-modal"] [data-field="name"]').fill("Nori");
  await at("ob-cat-color-6fb3f2").click();
  await shot("5-create-uberbot-dark");
  await at("uberbot-create").click();
  const made = await until(async () => events().find((e) => e.$ === "BotSet" && e.name === "Nori"), 15000);
  check(made?.color === "#6fb3f2", "Create Uberbot makes it in the colour picked", JSON.stringify(made));
  check(!!(await until(async () => events().some((e) => e.$ === "UberSet" && e.bot === made?.id), 15000)), "as the uberbot");
  check(!!(await until(async () => (await at("crew-pill-create-uber").count()) === 0 && (await at("crew-pill-uber").count()) === 1, 15000)), "and it takes the button's place");
  await Bun.sleep(1200); await shot("6-uberbot-dark");

  // the same step with no uberbot again: made from setup, with its colour
  const rpc = spawn("bun", [join(root, "test/cef/hub_rpc.mjs"), String(port), join(hubHome, "token"), JSON.stringify([
    { m: "bots.uber", p: { bot: "" } }, { m: "setting.set", p: { key: "onboard.step", value: "bots" } }, { m: "setting.set", p: { key: "onboard.done", value: "" } }])], { stdio: "ignore" });
  await once(rpc, "exit");
  await page.reload(); await at("ob-cat").waitFor({ timeout: 20000 });
  await page.locator('[data-field="obubername"]').fill("Mochi");
  await at("ob-cat-color-a98bf0").click(); await Bun.sleep(400);
  await at("ob-next").click();
  check(!!(await until(async () => (await page.locator(".bp-ob-shell").count()) === 0, 20000)), "Create bot closes setup");
  const mochi = await until(async () => events().find((e) => e.$ === "BotSet" && e.name === "Mochi"), 15000);
  check(mochi?.color === "#a98bf0" && !!(await until(async () => events().some((e) => e.$ === "UberSet" && e.bot === mochi.id), 15000)), "and makes the uberbot in the colour picked", JSON.stringify(mochi));
  await page.reload(); await page.getByTestId("sidebar-list").waitFor({ timeout: 20000 }); await Bun.sleep(1500);
  check((await page.locator(".bp-ob-shell").count()) === 0, "and does not come back on the next open");
  check(errors.length === 0, "no page errors", errors.join(" | "));
} catch (e) { check(false, "the walk", String(e?.stack || e)); } finally {
  await browser?.close(); server?.stop(true); hub.kill("SIGTERM"); await Promise.race([once(hub, "exit"), Bun.sleep(8000)]); hub.kill("SIGKILL"); await log.end();
  if (!process.env.KEEP) rmSync(rig, { recursive: true, force: true });
}
console.log(`fails=${fails}`);
process.exit(fails ? 1 : 0);
