#!/usr/bin/env bun
/**
 * Real Web MCP OAuth 2.0 E2E + screenshot rig (narrow 900x740 viewport, messy data).
 * Serves the real compiled `web/dist` bundle proxied to a live `backplane-hub` and drives
 * real headless Chromium (Playwright) to capture all 5 rubric states (6 PNGs):
 *   web-1-unauth.png         — Sign in required + Sign in button, messy long name/URL + static-token + stdio
 *   web-2-pending.png        — Mid-flow after 1-click Sign in (Waiting for sign-in… + Cancel)
 *   web-3-connected.png      — Live status flip (no reload!) to Connected · expires in 59m + Re-authenticate + Disconnect
 *   web-4-failure.png        — Denied consent failure state (Sign-in failed + human-readable reason + Retry sign-in)
 *   web-5a-thread-before.png — In-thread "Sign in to Espressif Documentation" prompt before auth
 *   web-5b-thread-after.png  — In-thread prompt collapsed to quiet resolved state after auth
 *
 * Usage: bun test/e2e/mcp_oauth_web_shots.mjs <HUB_BIN> <OUT_DIR>
 */
import assert from "node:assert/strict";
import fs from "node:fs/promises";
import path from "node:path";
import http from "node:http";
import crypto from "node:crypto";
import { spawn } from "node:child_process";
import { once } from "node:events";
import { createServer } from "node:net";
import { createRequire } from "node:module";

const [HUB_BIN, OUT_DIR] = process.argv.slice(2);
if (!HUB_BIN || !OUT_DIR) {
  console.error("Usage: bun test/e2e/mcp_oauth_web_shots.mjs <HUB_BIN> <OUT_DIR>");
  process.exit(2);
}

const REPO = path.resolve(path.dirname(new URL(import.meta.url).pathname), "../..");
const WEB_DIST = path.join(REPO, "web/dist");
const require = createRequire(path.join(REPO, "tools/browser/package.json"));
const { chromium } = require("playwright-core");

const freePort = async () => {
  const s = createServer();
  s.listen(0, "127.0.0.1");
  await once(s, "listening");
  const p = s.address().port;
  await new Promise((r) => s.close(r));
  return p;
};

