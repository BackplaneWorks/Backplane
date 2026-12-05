#!/usr/bin/env python3
"""What a held hub says of its bot's presence right now (its data hello), as JSON: the hub-side proof beside ios-shots.sh's pictures.
  ios-hub-says.py [KEY] < the rig's hold line (JSON with `base` and `token`)   KEY: presence (default) or fleet (the fleet bar; null for one machine)"""
import json, os, sys
sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "../pairing"))
from proto import Hub, Socket  # noqa: E402

j = json.loads(sys.stdin.readline())
hub = Hub(j["base"], j["token"])
s = Socket(hub, hub.root)
try:
    print(json.dumps((s.hello() or {}).get(sys.argv[1] if len(sys.argv) > 1 else "presence"), ensure_ascii=False, indent=1))
finally:
    s.close()
