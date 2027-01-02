#!/usr/bin/env bash
# End-to-end test for Enterprise Orders (orders.* RPC + Buy it approval/cancel sync)
# over a real backplane-hub + local fixture servers.
# HUB_BIN points to a built backplane-hub binary.
set -euo pipefail
cd "$(dirname "$0")/../.."
. scripts/lib-bptmp.sh
export HUB_BIN=${HUB_BIN:-"$PWD/native/host/target/debug/backplane-hub"}
test -x "$HUB_BIN" || { echo "Build the hub or set HUB_BIN" >&2; exit 1; }
export ORDERS_ROOT=$(mktemp -d "$BP_TMP/ent-orders.XXXXXXXX")
trap 'rm -rf "$ORDERS_ROOT"' EXIT

bun - <<'JS'
import assert from "node:assert/strict";
import {chmodSync, mkdirSync, readFileSync, writeFileSync} from "node:fs";
import {client, makeStandins, startHub, stopHub} from "./test/perf/lib.mjs";

const root = process.env.ORDERS_ROOT;
const OID1 = "0b0e4c2a-1111-4222-8333-444455556666";
const OID2 = "1b0e4c2a-1111-4222-8333-444455556666";
const OID3 = "2b0e4c2a-1111-4222-8333-444455556666";

const ORDERS = {
  [OID1]: {
    id: OID1, orderNumber: "BP-AAA111", title: "Main Controller",
    boardName: "main-ctrl", quantity: 5, currency: "USD", totalCents: 12500,
    state: "pending_approval", approvalRequired: true, approvedBy: null,
    paymentRequired: false, paymentState: "none", vendorName: "Backplane",
    version: 1,
  },
  [OID2]: {
    id: OID2, orderNumber: "BP-BBB222", title: "Sensor Breakout",
    boardName: "sensor", quantity: 10, currency: "USD", totalCents: 4800,
    state: "ordered", buyItStatus: "quoted", approvalRequired: false, approvedBy: "u-approver",
    paymentRequired: false, paymentState: "none", vendorName: "Backplane",
    version: 2,
  },
  [OID3]: {
    id: OID3, orderNumber: "BP-CCC333", title: "Power Board",
    boardName: "power", quantity: 2, currency: "USD", totalCents: 2400,
    state: "cancelled", buyItStatus: "refunded", approvalRequired: false, approvedBy: "u-approver",
    paymentRequired: false, paymentState: "refunded", vendorName: "Backplane",
    version: 3,
  },
};

let denyOrders = false;
let buyItOffline = false;
const buyItReceipts = [];
const allowedCaps = ["orders.read", "orders.write", "orders.approve"];

const server = Bun.serve({
  hostname: "127.0.0.1",
  port: 0,
  async fetch(req) {
    const auth = req.headers.get("Authorization") || "";
    if (auth !== "Bearer tok-ok") {
      return Response.json({error: {code: "unauthorized", message: "expired"}}, {status: 401});
    }
    const route = new URL(req.url).pathname;
    if (route === "/v1/me") {
      return Response.json({
        userId: "u-1", email: "eng@example.com", tenantName: "Acme", tenantSlug: "acme",
        role: "org_admin", seatTier: "enterprise_full",
        permissions: ["orders_read", "orders_write", "orders_approve"],
        effectiveCapabilities: allowedCaps,
      });
    }
    if (route === "/v1/policy") {
      return Response.json({
        seatTier: "enterprise_full",
        effectivePolicy: {role: "org_admin", seatTier: "enterprise_full", allowedCapabilities: allowedCaps},
      });
    }
    if (denyOrders && route.startsWith("/v1/orders")) {
      return Response.json({error: {code: "forbidden", message: "not allowed"}}, {status: 403});
    }
    if (req.method === "POST" && route === "/v1/orders/buy-it") {
      if (buyItOffline) {
        return Response.json({error: {code: "unavailable", message: "offline"}}, {status: 503});
      }
      const body = await req.json();
      buyItReceipts.push(body);
      if (body.status === "cancelled") {
        ORDERS[OID1].state = "cancelled";
        return Response.json({id: OID1, state: "cancelled", canPay: false});
      }
      return Response.json({id: OID1, state: "pending_approval", canPay: false});
    }
    if (req.method === "GET" && route === "/v1/orders") return Response.json(Object.values(ORDERS));
    if (req.method === "GET" && route === `/v1/orders/${OID1}`) return Response.json(ORDERS[OID1]);
    if (req.method === "GET" && route === `/v1/orders/${OID1}/events`) {
      return Response.json([{id: "e1", fromState: "draft", toState: "pending_approval", source: "user"}]);
    }
    if (req.method === "GET" && route === `/v1/orders/${OID1}/documents`) {
      return Response.json([{id: "d1", kind: "quote", fileName: "gerbers.zip", size: 1024}]);
    }
    if (req.method === "GET" && route === "/v1/orders/bom/main-ctrl") {
      return Response.json([{id: "b1", boardId: "main-ctrl", mpn: "RP2350", qtyPerBoard: 1}]);
    }
    if (req.method === "POST" && route === `/v1/orders/${OID1}/transition`) {
      return Response.json({...ORDERS[OID1], approvalRequestId: "3b0e4c2a-1111-4222-8333-444455556666"}, {status: 202});
    }
    if (req.method === "POST" && route === `/v1/orders/${OID1}/issue`) {
      return Response.json({...ORDERS[OID1], version: ORDERS[OID1].version + 1});
    }
    return Response.json({error: {code: "not_found", message: "not found"}}, {status: 404});
  },
});

