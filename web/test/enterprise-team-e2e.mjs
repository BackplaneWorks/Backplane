// Real-browser e2e check for Settings > Enterprise (Orders and Agent home, read-only) against
// a disposable backplane-hub binary, the built web/dist client, and a local stand-in Enterprise
// HTTP server:
//   1. Signed out: account card shown, Enterprise tabs hidden.
//   2. Signed in (Account A): Orders tab (prices + waitingOn labels) and Agent home tab (state + hourly cost).
//   3. Account change (Account B): reopening Settings drops Account A's orders, shows Account B's
//      ("Boat controller", preserving titles containing "boat") and Account B's running Agent home.
//   4. Sign out: reopening Settings hides the Enterprise tabs again.
//
// Usage:
//   BP_TMP=/data/bp-tmp bun web/test/enterprise-team-e2e.mjs <backplane-hub binary> <shots dir>
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { once } from "node:events";
import fs from "node:fs/promises";
import http from "node:http";
import { createRequire } from "node:module";
import { createServer } from "node:net";
import path from "node:path";
import { client as appClient } from "../../test/perf/lib.mjs";

const [hubBin, shotDir] = process.argv.slice(2);
assert.ok(
  hubBin && shotDir && process.env.BP_TMP,
  "usage: BP_TMP=... bun web/test/enterprise-team-e2e.mjs <backplane-hub binary> <shots dir>",
);

const root = path.resolve(import.meta.dir, "../..");
const { chromium } = createRequire(path.resolve(root, "tools/browser/package.json"))("playwright-core");
const DIST = path.resolve(root, "web/dist");
const temp = await fs.mkdtemp(path.join(process.env.BP_TMP, "web-ent-team-"));
const home = path.join(temp, "hub");
await fs.mkdir(home, { recursive: true });
await fs.writeFile(
  path.join(home, "events.jsonl"),
  [
    JSON.stringify({ $: "SettingSet", key: "onboard.done", value: "1", at: 1700000000 }),
    JSON.stringify({ $: "SettingSet", key: "onboard.uber", value: "1", at: 1700000000 }),
  ].join("\n") + "\n",
);
await fs.mkdir(shotDir, { recursive: true });

const step = (name, extra = {}) => console.log(JSON.stringify({ step: name, ok: true, ...extra }));
const shot = (page, name) => page.screenshot({ path: path.join(shotDir, `${name}.png`) });

// ---- Stand-in Enterprise server (two isolated accounts on 127.0.0.1) ----

const ACCOUNTS = {
  "bpe_u_test_alice": {
    me: {
      userId: "u-alice",
      email: "alice@example.com",
      name: "Alice",
      orgSlug: "acme",
      orgName: "Acme Hardware",
      role: "engineer",
      seatTier: "enterprise_full",
      scopes: ["*"],
      effectiveCapabilities: ["orders.read", "compute.vm.use", "parts.read"],
    },
    policy: {
      seatTier: "enterprise_full",
      effectivePolicy: {
        role: "engineer",
        seatTier: "enterprise_full",
        allowedCapabilities: ["orders.read", "compute.vm.use", "parts.read"],
      },
    },
    orders: [
      {
        id: "ord-a1",
        orderNumber: "ORD-101",
        boardName: "sensor-rev2",
        vendorName: "Fab A",
        title: "Sensor Rev 2",
        totalCents: 12500,
        currency: "USD",
        state: "pending_approval",
        approvalRequestId: "apr-101",
        updatedAt: "2027-01-02T01:00:00Z",
      },
      {
        id: "ord-a2",
        orderNumber: "ORD-102",
        boardName: "power-rail",
        vendorName: "Fab B",
        title: "Power Rail v1",
        totalCents: 500,
        currency: "JPY",
        state: "ordered",
        buyItStatus: "quoted",
        updatedAt: "2027-01-02T01:10:00Z",
      },
    ],
    home: {
      home: {
        id: "home-alice",
        name: "alice-cloud",
        state: "stopped",
        message: "Sleeping while idle",
        alwaysOn: true,
        vmTier: "standard",
        canStart: true,
        canStop: false,
      },
      canCreate: false,
      canRequest: false,
      requested: false,
      refusal: null,
      billing: "hourly",
    },
  },
  "bpe_u_test_bob": {
    me: {
      userId: "u-bob",
      email: "bob@example.com",
      name: "Bob",
      orgSlug: "boatworks",
      orgName: "Boatworks",
      role: "engineer",
      seatTier: "enterprise_full",
      scopes: ["*"],
      effectiveCapabilities: ["orders.read", "compute.vm.use", "parts.read"],
    },
    policy: {
      seatTier: "enterprise_full",
      effectivePolicy: {
        role: "engineer",
        seatTier: "enterprise_full",
        allowedCapabilities: ["orders.read", "compute.vm.use", "parts.read"],
      },
    },
    orders: [
      {
        id: "ord-b1",
        orderNumber: "ORD-201",
        boardName: "hull-ctrl",
        vendorName: "Fab C",
        title: "Boat controller",
        totalCents: 8900,
        currency: "EUR",
        state: "in_fabrication",
        updatedAt: "2027-01-02T01:20:00Z",
      },
    ],
    home: {
      home: {
        id: "home-bob",
        name: "bob-cloud",
        state: "online",
        message: "Ready for turns",
        alwaysOn: true,
        vmTier: "standard",
        canStart: false,
        canStop: true,
      },
      canCreate: false,
      canRequest: false,
      requested: false,
      refusal: null,
      billing: "included",
    },
  },
};

