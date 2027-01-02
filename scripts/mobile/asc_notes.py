#!/usr/bin/env python3
"""Sets "What to Test" on one of our TestFlight builds, from a text file.

  python3 asc_notes.py --check FILE                     is the text fit for TestFlight? Needs no credentials and no network
  python3 asc_notes.py --show --build N                 what Apple holds for build N now; reads only
  python3 asc_notes.py --build N FILE [--locale en-US] [--env PATH]   write it on build N, read it back; exit 0 only when Apple holds the same text

FILE is a release note in Markdown (docs/releases/ios-testflight-*.md), or - for standard input. TestFlight shows plain text, so headings become lines
of their own, bullets become "•", ** and ` go. An HTML comment is left out: notes for ourselves stay out of it.
Only the text for testers is changed. The build goes to no new group and not to review. Runs where the archive's credentials are (signing.env:
BUNDLE_ID, ASC_KEY_ID, ASC_ISSUER_ID, ASC_KEY_PATH, as asc_builds.py); the key and the token are never printed.
"""
import argparse, base64, json, os, re, subprocess, sys, time, urllib.error, urllib.request

LIMIT = 4000   # Apple's, in characters


def plain(md):
    """Markdown as TestFlight can show it."""
    md = re.sub(r"<!--.*?-->", "", md, flags=re.S)
    out = []
    for line in md.splitlines():
        line = re.sub(r"^#{1,6}\s+", "", line.rstrip())
        line = re.sub(r"^(\s*)[-*]\s+", r"\1• ", line)
        out.append(line.replace("**", "").replace("`", ""))
    return re.sub(r"\n{3,}", "\n\n", "\n".join(out)).strip()


def b64(b): return base64.urlsafe_b64encode(b).rstrip(b"=").decode()


def read_env(path):
    env = {}
    with open(os.path.expanduser(path)) as f:
        for line in f:
            if "=" in line and not line.lstrip().startswith("#"):
                k, v = line.strip().split("=", 1)
                env[k] = v.split("#")[0].strip().strip('"')
    return env


def token(env):
    now = int(time.time())
    head = b64(json.dumps({"alg": "ES256", "kid": env["ASC_KEY_ID"], "typ": "JWT"}).encode())
    body = b64(json.dumps({"iss": env["ASC_ISSUER_ID"], "iat": now, "exp": now + 900, "aud": "appstoreconnect-v1"}).encode())
    msg = (head + "." + body).encode()
    der = subprocess.run(["openssl", "dgst", "-sha256", "-sign", os.path.expanduser(env["ASC_KEY_PATH"])], input=msg, capture_output=True, check=True).stdout
    i, raw = 2, b""
    for _ in range(2):  # DER (r, s) -> the 64 raw bytes ES256 wants
        n = der[i + 1]; raw += der[i + 2:i + 2 + n].lstrip(b"\0").rjust(32, b"\0"); i += 2 + n
    return msg.decode() + "." + b64(raw)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("file", nargs="?")
    ap.add_argument("--check", action="store_true")
    ap.add_argument("--show", action="store_true")
    ap.add_argument("--build")
    ap.add_argument("--locale", default="en-US")
    ap.add_argument("--env", default="~/backplane-ios/signing.env")
    a = ap.parse_args()
    if a.check == bool(a.build): ap.error("give --check or --build N")
    if a.show and (a.check or a.file): ap.error("--show takes only --build N")
    if not a.show and not a.file: ap.error("which text file?")
    if a.build and not a.build.isdigit(): ap.error("a build number is digits only")

    if a.show: text = ""
    elif a.file == "-": text = plain(sys.stdin.read())
    else:
        with open(a.file, encoding="utf-8") as f: text = plain(f.read())
    if not text and not a.show: sys.exit("asc_notes: the text is empty")
    if len(text) > LIMIT: sys.exit(f"asc_notes: {len(text)} characters, TestFlight takes {LIMIT}")
    if a.check:
        print(text); print(f"asc_notes: {len(text)} of {LIMIT} characters", file=sys.stderr); return

    env = read_env(a.env); auth = "Bearer " + token(env)

    def call(method, path, body=None):
        req = urllib.request.Request("https://api.appstoreconnect.apple.com" + path, method=method, data=json.dumps(body).encode() if body else None,
                                     headers={"Authorization": auth, "Content-Type": "application/json"})
        try:
            with urllib.request.urlopen(req, timeout=60) as r: return json.load(r)
        except urllib.error.HTTPError as e:
            try: why = "; ".join(x.get("detail") or x.get("title") or "" for x in json.load(e).get("errors", []))
            except ValueError: why = ""
            sys.exit(f"asc_notes: {method} {path.split('?')[0]}: HTTP {e.code} {why}")
        except OSError as e: sys.exit(f"asc_notes: App Store Connect does not answer: {e}")

    apps = call("GET", "/v1/apps?filter[bundleId]=" + env["BUNDLE_ID"])["data"]
    if not apps: sys.exit("asc_notes: the app is not in App Store Connect")
    builds = call("GET", f"/v1/builds?filter[app]={apps[0]['id']}&filter[version]={a.build}")["data"]
    if len(builds) != 1: sys.exit(f"asc_notes: {len(builds)} builds with number {a.build}, expected one (Apple may not list it yet)")
    at = f"/v1/builds/{builds[0]['id']}/betaBuildLocalizations"

    def held(): return next((x for x in call("GET", at)["data"] if x["attributes"]["locale"] == a.locale), None)

    was = held()
    if a.show:
        print(f"build {a.build}, {a.locale}: " + (was["attributes"].get("whatsNew") or "no text" if was else "no text")); return
    if was: call("PATCH", "/v1/betaBuildLocalizations/" + was["id"], {"data": {"type": "betaBuildLocalizations", "id": was["id"], "attributes": {"whatsNew": text}}})
    else: call("POST", "/v1/betaBuildLocalizations", {"data": {"type": "betaBuildLocalizations", "attributes": {"locale": a.locale, "whatsNew": text},
                                                               "relationships": {"build": {"data": {"type": "builds", "id": builds[0]["id"]}}}}})
    now = held()
    if not now or (now["attributes"].get("whatsNew") or "").strip() != text: sys.exit("asc_notes: Apple does not hold the text that was sent")
    print(f"build {a.build}: What to Test is set ({a.locale}, {len(text)} characters)")


if __name__ == "__main__": main()