const quoteServer = Bun.serve({
  hostname: "127.0.0.1",
  port: 0,
  fetch(req) {
    const route = new URL(req.url).pathname;
    if (route === "/v1/quotes/q_e2e_wait" || route === "/v1/quotes/q_e2e_online") {
      const qid = route.split("/").pop();
      return Response.json({
        id: qid,
        status: "ready",
        quote: {
          total: 112.4,
          currency: "USD",
          lead_days: 9,
          pay_label: "Buy now · $112.40",
          markdown: "| Part | Qty |\n|---|---|\n| Lamp | 5 |",
          problems: [],
          warnings: [],
          shipping: {ddp: true},
        },
      });
    }
    return new Response("not found", {status: 404});
  },
});

function freePort() {
  const probe = Bun.serve({hostname: "127.0.0.1", port: 0, fetch: () => new Response()});
  const port = probe.port;
  probe.stop(true);
  return port;
}

function readEvents(home) {
  return readFileSync(`${home}/events.jsonl`, "utf8")
    .split("\n")
    .filter(Boolean)
    .map((line) => JSON.parse(line));
}

async function waitFor(label, fn, timeoutMs = 15000) {
  const end = Date.now() + timeoutMs;
  while (Date.now() < end) {
    const v = await fn();
    if (v) return v;
    await new Promise((r) => setTimeout(r, 150));
  }
  throw new Error(`timed out waiting for ${label}`);
}

const hubs = [];
const clients = [];

const home = root + "/hub";
const standins = root + "/bin";
makeStandins(standins);
const h = await startHub({
  bin: process.env.HUB_BIN,
  home,
  standins,
  host: "127.0.0.1",
  port: Number(process.env.ORDERS_PORT || freePort()),
  extraEnv: {HOME: home, BACKPLANE_VAULT_KEYRING: "file"},
});
hubs.push(h);
const c = await client(h);
clients.push(c);

async function call(op, args = {}) {
  const r = await c.rpc("enterprise", {op, ...args});
  assert(r?.o?.ok, `${op} rpc failed: ${JSON.stringify(r)}`);
  return r.o.result;
}

