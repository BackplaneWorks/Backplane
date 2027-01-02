#!/usr/bin/env bash
# End-to-end proof for Enterprise Teams & Seats (`enterprise` RPC `teams.*`).
#
# Runs two isolated temp hubs (admin + regular member) against either:
# - a built-in loopback mock Enterprise server (default), or
# - a live local/staging Enterprise server when ENTERPRISE_URL and
#   ENTERPRISE_ADMIN_TOKEN (and optionally ENTERPRISE_MEMBER_TOKEN) are set.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
# shellcheck source=../../scripts/lib-bptmp.sh
. "$ROOT/scripts/lib-bptmp.sh"
# shellcheck source=./lib/own-group.sh
. "$ROOT/test/e2e/lib/own-group.sh"

HUB_BIN="${HUB_BIN:-}"
if [ -z "$HUB_BIN" ]; then
  for cand in \
    "$ROOT/target/fast/backplane-hub" \
    "$ROOT/target/debug/backplane-hub" \
    "$ROOT/native/host/target/fast/backplane-hub" \
    "$ROOT/native/host/target/debug/backplane-hub"; do
    if [ -x "$cand" ]; then
      HUB_BIN="$cand"
      break
    fi
  done
fi
if [ -z "$HUB_BIN" ] || [ ! -x "$HUB_BIN" ]; then
  echo "enterprise-teams: backplane-hub binary not found (set HUB_BIN or build native/host)" >&2
  exit 1
fi

WORK="$(mktemp -d "${BP_TMP}/ent-teams-e2e.XXXXXX")"
cleanup() {
  own_stop
  rm -rf "$WORK"
}
trap cleanup EXIT

export ROOT HUB_BIN WORK

node --input-type=module <<'EOF'
import assert from 'node:assert/strict';
import http from 'node:http';
import { mkdirSync } from 'node:fs';
import { join } from 'node:path';
import { startHub, stopHub, client, makeStandins } from './test/perf/lib.mjs';

const work = process.env.WORK;
const hubBin = process.env.HUB_BIN;
const standins = join(work, 'bin');
mkdirSync(standins, { recursive: true });
makeStandins(standins);

const liveUrl = (process.env.ENTERPRISE_URL || '').trim();
const liveAdminToken = (process.env.ENTERPRISE_ADMIN_TOKEN || '').trim();
const liveMemberToken = (process.env.ENTERPRISE_MEMBER_TOKEN || '').trim();

let mockMode = 0; // 0 = ok, 1 = 503 offline, 2 = 401 expired
let mockServer = null;
let entUrl = liveUrl;
let adminToken = liveAdminToken || 'tok-admin-e2e';
let memberToken = liveMemberToken || 'tok-member-e2e';

if (!liveUrl) {
  mockServer = http.createServer((req, res) => {
    const auth = req.headers.authorization || '';
    const isAdmin = auth === `Bearer ${adminToken}`;
    const isMember = auth === `Bearer ${memberToken}`;
    const send = (code, obj) => {
      const body = JSON.stringify(obj);
      res.writeHead(code, { 'Content-Type': 'application/json', 'Content-Length': Buffer.byteLength(body) });
      res.end(body);
    };
    if (mockMode === 1) return send(503, { error: { code: 'unavailable', message: 'down' } });
    if (mockMode === 2 || (!isAdmin && !isMember)) {
      return send(401, { error: { code: 'unauthorized', message: 'token expired' } });
    }
    const { method, url } = req;
    if (method === 'GET' && url === '/v1/me') {
      return send(200, {
        tenantId: '11111111-1111-4111-8111-111111111111',
        tenantSlug: 'example-org',
        tenantName: 'Example Org',
        userId: isAdmin ? '22222222-2222-4222-8222-222222222222' : '33333333-3333-4333-8333-333333333333',
        email: isAdmin ? 'alex@example.com' : 'sam@example.com',
        displayName: isAdmin ? 'Alex' : 'Sam',
        role: isAdmin ? 'org_admin' : 'engineer',
        authKind: 'user_token',
        scopes: ['*'],
        permissions: isAdmin ? ['admin_manage', 'billing_manage', 'parts_read'] : ['parts_read'],
        seatTier: isAdmin ? 'enterprise_full' : 'bot_only',
        effectiveCapabilities: ['parts.read'],
        overrideCount: 0,
        canViewApprovals: isAdmin,
      });
    }
    if (method === 'GET' && url === '/v1/billing/status') {
      return send(200, {
        enforced: true,
        entitlement: 'active',
        canWrite: true,
        canRunCompute: true,
        canManage: isAdmin,
        plan: 'enterprise',
      });
    }
    if (method === 'GET' && url === '/v1/admin/org') {
      if (!isAdmin) return send(403, { error: { code: 'forbidden', message: 'forbidden' } });
      return send(200, {
        id: '11111111-1111-4111-8111-111111111111',
        name: 'Example Org',
        slug: 'example-org',
        createdAt: '2026-01-01T00:00:00Z',
        activeSeats: 2,
      });
    }
    if (method === 'GET' && url === '/v1/admin/users') {
      if (!isAdmin) return send(403, { error: { code: 'forbidden', message: 'forbidden' } });
      return send(200, [
        {
          id: '22222222-2222-4222-8222-222222222222',
          email: 'alex@example.com',
          displayName: 'Alex',
          role: 'org_admin',
          status: 'active',
          seatTier: 'enterprise_full',
          overrideCount: 0,
          hasAllowOverrides: false,
          hasDenyOverrides: false,
          lastLoginAt: '2026-12-31T12:00:00Z',
          createdAt: '2026-01-01T00:00:00Z',
        },
        {
          id: '33333333-3333-4333-8333-333333333333',
          email: 'sam@example.com',
          displayName: 'Sam',
          role: 'engineer',
          status: 'active',
          seatTier: 'bot_only',
          overrideCount: 0,
          hasAllowOverrides: false,
          hasDenyOverrides: false,
          lastLoginAt: null,
          createdAt: '2026-02-01T00:00:00Z',
        },
      ]);
    }
    if (method === 'GET' && url === '/v1/admin/invitations') {
      if (!isAdmin) return send(403, { error: { code: 'forbidden', message: 'forbidden' } });
      return send(200, [
        {
          id: '55555555-5555-4555-8555-555555555555',
          email: 'pending@example.com',
          role: 'engineer',
          status: 'pending',
          expiresAt: '2027-01-09T00:00:00Z',
          createdAt: '2027-01-02T00:00:00Z',
        },
      ]);
    }
    if (method === 'GET' && url === '/v1/billing/summary') {
      if (!isAdmin) return send(403, { error: { code: 'forbidden', message: 'forbidden' } });
      return send(200, {
        planName: 'Enterprise',
        seatsActive: 2,
        seatsIncluded: 5,
        vmHoursThisCycle: 4.5,
        estimatedInvoiceUsd: 245.0,
        stripeCustomerLinked: true,
        subscriptionStatus: 'active',
        currentPeriodEnd: '2027-02-01T00:00:00Z',
      });
    }
    return send(404, { error: { code: 'not_found', message: 'not found' } });
  });
  await new Promise((resolve) => mockServer.listen(0, '127.0.0.1', resolve));
  entUrl = `http://127.0.0.1:${mockServer.address().port}`;
}

