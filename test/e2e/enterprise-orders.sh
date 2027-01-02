#!/usr/bin/env bash
# End-to-end test for Enterprise Orders (orders.* RPC over a real backplane-hub + local Enterprise mock).
# Exercises: signed_out, orders.list (with board filter + counts + portalUrl), orders.get,
# orders.events, orders.documents, orders.transition (HTTP 202 waiting for approval),
# orders.issue, orders.bom, offline cache retention, and 403 not_allowed cache drop.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
# shellcheck source=scripts/lib-bptmp.sh
. "$ROOT/scripts/lib-bptmp.sh"

HUB_BIN="${HUB_BIN:-$ROOT/target/fast/backplane-hub}"
if [[ ! -x "$HUB_BIN" ]]; then
  HUB_BIN="$ROOT/target/debug/backplane-hub"
fi
if [[ ! -x "$HUB_BIN" ]]; then
  echo "enterprise-orders: missing backplane-hub binary (set HUB_BIN or build native/host)" >&2
  exit 1
fi

TMP_DIR="$(mktemp -d "$BP_TMP/ent-orders-e2e.XXXXXX")"
HUB_PID=""
MOCK_PID=""

cleanup() {
  if [[ -n "$HUB_PID" ]]; then kill "$HUB_PID" 2>/dev/null || true; wait "$HUB_PID" 2>/dev/null || true; fi
  if [[ -n "$MOCK_PID" ]]; then kill "$MOCK_PID" 2>/dev/null || true; wait "$MOCK_PID" 2>/dev/null || true; fi
  rm -rf "$TMP_DIR"
}
trap cleanup EXIT

HOME_DIR="$TMP_DIR/home"
mkdir -p "$HOME_DIR/secrets"
chmod 700 "$HOME_DIR/secrets"

# Pick two free localhost ports
PORTS="$(python3 -c '
import socket
s1 = socket.socket(); s1.bind(("127.0.0.1", 0))
s2 = socket.socket(); s2.bind(("127.0.0.1", 0))
print(s1.getsockname()[1], s2.getsockname()[1])
s1.close(); s2.close()
')"
HUB_PORT="${PORTS%% *}"
MOCK_PORT="${PORTS##* }"

cat > "$TMP_DIR/mock_enterprise.py" <<'PY'
import json, sys, urllib.parse
from http.server import BaseHTTPRequestHandler, HTTPServer

PORT = int(sys.argv[1])
OID1 = "0b0e4c2a-1111-4222-8333-444455556666"
OID2 = "1b0e4c2a-1111-4222-8333-444455556666"

ORDERS = {
    OID1: {
        "id": OID1, "orderNumber": "BP-AAA111", "title": "Main Controller",
        "boardName": "main-ctrl", "quantity": 5, "currency": "USD", "totalCents": 12500,
        "state": "pending_approval", "approvalRequired": True, "approvedBy": None,
        "paymentRequired": False, "paymentState": "none", "vendorName": "Backplane",
        "version": 1
    },
    OID2: {
        "id": OID2, "orderNumber": "BP-BBB222", "title": "Sensor Breakout",
        "boardName": "sensor", "quantity": 10, "currency": "USD", "totalCents": 4800,
        "state": "delivered", "approvalRequired": False, "approvedBy": "u-approver",
        "paymentRequired": False, "paymentState": "paid", "vendorName": "Backplane",
        "version": 4
    },
}

class H(BaseHTTPRequestHandler):
    def log_message(self, fmt, *args): pass
    def send_json(self, code, obj):
        body = json.dumps(obj).encode()
        self.send_response(code)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def check_auth(self):
        auth = self.headers.get("Authorization", "")
        if auth == "Bearer tok-denied":
            self.send_json(403, {"error": {"code": "forbidden", "message": "not allowed"}})
            return False
        if auth != "Bearer tok-ok":
            self.send_json(401, {"error": {"code": "unauthorized", "message": "expired"}})
            return False
        return True

    def do_GET(self):
        if not self.check_auth(): return
        u = urllib.parse.urlparse(self.path)
        p = u.path
        if p == "/v1/me":
            return self.send_json(200, {"email": "eng@example.com", "tenantName": "Acme", "tenantSlug": "acme"})
        if p == "/v1/orders":
            return self.send_json(200, list(ORDERS.values()))
        if p == f"/v1/orders/{OID1}":
            return self.send_json(200, ORDERS[OID1])
        if p == f"/v1/orders/{OID1}/events":
            return self.send_json(200, [{"id": "e1", "fromState": "draft", "toState": "pending_approval", "source": "user"}])
        if p == f"/v1/orders/{OID1}/documents":
            return self.send_json(200, [{"id": "d1", "kind": "quote", "fileName": "gerbers.zip", "size": 1024}])
        if p == "/v1/orders/bom/main-ctrl":
            return self.send_json(200, [{"id": "b1", "boardId": "main-ctrl", "mpn": "RP2350", "qtyPerBoard": 1}])
        self.send_json(404, {"error": {"code": "not_found", "message": "not found"}})

    def do_POST(self):
        if not self.check_auth(): return
        n = int(self.headers.get("Content-Length", "0"))
        body = json.loads(self.rfile.read(n).decode() or "{}")
        p = urllib.parse.urlparse(self.path).path
        if p == f"/v1/orders/{OID1}/transition":
            out = dict(ORDERS[OID1])
            out["approvalRequestId"] = "2b0e4c2a-1111-4222-8333-444455556666"
            return self.send_json(202, out)
        if p == f"/v1/orders/{OID1}/issue":
            out = dict(ORDERS[OID1])
            out["version"] += 1
            return self.send_json(200, out)
        self.send_json(404, {"error": {"code": "not_found", "message": "not found"}})

