"""Exercise release gates locally with disposable inputs. Never publish or call GitHub."""
import importlib.util
import io
import os
from pathlib import Path
import subprocess
import tarfile
import tempfile
import textwrap
import unittest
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
            for asset in (current, "other-native.tar.gz", "old-native.zip", "stale.dmg"):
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

    def staged(self, version, platforms, missing=None):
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
            if "darwin-arm64" in targets:
                (root / (prefix + "darwin-arm64.dmg")).write_bytes(b"disk image")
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


if __name__ == "__main__":
    unittest.main()
