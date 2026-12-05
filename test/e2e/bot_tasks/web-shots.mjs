#!/usr/bin/env bun
// Real-hub Web screenshot rig for Milestone 6:
//   - Remote bot task rows + pre-dispatch sentence (bot.tasks.get / bot.tasks.act)
//   - Cross-machine approval cards with time-box picker (approval.cards.get / approval.cards.act)
//   - Settings -> Permissions grants list with two-press Revoke (approval.grants.get / approval.grants.revoke)
//
// Usage:
//   bun test/e2e/bot_tasks/web-shots.mjs <backplane-hub-bin> <out-dir>

import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import fs from "node:fs/promises";
import http from "node:http";
import { createServer } from "node:net";
import path from "node:path";
import { setTimeout as delay } from "node:timers/promises";

const HUB_BIN = process.argv[2];
const OUT_DIR = process.argv[3] || "/home/h/.cache/bp-tmp/bot-tasks-shots/web";
assert.ok(HUB_BIN, "usage: bun test/e2e/bot_tasks/web-shots.mjs <backplane-hub-bin> [out-dir]");

const REPO = path.resolve(import.meta.dir, "../../..");
const WEB_DIR = path.join(REPO, "web");
const BP_TMP = process.env.BP_TMP || "/home/h/.cache/bp-tmp";

async function freePort() {
  const s = createServer();
  s.listen(0, "127.0.0.1");
  await new Promise((r) => s.once("listening", r));
  const p = s.address().port;
  await new Promise((r) => s.close(r));
  return p;
}

async function loadCatalog(lang) {
  const txt = await fs.readFile(path.join(REPO, "i18n", `${lang}.msg`), "utf8");
  const out = {};
  for (const line of txt.split("\n")) {
    const eq = line.indexOf(" = ");
    if (eq > 0 && !line.startsWith("#")) {
      out[line.slice(0, eq).trim()] = line.slice(eq + 3);
    }
  }
  return out;
}

class Cdp {
  constructor(ws) {
    this.ws = ws;
    this.id = 0;
    this.pending = new Map();
    ws.addEventListener("message", (ev) => {
      const msg = JSON.parse(ev.data);
      if (msg.id && this.pending.has(msg.id)) {
        const { resolve, reject } = this.pending.get(msg.id);
        this.pending.delete(msg.id);
        if (msg.error) reject(new Error(msg.error.message));
        else resolve(msg.result);
      }
    });
  }
  send(method, params = {}) {
    const id = ++this.id;
    return new Promise((resolve, reject) => {
      this.pending.set(id, { resolve, reject });
      this.ws.send(JSON.stringify({ id, method, params }));
    });
  }
  async evalJs(expression) {
    const r = await this.send("Runtime.evaluate", {
      expression,
      awaitPromise: true,
      returnByValue: true,
    });
    if (r.exceptionDetails) {
      throw new Error("JS error: " + JSON.stringify(r.exceptionDetails));
    }
    return r.result?.value;
  }
  async shot(filename, width, height) {
    await this.send("Emulation.setDeviceMetricsOverride", {
      width,
      height,
      deviceScaleFactor: 2,
      mobile: width < 600,
    });
    await delay(200);
    const check = await this.evalJs(`(() => {
      const text = document.body.innerText || "";
      const overflow = document.documentElement.scrollWidth > document.documentElement.clientWidth + 1;
      const rawKey = /\\b(task\\.(state|action|title|predispatch)|approval\\.(bot|thread|scope|action|request|status|stale)|action\\.reason)\\.[a-z.]+/i.test(text);
      const hole = /\\{[a-zA-Z0-9_.-]+\\}/.test(text);
      const boat = /\\bBoat\\b/.test(text);
      return { overflow, rawKey, hole, boat, scrollW: document.documentElement.scrollWidth, clientW: document.documentElement.clientWidth };
    })()`);
    assert.equal(check.rawKey, false, `raw catalog key leaked in ${filename}`);
    assert.equal(check.hole, false, `unresolved placeholder leaked in ${filename}`);
    assert.equal(check.boat, false, `legacy Boat copy leaked in ${filename}`);
    assert.equal(
      check.overflow,
      false,
      `horizontal overflow in ${filename}: scrollW=${check.scrollW} > clientW=${check.clientW}`,
    );
    const { data } = await this.send("Page.captureScreenshot", { format: "png" });
    const full = path.join(OUT_DIR, filename);
    await fs.writeFile(full, Buffer.from(data, "base64"));
    console.log("shot", full);
    return { file: full, width, height, ...check };
  }
}