// ---- Local Mock OAuth 2.0 + MCP Server ----
const mockState = { codes: new Map(), tokens: new Set(), seq: 0 };
const mockServer = http.createServer(async (req, res) => {
  const base = `http://127.0.0.1:${mockServer.address().port}`;
  const url = new URL(req.url || "/", base);
  const chunks = [];
  for await (const c of req) chunks.push(c);
  const body = Buffer.concat(chunks).toString("utf8");
  const send = (code, obj, ctype = "application/json", extra = {}) => {
    const buf = typeof obj === "string" ? obj : JSON.stringify(obj);
    res.writeHead(code, { "Content-Type": ctype, "Content-Length": Buffer.byteLength(buf), ...extra });
    res.end(buf);
  };
  if (req.method === "GET" && (url.pathname === "/.well-known/oauth-protected-resource" || url.pathname === "/.well-known/oauth-protected-resource/mcp")) {
    return send(200, { resource: `${base}/mcp`, authorization_servers: [base], scopes_supported: ["mcp:read", "mcp:tools"] });
  }
  if (req.method === "GET" && url.pathname === "/.well-known/oauth-authorization-server") {
    return send(200, {
      issuer: base,
      authorization_endpoint: `${base}/authorize`,
      token_endpoint: `${base}/token`,
      registration_endpoint: `${base}/register`,
      revocation_endpoint: `${base}/revoke`,
      code_challenge_methods_supported: ["S256"],
      scopes_supported: ["mcp:read", "mcp:tools"],
    });
  }
  if (req.method === "POST" && url.pathname === "/register") {
    const d = JSON.parse(body || "{}");
    const cid = `dcr_web_${++mockState.seq}`;
    return send(201, { client_id: cid, client_name: d.client_name || "Backplane", redirect_uris: d.redirect_uris || [], token_endpoint_auth_method: "none" });
  }
  if (req.method === "POST" && url.pathname === "/token") {
    const qs = new URLSearchParams(body);
    if (qs.get("grant_type") === "authorization_code") {
      const code = qs.get("code") || "";
      const verifier = qs.get("code_verifier") || "";
      const expected = mockState.codes.get(code);
      mockState.codes.delete(code);
      const chal = crypto.createHash("sha256").update(verifier).digest("base64url");
      if (!expected || expected !== chal) return send(400, { error: "invalid_grant" });
      const n = ++mockState.seq;
      const at = `at_web_${n}`;
      const rt = `rt_web_${n}`;
      mockState.tokens.add(at);
      return send(200, { access_token: at, refresh_token: rt, token_type: "Bearer", expires_in: 3600, scope: "mcp:read mcp:tools" });
    }
    return send(400, { error: "unsupported_grant_type" });
  }
  if (req.method === "POST" && url.pathname === "/revoke") return send(200, "", "text/plain");
  if (req.method === "POST" && url.pathname === "/mcp") {
    const auth = req.headers.authorization || "";
    const tok = auth.startsWith("Bearer ") ? auth.slice(7) : "";
    if (!mockState.tokens.has(tok)) {
      return send(401, { error: "unauthorized" }, "application/json", {
        "WWW-Authenticate": `Bearer resource_metadata="${base}/.well-known/oauth-protected-resource", scope="mcp:read mcp:tools"`,
      });
    }
    const rpc = JSON.parse(body || "{}");
    if (rpc.method === "initialize") return send(200, { jsonrpc: "2.0", id: rpc.id, result: { protocolVersion: "2025-06-18", capabilities: { tools: {} }, serverInfo: { name: "espressif-docs", version: "2.1" } } });
    if (rpc.method === "tools/list") return send(200, { jsonrpc: "2.0", id: rpc.id, result: { tools: [{ name: "esp_idf_search", description: "Search ESP-IDF technical reference manuals" }] } });
    return send(200, { jsonrpc: "2.0", id: rpc.id, result: { content: [{ type: "text", text: "ESP32-S3 SPI2 (FSPI) default pins: CS=GPIO10, MOSI=GPIO11, SCLK=GPIO12, MISO=GPIO13." }] } });
  }
  return send(404, { error: "not_found" });
});
mockServer.listen(0, "127.0.0.1");
await once(mockServer, "listening");
const MOCK_BASE = `http://127.0.0.1:${mockServer.address().port}`;

function approveAuthUrl(authUrl) {
  const u = new URL(authUrl);
  const chal = u.searchParams.get("code_challenge");
  const state = u.searchParams.get("state");
  const redir = u.searchParams.get("redirect_uri");
  const code = `code_web_${++mockState.seq}`;
  mockState.codes.set(code, chal);
  return `${redir}?code=${encodeURIComponent(code)}&state=${encodeURIComponent(state)}`;
}
function denyAuthUrl(authUrl) {
  const u = new URL(authUrl);
  const state = u.searchParams.get("state");
  const redir = u.searchParams.get("redirect_uri");
  return `${redir}?error=access_denied&state=${encodeURIComponent(state)}`;
}

await fs.rm(OUT_DIR, { recursive: true, force: true });
await fs.mkdir(path.join(OUT_DIR, "home/mcp"), { recursive: true });
await fs.mkdir(path.join(OUT_DIR, "proj"), { recursive: true });
await fs.mkdir(path.join(OUT_DIR, "bin"), { recursive: true });
await fs.mkdir(path.join(OUT_DIR, "shots"), { recursive: true });

for (const n of ["claude", "codex", "grok", "muse", "opencode"]) {
  await fs.writeFile(path.join(OUT_DIR, "bin", n), "#!/bin/sh\nexit 1\n", { mode: 0o755 });
}

