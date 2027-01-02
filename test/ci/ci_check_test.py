#!/usr/bin/env python3
"""ci.yml's last job, `check`: its own script, run on what GitHub hands it (`toJSON(needs)`). It says green only when every job passed or had a reason to skip."""
import json
import os
import subprocess
import unittest
from pathlib import Path

import yaml

ROOT = Path(__file__).resolve().parents[2]
JOB = yaml.safe_load((ROOT / ".github/workflows/ci.yml").read_text(encoding="utf-8"))["jobs"]["check"]
FLAG = {"guard": "guard", "voice": "voice", "hub-linux": "host", "hub-windows": "host_windows", "hub-macos": "host_macos", "window": "gpui",
        "browser-linux": "browser", "windows-smoke": "windows", "android": "android"}


def verdict(result=None, **outputs):
    """True when `check` is green. Every job passed and every stack runs, but for `result` ({job: result}) and `outputs` (None: GitHub left it out)."""
    flags = {flag: "true" for flag in FLAG.values()} | {"ios": "true", "compile": "host bins"} | outputs
    needs = {job: {"result": "success", "outputs": {}} for job in JOB["needs"]} | {job: {"result": r, "outputs": {}} for job, r in (result or {}).items()}
    needs["plan"]["outputs"] = {k: v for k, v in flags.items() if v is not None}
    ran = subprocess.run(["bash", "-e", "-c", JOB["steps"][0]["run"]], env=dict(os.environ, NEEDS=json.dumps(needs)), capture_output=True, text=True, timeout=30)
    return ran.returncode == 0


class Check(unittest.TestCase):
    def test_every_job_passed(self):
        self.assertTrue(verdict())

    def test_nothing_to_compile_as_github_says_it(self):
        # main's runs compile nothing extra: 53227981219 had every test green and ended red
        self.assertTrue(verdict({"compile": "skipped"}, compile=None))
        self.assertTrue(verdict({"compile": "skipped"}, compile=""))

    def test_a_compile_that_was_asked_for_may_not_skip(self):
        self.assertFalse(verdict({"compile": "skipped"}, compile="host bins"))
        for r in ("failure", "cancelled"):
            self.assertFalse(verdict({"compile": r}))
            self.assertFalse(verdict({"compile": r}, compile=None))

    def test_each_other_job_skips_only_when_its_flag_says_false(self):
        for job, flag in FLAG.items():
            with self.subTest(job=job):
                self.assertTrue(verdict({job: "skipped"}, **{flag: "false"}))
                for said in ("true", "", None):
                    self.assertFalse(verdict({job: "skipped"}, **{flag: said}), said)
                    self.assertFalse(verdict({job: "skipped", "compile": "skipped"}, compile=None, **{flag: said}), said)

    def test_no_job_may_fail(self):
        for job in JOB["needs"]:
            for r in ("failure", "cancelled"):
                with self.subTest(job=job, result=r):
                    self.assertFalse(verdict({job: r}))

    def test_plan_author_and_ios_never_skip(self):
        for job in ("plan", "author", "ios"):
            with self.subTest(job=job):
                self.assertFalse(verdict({job: "skipped"}, ios="false"))

    def test_every_job_that_may_skip_is_in_this_test(self):
        self.assertEqual(set(JOB["needs"]), {"plan", "author", "ios", "compile", *FLAG})


if __name__ == "__main__":
    unittest.main()
