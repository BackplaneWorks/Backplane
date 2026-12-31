#!/usr/bin/env python3
"""Deterministic unit/regression tests for test/update/mac-dmg.py teardown and cleanup."""
import errno
import importlib.util
import json
import os
from pathlib import Path
import shutil
import signal
import subprocess
import sys
import tempfile
import threading
import time
import unittest
from unittest import mock


SCRIPT = Path(__file__).with_name("mac-dmg.py")


def load_mac_dmg():
    spec = importlib.util.spec_from_file_location("mac_dmg", SCRIPT)
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


class MacDmgCleanupTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.mod = load_mac_dmg()

    def test_remove_tree_retries_transient_enotempty_and_ebusy(self):
        with tempfile.TemporaryDirectory() as outer:
            target = Path(outer) / "tmp"
            nested = target / "fresh/.local/share/backplane"
            nested.mkdir(parents=True)
            (nested / "pin").write_text("1\n", encoding="utf-8")

            attempts = 0
            now = [0.0]

            def flaky_rmtree(p):
                nonlocal attempts
                attempts += 1
                if attempts == 1:
                    raise OSError(errno.ENOTEMPTY, "Directory not empty", str(nested))
                if attempts == 2:
                    raise OSError(errno.EBUSY, "Resource busy", str(nested))
                if attempts == 3:
                    raise FileNotFoundError(errno.ENOENT, "No such file or directory", str(nested / "pin"))
                shutil.rmtree(p)

            def fake_sleep(dt):
                now[0] += dt

            self.mod.remove_tree(target, timeout=5.0, interval=0.1,
                                 rmtree=flaky_rmtree, sleep=fake_sleep, monotonic=lambda: now[0])
            self.assertEqual(attempts, 4)
            self.assertFalse(target.exists())

    def test_remove_tree_raises_with_remaining_entries_on_timeout(self):
        with tempfile.TemporaryDirectory() as outer:
            target = Path(outer) / "tmp"
            nested = target / "fresh/.local/share/backplane"
            nested.mkdir(parents=True)
            (nested / "lingering.lock").write_text("held\n", encoding="utf-8")

            now = [0.0]

            def always_enotempty(_p):
                raise OSError(errno.ENOTEMPTY, "Directory not empty", str(nested))

            def fake_sleep(dt):
                now[0] += dt

            with self.assertRaises(OSError) as ctx:
                self.mod.remove_tree(target, timeout=0.3, interval=0.1,
                                     rmtree=always_enotempty, sleep=fake_sleep, monotonic=lambda: now[0])
            self.assertEqual(ctx.exception.errno, errno.ENOTEMPTY)
            self.assertIn("lingering.lock", str(ctx.exception))
            self.assertIn("retrying cleanup", str(ctx.exception))

    def test_remove_tree_does_not_swallow_non_transient_errors(self):
        with tempfile.TemporaryDirectory() as outer:
            target = Path(outer) / "tmp"
            target.mkdir()
            attempts = 0

            def perm_error(_p):
                nonlocal attempts
                attempts += 1
                raise OSError(errno.EPERM, "Operation not permitted", str(target))

            with self.assertRaises(OSError) as ctx:
                self.mod.remove_tree(target, timeout=2.0, interval=0.1, rmtree=perm_error, sleep=lambda _: None)
            self.assertEqual(ctx.exception.errno, errno.EPERM)
            self.assertEqual(attempts, 1)

    def test_read_guard_pids_and_wait_for_exiting_owned_writer_deterministic(self):
        with tempfile.TemporaryDirectory() as outer:
            root = Path(outer) / "fresh"
            prefix = root / ".local/share/backplane"
            hub = root / "hub"
            (hub / "guard").mkdir(parents=True)
            prefix.mkdir(parents=True)
            ready = prefix / "ready"
            stop = prefix / "stop"

            # Direct child with temp path in argv (models `backplane hub run --home <hub>`),
            # synchronized via sentinel files and deterministically reaped in a thread.
            writer = subprocess.Popen([
                sys.executable, "-c",
                (
                    "import pathlib, sys, time\n"
                    "prefix = pathlib.Path(sys.argv[1])\n"
                    "(prefix / 'ready').write_text('1', encoding='utf-8')\n"
                    "while not (prefix / 'stop').exists():\n"
                    "    f = prefix / 'pin.tmp'; f.write_text('x', encoding='utf-8'); f.unlink(missing_ok=True)\n"
                    "    time.sleep(0.01)\n"
                ),
                str(prefix),
            ])
            try:
                deadline = time.monotonic() + 5.0
                while not ready.exists() and time.monotonic() < deadline:
                    time.sleep(0.01)
                self.assertTrue(ready.exists(), "writer child did not signal ready")

                (hub / "guard/status.json").write_text(
                    json.dumps({"guardPid": writer.pid, "hubPid": 0, "stable": True}),
                    encoding="utf-8",
                )
                pids = self.mod.read_guard_pids(hub)
                self.assertEqual(pids, {writer.pid})
                markers = {str(root), str(root.resolve()), str(prefix)}
                self.assertTrue(self.mod.is_owned_process(writer.pid, markers))

                # Trigger exit asynchronously and reap the direct child so it never stays a zombie.
                def stop_and_reap():
                    time.sleep(0.08)
                    stop.write_text("1", encoding="utf-8")
                    writer.wait(timeout=5)

                reaper = threading.Thread(target=stop_and_reap, daemon=True)
                reaper.start()
                self.mod.wait_for_pids(pids, markers, timeout=5.0, interval=0.02)
                reaper.join(timeout=5.0)
                self.assertEqual(writer.poll(), 0)

                self.mod.remove_tree(root, timeout=5.0, interval=0.02)
                self.assertFalse(root.exists())
            finally:
                if writer.poll() is None:
                    writer.kill()
                    writer.wait(timeout=2)

    def test_wait_for_pids_verifies_identity_and_skips_recycled_pid(self):
        signals_sent = []
        now = [0.0]

        def unrelated_cmd(_pid):
            return "/usr/sbin/sshd -D"

        def fake_kill(pid, sig):
            signals_sent.append((pid, sig))

        self.mod.wait_for_pids(
            {999999},
            {"/var/folders/tmp/backplane-mac-dmg-abc/fresh"},
            timeout=0.2,
            term_timeout=0.2,
            interval=0.1,
            get_command=unrelated_cmd,
            kill_fn=fake_kill,
            sleep=lambda dt: now.__setitem__(0, now[0] + dt),
            monotonic=lambda: now[0],
        )
        self.assertEqual(signals_sent, [])

    def test_wait_for_pids_escalates_and_raises_if_owned_process_survives(self):
        signals_sent = []
        now = [0.0]
        marker = "/var/folders/tmp/backplane-mac-dmg-xyz/fresh"

        def owned_cmd(_pid):
            return f"{marker}/.local/share/backplane/backplane hub run --home {marker}/hub"

        def fake_kill(pid, sig):
            signals_sent.append((pid, sig))

        with self.assertRaises(RuntimeError) as ctx:
            self.mod.wait_for_pids(
                {999999},
                {marker},
                timeout=0.2,
                term_timeout=0.2,
                kill_timeout=0.2,
                interval=0.1,
                get_command=owned_cmd,
                kill_fn=fake_kill,
                sleep=lambda dt: now.__setitem__(0, now[0] + dt),
                monotonic=lambda: now[0],
            )
        self.assertEqual(signals_sent, [(999999, signal.SIGTERM), (999999, signal.SIGKILL)])
        self.assertIn("999999", str(ctx.exception))

    def test_detach_volume_retries_called_process_error_and_timeout(self):
        calls = []

        def flaky_runner(*args, **kwargs):
            calls.append((args, kwargs.get("timeout")))
            if len(calls) == 1:
                raise subprocess.TimeoutExpired(args, 30)
            if len(calls) == 2:
                raise subprocess.CalledProcessError(16, args)

        self.mod.detach_volume(Path("/tmp/mount"), attempts=3, interval=0.01, detach_timeout=30,
                               runner=flaky_runner, sleep=lambda _: None)
        self.assertEqual(calls, [
            (("hdiutil", "detach", Path("/tmp/mount")), 30),
            (("hdiutil", "detach", Path("/tmp/mount")), 30),
            (("hdiutil", "detach", "-force", Path("/tmp/mount")), 30),
        ])

    def test_main_handles_partial_attach_timeout_without_removing_mounted_tree(self):
        with tempfile.TemporaryDirectory() as outer:
            fake_temp = Path(outer) / "dmg-temp"
            fake_temp.mkdir()
            remove_calls = []
            detach_calls = []

            def timeout_attach(*args, **kwargs):
                raise subprocess.TimeoutExpired(args, 120)

            with mock.patch.object(self.mod, "verify"), \
                 mock.patch.object(self.mod.tempfile, "mkdtemp", return_value=str(fake_temp)), \
                 mock.patch.object(self.mod, "run", side_effect=timeout_attach), \
                 mock.patch.object(self.mod, "is_mounted", return_value=True), \
                 mock.patch.object(self.mod, "detach_volume", side_effect=lambda v: detach_calls.append(v)), \
                 mock.patch.object(self.mod, "remove_tree", side_effect=lambda p: remove_calls.append(p)):
                with self.assertRaises(subprocess.TimeoutExpired):
                    self.mod.main("fake.dmg", "v0.17.6")
            self.assertEqual(len(detach_calls), 1)
            # Volume stayed mounted even after detach_volume returned, so remove_tree MUST be skipped.
            self.assertEqual(remove_calls, [])

    def test_smoke_client_teardown_error_does_not_mask_primary_failure(self):
        with tempfile.TemporaryDirectory() as outer:
            root = Path(outer) / "fresh"
            app = Path(outer) / "Backplane.app"
            (app / "Contents/Resources/build").mkdir(parents=True)
            (app / "Contents/Resources/build/COMMIT").write_text("abc1234\n", encoding="utf-8")
            (app / "Contents/MacOS").mkdir(parents=True)

            class DeadClient:
                def poll(self):
                    return 1

            with mock.patch.object(self.mod.subprocess, "Popen", return_value=DeadClient()), \
                 mock.patch.object(self.mod, "stop_popen", side_effect=RuntimeError("client stop boom")):
                with self.assertRaisesRegex(RuntimeError, "client exited early"):
                    self.mod.smoke(root, app, "v0.17.6")

    def test_main_skips_rmtree_when_detach_fails_and_preserves_primary_error(self):
        with tempfile.TemporaryDirectory() as outer:
            fake_temp = Path(outer) / "dmg-temp"
            fake_temp.mkdir()
            remove_calls = []

            def fake_run(*args, **kwargs):
                if args and args[0] == "hdiutil" and args[1] == "attach":
                    mount = Path(args[5])
                    os.symlink("/Applications", mount / "Applications")
                    for f in (".DS_Store", ".background.tiff", ".VolumeIcon.icns"):
                        (mount / f).write_bytes(b"x")
                    (mount / "Backplane.app").mkdir()
                    return None
                return None

            with mock.patch.object(self.mod, "verify"), \
                 mock.patch.object(self.mod.tempfile, "mkdtemp", return_value=str(fake_temp)), \
                 mock.patch.object(self.mod, "run", side_effect=fake_run), \
                 mock.patch.object(self.mod, "check_selection"), \
                 mock.patch.object(self.mod, "smoke", side_effect=RuntimeError("primary smoke boom")), \
                 mock.patch.object(self.mod, "detach_volume", side_effect=subprocess.CalledProcessError(16, ["hdiutil"])), \
                 mock.patch.object(self.mod, "remove_tree", side_effect=lambda p: remove_calls.append(p)):
                with self.assertRaisesRegex(RuntimeError, "primary smoke boom"):
                    self.mod.main("fake.dmg", "v0.17.6")
            self.assertEqual(remove_calls, [])

    def test_smoke_teardown_still_waits_for_pids_when_hub_stop_fails(self):
        with tempfile.TemporaryDirectory() as outer:
            root = Path(outer) / "fresh"
            app = Path(outer) / "Backplane.app"
            (app / "Contents/Resources/build").mkdir(parents=True)
            (app / "Contents/Resources/build/COMMIT").write_text("abc1234\n", encoding="utf-8")
            (app / "Contents/MacOS").mkdir(parents=True)

            class DeadClient:
                def poll(self):
                    return 1

                def terminate(self):
                    pass

                def wait(self, timeout=None):
                    return 1

            waited = []

            def fake_popen(*args, **kwargs):
                # Simulate guard already started before client failed early.
                prefix = root / ".local/share/backplane"
                prefix.mkdir(parents=True, exist_ok=True)
                (prefix / "backplane").write_text("#!/bin/sh\n", encoding="utf-8")
                (root / "hub/guard").mkdir(parents=True, exist_ok=True)
                (root / "hub/guard/status.json").write_text(
                    json.dumps({"guardPid": 424242, "hubPid": 424243}),
                    encoding="utf-8",
                )
                return DeadClient()

            def failing_stop(*args, **kwargs):
                raise subprocess.CalledProcessError(1, args)

            with mock.patch.object(self.mod.subprocess, "Popen", side_effect=fake_popen), \
                 mock.patch.object(self.mod, "run", side_effect=failing_stop), \
                 mock.patch.object(self.mod, "wait_for_pids", side_effect=lambda pids, markers: waited.append(set(pids))):
                with self.assertRaisesRegex(RuntimeError, "client exited early"):
                    self.mod.smoke(root, app, "v0.17.6")
            self.assertEqual(waited, [{424242, 424243}])


if __name__ == "__main__":
    unittest.main()
