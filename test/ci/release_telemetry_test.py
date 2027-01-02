"""Exercise release gates locally with disposable inputs. Never publish or call GitHub."""
import datetime
import hashlib
import hmac
import importlib.util
import io
import json
import os
from pathlib import Path
import re
import runpy
import subprocess
import tarfile
import tempfile
import textwrap
import time
import unittest
from unittest import mock
import zipfile

ROOT = Path(__file__).resolve().parents[2]
_ver_spec = importlib.util.spec_from_file_location(
    "backplane_verify_release_assets",
    ROOT / "scripts/backplane-verify-release-assets.py",
)
_verifier = importlib.util.module_from_spec(_ver_spec)
_ver_spec.loader.exec_module(_verifier)
SEXCRANDR_REQUIRED = _verifier.SEXCRANDR_REQUIRED
WORKFLOW = (ROOT / ".github/workflows/release.yml").read_text()
Probe = runpy.run_path(str(ROOT / "scripts/check-packaged-telemetry.py"))["Probe"]
SHA = "a" * 40
NIGHTLY = "1.2.3-nightly.20261228.1"
ALL = ("linux-x64", "linux-arm64", "darwin-arm64", "windows-x64")


def step(name):
    return WORKFLOW.split(f"      - name: {name}\n", 1)[1].split("\n      - ", 1)[0]


def script(name):
    block = textwrap.dedent(step(name).split("run: |\n", 1)[1])
    return block.replace("${{ github.sha }}", SHA).replace("${{ github.repository }}", "example/repo")