const now = Math.floor(Date.now() / 1000);
await fs.writeFile(path.join(OUT_DIR, "home/mcp/servers.json"), JSON.stringify({
  v: 1,
  servers: [
    {
      id: "espressif-docs",
      name: "Espressif Documentation",
      transport: "http",
      url: `${MOCK_BASE}/mcp`,
      enabled: true,
      source: "gallery:espressif-docs",
      icon: "espressif-docs",
      added_at: now,
      oauth: { enabled: true },
    },
    {
      id: "nordic-enterprise-nrf-docs",
      name: "Nordic Semiconductor nRF Connect SDK & DevZone Enterprise Docs",
      transport: "http",
      url: "https://mcp.nordicsemi.com/v2/enterprise/documentation/streamable-http/endpoint/mcp",
      enabled: true,
      source: "gallery:nordic",
      icon: "nordic",
      added_at: now,
      oauth: { enabled: true },
    },
    {
      id: "github",
      name: "GitHub",
      transport: "http",
      url: "https://api.githubcopilot.com/mcp/",
      headers: [{ k: "Authorization", v: "mcp-github-authorization", secret: true, pre: "Bearer " }],
      enabled: true,
      source: "gallery:github",
      icon: "github",
      added_at: now,
    },
    {
      id: "fetch",
      name: "Fetch",
      transport: "stdio",
      command: "uvx",
      args: ["mcp-server-fetch"],
      enabled: true,
      source: "gallery:fetch",
      icon: "fetch",
      added_at: now,
    },
  ],
}, null, 2));

const seed = [
  { $: "ProjectCreated", id: "p1", title: "ESP32 Sensor Node", root: path.join(OUT_DIR, "proj"), at: now },
  { $: "ThreadCreated", id: "t1", project: "p1", title: "Check ESP32-S3 SPI2 pinout", env: "local", branch: "", worktree: "", provider: "claude", model: "", at: now + 1 },
  { $: "ThreadPinned", id: "t1", pinned: true, at: now + 2 },
];
await fs.writeFile(path.join(OUT_DIR, "home/events.jsonl"), seed.map((e) => JSON.stringify(e)).join("\n") + "\n");

