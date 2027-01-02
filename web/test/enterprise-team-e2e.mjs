// Real-browser e2e check for Settings > Enterprise (Orders and Agent home, read-only) against
// a disposable backplane-hub binary and a local stand-in Enterprise HTTP server:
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
import { createServer } from "node:net";
import path from "node:path";
import { withBrowser, withTestTls } from "../../test/web/rig.mjs";

const [hubBin, shotDir] = process.argv.slice(2);
assert.ok(
  hubBin && shotDir && process.env.BP_TMP,
  "usage: BP_TMP=... bun web/test/enterprise-team-e2e.mjs <backplane-hub binary> <shots dir>",
);

const DIST = new URL("../dist/", import.meta.url);
const temp = await fs.mkdtemp(path.join(process.env.BP_TMP, "web-ent-team-"));
const home = path.join(temp, "hub");
await fs.mkdir(home, { recursive: true });
await fs.mkdir(shotDir, { recursive: true });

const step = (name, extra = {}) => console.log(JSON.stringify({ step: name, ok: true, ...extra }));
const shot = (page, name) => page.screenshot({ path: path.join(shotDir, `${name}.png`) });

// ---- Stand-in Enterprise server (two isolated accounts on 127.0.0.1) ----

const ACCOUNTS = {
  "bpe_u_test_alice": {
    me: {
      user: { id: "u-alice", email: "alice@example.com", name: "Alice" },
      org: { id: "org-acme", slug: "acme", name: "Acme Hardware" },
      role: "engineer",
      seatTier: "enterprise_full",
    },
    policy: {
      enforced: true,
      status: "active",
      seatTier: "enterprise_full",
      allowedCapabilities: ["orders.read", "vm.use", "parts.read"],
      deniedCapabilities: [],
    },
    orders: {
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
          approvalRequestId: "req-a1",
          waitingOn: "approver",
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
          waitingOn: "payment",
          updatedAt: "2027-01-02T01:10:00Z",
        },
      ],
    },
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
      user: { id: "u-bob", email: "bob@example.com", name: "Bob" },
      org: { id: "org-boatworks", slug: "boatworks", name: "Boatworks" },
      role: "engineer",
      seatTier: "enterprise_full",
    },
    policy: {
      enforced: true,
      status: "active",
      seatTier: "enterprise_full",
      allowedCapabilities: ["orders.read", "vm.use", "parts.read"],
      deniedCapabilities: [],
    },
    orders: {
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
    },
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

const entServer = http.createServer((req, res) => {
  const auth = req.headers.authorization || "";
  const token = auth.startsWith("Bearer ") ? auth.slice(7).trim() : "";
  const acct = ACCOUNTS[token];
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

try {
  await withTestTls(path.join(home, "browser.sock"), async (tls) => {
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
      if (hasToken) break;
      assert.ok(child.exitCode === null, "hub exited early: " + Buffer.concat(logs).toString().slice(-2000));
      await Bun.sleep(50);
    }

    const credential = (await fs.readFile(path.join(home, "token"), "utf8")).trim();
    const ws = new WebSocket(`ws://127.0.0.1:${nativePort}/ws?data=1&enc=json`, {
      headers: { Authorization: `Bearer ${credential}` },
    });
    const replies = new Map();
    let next = 0;
    ws.onmessage = (e) => {
      if (typeof e.data === "string") {
        const f = JSON.parse(e.data);
        if (f.t === "reply") replies.get(f.id)?.(f);
      }
    };
    await new Promise((res, rej) => {
      ws.onopen = res;
      ws.onerror = () => rej(new Error("native ws failed"));
    });

    const rpc = async (m, p = {}) => {
      const id = ++next;
      const f = await new Promise((res, rej) => {
        const tm = setTimeout(() => rej(new Error(`${m} timed out`)), 10000);
        replies.set(id, (reply) => {
          clearTimeout(tm);
          res(reply);
        });
        ws.send(JSON.stringify({ id, m, p }));
      });
      replies.delete(id);
      assert.equal(f.ok, true, `${m} failed: ${JSON.stringify(f)}`);
      return f.result;
    };

    try {
      await rpc("devices.page.act", { action: "device-web-access", value: "1" });
      for (let i = 0; i < 200; ++i) {
        const ok = await fs.stat(path.join(home, "browser.sock")).then((s) => s.isSocket(), () => false);
        if (ok) break;
        await Bun.sleep(50);
      }

      await withBrowser(tls, async (context, origin) => {
        const distAssets = await fs.readdir(new URL("assets/", DIST)).catch(() => []);
        const types = { js: "application/javascript", css: "text/css" };
        for (const file of distAssets.filter((f) => /\.(js|css)$/.test(f))) {
          const body = await fs.readFile(new URL(`assets/${file}`, DIST));
          await context.route(
            (u) => new URL(u).pathname.replace(/\/~[0-9a-f]+(?=\/)/, "") === `/assets/${file}`,
            (r) => r.fulfill({ status: 200, contentType: types[file.split(".").pop()], body }),
          );
        }

        const page = await context.newPage();
        page.setDefaultTimeout(10000);
        await page.setViewportSize({ width: 1200, height: 800 });
        const errors = [];
        page.on("pageerror", (e) => errors.push(e.message));
        page.on("console", (m) => {
          if (m.type() === "error" && /Content Security Policy|Refused/.test(m.text())) {
            errors.push(`csp: ${m.text()}`);
          }
        });
        const id = (n) => page.getByTestId(n);

        // Pair the browser cleanly
        await page.goto(origin);
        await id("pair-card").waitFor();
        await id("pair-name").fill("Enterprise web check");
        await id("pair-request-btn").click();
        await id("pair-code").waitFor();
        const { rows } = await rpc("devices.page", {});
        const approve = rows
          .find((r) => r.label === "Enterprise web check" && r.buttons?.some((b) => b.action === "device-web-approve"))
          ?.buttons?.find((b) => b.action === "device-web-approve");
        assert.ok(approve, "missing pending browser pair row");
        await rpc("devices.page.act", approve);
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
        await page.waitForTimeout(400);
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

        // 5. Sign out -> hidden again
        await rpc("enterprise", { op: "sign_out" });
        await openEnterprise();
        await page.waitForTimeout(400);
        const hiddenAfterSignOut = await page.evaluate(() => {
          const el = document.querySelector('[data-testid="enterprise-team"]');
          return !el || el.hidden;
        });
        assert.equal(hiddenAfterSignOut, true, "enterprise-team must hide again after sign-out");
        await shot(page, "06-signed-out-again");
        step("signed-out-again-hidden");

        assert.deepEqual(errors, [], `unexpected browser/CSP errors: ${JSON.stringify(errors)}`);
      });
    } finally {
      ws.close();
    }
  });
} finally {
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
