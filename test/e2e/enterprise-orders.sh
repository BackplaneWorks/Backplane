#!/usr/bin/env bash
# End-to-end test for Enterprise Orders (orders.* RPC over a real backplane-hub + local fixture server).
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

const home = root + "/hub";
const standins = root + "/bin";
makeStandins(standins);
const probe = Bun.serve({hostname: "127.0.0.1", port: 0, fetch: () => new Response()});
const hubPort = Number(process.env.ORDERS_PORT || probe.port);
probe.stop(true);
const h = await startHub({
  bin: process.env.HUB_BIN,
  home,
  standins,
  host: "127.0.0.1",
  port: hubPort,
  extraEnv: {HOME: home, BACKPLANE_VAULT_KEYRING: "file"},
});
const c = await client(h);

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
  assert.equal(byId[OID1].waitingOn, "approver");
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

  // 4. 403 drops cached list and returns not_allowed
  denyOrders = true;
  const na = await call("orders.list");
  assert.equal(na.state, "not_allowed");
  assert.equal(na.data, null);

  // 5. Restore, populate cache, stop server -> offline retains last good list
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
  c.ws.close();
  stopHub(h);
  server.stop(true);
  await new Promise((resolve) =>
    h.proc.exitCode === null && !h.proc.signalCode ? h.proc.once("exit", resolve) : resolve(),
  );
}
JS