const revokedTokens = new Set();

const entServer = http.createServer((req, res) => {
  const auth = req.headers.authorization || "";
  const token = auth.startsWith("Bearer ") ? auth.slice(7).trim() : "";
  const acct = revokedTokens.has(token) ? null : ACCOUNTS[token];
  res.setHeader("content-type", "application/json");
  if (!acct) {
    res.statusCode = 401;
    res.end(JSON.stringify({ error: { code: "unauthorized", message: "Invalid token" } }));
    return;
  }
  const urlPath = (req.url || "").split("?")[0];
  if (urlPath === "/v1/me") {
    res.end(JSON.stringify(acct.me));
    return;
  }
  if (urlPath === "/v1/policy") {
    res.end(JSON.stringify(acct.policy));
    return;
  }
  if (urlPath === "/v1/orders") {
    res.end(JSON.stringify(acct.orders));
    return;
  }
  if (urlPath === "/v1/home") {
    res.end(JSON.stringify(acct.home));
    return;
  }
  res.statusCode = 404;
  res.end(JSON.stringify({ error: { code: "not_found", message: "Not found" } }));
});

entServer.listen(0, "127.0.0.1");
await once(entServer, "listening");
const entUrl = `http://127.0.0.1:${entServer.address().port}`;
step("standin-enterprise-ready", { entUrl });

const probe = createServer();
probe.listen(0, "127.0.0.1");
await once(probe, "listening");
const nativePort = probe.address().port;
await new Promise((r) => probe.close(r));

let child = null;
let exited = null;
let webServer = null;
let browser = null;