try {
  // 1. Signed out
  assert.equal((await call("orders.list")).state, "signed_out");

  // 2. Sign in and check orders.list (with board filter + portal_url + buyItStatus labels + waitingOn)
  await call("set_token", {url: server.url.origin, token: "tok-ok"});
  const portalUrl = `${server.url.origin}/#/purchasing`;

  const all = await call("orders.list");
  assert.equal(all.state, "ok", all.message);
  assert.equal(all.data.counts.total, 3);
  assert.equal(all.data.portal_url, portalUrl);
  const byId = Object.fromEntries(all.data.orders.map((o) => [o.id, o]));
  assert.equal(byId[OID1].stateLabel, "Pending approval");
  assert.equal(byId[OID1].waitingOn, "request");
  assert.equal(byId[OID2].stateLabel, "Approved, waiting for payment");
  assert.equal(byId[OID2].waitingOn, "payment");
  assert.equal(byId[OID3].stateLabel, "Refunded");

  const filtered = await call("orders.list", {board: "main-ctrl"});
  assert.equal(filtered.state, "ok");
  assert.equal(filtered.data.counts.total, 1);
  assert.equal(filtered.data.orders[0].id, OID1);

  // 3. Detail, events, documents, HTTP 202 transition, issue, BOM
  const g = await call("orders.get", {id: OID1});
  assert.equal(g.state, "ok");
  assert.equal(g.data.portalUrl, portalUrl);

  const ev = await call("orders.events", {id: OID1});
  assert.equal(ev.state, "ok");
  assert.equal(ev.data.length, 1);

  const docs = await call("orders.documents", {id: OID1});
  assert.equal(docs.state, "ok");
  assert.equal(docs.data[0].fileName, "gerbers.zip");

  const tr = await call("orders.transition", {id: OID1, state: "ordered"});
  assert.equal(tr.state, "ok");
  assert.equal(tr.http, 202);
  assert.equal(tr.data.waiting, true);
  assert.equal(tr.data.waitingOn, "approver");

  const iss = await call("orders.issue", {id: OID1, kind: "delayed", note: "Customs hold"});
  assert.equal(iss.state, "ok");
  assert.equal(iss.data.version, 2);

  const bom = await call("orders.bom", {board: "main-ctrl"});
  assert.equal(bom.state, "ok");
  assert.equal(bom.data[0].mpn, "RP2350");

  // 4. J5-7 + J5-6: Buy it waiting-for-approval card (no raw order:q_ link) + offline/online cancel sync
  const home2 = root + "/hub-buy";
  const projDir = root + "/proj";
  mkdirSync(`${home2}/secrets`, {recursive: true, mode: 0o700});
  mkdirSync(`${home2}/orders`, {recursive: true, mode: 0o700});
  mkdirSync(projDir, {recursive: true});
  writeFileSync(
    `${home2}/secrets/enterprise.json`,
    JSON.stringify({
      url: server.url.origin,
      token: "tok-ok",
      org_slug: "acme",
      email: "eng@example.com",
      org_name: "Acme",
    }),
  );
  chmodSync(`${home2}/secrets/enterprise.json`, 0o600);
  writeFileSync(
    `${home2}/orders/q_e2e_wait.json`,
    JSON.stringify({
      id: "q_e2e_wait",
      token: "qtok",
      thread: "t_buy1",
      server: quoteServer.url.origin,
      status: "quoting",
      boards: true,
      ledger: {
        account: {url: server.url.origin, org: "acme", email: "eng@example.com"},
        request: {title: "Lamp", quantity: 5, files: []},
      },
    }),
  );
  chmodSync(`${home2}/orders/q_e2e_wait.json`, 0o600);
  writeFileSync(
    `${home2}/orders/q_e2e_online.json`,
    JSON.stringify({
      id: "q_e2e_online",
      token: "qtok2",
      thread: "t_buy2",
      server: quoteServer.url.origin,
      status: "quoting",
      boards: true,
      ledger: {
        account: {url: server.url.origin, org: "acme", email: "eng@example.com"},
        request: {title: "Lamp", quantity: 5, files: []},
      },
    }),
  );
  chmodSync(`${home2}/orders/q_e2e_online.json`, 0o600);
  writeFileSync(
    `${home2}/events.jsonl`,
    [
      JSON.stringify({$: "ProjectAdded", id: "p_e2e", name: "Lamp", path: projDir, at: 1700000000}),
      JSON.stringify({$: "ThreadCreated", id: "t_buy1", project: "p_e2e", title: "Buy it", at: 1700000001}),
      JSON.stringify({$: "SettingSet", key: "buy.t_buy1", value: "t_src", at: 1700000001}),
      JSON.stringify({$: "ThreadCreated", id: "t_buy2", project: "p_e2e", title: "Buy it 2", at: 1700000002}),
      JSON.stringify({$: "SettingSet", key: "buy.t_buy2", value: "t_src2", at: 1700000002}),
      JSON.stringify({$: "SettingSet", key: "order.enabled", value: "on", at: 1700000001}),
    ].join("\n") + "\n",
  );

  const h2 = await startHub({
    bin: process.env.HUB_BIN,
    home: home2,
    standins,
    host: "127.0.0.1",
    port: freePort(),
    extraEnv: {HOME: home2, BACKPLANE_VAULT_KEYRING: "file"},
  });
  hubs.push(h2);
  const c2 = await client(h2);
  clients.push(c2);

  // J5-7: wait for quoted() to post the quote message and card summary
  const quoteSummary = await waitFor("waiting-for-approval quote summary", () => {
    const evs = readEvents(home2);
    const set = [...evs].reverse().find((e) => e.$ === "SettingSet" && e.key === "order.quote.t_buy1" && e.value);
    if (!set) return null;
    const parsed = JSON.parse(set.value);
    return parsed.approval ? parsed : null;
  });
  assert(
    quoteSummary.approval.startsWith("Waiting for approval."),
    `unexpected waiting card text: ${quoteSummary.approval}`,
  );
  assert.equal(quoteSummary.payable, false, "waiting card must not be payable");
  assert.equal(quoteSummary.label, "", "waiting card must not carry a Buy now label");

  const quoteMsg = readEvents(home2).find((e) => e.$ === "MessagePosted" && e.msg === "q:q_e2e_wait");
  assert(quoteMsg, "expected posted quote message q:q_e2e_wait");
  assert(
    !String(quoteMsg.text || "").includes("order:q_"),
    `posted quote message must not leak raw order:q_ link: ${quoteMsg.text}`,
  );

  // J5-6 (offline): cancel while Enterprise is unreachable stays pending, never settled
  buyItOffline = true;
  const offCancel = await c2.rpc("order.cancel", {thread: "t_buy1"});
  assert.equal(offCancel?.o?.ok, true, `offline cancel rpc failed: ${JSON.stringify(offCancel)}`);
  assert.equal(offCancel.o.cancelled, false, "offline cancel must not claim cancelled: true");
  assert.equal(offCancel.o.pending, true, "offline cancel must return pending: true");

  // J5-6 (offline -> online background retry): restore server and wait for retry without a second RPC
  buyItOffline = false;
  await waitFor("background retry to deliver cancelled receipt", () => {
    const rec = JSON.parse(readFileSync(`${home2}/orders/q_e2e_wait.json`, "utf8"));
    return (
      rec.status === "cancelled" &&
      buyItReceipts.some((r) => r.quoteId === "q_e2e_wait" && r.status === "cancelled")
    );
  }, 20000);
  const cancelledOrder = await call("orders.get", {id: OID1});
  assert.equal(cancelledOrder.state, "ok");
  assert.equal(cancelledOrder.data.state, "cancelled");

  // J5-6 (online): fresh quote cancels immediately with cancelled: true
  await waitFor("second waiting quote summary", () => {
    const evs = readEvents(home2);
    const set = [...evs].reverse().find((e) => e.$ === "SettingSet" && e.key === "order.quote.t_buy2" && e.value);
    return set && JSON.parse(set.value).approval ? true : null;
  });
  const onCancel = await c2.rpc("order.cancel", {thread: "t_buy2"});
  assert.equal(onCancel?.o?.ok, true, `online cancel rpc failed: ${JSON.stringify(onCancel)}`);
  assert.equal(onCancel.o.cancelled, true, "online cancel must confirm cancelled: true");
  assert(
    buyItReceipts.some((r) => r.quoteId === "q_e2e_online" && r.status === "cancelled"),
    `stand-in Enterprise server did not receive online cancelled receipt: ${JSON.stringify(buyItReceipts)}`,
  );

  // 5. 403 drops cached list and returns not_allowed
  denyOrders = true;
  const na = await call("orders.list");
  assert.equal(na.state, "not_allowed");
  assert.equal(na.data, null);

  // 6. Restore, populate cache, stop server -> offline retains last good list
  denyOrders = false;
  const ok2 = await call("orders.list");
  assert.equal(ok2.state, "ok");
  assert.equal(ok2.data.counts.total, 3);
  server.stop(true);
  const off = await call("orders.list");
  assert.equal(off.state, "offline");
  assert.equal(off.data.counts.total, 3);
  assert.equal(off.fetched_at, ok2.fetched_at);

  console.log("enterprise-orders e2e: PASS");
} finally {
  for (const cli of clients) cli.ws.close();
  for (const hub of hubs) stopHub(hub);
  server.stop(true);
  quoteServer.stop(true);
  await Promise.all(
    hubs.map(
      (hub) =>
        new Promise((resolve) =>
          hub.proc.exitCode === null && !hub.proc.signalCode ? hub.proc.once("exit", resolve) : resolve(),
        ),
    ),
  );
}
JS