HTTPServer(("127.0.0.1", PORT), H).serve_forever()
PY

python3 "$TMP_DIR/mock_enterprise.py" "$MOCK_PORT" &
MOCK_PID=$!

"$HUB_BIN" --home "$HOME_DIR" --port "$HUB_PORT" --no-tailscale --foreground >"$TMP_DIR/hub.log" 2>&1 &
HUB_PID=$!

# Wait for hub /hello
for _ in $(seq 1 50); do
  if curl -sf "http://127.0.0.1:$HUB_PORT/hello" >/dev/null 2>&1; then break; fi
  sleep 0.1
done

python3 - "$HUB_PORT" "$MOCK_PORT" "$HOME_DIR" "$MOCK_PID" <<'PY'
import json, os, signal, sys, urllib.request

hub_port, mock_port, home_dir, mock_pid = int(sys.argv[1]), int(sys.argv[2]), sys.argv[3], int(sys.argv[4])
OID1 = "0b0e4c2a-1111-4222-8333-444455556666"

def rpc(params):
    req = urllib.request.Request(
        f"http://127.0.0.1:{hub_port}/rpc",
        data=json.dumps({"method": "enterprise", "params": params}).encode(),
        headers={"Content-Type": "application/json"},
    )
    with urllib.request.urlopen(req, timeout=10) as resp:
        body = json.loads(resp.read().decode())
    assert body.get("ok"), f"rpc failed: {body}"
    return body["result"]

def write_creds(token):
    p = os.path.join(home_dir, "secrets", "enterprise.json")
    with open(p, "w") as f:
        json.dump({
            "url": f"http://127.0.0.1:{mock_port}",
            "token": token,
            "org_slug": "acme",
            "email": "eng@example.com",
            "org_name": "Acme",
        }, f)
    os.chmod(p, 0o600)

# 1. Signed out
r = rpc({"op": "orders.list"})
assert r["state"] == "signed_out", r

# 2. Signed in: list + board filter + portalUrl + approvalState
write_creds("tok-ok")
r = rpc({"op": "orders.list", "board": "main-ctrl"})
assert r["state"] == "ok", r
assert r["data"]["counts"]["total"] == 1, r
assert r["data"]["counts"]["pending_approval"] == 1, r
o = r["data"]["orders"][0]
assert o["portalUrl"] == f"http://127.0.0.1:{mock_port}/orders/{OID1}", o
assert o["approvalState"] == "pending", o
assert o["stateLabel"] == "Pending approval", o
fetched_at = r["fetched_at"]

# 3. Detail, events, documents, transition (202 waiting), issue, bom
g = rpc({"op": "orders.get", "id": OID1})
assert g["state"] == "ok" and g["data"]["portalUrl"].endswith(f"/orders/{OID1}"), g

ev = rpc({"op": "orders.events", "id": OID1})
assert ev["state"] == "ok" and len(ev["data"]) == 1, ev

docs = rpc({"op": "orders.documents", "id": OID1})
assert docs["state"] == "ok" and docs["data"][0]["fileName"] == "gerbers.zip", docs

tr = rpc({"op": "orders.transition", "id": OID1, "state": "ordered"})
assert tr["state"] == "ok" and tr["http"] == 202 and tr["data"]["waiting"] is True, tr

iss = rpc({"op": "orders.issue", "id": OID1, "kind": "delayed", "note": "Customs hold"})
assert iss["state"] == "ok" and iss["data"]["version"] == 2, iss

bom = rpc({"op": "orders.bom", "board": "main-ctrl"})
assert bom["state"] == "ok" and bom["data"][0]["mpn"] == "RP2350", bom

# 4. Forbidden (403) drops cached data and returns not_allowed
write_creds("tok-denied")
na = rpc({"op": "orders.list"})
assert na["state"] == "not_allowed" and na["data"] is None, na

# 5. Restore valid token, cache list, then kill mock -> offline keeps last good data
write_creds("tok-ok")
ok2 = rpc({"op": "orders.list"})
assert ok2["state"] == "ok" and ok2["data"]["counts"]["total"] == 2, ok2
os.kill(mock_pid, signal.SIGTERM)
import time; time.sleep(0.3)
off = rpc({"op": "orders.list"})
assert off["state"] == "offline", off
assert off["data"]["counts"]["total"] == 2, off
assert off["fetched_at"] == ok2["fetched_at"], off

print("enterprise-orders e2e: PASS")
PY