try {
  const env = {
    PATH: process.env.PATH,
    HOME: temp,
    TMPDIR: temp,
    BP_TMP: temp,
    BACKPLANE_VAULT_KEYRING: "file",
    BACKPLANE_NO_UPDATE: "1",
    BACKPLANE_ORDER_SERVER: "http://127.0.0.1:9",
  };
  child = spawn(
    hubBin,
    ["--home", home, "--port", String(nativePort), "--no-tailscale", "--foreground"],
    { env, stdio: ["ignore", "pipe", "pipe"], detached: true },
  );
  const logs = [];
  child.stdout.on("data", (c) => logs.push(c));
  child.stderr.on("data", (c) => logs.push(c));
  exited = once(child, "exit");

  for (let i = 0; i < 600; ++i) {
    const hasToken = await fs.stat(path.join(home, "token")).then(() => true, () => false);
    if (hasToken) {
      const up = await fetch(`http://127.0.0.1:${nativePort}/hello`).then((r) => r.ok, () => false);
      if (up) break;
    }
    assert.ok(child.exitCode === null, "hub exited early: " + Buffer.concat(logs).toString().slice(-2000));
    await Bun.sleep(50);
  }

  const credential = (await fs.readFile(path.join(home, "token"), "utf8")).trim();
  const app = await appClient({ host: "127.0.0.1", port: nativePort, token: credential });

  const rpc = async (m, p = {}) => {
    const r = await app.rpc(m, p, 15000);
    assert.ok(r?.o?.ok, `${m} failed: ${JSON.stringify(r?.o)}`);
    return r.o.result;
  };

  // Serve built web/dist and proxy /ws 1:1 to the real hub's data=1 WebSocket.
  const MIME = {
    ".html": "text/html; charset=utf-8",
    ".js": "application/javascript; charset=utf-8",
    ".css": "text/css; charset=utf-8",
    ".svg": "image/svg+xml",
    ".png": "image/png",
    ".woff2": "font/woff2",
    ".wasm": "application/wasm",
  };
  webServer = Bun.serve({
    hostname: "127.0.0.1",
    port: 0,
    async fetch(req, server) {
      const u = new URL(req.url);
      if (u.pathname === "/ws") {
        const ok = server.upgrade(req, { data: { search: u.search } });
        return ok ? undefined : new Response("upgrade failed", { status: 400 });
      }
      const cleanPath = u.pathname.replace(/\/~[0-9a-f]+(?=\/)/, "");
      const rel = cleanPath === "/" ? "index.html" : cleanPath.replace(/^\/+/, "");
      if (!path.extname(rel) && cleanPath.startsWith("/assets/")) {
        return new Response('export * from "/assets/app.js";', {
          headers: { "content-type": "application/javascript; charset=utf-8" },
        });
      }
      const full = path.resolve(DIST, rel);
      if (!full.startsWith(DIST)) return new Response("forbidden", { status: 403 });
      try {
        const data = await fs.readFile(full);
        const ext = path.extname(full);
        return new Response(data, { headers: { "content-type": MIME[ext] || "application/octet-stream" } });
      } catch {
        console.error("[404]", u.pathname, "->", full);
        return new Response("not found", { status: 404 });
      }
    },
    websocket: {
      open(ws) {
        const upstream = new WebSocket(`ws://127.0.0.1:${nativePort}/ws${ws.data.search}`, {
          headers: { Authorization: `Bearer ${credential}` },
        });
        upstream.binaryType = "arraybuffer";
        ws.data.upstream = upstream;
        ws.data.pending = [];
        upstream.onopen = () => {
          for (const msg of ws.data.pending) upstream.send(msg);
          ws.data.pending = [];
        };
        upstream.onmessage = (e) => {
          try {
            ws.send(e.data);
          } catch {}
        };
        upstream.onclose = () => {
          try {
            ws.close();
          } catch {}
        };
      },
      message(ws, msg) {
        const u = ws.data.upstream;
        if (u && u.readyState === WebSocket.OPEN) u.send(msg);
        else ws.data.pending.push(msg);
      },
      close(ws) {
        try {
          ws.data.upstream?.close();
        } catch {}
      },
    },
  });
  const origin = `http://127.0.0.1:${webServer.port}`;
  step("web-bridge-ready", { origin });

  try {
    browser = await chromium.launch({ channel: "chrome", headless: true });
    const context = await browser.newContext({ viewport: { width: 1200, height: 800 } });
    const page = await context.newPage();
    page.setDefaultTimeout(12000);
    const errors = [];
    page.on("pageerror", (e) => {
      errors.push(e.message);
      console.error("[pageerror]", e.message);
    });
    page.on("console", (m) => {
      if (m.type() === "error") console.error("[console.error]", m.text());
      if (m.type() === "error" && /Content Security Policy|Refused/.test(m.text())) {
        errors.push(`csp: ${m.text()}`);
      }
    });
    const id = (n) => page.getByTestId(n);

    await page.goto(origin);
    await id("settings-btn").waitFor({ timeout: 15000 });

    const openEnterprise = async () => {
      await id("settings-btn").click();
      await id("settings-modal").waitFor();
      await id("settings-nav-enterprise").click();
      await id("settings-enterprise-card").waitFor();
    };
    const closeSettings = async () => {
      await page.keyboard.press("Escape");
      await id("settings-modal").waitFor({ state: "hidden" });
    };

    // 1. Signed out: account card shown, Enterprise tabs hidden
    await openEnterprise();
    await page.waitForTimeout(500);
    const hiddenWhenSignedOut = await page.evaluate(() => {
      const el = document.querySelector('[data-testid="enterprise-team"]');
      return !el || el.hidden;
    });
    assert.equal(hiddenWhenSignedOut, true, "enterprise-team must be hidden when signed out");
    await shot(page, "01-signed-out");
    step("signed-out-hidden");
    await closeSettings();

    // 2. Account A (Alice / Acme Hardware): Orders tab
    await rpc("enterprise", { op: "set_token", url: entUrl, token: "bpe_u_test_alice" });
    await openEnterprise();
    await id("enterprise-team").waitFor({ state: "visible" });
    await page.getByText("Sensor Rev 2").waitFor();
    const ordersTextA = await id("enterprise-team").textContent();
    assert.ok(ordersTextA.includes("125.00 USD"), `expected USD price, got: ${ordersTextA}`);
    assert.ok(ordersTextA.includes("Waiting for approval"), `expected approver wait label, got: ${ordersTextA}`);
    assert.ok(ordersTextA.includes("Power Rail v1"), `expected second order, got: ${ordersTextA}`);
    assert.ok(ordersTextA.includes("500 JPY"), `expected zero-decimal JPY price, got: ${ordersTextA}`);
    assert.ok(ordersTextA.includes("Approved, waiting for payment"), `expected payment wait label, got: ${ordersTextA}`);
    await shot(page, "02-orders-alice");
    step("orders-alice-ok");

    // 3. Account A: Agent home tab
    await id("enterprise-tab-home").click();
    await page.getByText("alice-cloud").waitFor();
    const homeTextA = await id("enterprise-team").textContent();
    assert.ok(homeTextA.includes("Off"), `expected translated stopped state, got: ${homeTextA}`);
    assert.ok(homeTextA.includes("billed"), `expected hourly billing line when canStart=true, got: ${homeTextA}`);
    await shot(page, "03-home-alice");
    step("home-alice-ok");
    await closeSettings();

    // 4. Account change -> Account B (Bob / Boatworks): stale Account A orders gone, "Boat controller" shown
    await rpc("enterprise", { op: "set_token", url: entUrl, token: "bpe_u_test_bob" });
    await openEnterprise();
    await id("enterprise-tab-orders").click();
    await page.getByText("Boat controller").waitFor();
    const ordersTextB = await id("enterprise-team").textContent();
    assert.ok(!ordersTextB.includes("Sensor Rev 2"), `stale Account A order leaked after account change: ${ordersTextB}`);
    assert.ok(ordersTextB.includes("89.00 EUR"), `expected EUR price, got: ${ordersTextB}`);
    assert.ok(ordersTextB.includes("In fabrication"), `expected translated state, got: ${ordersTextB}`);
    await shot(page, "04-account-change-bob-orders");

    await id("enterprise-tab-home").click();
    await page.getByText("bob-cloud").waitFor();
    const homeTextB = await id("enterprise-team").textContent();
    assert.ok(homeTextB.includes("Running"), `expected translated online state, got: ${homeTextB}`);
    assert.ok(!homeTextB.includes("included"), `cost line should stay hidden when canStart=false: ${homeTextB}`);
    await shot(page, "05-account-change-bob-home");
    step("account-change-bob-ok");
    await closeSettings();

    // 5. Revoke Account B (401): Orders and Agent home must each show "Sign-in expired" on first AND second look
    revokedTokens.add("bpe_u_test_bob");
    await openEnterprise();
    await id("enterprise-tab-orders").click();
    await id("enterprise-state-banner").waitFor({ state: "visible" });
    const expOrders1 = await id("enterprise-state-banner").textContent();
    assert.ok(expOrders1.includes("Sign-in expired"), `first look Orders expected Sign-in expired, got: ${expOrders1}`);
    assert.ok(!expOrders1.includes("Not allowed"), `first look Orders must not blame org: ${expOrders1}`);
    await id("enterprise-tab-home").click();
    await id("enterprise-state-banner").waitFor({ state: "visible" });
    const expHome1 = await id("enterprise-state-banner").textContent();
    assert.ok(expHome1.includes("Sign-in expired"), `first look Home expected Sign-in expired, got: ${expHome1}`);
    await shot(page, "06-expired-first");
    await closeSettings();

    // Wait briefly so hub's background refresh() marks policy revoked, then verify second look still says Sign-in expired.
    await page.waitForTimeout(800);
    await openEnterprise();
    await id("enterprise-tab-orders").click();
    await id("enterprise-state-banner").waitFor({ state: "visible" });
    const expOrders2 = await id("enterprise-state-banner").textContent();
    assert.ok(expOrders2.includes("Sign-in expired"), `second look Orders expected Sign-in expired, got: ${expOrders2}`);
    assert.ok(!expOrders2.includes("Not allowed"), `second look Orders must not blame org: ${expOrders2}`);
    await id("enterprise-tab-home").click();
    await id("enterprise-state-banner").waitFor({ state: "visible" });
    const expHome2 = await id("enterprise-state-banner").textContent();
    assert.ok(expHome2.includes("Sign-in expired"), `second look Home expected Sign-in expired, got: ${expHome2}`);
    await shot(page, "07-expired-second");
    step("expired-401-first-and-second-look-ok");
    await closeSettings();

    // 6. Sign out -> hidden again
    await rpc("enterprise", { op: "sign_out" });
    await openEnterprise();
    await page.waitForTimeout(500);
    const hiddenAfterSignOut = await page.evaluate(() => {
      const el = document.querySelector('[data-testid="enterprise-team"]');
      return !el || el.hidden;
    });
    assert.equal(hiddenAfterSignOut, true, "enterprise-team must hide again after sign-out");
    await shot(page, "08-signed-out-again");
    step("signed-out-again-hidden");

    assert.deepEqual(errors, [], `unexpected browser/CSP errors: ${JSON.stringify(errors)}`);
  } finally {
    app.ws.close();
  }
} finally {
  if (browser) await browser.close();
  if (webServer) webServer.stop(true);
  if (child && child.exitCode === null) {
    try {
      process.kill(-child.pid, "SIGTERM");
    } catch {}
    await Promise.race([exited, Bun.sleep(3000)]);
  }
  entServer.close();
  await fs.rm(temp, { recursive: true, force: true });
}

console.log("enterprise-team-e2e: PASS");