class ReleaseChecks(unittest.TestCase):
    def test_only_an_explicit_dry_run_skips_credentials(self):
        build = script("build")
        gate = build[build.index("unset BACKPLANE_TELEMETRY_URL"):build.index("unset TM_KID")]
        key = "a" * 64
        for event, nightly in [("push", ""), ("schedule", "1"), ("workflow_dispatch", "1"),
                               ("workflow_dispatch", "")]:
            dry = event == "workflow_dispatch" and not nightly
            for kid, secret in [("", key), ("rel-test", ""), ("dev-test", key),
                                ("rel-test", "x" * 64), ("rel-test", key)]:
                with self.subTest(event=event, nightly=nightly, kid=kid, length=len(secret)):
                    env = dict(GITHUB_EVENT_NAME=event, NIGHTLY=nightly, TM_KID=kid, TM_KEY=secret,
                               BACKPLANE_TELEMETRY_KEY="inherited")
                    result = subprocess.run(["bash", "-e", "-c", gate + 'echo "${BACKPLANE_TELEMETRY_KEY:+set}"'],
                                            env=env, text=True, capture_output=True)
                    valid = kid == "rel-test" and secret == key
                    self.assertEqual(result.returncode, 0 if dry or valid else 1)
                    self.assertEqual("set" in result.stdout.splitlines(), valid and not dry)
                    self.assertNotIn(key, result.stdout + result.stderr)

    def test_both_publish_steps_require_successful_checks(self):
        condition = "if: github.event_name != 'workflow_dispatch' || inputs.nightly"
        target = step("verify packaged telemetry on the target")
        self.assertIn(condition, target)
        self.assertIn('scripts/check-packaged-telemetry.py "$ARCHIVE"', target)
        check = step("verify signed assets and packaged telemetry before publication")
        self.assertIn(condition, check)
        self.assertIn("id: verify_release", check)
        self.assertIn("--telemetry-receipts .", check)
        self.assertIn("needs.build.result == 'success'", WORKFLOW)
        self.assertIn('telemetry-${{ matrix.target }}.json', WORKFLOW)
        self.assertIn('secrets.BACKPLANE_TELEMETRY_KEY', target)
        self.assertIn('secrets.BACKPLANE_TELEMETRY_KID', target)
        self.assertIn("scripts/backplane-verify-release-assets.py", check)
        publishers = [s for s in WORKFLOW.split("\n      - ") if "--draft=false" in s]
        self.assertEqual(len(publishers), 2)
        for publish in publishers:
            self.assertIn("steps.verify_release.outcome == 'success'", publish.split("run:")[0])
            self.assertLess(WORKFLOW.index(check), WORKFLOW.index(publish))

    def test_unverified_draft_archives_cannot_survive_publication(self):
        publish = script("publish (tags only, signed only; manifest and signature go last)")
        fake_gh = """
gh() {
    case "$1 $2" in
        'api '*) echo 1;;
        'release view') printf '{"assets":[{"name":"%s"}]}' "$ASSET";;
        'release upload'|'release edit') echo "mock $2";;
        *) exit 2;;
    esac
}
"""
        with tempfile.TemporaryDirectory() as folder:
            current = "backplane-v1.2.3-windows-x64-native.zip"
            (Path(folder) / current).touch()
            for asset in (current, "other-native.tar.gz", "old-native.zip", "stale.dmg", "Old-Setup.exe"):
                env = dict(PATH=os.environ["PATH"], GH_REPO="example/repo", TAG="v1.2.3", ASSET=asset)
                result = subprocess.run(["bash", "-eo", "pipefail", "-c", fake_gh + publish],
                                        cwd=folder, env=env, capture_output=True, text=True)
                if asset == current:
                    self.assertEqual(result.returncode, 0, result.stderr)
                    self.assertIn("mock edit", result.stdout)
                else:
                    self.assertNotEqual(result.returncode, 0)
                    self.assertIn("unverified archives", result.stderr)
                    self.assertNotIn("mock", result.stdout)

    def test_dispatch_helper_propagates_failed_workflow(self):
        with tempfile.TemporaryDirectory() as folder:
            gh = Path(folder) / "gh"
            gh.write_text("""#!/bin/sh
case "$1 $2" in
  'variable list') echo '[]';;
  'run watch') exit "$WATCH_RESULT";;
  'run view') exit 0;;
  *) exit 2;;
esac
""")
            gh.chmod(0o700)
            for code in (0, 1):
                env = dict(PATH=folder + ":" + os.environ["PATH"], HOME=folder, WATCH_RESULT=str(code))
                result = subprocess.run([ROOT / "scripts/release-dispatch.sh", "watch", "123"],
                                        env=env, capture_output=True, timeout=10)
                self.assertEqual(result.returncode, code, result.stderr)

    def test_dispatch_helper_knows_the_workflow_labels(self):
        # the helper's table of jobs and labels is release.yml's own: every label one names, the other does
        labels = lambda text: set(re.findall(r"bp-[a-z0-9]+(?:-[a-z0-9]+)?", text))
        wanted = labels("\n".join(line for line in WORKFLOW.splitlines() if line.strip().startswith("runs-on:")))
        table = (ROOT / "scripts/release-dispatch.sh").read_text().split("DEFAULTS = {")[1].split("}")[0]
        self.assertEqual(labels(table), wanted)

    def test_every_platforms_choice_has_its_targets(self):
        # a choice the matrix does not know would build everything; one it knows and the form does not list cannot be started
        by_hand = WORKFLOW.split("workflow_dispatch:")[1].split("concurrency:")[0].split("platforms:")[1]
        choices = set(re.findall(r"^ +- (\S+)$", by_hand, re.M)) - {"all"}
        matrix = next(line for line in WORKFLOW.splitlines() if line.strip().startswith("include:") and "windows-x64" in line)
        self.assertEqual(set(re.findall(r"inputs\.platforms == '([a-z0-9-]+)'", matrix)), choices)

    def test_dispatch_helper_names_a_runner_that_is_off(self):
        names = ["bp-linux-release", "bp-linux-arm64", "bp-linux-ops", "bp-mac", "bp-mac-smoke", "bp-win-release", "bp-android-release"]
        for off in (None, "bp-mac"):
            runners = {"runners": [{"status": "offline" if n == off else "online", "labels": [{"name": n}]} for n in names]}
            with tempfile.TemporaryDirectory() as folder:
                gh = Path(folder) / "gh"
                gh.write_text("#!/bin/sh\ncase \"$1\" in variable) echo '[]';; api) printf '%s' \"$RUNNERS\";; *) exit 2;; esac\n")
                gh.chmod(0o700)
                env = dict(PATH=folder + ":" + os.environ["PATH"], HOME=folder, RUNNERS=json.dumps(runners))
                result = subprocess.run([ROOT / "scripts/release-dispatch.sh", "check"], env=env, capture_output=True, text=True, timeout=10)
                self.assertEqual(result.returncode, 1 if off else 0, result.stderr)
                if off:
                    self.assertIn("build darwin-arm64: no runner with the label bp-mac is online", result.stderr)

    def staged(self, version, platforms, missing=None, incomplete=None):
        # Use the workflow's real manifest, installer, legacy bundle and final
        # verification steps. Sign fixtures with an ephemeral test key only.
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            keys = root / "native/host/src/update"
            keys.mkdir(parents=True)
            (root / "scripts").mkdir()
            verifier = Path("scripts/backplane-verify-release-assets.py")
            (root / verifier).write_bytes((ROOT / verifier).read_bytes())
            (root / "deploy").symlink_to(ROOT / "deploy")
            tag = "v" + version
            env = dict(PATH=os.environ["PATH"], RUNNER_TEMP=folder, TAG=tag, GITHUB_SHA=SHA, PLATFORMS=platforms)
            targets = {"all": ALL, "linux": ALL[:2], "linux-x64": ALL[:1]}[platforms]
            prefix = f"backplane-{tag}-"
            for target in targets:
                hub = b"unconfigured" if missing == target else b"bp-telemetry-release-v1"
                sexcrandr_files = SEXCRANDR_REQUIRED[target]
                if target == "windows-x64":
                    with zipfile.ZipFile(root / (prefix + target + "-native.zip"), "w") as archive:
                        archive.writestr("COMMIT", SHA + "\n")
                        archive.writestr("backplane-hub.exe", hub)
                        for rel in sexcrandr_files:
                            archive.writestr(rel, b"fixture")
                else:
                    with tarfile.open(root / (prefix + target + "-native.tar.gz"), "w:gz") as archive:
                        entries = [("COMMIT", (SHA + "\n").encode()), ("backplane-hub", hub)]
                        entries += [(rel, b"fixture") for rel in sexcrandr_files]
                        for name, data in entries:
                            entry = tarfile.TarInfo("./" + name)
                            entry.size = len(data)
                            archive.addfile(entry, io.BytesIO(data))
                archive_file, = root.glob(prefix + target + "-native.*")
                events = ["active", "install", "update"]
                if incomplete and incomplete[0] == target:
                    events.remove(incomplete[1])
                receipt = {"target": target, "version": version, "sha256": hashlib.sha256(archive_file.read_bytes()).hexdigest(),
                           "credentials": "matched", "events": events}
                if target == "darwin-arm64":
                    receipt["dmg_sha256"] = hashlib.sha256(b"disk image").hexdigest()
                (root / f"telemetry-{target}.json").write_text(json.dumps(receipt))
            if "darwin-arm64" in targets:
                (root / (prefix + "darwin-arm64.dmg")).write_bytes(b"disk image")
            if "windows-x64" in targets:
                (root / "Backplane-Setup.exe").write_bytes(b"installer")
            if version != NIGHTLY:
                for ext in ("apk", "aab"):
                    (root / (prefix + "android." + ext)).write_bytes(b"fixture")
            setup = "\n".join([script("manifest"), script("installer"), """
openssl genpkey -algorithm ED25519 -out test.pem
openssl pkey -in test.pem -pubout -out native/host/src/update/release.pub
openssl pkeyutl -sign -inkey test.pem -rawin -in manifest.json -out manifest.json.sig
echo test > native/host/src/update/release.keyid
cp native/host/src/update/release.keyid manifest.json.keyid
""", script("the way from 0.14"), script("verify signed assets and packaged telemetry before publication")])
            return subprocess.run(["bash", "-eo", "pipefail", "-c", setup], cwd=root, env=env,
                                  capture_output=True, text=True)

    def test_receipt_must_match_the_signed_archive(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            check = _verifier.verify_receipt
            with self.assertRaises(ValueError):
                check(root, "linux-x64", "1.2.3", "a"*64)
            receipt = dict(target="linux-x64", version="1.2.3", sha256="a"*64,
                           credentials="matched", events=["active", "install", "update"])
            for change in [dict(sha256="b"*64), dict(credentials="missing"), dict(version="1.2.4"),
                           dict(target="linux-arm64")]:
                (root / "telemetry-linux-x64.json").write_text(json.dumps(dict(receipt, **change)))
                with self.assertRaises(ValueError):
                    check(root, "linux-x64", "1.2.3", "a"*64)

            receipt.update(target="darwin-arm64", dmg_sha256="c"*64)
            (root / "telemetry-darwin-arm64.json").write_text(json.dumps(receipt))
            with self.assertRaises(ValueError):
                check(root, "darwin-arm64", "1.2.3", "a"*64, "d"*64)

    def test_a_folder_still_written_to_does_not_fail_a_check_that_passed(self):
        scratch = runpy.run_path(str(ROOT / "scripts/check-packaged-telemetry.py"))["scratch"]
        remove, waits, out = scratch.__wrapped__.__globals__["shutil"].rmtree, [], io.StringIO()

        def busy(times):
            left = [times]

            def rmtree(path, ignore_errors):
                left[0] -= 1
                if left[0] < 0:
                    remove(path, ignore_errors=ignore_errors)
            return rmtree

        with mock.patch.object(time, "sleep", waits.append), mock.patch("sys.stdout", out):
            with mock.patch("shutil.rmtree", busy(2)), scratch() as tmp:
                Path(tmp, "object").write_bytes(b"x")
                Path(tmp, "object").chmod(0o400)
            self.assertFalse(Path(tmp).exists())
            self.assertEqual((waits, out.getvalue()), ([0, 0.5, 1.5], ""))
            with mock.patch("shutil.rmtree", busy(99)), scratch() as tmp:
                pass
            self.assertIn(f"::warning::left behind: {tmp}", out.getvalue())
            remove(tmp)
            # a check that failed stays failed
            with self.assertRaisesRegex(SystemExit, "no events"), scratch():
                raise SystemExit("no events")

    def test_separately_signed_disk_image_hub_must_also_pass(self):
        verify = runpy.run_path(str(ROOT / "scripts/check-packaged-telemetry.py"))["verify"]
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            target, version = "darwin-arm64", "1.2.3"
            archive = root / "backplane-v1.2.3-darwin-arm64-native.tar.gz"
            archive.write_bytes(b"archive")
            (root / "backplane-v1.2.3-darwin-arm64.dmg").write_bytes(b"image")

            def mount(args, **kwargs):
                if args[1] == "attach":
                    embedded = Path(args[-2]) / "Backplane.app/Contents/Resources/build/backplane-hub"
                    embedded.parent.mkdir(parents=True)
                    embedded.write_bytes(b"disk image hub")

            hubs = mock.Mock(side_effect=[["active", "install", "update"], ValueError("bad disk image hub")])
            with mock.patch.object(subprocess, "run", side_effect=mount), mock.patch.dict(
                    verify.__globals__, assets={"telemetry_hub": lambda _: b"archive hub", "digest": _verifier.digest},
                    verify_hub=hubs):
                with self.assertRaisesRegex(ValueError, "bad disk image hub"):
                    verify(archive, target, version)
            self.assertEqual(hubs.call_args_list, [mock.call(b"archive hub", target, version),
                                                  mock.call(b"disk image hub", target, version)])
            self.assertFalse((root / "telemetry-darwin-arm64.json").exists())

    def test_each_missing_event_blocks_stable_publication(self):
        for target in ALL:
            for kind in ("install", "update", "active"):
                with self.subTest(target=target, kind=kind):
                    result = self.staged("1.2.3", "all", incomplete=(target, kind))
                    self.assertNotEqual(result.returncode, 0)
                    self.assertIn("telemetry evidence for " + target, result.stderr)

    def test_missing_marker_blocks_each_channel_and_supported_nightly_subset(self):
        for version, platforms, target in [("1.2.3", "all", "linux-arm64"), ("1.2.3-beta.1", "all", "windows-x64"),
                                           (NIGHTLY, "all", "darwin-arm64"), (NIGHTLY, "linux", "linux-arm64"),
                                           (NIGHTLY, "linux-x64", "linux-x64")]:
            with self.subTest(version=version, platforms=platforms):
                good = self.staged(version, platforms)
                self.assertEqual(good.returncode, 0, good.stderr)
                bad = self.staged(version, platforms, target)
                self.assertNotEqual(bad.returncode, 0)
                self.assertIn("missing release telemetry", bad.stderr)
                self.assertIn(target, bad.stderr)


class ProbeChecks(unittest.TestCase):
    def setUp(self):
        self.probe = Probe("linux-x64", "1.2.3")
        self.install = dict(e="install", day=datetime.datetime.now(datetime.timezone.utc).date().isoformat(),
                            id="00000000-0000-4000-8000-000000000000", share=True, ver="1.2.3",
                            ch="dev", os="linux", arch="x64", pow="b4b74")

    def send(self, events, nonce="a"*16, age=0, key=None):
        ts = str(int(time.time()) - age)
        raw = json.dumps(dict(v=1, ts=int(ts), events=events, nonce=nonce)).encode()
        sig = hmac.new(key or self.probe.key, ts.encode() + b"." + raw, hashlib.sha256)
        headers = {"Content-Type": "application/json", "X-Backplane-Key": "dev-probe",
                   "X-Backplane-Timestamp": ts, "X-Backplane-Signature": "sha256=" + sig.hexdigest()}
        self.probe.receive("/api/v1/events", headers, raw)

    def test_invalid_requests_do_not_register(self):
        for overrides in [dict(pow="0"), dict(ch="release"), dict(os="darwin"), dict(ver="1.2.4"),
                          dict(day="2026-02-30"), dict(extra="unknown"), dict(share=1)]:
            with self.assertRaises(ValueError):
                self.send([dict(self.install, **overrides)])
        for options in [dict(age=301), dict(key=b"wrong"), dict(nonce="BAD")]:
            with self.assertRaises(ValueError):
                self.send([self.install], **options)
        with self.assertRaises(ValueError):
            self.send([self.install] * 51)
        self.assertIsNone(self.probe.identity)

    def test_project_usage_cannot_substitute_for_active(self):
        self.send([self.install])
        counts = dict.fromkeys(["threads_created", "user_messages", "assistant_messages", "bot_messages",
                                "bot_wakes", "input_tokens", "cache_read_tokens", "cache_write_tokens",
                                "output_tokens", "usage_turns", "boards_created", "boards_ordered"], 0)
        usage = dict(self.install, e="usage", counts=counts)
        del usage["pow"]
        for invalid in (True, -1, 2**48):
            counts["threads_created"] = invalid
            with self.assertRaisesRegex(ValueError, "usage counts"):
                self.send([usage], "b"*16)
        counts["threads_created"] = 1
        self.send([usage], "b"*16)
        self.assertNotIn("active", self.probe.accepted)

    def test_requires_registered_identity_correct_upgrade_and_fresh_nonce(self):
        active = dict(self.install, e="active")
        del active["pow"]
        self.send([self.install])
        with self.assertRaisesRegex(ValueError, "nonce"):
            self.send([active])
        with self.assertRaisesRegex(ValueError, "changed id"):
            self.send([dict(active, id=active["id"][:-1]+"1")], "b"*16)
        with self.assertRaisesRegex(ValueError, "previous version"):
            self.send([dict(active, e="update", prev="1.2.3")], "b"*16)
        self.send([dict(active, e="update", prev="0.0.0"), active], "b"*16)
        self.assertEqual(self.probe.accepted, {"install", "update", "active"})
        with self.assertRaisesRegex(ValueError, "duplicate"):
            self.send([active], "c"*16)


# the stand-in gh of WindowsSmoke
SMOKE_RUN = "windows smoke v1.2.3 for 77.2"
SMOKE_GH = r"""#!/bin/bash
echo "$*" >> "$LOG"
case "$1 $2" in
  "workflow run") exit "${ASK:-0}";;
  "run list") jq_=${!#}; printf '%s' "$RUNS" | python3 -I -c '
import json, sys
want = sys.argv[1].split("== \"")[1].split("\"")[0]
print("\n".join(str(r["databaseId"]) for r in json.load(sys.stdin) if r["displayTitle"] == want))' "$jq_";;
  "run view") n=$(grep -c "^run view" "$LOG"); set -- $SAYS; said=${!n:-${!#}}; [ "$said" = down ] && exit 1; echo "${said/,/ }";;
  "run cancel") ;;
  *) exit 2;;
esac
"""


class WindowsSmoke(unittest.TestCase):
    # scripts/release-windows-smoke.sh against a stand-in gh: it ends as the run it asked for ends, takes no other run for its own, never passes without one
    def go(self, says, runs=None, **more):
        with tempfile.TemporaryDirectory() as d:
            (Path(d) / "gh").write_text(SMOKE_GH); (Path(d) / "gh").chmod(0o700)
            runs = runs if runs is not None else '[{"databaseId":9,"displayTitle":"windows smoke v1.2.3 for 77.1"},{"databaseId":5,"displayTitle":"%s"}]' % SMOKE_RUN
            env = dict(PATH=d + ":" + os.environ["PATH"], LOG=d + "/log", RUNS=runs, SAYS=says, GITHUB_REPOSITORY="o/r", GITHUB_RUN_ID="77", GITHUB_RUN_ATTEMPT="2",
                       SMOKE_POLL_S="0.01", **more)
            r = subprocess.run(["bash", ROOT / "scripts/release-windows-smoke.sh", "v1.2.3", "11", ""], env=env, capture_output=True, text=True, timeout=30)
            return r.returncode, r.stdout + r.stderr, (Path(d) / "log").read_text()

    def test_it_passes_only_as_its_own_run_passes(self):
        rc, out, log = self.go("queued, in_progress, down completed,success")
        self.assertEqual(rc, 0, out)
        self.assertIn("actions/runs/5", out); self.assertNotIn("run view 9", log)
        self.assertIn("workflow run windows-rc.yml -R o/r --ref main -f part=smoke -f archive_run=77 -f archive_tag=v1.2.3 -f asked_by=77.2 -f first_run=11 -f broken_run=", log)
        for bad in ("failure", "cancelled", "timed_out", "skipped"):
            self.assertEqual(self.go("completed," + bad)[0], 1, bad)

    def test_without_a_run_it_fails(self):
        self.assertEqual(self.go("completed,success", runs="[]")[0], 1)
        self.assertNotEqual(self.go("completed,success", ASK="1")[0], 0)

    def test_one_that_never_ends_is_cancelled_and_fails(self):
        rc, _, log = self.go("in_progress,", SMOKE_LIMIT_S="0")
        self.assertEqual(rc, 1); self.assertIn("run cancel 5", log)

    def test_the_title_it_looks_for_is_the_workflows(self):
        self.assertIn("format('windows smoke {0} for {1}', inputs.archive_tag, inputs.asked_by)", (ROOT / ".github/workflows/windows-rc.yml").read_text())


if __name__ == "__main__":
    unittest.main()