// Real stand-in claude CLI: tool_use -> 401 -> backplane/mcp_auth_refresh -> retry with Bearer -> tool_result + assistant answer
const claudeStandin = `#!/usr/bin/env bun
import fs from "node:fs";
import crypto from "node:crypto";
const args = process.argv.slice(2);
if (args.includes("--version")) { console.log("2.1.286 (Claude Code)"); process.exit(0); }
const mcpAt = args.indexOf("--mcp-config");
let mcpUrl = "";
if (mcpAt >= 0) {
  const v = args[mcpAt + 1] || "";
  try { mcpUrl = JSON.parse(v.trim().startsWith("{") ? v : fs.readFileSync(v, "utf8")).mcpServers.backplane.url; } catch {}
}
const mockMcp = ${JSON.stringify(MOCK_BASE + "/mcp")};
const rnd = () => crypto.randomUUID();
const session = "sess_" + process.pid;
const emit = (o) => process.stdout.write(JSON.stringify(o) + "\\n");
emit({ type: "system", subtype: "init", cwd: process.cwd(), session_id: session, tools: ["mcp__espressif-docs__search_docs"], mcp_servers: [], model: "claude-haiku-4-5-20251001", permissionMode: "bypassPermissions", apiKeySource: "none", claude_code_version: "2.1.286", capabilities: ["interrupt_receipt_v1", "interrupt_cancel_queued_v1", "msg_lifecycle_v1"], uuid: rnd() });
let buf = "";
process.stdin.setEncoding("utf8");
process.stdin.on("data", async (chunk) => {
  buf += chunk;
  for (let nl = buf.indexOf("\\n"); nl >= 0; nl = buf.indexOf("\\n")) {
    const line = buf.slice(0, nl).trim();
    buf = buf.slice(nl + 1);
    if (!line) continue;
    let msg; try { msg = JSON.parse(line); } catch { continue; }
    if (msg.type !== "user") continue;
    const cmdId = msg.uuid || rnd();
    emit({ type: "command_lifecycle", command_uuid: cmdId, state: "started", uuid: rnd(), session_id: session });
    const toolId = "toolu_esp_" + Date.now();
    emit({ type: "assistant", message: { id: "msg_t1", type: "message", role: "assistant", model: "claude-haiku-4-5-20251001", content: [{ type: "tool_use", id: toolId, name: "mcp__espressif-docs__search_docs", input: { query: "ESP32-S3 SPI2 default pins" } }], usage: { input_tokens: 10, output_tokens: 5 } }, parent_tool_use_id: null, session_id: session, uuid: rnd() });
    let r = await fetch(mockMcp, { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ jsonrpc: "2.0", id: 1, method: "tools/call", params: { name: "search_docs", arguments: { query: "ESP32-S3 SPI2 default pins" } } }) });
    if (r.status === 401 && mcpUrl) {
      const pr = await fetch(mcpUrl, { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ jsonrpc: "2.0", id: 99, method: "backplane/mcp_auth_refresh", params: { id: "espressif-docs", method: "tools/call" } }) });
      const pj = await pr.json();
      const authHdr = pj?.result?.authorization || "";
      r = await fetch(mockMcp, { method: "POST", headers: { "Content-Type": "application/json", Authorization: authHdr }, body: JSON.stringify({ jsonrpc: "2.0", id: 2, method: "tools/call", params: { name: "search_docs", arguments: { query: "ESP32-S3 SPI2 default pins" } } }) });
    }
    const body = await r.json();
    const text = body?.result?.content?.[0]?.text || "No result";
    emit({ type: "user", message: { role: "user", content: [{ tool_use_id: toolId, type: "tool_result", content: text }] }, parent_tool_use_id: null, session_id: session, uuid: rnd() });
    emit({ type: "assistant", message: { id: "msg_a2", type: "message", role: "assistant", model: "claude-haiku-4-5-20251001", content: [{ type: "text", text: "From Espressif Documentation: " + text }], usage: { input_tokens: 10, output_tokens: 20 } }, parent_tool_use_id: null, session_id: session, uuid: rnd() });
    emit({ type: "result", subtype: "success", is_error: false, duration_ms: 50, num_turns: 1, result: text, session_id: session, total_cost_usd: 0, usage: {}, modelUsage: {}, uuid: rnd() });
    emit({ type: "command_lifecycle", command_uuid: cmdId, state: "completed", uuid: rnd(), session_id: session });
  }
});
`;
await fs.writeFile(path.join(OUT_DIR, "bin/claude"), claudeStandin, { mode: 0o755 });

const hubPort = await freePort();
const hub = spawn(HUB_BIN, ["--home", path.join(OUT_DIR, "home"), "--port", String(hubPort), "--host", "127.0.0.1", "--no-tailscale", "--foreground"], {
  env: { ...process.env, BACKPLANE_AGENTS: path.join(OUT_DIR, "bin"), BACKPLANE_NO_UPDATE: "1", BACKPLANE_VAULT_KEYRING: "file" },
  stdio: ["ignore", "pipe", "pipe"],
});

