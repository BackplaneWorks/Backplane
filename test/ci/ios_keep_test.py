#!/usr/bin/env python3
"""scripts/ios-keep.py against a made-up origin, a shallow clone as actions/checkout makes it, and a stand-in gh: when a green `ios` outlives a rebase, and when it must not."""
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]
REPO = "BackplaneWorks/Backplane"
GH = """#!/usr/bin/env python3
import json, os, sys
said = json.load(open(os.environ["FAKE_GH"]))
if said.get("down"): sys.exit("gh: HTTP 502")
path = sys.argv[2]
if "/runs?" in path: print(json.dumps({"workflow_runs": said["runs"]}) if "branch=lane%2Fx&" in path else "{}")
else: print(json.dumps({"check_runs": said["checks"].get(path.split("/commits/")[1].split("/")[0], [])}))
"""


class Keep(unittest.TestCase):
    def setUp(self):
        self.t = Path(tempfile.mkdtemp(prefix="ios-keep."))
        self.addCleanup(shutil.rmtree, self.t, True)
        (self.t / "bin").mkdir()
        (self.t / "bin/gh").write_text(GH)
        (self.t / "bin/gh").chmod(0o755)
        self.env = {**{k: v for k, v in os.environ.items() if not k.startswith("GIT_")}, "PATH": f"{self.t}/bin:{os.environ['PATH']}", "FAKE_GH": str(self.t / "said"),
                    "GIT_CONFIG_GLOBAL": "/dev/null", "GIT_CONFIG_NOSYSTEM": "1", "PYTHONDONTWRITEBYTECODE": "1",
                    **{f"GIT_{who}_{what}": v for who in ("AUTHOR", "COMMITTER") for what, v in (("NAME", "t"), ("EMAIL", "t@example.invalid"))}}
        self.w = self.t / "w"
        self.w.mkdir()
        self.git("init", "-q", "-b", "main")
        self.git("config", "uploadpack.allowAnySHA1InWant", "true")
        self.git("config", "uploadpack.allowFilter", "true")
        self.commit({"mobile/ios/App.swift": "a\nb\nc\n", "native/host/src/x.rs": "x\n", "docs/a.md": "a\n"})
        self.git("checkout", "-q", "-b", "lane/x")
        self.old = self.commit({"mobile/ios/App.swift": "a\nb\nc\nmine\n"})
        self.said = {"runs": [self.run_of(self.old)], "checks": {self.old: [self.check()]}}

    def git(self, *args, cwd=None):
        return subprocess.run(["git", *args], cwd=cwd or self.w, env=self.env, check=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True).stdout.strip()

    def commit(self, files):
        for name, text in files.items():
            (self.w / name).parent.mkdir(parents=True, exist_ok=True)
            (self.w / name).write_text(text)
        self.git("add", "-A")
        self.git("commit", "-q", "-m", "c")
        return self.git("rev-parse", "HEAD")

    @staticmethod
    def run_of(sha, repo=REPO):
        return {"head_sha": sha, "head_repository": {"full_name": repo}}

    @staticmethod
    def check(conclusion="success", state="completed", app=15368, id=1):
        return {"id": id, "name": "ios", "status": state, "conclusion": conclusion, "app": {"id": app}}

    def main_gains(self, *steps):
        self.git("checkout", "-q", "main")
        for files in steps:
            self.commit(files)

    def rebase(self):
        self.git("checkout", "-q", "lane/x")
        self.git("rebase", "-q", "main")
        return self.git("rev-parse", "HEAD")

    def keep(self):
        """What CI's plan is told: the script of a shallow clone of the pull request's merge commit."""
        self.git("checkout", "-q", "--detach", "main")
        self.git("merge", "-q", "--no-ff", "-m", "merge", "lane/x")
        self.git("update-ref", "refs/pull/1/merge", "HEAD")
        (self.t / "said").write_text(json.dumps(self.said))
        c = self.t / "c"
        shutil.rmtree(c, True)
        self.git("init", "-q", str(c))
        self.git("remote", "add", "origin", f"file://{self.w}", cwd=c)
        self.git("fetch", "-q", "--depth=2", "origin", "refs/pull/1/merge", cwd=c)
        self.git("checkout", "-q", "FETCH_HEAD", cwd=c)
        r = subprocess.run([sys.executable, str(ROOT / "scripts/ios-keep.py"), "--branch", "lane/x"], cwd=c, env=self.env, capture_output=True, text=True)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.why = r.stderr
        return r.stdout

    def no(self, why):
        self.assertEqual(self.keep(), "", self.why)
        self.assertIn(why, self.why)

    def test_kept_when_the_change_is_the_same_and_main_gained_nothing_for_the_app(self):
        self.main_gains({"docs/a.md": "b\n"}, {"native/host/src/x.rs": "y\n"})
        self.rebase()
        self.assertEqual(self.keep(), f'ios=kept\non_ios=["self-hosted", "linux", "x64", "backplane-light"]\nios_from={self.old}\n', self.why)

    def test_runs_again_when_main_gained_a_change_to_the_app_or_its_checks(self):
        for name in ("mobile/ios/Other.swift", "scripts/mobile/ios-ship-gate.sh", ".github/workflows/ci.yml", "scripts/ios-keep.py"):
            with self.subTest(name):
                self.main_gains({name: "new\n"})
                self.rebase()
                self.no("main has gained a change to the app")

    def test_runs_again_when_main_changed_the_app_and_took_it_back(self):
        self.main_gains({"mobile/ios/Other.swift": "new\n"})
        self.git("revert", "--no-edit", "HEAD")
        self.rebase()
        self.no("main has gained a change to the app")

    def test_runs_again_when_the_change_is_another_one(self):
        self.main_gains({"docs/a.md": "b\n"})
        for files in ({"mobile/ios/App.swift": "a\nb\nc\nmine \n"}, {"docs/new.md": "n\n"}):   # white space alone counts, and so does a file outside the app
            with self.subTest(files):
                self.rebase()
                self.commit(files)
                self.no("another change")

    def test_only_a_finished_success_by_github_actions_is_carried(self):
        self.main_gains({"docs/a.md": "b\n"})
        self.rebase()
        ok = self.check()
        for checks in ([], [self.check("failure")], [self.check("cancelled")], [self.check("skipped")], [self.check("neutral")], [self.check("timed_out")],
                       [self.check(None, "in_progress")], [self.check(None, "queued")], [self.check(app=1)],
                       [ok, self.check("failure", id=2)], [self.check(None, "in_progress", id=2), ok]):
            with self.subTest(checks):
                self.said["checks"] = {self.old: checks}
                self.no("no green ios")

    def test_a_failure_on_a_newer_head_does_not_hide_behind_its_own_result(self):
        self.main_gains({"docs/a.md": "b\n"})
        red = self.rebase()
        self.main_gains({"docs/a.md": "c\n"})
        self.rebase()
        self.said = {"runs": [self.run_of(red), self.run_of(self.old)], "checks": {red: [self.check("failure")], self.old: [self.check()]}}
        self.no("no green ios (failure)")
        self.assertNotIn(self.old[:10], self.why)

    def test_a_green_result_behind_a_cancelled_one_is_found(self):
        self.main_gains({"docs/a.md": "b\n"})
        stopped = self.rebase()
        self.main_gains({"docs/a.md": "c\n"})
        self.rebase()
        self.said = {"runs": [self.run_of(stopped), self.run_of(self.old)], "checks": {stopped: [self.check("cancelled")], self.old: [self.check()]}}
        self.assertIn(f"ios_from={self.old}", self.keep(), self.why)

    def test_a_forks_result_and_no_answer_are_no(self):
        self.main_gains({"docs/a.md": "b\n"})
        self.rebase()
        self.said["runs"] = [self.run_of(self.old, "someone/Backplane")]
        self.assertEqual(self.keep(), "", self.why)
        self.said["down"] = True
        self.no("the whole ios runs")


if __name__ == "__main__":
    unittest.main()
