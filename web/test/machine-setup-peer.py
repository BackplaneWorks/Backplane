"""Stand-in destination for the browser setup flow. Approve one pairing and exit with the driver."""
import json
import os
from pathlib import Path
import runpy
import sys
import time

fixture = runpy.run_path("test/e2e/signinthere/there.py")
name = "electronics-verification-workstation-west"
root = Path(sys.argv[2])
installer = root / "standin-installer"
installer.write_text("""#!/bin/sh
echo 'Preparing the stand-in CLI'
sleep 9
echo 'The synthetic package mirror could not supply the requested CLI for the electronics verification workstation. Check the destination connection and retry installation.'
exit 1
""")
installer.chmod(0o700)
os.environ["BACKPLANE_TOOL_INSTALLER"] = str(installer)
peer = fixture["start"](name)
try:
    (root / ("agents-" + name) / "agy").unlink()
    Path(peer.user, ".zshrc").write_text('PROMPT="destination% "\n')
    code = fixture["wait"](lambda: fixture["rpc"](peer, "machines.code").get("code"), 20)
    if not code:
        raise RuntimeError("Synthetic destination did not offer a pairing code within 20 seconds")
    print(json.dumps({"address": peer.base, "code": code}), flush=True)
    requests = fixture["wait"](lambda: fixture["rpc"](peer, "machines.requests").get("requests"), 60)
    if requests:
        time.sleep(4)  # allow the browser to render pending approval
        fixture["rpc"](peer, "machines.approve", {"request": requests[0]["id"]})
    sys.stdin.readline()
finally:
    fixture["stop"](name)
