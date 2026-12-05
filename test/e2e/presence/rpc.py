#!/usr/bin/env python3
"""One request to a hub over its view socket (what the desktop client speaks), the reply as JSON on stdout: for drivers in other languages.
  rpc.py BASE TOKEN METHOD [PARAMS_JSON]"""
import json, os, sys
HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.join(HERE, "../pairing"))
from proto import Hub  # noqa: E402
from settings_revoke import View  # noqa: E402

hub = Hub(sys.argv[1], sys.argv[2])
v = View(hub)
try:
    v.next += 1
    v.send({"id": v.next, "m": sys.argv[3], "p": json.loads(sys.argv[4]) if len(sys.argv) > 4 else {}})
    r = v.until(lambda j: str(j.get("id")) == str(v.next))
    print(json.dumps(r["result"] if isinstance(r, dict) and isinstance(r.get("result"), dict) else r))
finally:
    v.close()
