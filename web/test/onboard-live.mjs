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
  const where = (await folder.inputValue()).replace(/^~/, home);
  await at("ob-next").click();
  check(!!(await until(async () => (await step()) === "bots", 20000)), "Create project opens step 3", String(await step()));
  check(events().some((e) => e.$ === "ProjectCreated"), "the project is in the hub");
  check(existsSync(where) && where.startsWith(rig), "and its folder is on disk", where);
  await shot("4-bots-dark");
  await at("ob-next").click();
  check(!!(await until(async () => (await page.locator(".bp-ob-shell").count()) === 0, 20000)), "the last press closes setup");
  check(setting("onboard.done") === "1", "setup is finished", setting("onboard.done"));
  const composer = at("composer-input");
  await composer.waitFor({ timeout: 10000 }).catch(() => {});
  check(await composer.isVisible() && (await at("crumb-project").innerText()).includes("Motor driver"), "and the new project's thread is open to type in");
  await Bun.sleep(1500); await shot("5-workspace-dark");
  await page.reload(); await page.getByTestId("sidebar-list").waitFor({ timeout: 20000 }); await Bun.sleep(1500);
  check((await page.locator(".bp-ob-shell").count()) === 0, "and does not come back on the next open");
  check(errors.length === 0, "no page errors", errors.join(" | "));
} catch (e) { check(false, "the walk", String(e?.stack || e)); } finally {
  await browser?.close(); server?.stop(true); hub.kill("SIGTERM"); await Promise.race([once(hub, "exit"), Bun.sleep(8000)]); hub.kill("SIGKILL"); await log.end();
  if (!process.env.KEEP) rmSync(rig, { recursive: true, force: true });
}
console.log(`fails=${fails}`);
process.exit(fails ? 1 : 0);