const portBase = 4100 + (process.pid % 1000);
const hubA = await startHub({ bin: hubBin, home: join(work, 'home-admin'), port: portBase, standins, log: join(work, 'hub-admin.log') });
const hubB = await startHub({ bin: hubBin, home: join(work, 'home-member'), port: portBase + 1, standins, log: join(work, 'hub-member.log') });

const cliA = await client(hubA);
const cliB = await client(hubB);

const rpc = async (cli, params) => {
  const res = await cli.rpc('enterprise', params, 15000);
  assert.equal(res?.o?.ok, true, `enterprise rpc failed: ${JSON.stringify(res)}`);
  return res.o.result;
};

try {
  // 1. Signed-out state before credentials
  const signedOut = await rpc(cliA, { op: 'teams.overview' });
  assert.equal(signedOut.state, 'signed_out');
  assert.equal(signedOut.data, null);

  // 2. Connect admin hub
  await rpc(cliA, { op: 'set_token', url: entUrl, org_slug: 'example-org', token: adminToken });
  const ovAdmin = await rpc(cliA, { op: 'teams.overview' });
  assert.equal(ovAdmin.state, 'ok');
  assert.equal(ovAdmin.data.me.can_manage_team, true);
  assert.ok(ovAdmin.data.org.name.length > 0, 'org name populated');
  assert.equal(ovAdmin.data.members.state, 'ok');
  assert.ok(ovAdmin.data.members.items.length >= 1, 'admin sees members');
  assert.equal(ovAdmin.data.invitations.state, 'ok');
  assert.equal(ovAdmin.data.portal.can_edit_in_app, false);
  assert.ok(ovAdmin.data.portal.members_url.endsWith('/#/admin/sso'));

  // 3. Non-admin member hub (when mock or ENTERPRISE_MEMBER_TOKEN is provided)
  if (!liveUrl || liveMemberToken) {
    await rpc(cliB, { op: 'set_token', url: entUrl, org_slug: 'example-org', token: memberToken });
    const ovMember = await rpc(cliB, { op: 'teams.overview' });
    assert.equal(ovMember.state, 'ok');
    assert.equal(ovMember.data.me.can_manage_team, false);
    assert.ok(ovMember.data.org.name.length > 0, 'member still sees org name');
    assert.equal(ovMember.data.members.state, 'not_allowed');
    assert.equal(ovMember.data.invitations.state, 'not_allowed');
    assert.equal(ovMember.data.billing.state, 'not_allowed');
  }

  // 4. Offline cache preservation + 401 purge (mock server only)
  if (!liveUrl) {
    mockMode = 1;
    const off = await rpc(cliA, { op: 'teams.overview' });
    assert.equal(off.state, 'offline');
    assert.ok(off.fetched_at > 0);
    assert.equal(off.data.members.items.length, 2);

    mockMode = 2;
    const expired = await rpc(cliA, { op: 'teams.overview' });
    assert.equal(expired.state, 'signed_out');
    assert.equal(expired.data, null);

    // The first 401 starts a background refresh. After that refresh the
    // policy gate answers before any area can ask the server again.
    const deadline = Date.now() + 5000;
    let account = await rpc(cliA, { op: 'status' });
    while (account.policy?.status !== 'revoked' && Date.now() < deadline) {
      await new Promise(resolve => setTimeout(resolve, 50));
      account = await rpc(cliA, { op: 'status' });
    }
    assert.equal(account.policy?.status, 'revoked');
    assert.equal(account.connection_status, 'expired');
    for (const op of ['teams.overview', 'orders.list', 'home.get', 'libraries.get']) {
      const again = await rpc(cliA, { op });
      assert.equal(again.state, 'signed_out', op);
      assert.equal(again.http, 401, op);
      assert.equal(again.data, null, op);
      assert.equal(again.op, op);
    }
  }

  console.log('enterprise-teams e2e: PASS');
} finally {
  try { cliA.ws.close(); } catch {}
  try { cliB.ws.close(); } catch {}
  stopHub(hubA);
  stopHub(hubB);
  if (mockServer) mockServer.close();
}
EOF
