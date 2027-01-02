#!/usr/bin/env bash
# HUB_BIN points to a checkout build. Optional BP_POLICY_API and two test
# credentials (BP_POLICY_TOKEN_A/B) replay real read-only responses locally.
set -euo pipefail
cd "$(dirname "$0")/../.."
. scripts/lib-bptmp.sh
export HUB_BIN=${HUB_BIN:-"$PWD/native/host/target/debug/backplane-hub"}
test -x "$HUB_BIN" || { echo "Build the hub or set HUB_BIN" >&2; exit 1; }
export POLICY_ROOT=$(mktemp -d "$BP_TMP/policy.XXXXXXXX")
trap 'rm -rf "$POLICY_ROOT"' EXIT
bun - <<'JS'
import assert from "node:assert/strict";
import {existsSync} from "node:fs";
import {client, makeStandins, startHub, stopHub} from "./test/perf/lib.mjs";

const root = process.env.POLICY_ROOT;
const base = process.env.BP_POLICY_API;
const tokens = [process.env.BP_POLICY_TOKEN_A, process.env.BP_POLICY_TOKEN_B];
delete process.env.BP_POLICY_TOKEN_A;
delete process.env.BP_POLICY_TOKEN_B;
async function snapshot(i) {
  if (!base) {
    const seatTier = i ? "bot_only" : "enterprise_full";
    const role = "engineer";
    const allowedCapabilities = i ? ["parts.read"] : ["parts.read", "tools.shell.exec"];
    return {
      me: {userId: String(i), role, seatTier, scopes: ["*"], effectiveCapabilities: allowedCapabilities},
      policy: {seatTier, effectivePolicy: {role, seatTier, allowedCapabilities}},
    };
  }
  assert(tokens[i], "Both test credentials are required");
  const get = async route => {
    const res = await fetch(base + "/v1/" + route, {
      headers: {Authorization: "Bearer " + tokens[i]}, redirect: "error",
      signal: AbortSignal.timeout(15000),
    });
    assert.equal(res.status, 200, route);
    return res.json();
  };
  return {me: await get("me"), policy: await get("policy")};
}
const data = await Promise.all([snapshot(0), snapshot(1)]);
assert(data[0].me.userId && data[1].me.userId && data[0].me.userId !== data[1].me.userId);
const server = Bun.serve({
  hostname: "127.0.0.1", port: 0,
  fetch(req) {
    const row = data.find((_, i) => req.headers.get("Authorization") === "Bearer fixture-" + i);
    if (!row) return new Response(null, {status: 401});
    const route = new URL(req.url).pathname;
    if (route === "/v1/me") return Response.json(row.me);
    if (route === "/v1/policy") return Response.json(row.policy);
    return new Response(null, {status: 404});
  }
});
const hubs = [], clients = [];
try {
  for (const [i, row] of data.entries()) {
    const home = root + "/hub" + i;
    const standins = root + "/bin" + i;
    makeStandins(standins);
    const h = await startHub({bin: process.env.HUB_BIN, home, standins,
      host: "127.0.0.1", port: Number(process.env.POLICY_PORT || 43991) + i,
      extraEnv: {HOME: home, BACKPLANE_VAULT_KEYRING: "file"}});
    hubs.push(h);
    const c = await client(h);
    clients.push(c);
    row.call = async (op, args = {}) => {
      const r = await c.rpc("enterprise", {op, ...args});
      assert(r?.o?.ok, op + " failed");
      return r.o.result;
    };
    assert.equal((await row.call("policy")).status, "unenrolled");
    await row.call("set_token", {url: server.url.origin, token: "fixture-" + i});
    const summary = await row.call("policy");
    assert.equal(summary.status, "active");
    assert.equal(summary.seatTier, row.me.seatTier);
    const expected = row.policy.effectivePolicy.allowedCapabilities
      .filter(cap => row.me.effectiveCapabilities.includes(cap));
    assert.deepEqual(summary.allowedCapabilities.sort(), expected.sort());
    console.log("hub", i, summary.seatTier, expected.length, "grants");
  }
  const second = await data[1].call("policy");
  data[0].me.effectiveCapabilities = [];
  await data[0].call("refresh");
  assert.deepEqual((await data[0].call("policy")).allowedCapabilities, []);
  data[0].policy = {seatTier: "invalid"};
  await data[0].call("refresh");
  assert.equal((await data[0].call("policy")).status, "invalid");
  assert(!existsSync(hubs[0].home + "/enterprise-policy.json"));
  assert.deepEqual((await data[1].call("policy")).allowedCapabilities, second.allowedCapabilities);
  console.log("PASS", base ? "Enterprise replay" : "fixture", "narrowing, invalidation, isolation");
} finally {
  for (const c of clients) c.ws.close();
  for (const h of hubs) stopHub(h);
  server.stop(true);
  await Promise.all(hubs.map(h => new Promise(resolve => h.proc.exitCode === null && !h.proc.signalCode ?
    h.proc.once("exit", resolve) : resolve())));
}
JS
