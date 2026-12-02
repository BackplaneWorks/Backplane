#!/usr/bin/env python3
"""The iOS app's builds in App Store Connect (TestFlight), read-only.

Runs on the Mac that cuts TestFlight builds (scripts/ios-archive.sh sends it there): python3 asc_builds.py [--max | --build N [--wait S]] [--env PATH]
  (nothing)    one JSON line per recent build, newest first: build number, version, upload time, Apple's processing state, the internal TestFlight state
  --max        the highest build number Apple holds for the app, alone on a line (0 when it has none): the floor for the next build number
  --build N    that build's JSON line; exit 0 when Apple finished processing it (VALID), 3 while it is not there yet or still PROCESSING,
               4 when Apple refused it (FAILED, INVALID). --wait S asks again every 30 s for up to S seconds before answering 3.
The credentials are the ones the archive uses (signing.env: BUNDLE_ID, ASC_KEY_ID, ASC_ISSUER_ID, ASC_KEY_PATH, default ~/backplane-ios/signing.env);
nothing secret is in this file, and the key and token are never printed. The token is signed with openssl, so no Python packages are needed.
"""
import argparse, base64, json, os, subprocess, sys, time, urllib.error, urllib.request

ap = argparse.ArgumentParser()
ap.add_argument("--max", action="store_true")
ap.add_argument("--build")
ap.add_argument("--wait", type=float, default=0)
ap.add_argument("--env", default="~/backplane-ios/signing.env")
a = ap.parse_args()

env = {}
for line in open(os.path.expanduser(a.env)):
    if "=" in line and not line.lstrip().startswith("#"):
        k, v = line.strip().split("=", 1)
        env[k] = v.split("#")[0].strip().strip('"')

def b64(b): return base64.urlsafe_b64encode(b).rstrip(b"=").decode()

def token():
    now = int(time.time())
    head = b64(json.dumps({"alg": "ES256", "kid": env["ASC_KEY_ID"], "typ": "JWT"}).encode())
    body = b64(json.dumps({"iss": env["ASC_ISSUER_ID"], "iat": now, "exp": now + 900, "aud": "appstoreconnect-v1"}).encode())
    msg = (head + "." + body).encode()
    der = subprocess.run(["openssl", "dgst", "-sha256", "-sign", os.path.expanduser(env["ASC_KEY_PATH"])], input=msg, capture_output=True, check=True).stdout
    i, raw = 2, b""
    for _ in range(2):  # DER (r, s) -> the 64 raw bytes ES256 wants
        n = der[i + 1]; raw += der[i + 2:i + 2 + n].lstrip(b"\0").rjust(32, b"\0"); i += 2 + n
    return msg.decode() + "." + b64(raw)

def get(path):
    # a token for each call: --wait outlives one token (15 minutes)
    req = urllib.request.Request("https://api.appstoreconnect.apple.com" + path, headers={"Authorization": "Bearer " + token()})
    try:
        with urllib.request.urlopen(req, timeout=60) as r: return r.status, json.load(r)
    except urllib.error.HTTPError as e:
        return e.code, {}
    except (urllib.error.URLError, OSError):
        return 0, {}

def fail(msg): print(json.dumps({"error": msg})); sys.exit(1)

s, apps = get("/v1/apps?filter[bundleId]=" + env["BUNDLE_ID"])
if s != 200 or not apps.get("data"): fail("app %s not readable (HTTP %s)" % (env["BUNDLE_ID"], s))
APP = apps["data"][0]["id"]

def builds(extra, limit):
    s, j = get("/v1/builds?filter[app]=%s&sort=-uploadedDate&limit=%d&include=preReleaseVersion,buildBetaDetail"
               "&fields[builds]=version,uploadedDate,processingState,expired,preReleaseVersion,buildBetaDetail"
               "&fields[preReleaseVersions]=version&fields[buildBetaDetails]=internalBuildState,externalBuildState%s" % (APP, limit, extra))
    if s != 200: return None
    inc = {(i["type"], i["id"]): i.get("attributes", {}) for i in j.get("included", [])}
    out = []
    for b in j.get("data", []):
        at, rel = b["attributes"], b.get("relationships", {})
        def of(name, kind):
            d = (rel.get(name) or {}).get("data") or {}
            return inc.get((kind, d.get("id")), {})
        out.append({"build": at.get("version"), "version": of("preReleaseVersion", "preReleaseVersions").get("version"), "uploaded": at.get("uploadedDate"),
                    "processing": at.get("processingState"), "internal": of("buildBetaDetail", "buildBetaDetails").get("internalBuildState"),
                    "expired": at.get("expired"), "app": APP, "id": b["id"]})
    return out

if a.max:
    bs = builds("", 200)
    if bs is None: fail("builds not readable")
    print(max([int(b["build"]) for b in bs if (b["build"] or "").isdigit()] or [0]))
elif a.build:
    end = time.time() + a.wait
    while True:
        bs = builds("&filter[version]=" + a.build, 5)
        b = bs[0] if bs else None
        state = b["processing"] if b else None
        if state == "VALID": print(json.dumps(b)); sys.exit(0)
        if state in ("FAILED", "INVALID"): print(json.dumps(b)); sys.exit(4)
        if time.time() >= end:
            print(json.dumps(b or {"build": a.build, "processing": None, "note": "not in App Store Connect yet" if bs is not None else "builds not readable"})); sys.exit(3)
        time.sleep(30)
else:
    bs = builds("", 10)
    if bs is None: fail("builds not readable")
    for b in bs: print(json.dumps(b))