async function main() {
  await fs.mkdir(OUT_DIR, { recursive: true });
  const temp = await fs.mkdtemp(path.join(BP_TMP, "bot-tasks-web-"));
  const hubHome = path.join(temp, "hub");
  await fs.mkdir(path.join(hubHome, "bots"), { recursive: true });

  const nowMs = Date.now();
  const nowS = Math.floor(nowMs / 1000);
  const botThread = "t-bot-release";
  const normThread = "t-fix-drc";

  // 1. Seed real events.jsonl (project, bot thread, normal thread, 2 open approval asks)
  const events = [
    { $: "ProjectCreated", id: "proj-psu", title: "acme/psu", root: path.join(temp, "psu"), at: nowS - 300 },
    { $: "ThreadCreated", id: botThread, project: "proj-psu", title: "Release Bot", at: nowS - 290 },
    { $: "BotSet", id: "b-release", name: "Release Bot", thread: botThread, at: nowS - 285 },
    { $: "ThreadCreated", id: normThread, project: "proj-psu", title: "Fix DRC errors", at: nowS - 280 },
    {
      $: "AskOpened",
      id: "q-bot-1",
      thread: botThread,
      kind: "approval",
      tool: "kicad_drc",
      detail: "Run DRC on acme/psu",
      options: "",
      at: nowS - 60,
    },
    {
      $: "AskOpened",
      id: "q-thread-1",
      thread: normThread,
      kind: "approval",
      tool: "kicad_edit",
      detail: "Update silkscreen on rev B",
      options: "",
      at: nowS - 30,
    },
  ];
  await fs.writeFile(
    path.join(hubHome, "events.jsonl"),
    events.map((e) => JSON.stringify(e)).join("\n") + "\n",
  );

  // 2. Seed real bots/actions.jsonl (all 6 states across 2 machines: Lab Mac + Cloud Hub West)
  // Note: hub startup runs ActionStore::open crash recovery only if opened on startup, so we write
  // actions.jsonl AFTER hub starts so our "running" row stays live-running for the live Request stop press!
  const actionRecords = [
    {
      key: { realm: "personal", bot_id: botThread, action_id: "act-running" },
      term: 1,
      title_key: "task.title.thread.launch",
      title_args: [["project", "acme/psu"]],
      visible: true,
      input_digest: "d1",
      state: "running",
      side_effecting: true,
      machine: { mid: "m-lab", name: "Lab Mac" },
      result_ref: null,
      result_summary: null,
      reason: null,
      created_at_ms: nowMs - 10_000,
      updated_at_ms: nowMs - 1_000,
    },
    {
      key: { realm: "personal", bot_id: botThread, action_id: "act-reserved" },
      term: 1,
      title_key: "task.title.thread.send",
      title_args: [],
      visible: true,
      input_digest: "d2",
      state: "reserved",
      side_effecting: true,
      machine: { mid: "m-cloud", name: "Cloud Hub West" },
      result_ref: null,
      result_summary: null,
      reason: null,
      created_at_ms: nowMs - 20_000,
      updated_at_ms: nowMs - 2_000,
    },
    {
      key: { realm: "personal", bot_id: botThread, action_id: "act-succeeded" },
      term: 1,
      title_key: "task.title.other",
      title_args: [["tool", "kicad_drc"]],
      visible: true,
      input_digest: "d3",
      state: "succeeded",
      side_effecting: true,
      machine: { mid: "m-lab", name: "Lab Mac" },
      result_ref: "m-lab~t-drc-1",
      result_summary: "0 errors",
      reason: null,
      created_at_ms: nowMs - 30_000,
      updated_at_ms: nowMs - 3_000,
    },
    {
      key: { realm: "personal", bot_id: botThread, action_id: "act-unknown" },
      term: 1,
      title_key: "task.title.thread.send",
      title_args: [],
      visible: true,
      input_digest: "d4",
      state: "outcome_unknown",
      side_effecting: true,
      machine: { mid: "m-cloud", name: "Cloud Hub West" },
      result_ref: null,
      result_summary: null,
      reason: "timeout",
      created_at_ms: nowMs - 40_000,
      updated_at_ms: nowMs - 4_000,
    },
    {
      key: { realm: "personal", bot_id: botThread, action_id: "act-failed" },
      term: 1,
      title_key: "task.title.thread.update",
      title_args: [],
      visible: true,
      input_digest: "d5",
      state: "failed",
      side_effecting: true,
      machine: { mid: "m-lab", name: "Lab Mac" },
      result_ref: null,
      result_summary: null,
      reason: "pre_execution_denied",
      created_at_ms: nowMs - 50_000,
      updated_at_ms: nowMs - 5_000,
    },
    {
      key: { realm: "personal", bot_id: botThread, action_id: "act-cancelled" },
      term: 1,
      title_key: "task.title.thread.interrupt",
      title_args: [],
      visible: true,
      input_digest: "d6",
      state: "cancelled",
      side_effecting: false,
      machine: { mid: "m-cloud", name: "Cloud Hub West" },
      result_ref: null,
      result_summary: null,
      reason: "cancelled_by_user",
      created_at_ms: nowMs - 60_000,
      updated_at_ms: nowMs - 6_000,
    },
  ];

  // 3. Seed real bots/approval_grants.jsonl (active expires, active until-revoked, expired, revoked)
  const grants = [
    {
      id: "pgr-active-exp",
      thread: botThread,
      tool: "kicad_drc",
      project: "proj-psu",
      scope: "until_time",
      created_at_ms: nowMs - 3_600_000,
      expires_at_ms: nowMs + 7 * 86_400_000,
      revoked: false,
      revoked_at_ms: null,
    },
    {
      id: "pgr-active-proj",
      thread: normThread,
      tool: "Bash",
      project: "proj-psu",
      scope: "this_project",
      created_at_ms: nowMs - 7_200_000,
      expires_at_ms: null,
      revoked: false,
      revoked_at_ms: null,
    },
    {
      id: "pgr-expired",
      thread: botThread,
      tool: "files_write",
      project: "proj-psu",
      scope: "until_time",
      created_at_ms: nowMs - 10 * 86_400_000,
      expires_at_ms: nowMs - 3 * 86_400_000,
      revoked: false,
      revoked_at_ms: null,
    },
    {
      id: "pgr-revoked",
      thread: botThread,
      tool: "secret_run",
      project: "proj-psu",
      scope: "this_project",
      created_at_ms: nowMs - 14 * 86_400_000,
      expires_at_ms: null,
      revoked: true,
      revoked_at_ms: nowMs - 2 * 86_400_000,
    },
  ];
  await fs.writeFile(
    path.join(hubHome, "bots", "approval_grants.jsonl"),
    grants.map((g) => JSON.stringify(g)).join("\n") + "\n",
  );

  // 4. Launch REAL backplane-hub on a free port
  const hubPort = await freePort();
  const hubProc = spawn(
    HUB_BIN,
    ["--home", hubHome, "--port", String(hubPort), "--no-tailscale", "--foreground"],
    {
      env: { ...process.env, BACKPLANE_NO_UPDATE: "1", BACKPLANE_NAME: "Desktop", TMPDIR: temp },
      stdio: ["ignore", "pipe", "pipe"],
    },
  );

  // Wait for hub /hello
  for (let i = 0; i < 80; i++) {
    try {
      const r = await fetch(`http://127.0.0.1:${hubPort}/hello`);
      if (r.ok) break;
    } catch {}
    await delay(100);
  }
  // Write actions.jsonl now that hub is up
  await fs.writeFile(
    path.join(hubHome, "bots", "actions.jsonl"),
    actionRecords.map((r) => JSON.stringify(r)).join("\n") + "\n",
  );

  const token = (await fs.readFile(path.join(hubHome, "token"), "utf8")).trim();

  // Helper: call real hub RPC over native data WS
  const wsHub = new WebSocket(`ws://127.0.0.1:${hubPort}/ws?data=1&enc=json`, {
    headers: { Authorization: `Bearer ${token}` },
  });
  const pendingRpc = new Map();
  let rpcSeq = 0;
  wsHub.addEventListener("message", (ev) => {
    if (typeof ev.data !== "string") return;
    const f = JSON.parse(ev.data);
    if (f.t === "reply" && pendingRpc.has(f.id)) {
      pendingRpc.get(f.id)(f);
      pendingRpc.delete(f.id);
    }
  });
  await new Promise((res, rej) => {
    wsHub.addEventListener("open", res, { once: true });
    wsHub.addEventListener("error", rej, { once: true });
  });
  const hubRpc = (m, p) =>
    new Promise((resolve) => {
      const id = ++rpcSeq;
      pendingRpc.set(id, resolve);
      wsHub.send(JSON.stringify({ id, m, p }));
    });

  // 5. Bundle our real Web modules + real i18n catalogs into a live harness served on localhost
  const catalogs = {
    en: await loadCatalog("en"),
    es: await loadCatalog("es"),
    ja: await loadCatalog("ja"),
  };
  const harnessEntry = path.join(temp, "harness.ts");
  await fs.writeFile(
    harnessEntry,
    `
import { setLocale } from ${JSON.stringify(path.join(WEB_DIR, "src/i18n.ts"))};
import { renderTaskList } from ${JSON.stringify(path.join(WEB_DIR, "src/bot-tasks.ts"))};
import { renderApprovalCardList } from ${JSON.stringify(path.join(WEB_DIR, "src/approval-cards.ts"))};
import { renderPermissionsGrants } from ${JSON.stringify(path.join(WEB_DIR, "src/permissions-grants.ts"))};

async function rpc(m: string, p: Record<string, unknown>) {
  const r = await fetch("/rpc", {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ m, p }),
  });
  return r.json();
}

const root = document.getElementById("app")!;

async function renderView(view: string, lang: string, opts: any = {}) {
  setLocale(lang);
  root.innerHTML = "";
  if (view === "tasks") {
    const res = await rpc("bot.tasks.get", { bot_id: ${JSON.stringify(botThread)} });
    const tasks = res.result?.tasks || res.r?.tasks || [];
    const preDispatch = {
      label_key: "task.predispatch",
      args: [
        { k: "machine", v: "Lab Mac" },
        { k: "project", v: "acme/psu" },
        { k: "revision", v: "rev-b" },
      ],
      machine: { mid: "m-lab", name: "Lab Mac" },
      revision: "pd1",
    };
    root.appendChild(renderTaskList(tasks, {
      onAction: async (row, action) => {
        await rpc("bot.tasks.act", { bot_id: row.bot_id, action_id: row.action_id, action });
        await renderView("tasks", lang);
      },
    }, preDispatch));
  } else if (view === "approvals") {
    const res = await rpc("approval.cards.get", {});
    const liveCards = res.result?.cards || res.r?.cards || [];
    const extraDecided = opts.includeDecided ? [
      {
        approval_id: "apr-approved-demo",
        gate_kind: "bot_migrate",
        status: "approved",
        label_key: "approval.bot.migrate",
        args: [{ k: "bot", v: "DFM Review" }, { k: "person", v: "Liam" }, { k: "to", v: "Cloud Hub West" }],
        tone: "positive",
        scopes: [],
        allowed_actions: [],
        outcome_label_key: "approval.status.approved.until",
        outcome_args: [{ k: "approver", v: "Maya Chen" }, { k: "until", v: ${nowMs + 7 * 86_400_000}, as: "datetime" }],
        revision: "d1",
      },
      {
        approval_id: "apr-denied-demo",
        gate_kind: "bot_secret_access",
        status: "denied",
        label_key: "approval.bot.secret",
        args: [{ k: "bot", v: "BOM Buyer" }, { k: "person", v: "Noah" }, { k: "secret", v: "distributor-api-key" }, { k: "machine", v: "Cloud Hub West" }],
        tone: "danger",
        scopes: [],
        allowed_actions: [],
        outcome_label_key: "approval.status.denied",
        outcome_args: [{ k: "approver", v: "Maya Chen" }],
        revision: "d2",
      },
      {
        approval_id: "apr-expired-demo",
        gate_kind: "bot_action",
        status: "expired",
        label_key: "approval.bot.action.unattended",
        args: [{ k: "bot", v: "Release Bot" }, { k: "action", v: "kicad_drc" }, { k: "machine", v: "Lab Mac" }],
        tone: "neutral",
        scopes: [],
        allowed_actions: [],
        outcome_label_key: "approval.status.expired",
        outcome_args: [],
        revision: "d3",
      },
    ] : [];
    const selections = opts.selectUntil ? { "q-bot-1": { scope: "until_time", presetIndex: 1 } } : {};
    root.appendChild(renderApprovalCardList([...liveCards, ...extraDecided], {
      staleNoticeKey: opts.staleNoticeKey || null,
      onDecide: async (params) => {
        const out = await rpc("approval.cards.act", params);
        const payload = out.result || out.r || {};
        const staleKey = payload.stale ? payload.label_key : null;
        await renderView("approvals", lang, { staleNoticeKey: staleKey, includeDecided: opts.includeDecided });
      },
    }, selections));
  } else if (view === "grants") {
    const res = opts.empty ? { result: { grants: [] } } : await rpc("approval.grants.get", {});
    const grants = res.result?.grants || res.r?.grants || [];
    root.appendChild(renderPermissionsGrants(grants, {
      onRevoke: async (id) => {
        await rpc("approval.grants.revoke", { id });
        await renderView("grants", lang);
      },
    }, opts.confirmId || null));
  }
}

(window as any).__renderView = renderView;
(window as any).__rpc = rpc;
`,
  );

  const built = await Bun.build({
    entrypoints: [harnessEntry],
    outdir: temp,
    target: "browser",
    plugins: [
      {
        name: "virtual-i18n",
        setup(build) {
          build.onResolve({ filter: /^virtual:i18n$/ }, () => ({
            path: "virtual:i18n",
            namespace: "virtual-i18n",
          }));
          build.onLoad({ filter: /.*/, namespace: "virtual-i18n" }, () => ({
            contents: `export const CATALOGS = ${JSON.stringify(catalogs)};`,
            loader: "js",
          }));
        },
      },
    ],
  });
  assert.ok(built.success, "Bun.build failed: " + JSON.stringify(built.logs));
  const bundleJs = await fs.readFile(path.join(temp, "harness.js"), "utf8");
  const tasksCss = await fs.readFile(path.join(WEB_DIR, "src/bot-tasks.css"), "utf8");

  const webPort = await freePort();
  const server = http.createServer(async (req, res) => {
    if (req.url === "/rpc" && req.method === "POST") {
      let body = "";
      for await (const c of req) body += c;
      const { m, p } = JSON.parse(body);
      const reply = await hubRpc(m, p || {});
      res.writeHead(200, { "content-type": "application/json" });
      res.end(JSON.stringify(reply));
      return;
    }
    if (req.url === "/harness.js") {
      res.writeHead(200, { "content-type": "application/javascript" });
      res.end(bundleJs);
      return;
    }
    res.writeHead(200, { "content-type": "text/html; charset=utf-8" });
    res.end(`<!doctype html><html><head><meta charset="utf-8"><style>
      body { margin: 0; padding: 16px; background: #faf9f5; font-family: system-ui, -apple-system, sans-serif; color: #1a1917; }
      #app { max-width: 820px; margin: 0 auto; }
      ${tasksCss}
    </style></head><body><div id="app"></div><script type="module" src="/harness.js"></script></body></html>`);
  });
  await new Promise((r) => server.listen(webPort, "127.0.0.1", r));

  const cdpPort = await freePort();
  const chrome = spawn(
    "/usr/bin/google-chrome",
    [
      "--headless=new",
      "--no-sandbox",
      "--disable-gpu",
      "--hide-scrollbars",
      `--remote-debugging-port=${cdpPort}`,
      `--user-data-dir=${temp}/chrome-profile`,
      "about:blank",
    ],
    { stdio: ["ignore", "pipe", "pipe"] },
  );

  const manifest = [];
  try {
    let targets;
    for (let i = 0; i < 40; i++) {
      try {
        const r = await fetch(`http://127.0.0.1:${cdpPort}/json/list`);
        if (r.ok) {
          targets = await r.json();
          if (targets.length > 0) break;
        }
      } catch {}
      await delay(150);
    }
    const page = targets.find((t) => t.type === "page") || targets[0];
    const ws = new WebSocket(page.webSocketDebuggerUrl);
    await new Promise((r, rej) => {
      ws.addEventListener("open", r, { once: true });
      ws.addEventListener("error", rej, { once: true });
    });
    const cdp = new Cdp(ws);
    await cdp.send("Page.enable");
    await cdp.send("Runtime.enable");
    await cdp.send("Page.navigate", { url: `http://127.0.0.1:${webPort}/` });
    await delay(600);

    // 1. Task rows (en + ja, 1440 + 411)
    for (const lang of ["en", "ja"]) {
      await cdp.evalJs(`window.__renderView("tasks", ${JSON.stringify(lang)})`);
      for (const [w, h] of [[1440, 900], [411, 914]]) {
        manifest.push(await cdp.shot(`web-tasks-${lang}-${w}.png`, w, h));
      }
    }
    // Live press: Request stop on Running job -> transitions to outcome_unknown on real hub!
    await cdp.evalJs(`window.__renderView("tasks", "en")`);
    await cdp.evalJs(`(() => {
      const btn = [...document.querySelectorAll("button")].find(b => b.textContent.includes("Request stop"));
      if (btn) btn.click();
    })()`);
    await delay(300);
    manifest.push(await cdp.shot("web-tasks-after-stop-en-1440.png", 1440, 900));

    // 2. Approval cards (en + ja, 1440 + 411)
    for (const lang of ["en", "ja"]) {
      await cdp.evalJs(`window.__renderView("approvals", ${JSON.stringify(lang)}, { includeDecided: true, selectUntil: true })`);
      for (const [w, h] of [[1440, 960], [411, 1020]]) {
        manifest.push(await cdp.shot(`web-approvals-${lang}-${w}.png`, w, h));
      }
    }
    // Live press: Approve q-bot-1 -> then press stale approval.cards.act on q-bot-1 -> calm approval.stale banner!
    await cdp.evalJs(`window.__renderView("approvals", "en", { includeDecided: false, selectUntil: true })`);
    await cdp.evalJs(`(() => {
      const btn = [...document.querySelectorAll("button")].find(b => b.textContent.includes("Allow until"));
      if (btn) btn.click();
    })()`);
    await delay(300);
    manifest.push(await cdp.shot("web-approvals-after-approve-en-1440.png", 1440, 900));
    await cdp.evalJs(`(async () => {
      const staleRes = await window.__rpc("approval.cards.act", { id: "q-bot-1", scope: "once", deny: false });
      const payload = staleRes.result || staleRes.r || {};
      await window.__renderView("approvals", "en", { staleNoticeKey: payload.label_key || "approval.stale" });
    })()`);
    await delay(300);
    manifest.push(await cdp.shot("web-approvals-stale-en-1440.png", 1440, 900));

    // 3. Permissions grants (en + ja, 1440 + 411) + two-press Revoke + empty state
    for (const lang of ["en", "ja"]) {
      await cdp.evalJs(`window.__renderView("grants", ${JSON.stringify(lang)})`);
      for (const [w, h] of [[1440, 900], [411, 914]]) {
        manifest.push(await cdp.shot(`web-grants-${lang}-${w}.png`, w, h));
      }
    }
    await cdp.evalJs(`window.__renderView("grants", "en")`);
    // First press -> "Revoke: press again"
    await cdp.evalJs(`(() => {
      const btn = [...document.querySelectorAll("button")].find(b => b.textContent === "Revoke");
      if (btn) btn.click();
    })()`);
    await delay(200);
    manifest.push(await cdp.shot("web-grants-confirm-revoke-en-1440.png", 1440, 900));
    // Second press -> real approval.grants.revoke RPC -> row flips to revoked!
    await cdp.evalJs(`(() => {
      const btn = [...document.querySelectorAll("button")].find(b => b.textContent.includes("press again"));
      if (btn) btn.click();
    })()`);
    await delay(300);
    manifest.push(await cdp.shot("web-grants-after-revoke-en-1440.png", 1440, 900));

    // Empty state
    await cdp.evalJs(`window.__renderView("grants", "en", { empty: true })`);
    await delay(150);
    manifest.push(await cdp.shot("web-grants-empty-en-1440.png", 1440, 600));

    await fs.writeFile(path.join(OUT_DIR, "web-shots.json"), JSON.stringify(manifest, null, 2));
    ws.close();
  } finally {
    chrome.kill();
    server.close();
    wsHub.close();
    hubProc.kill();
    await fs.rm(temp, { recursive: true, force: true });
  }
}

await main();