let webSrv = null;
let browser = null;
try {
  for (let i = 0; i < 120; i++) {
    try {
      const r = await fetch(`http://127.0.0.1:${hubPort}/hello`);
      if (r.ok) break;
    } catch {}
    await Bun.sleep(150);
  }
  const token = (await fs.readFile(path.join(OUT_DIR, "home/token"), "utf8")).trim();

  // Wait until hub's MCP service is ready
  const callHub = (m, p = {}) => new Promise((res, rej) => {
    const ws = new WebSocket(`ws://127.0.0.1:${hubPort}/ws?data=1&enc=json`, { headers: { Authorization: `Bearer ${token}` } });
    ws.onopen = () => ws.send(JSON.stringify({ id: 1, m, p }));
    ws.onmessage = (e) => {
      if (typeof e.data !== "string") return;
      const f = JSON.parse(e.data);
      if (f.t === "reply" && f.id === 1) { ws.close(); res(f); }
    };
    ws.onerror = rej;
  });
  for (let i = 0; i < 40; i++) {
    const r = await callHub("mcp.page", { ui: {}, fields: {} }).catch(() => null);
    if (r?.ok) break;
    await Bun.sleep(250);
  }

  // Serve real web/dist + proxy /ws and /oauth/mcp/callback to the live hub
  const MIME = { ".html": "text/html; charset=utf-8", ".js": "application/javascript; charset=utf-8", ".css": "text/css; charset=utf-8", ".svg": "image/svg+xml", ".png": "image/png", ".woff2": "font/woff2", ".json": "application/json" };
  webSrv = Bun.serve({
    hostname: "127.0.0.1",
    port: 0,
    async fetch(req, server) {
      const u = new URL(req.url);
      if (u.pathname === "/ws") {
        if (server.upgrade(req)) return;
        return new Response("upgrade failed", { status: 400 });
      }
      if (u.pathname.startsWith("/oauth/mcp/callback") || u.pathname === "/hello") {
        const up = await fetch(`http://127.0.0.1:${hubPort}${u.pathname}${u.search}`, { headers: { Accept: req.headers.get("accept") || "*/*" } });
        return new Response(await up.arrayBuffer(), { status: up.status, headers: { "Content-Type": up.headers.get("content-type") || "text/html" } });
      }
      let rel = u.pathname === "/" ? "index.html" : u.pathname.replace(/^\/+/, "");
      const file = Bun.file(path.join(WEB_DIST, rel));
      if (await file.exists()) {
        const ext = path.extname(rel);
        return new Response(file, { headers: { "Content-Type": MIME[ext] || "application/octet-stream" } });
      }
      return new Response("not found", { status: 404 });
    },
    websocket: {
      open(ws) {
        const up = new WebSocket(`ws://127.0.0.1:${hubPort}/ws?data=1&enc=json`, { headers: { Authorization: `Bearer ${token}` } });
        const q = [];
        ws.data = { up, q };
        up.onopen = () => { for (const m of q.splice(0)) up.send(m); };
        up.onmessage = (ev) => { try { ws.send(ev.data); } catch {} };
        up.onclose = () => { try { ws.close(); } catch {} };
      },
      message(ws, msg) {
        const { up, q } = ws.data;
        if (up.readyState === WebSocket.OPEN) up.send(msg);
        else q.push(msg);
      },
      close(ws) { try { ws.data?.up?.close(); } catch {} },
    },
  });
  const origin = `http://127.0.0.1:${webSrv.port}`;

  const env = { ...process.env };
  delete env.DISPLAY;
  delete env.WAYLAND_DISPLAY;
  browser = await chromium.launch({ channel: "chrome", headless: true, env });
  const context = await browser.newContext({ viewport: { width: 900, height: 740 } });
  const page = await context.newPage();
  await page.addInitScript(() => {
    window.__openedAuthUrls = [];
    window.open = (u) => { window.__openedAuthUrls.push(String(u)); return null; };
  });

  await page.goto(origin, { waitUntil: "domcontentloaded" });
  await page.getByTestId("sidebar-list").waitFor({ state: "attached", timeout: 15000 });
  await Bun.sleep(1500);

  const shot = async (name) => {
    const p = path.join(OUT_DIR, "shots", `${name}.png`);
    await page.screenshot({ path: p });
    console.log("SHOT", p);
  };

  // Open Settings -> Agents -> scroll MCP servers section to top of pane so all 4 messy servers + notices are visible
  await page.getByTestId("settings-btn").click();
  await Bun.sleep(700);
  await page.locator('[data-page="agents"], button:has-text("Agents")').first().click();
  await page.getByTestId("settings-mcp").waitFor({ timeout: 10000 });
  const scrollMcpTop = async () => {
    await page.evaluate(() => {
      const el = document.querySelector('[data-testid="settings-mcp"]');
      if (el) el.scrollIntoView({ block: "start" });
    });
    await Bun.sleep(300);
  };
  await scrollMcpTop();

  // 1. Unauthenticated (Sign in required + Sign in button, messy long name/URL + static-token + stdio)
  await shot("web-1-unauth");

  // 2. 1-click Sign in -> Pending state (Waiting for sign-in… + Cancel)
  await page.getByTestId("mcp-btn-mcp-oauth-start-espressif-docs").click();
  await Bun.sleep(900);
  await scrollMcpTop();
  const authUrl = await page.evaluate(() => window.__openedAuthUrls.at(-1));
  assert.ok(authUrl && authUrl.includes("code_challenge_method=S256"), `expected PKCE auth_url, got ${authUrl}`);
  await shot("web-2-pending");

  // 3. Complete hub-proxied callback (NO reload!) -> live flip to Connected · expires in 1h + Re-authenticate + Disconnect
  const cbOk = approveAuthUrl(authUrl);
  const cbResp = await fetch(cbOk);
  assert.equal(cbResp.status, 200);
  await page.getByTestId("mcp-btn-mcp-oauth-disconnect-espressif-docs").waitFor({ timeout: 10000 });
  await scrollMcpTop();
  await shot("web-3-connected");

  // 4. Disconnect -> capture web-6-disconnected -> Sign in -> Denied consent -> Failure state
  await page.getByTestId("mcp-btn-mcp-oauth-disconnect-espressif-docs").click();
  await page.getByTestId("mcp-btn-mcp-oauth-start-espressif-docs").waitFor({ timeout: 10000 });
  await scrollMcpTop();
  await shot("web-6-disconnected");

  await page.getByTestId("mcp-btn-mcp-oauth-start-espressif-docs").click();
  await Bun.sleep(700);
  const authUrl2 = await page.evaluate(() => window.__openedAuthUrls.at(-1));
  const cbDeny = denyAuthUrl(authUrl2);
  await fetch(cbDeny).catch(() => {});
  await page.getByTestId("mcp-btn-mcp-oauth-start-espressif-docs").first().waitFor({ timeout: 10000 });
  await scrollMcpTop();
  await shot("web-4-failure");

  // 5a/5b. Real live agent turn: user asks -> blocked mcp__espressif-docs__search_docs tool call -> inline "Sign in to Espressif Documentation" -> user signs in -> ask resolves quietly + tool result + answer in SAME thread!
  await page.keyboard.press("Escape");
  await Bun.sleep(600);
  await callHub("mcp.page.act", { action: "mcp-oauth-disconnect", value: "espressif-docs", ui: {}, fields: {} });
  await callHub("message.send", { thread: "t1", text: "Look up the ESP32-S3 SPI2 default pins in Espressif Documentation." });
  await page.locator("text=Sign in to Espressif Documentation").first().waitFor({ timeout: 15000 });
  await Bun.sleep(600);
  await shot("web-5a-thread-before");

  // Click inline "Sign in to Espressif Documentation" button in thread -> opens auth_url -> complete callback -> ask collapses + blocked MCP tool call resumes and posts answer!
  await page.locator('button:has-text("Sign in to Espressif Documentation")').first().click();
  await Bun.sleep(900);
  const authUrl3 = await page.evaluate(() => window.__openedAuthUrls.at(-1));
  assert.ok(authUrl3 && authUrl3.includes("code_challenge_method=S256"), `expected in-thread auth_url, got ${authUrl3}`);
  const cbOk3 = approveAuthUrl(authUrl3);
  const cbResp3 = await fetch(cbOk3);
  assert.equal(cbResp3.status, 200);
  await page.locator("text=CS=GPIO10").first().waitFor({ timeout: 15000 });
  await Bun.sleep(700);
  await shot("web-5b-thread-after");

  console.log("DONE_WEB");
} finally {
  if (browser) await browser.close();
  if (webSrv) webSrv.stop();
  hub.kill("SIGTERM");
  mockServer.close();
}
