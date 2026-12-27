"""Studio material selection and cache inputs. Needs the renderer Python packages, no KiCad."""

import ctypes
import json
import os
import stat
import sys
import tempfile
import types
import unittest
from pathlib import Path
from unittest import mock

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "deploy/sexcrandr"))

from kicad_mcp import sexpr
from kicad_mcp.sexcrandr import prepare, textures


class FabStyleTest(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.pcb = Path(tmp.name) / "example.rev2.kicad_pcb"
        self.pcb.write_text(
            '(kicad_pcb (setup (stackup (layer "F.Mask" (color "Blue")) (copper_finish "OSP"))))'
        )
        self.fab = self.pcb.with_suffix(".fab.json")

    def spec(self, **fields):
        data = dict(kind="pcb", source=self.pcb.name, options={"color": "black", "finish": "enig"})
        self.fab.write_text(json.dumps({**data, **fields}))

    def style(self, **overrides):
        return textures.detect_board_style(
            sexpr.parse(self.pcb.read_text()), fab=prepare.fab_style(self.pcb), overrides=overrides
        )

    def test_each_field_has_its_own_precedence(self):
        self.assertEqual(self.style(), dict(soldermask="blue", finish="osp", silkscreen="white"))
        self.spec()
        self.assertEqual(self.style(), dict(soldermask="black", finish="enig", silkscreen="white"))
        self.assertEqual(self.style(soldermask="white"), dict(soldermask="white", finish="enig", silkscreen="black"))
        self.assertEqual(self.style(finish="hasl"), dict(soldermask="black", finish="hasl", silkscreen="white"))
        self.spec(options={"color": "yellow", "finish": []})
        self.assertEqual(self.style(), dict(soldermask="yellow", finish="osp", silkscreen="black"))
        self.spec(options={"color": "unknown", "finish": "hasl_lead_free"})
        self.assertEqual(self.style(), dict(soldermask="blue", finish="hasl", silkscreen="white"))
        # Explicit silkscreen in stackup is preserved unless explicitly overridden.
        self.pcb.write_text(
            '(kicad_pcb (setup (stackup (layer "F.Mask" (color "Blue")) (layer "F.SilkS" (color "Yellow")) (copper_finish "OSP"))))'
        )
        self.spec(options={"color": "white"})
        self.assertEqual(self.style(), dict(soldermask="white", finish="osp", silkscreen="yellow"))
        self.assertEqual(self.style(silkscreen="black"), dict(soldermask="white", finish="osp", silkscreen="black"))
        # Flex uses coverlay (yellow|black|white) directly; color does not suppress it.
        self.pcb.write_text(
            '(kicad_pcb (setup (stackup (layer "F.Mask" (color "Blue")) (copper_finish "OSP"))))'
        )
        self.spec(kind="flex", options={"color": "invalid", "coverlay": "black"})
        self.assertEqual(self.style(), dict(soldermask="black", finish="osp", silkscreen="white"))
        self.spec(kind="flex", options={"color": "red", "coverlay": "yellow"})
        self.assertEqual(self.style(), dict(soldermask="yellow", finish="osp", silkscreen="black"))
        self.spec(kind="flex", options={"coverlay": "green"})
        self.assertEqual(self.style(), dict(soldermask="blue", finish="osp", silkscreen="white"))
        self.pcb.write_text("(kicad_pcb)")
        self.fab.unlink()
        self.assertEqual(self.style(), dict(soldermask="green", finish="enig", silkscreen="white"))

    def test_only_the_matching_board_spec_is_used(self):
        for source in ("other.kicad_pcb", "../" + self.pcb.name, str(self.pcb), None):
            self.spec(source=source)
            self.assertEqual(prepare.fab_style(self.pcb), {})
        self.spec(kind="3dp")
        self.assertEqual(prepare.fab_style(self.pcb), {})
        for invalid in ("{", "null", "[]"):
            self.fab.write_text(invalid)
            self.assertEqual(prepare.fab_style(self.pcb), {})
        self.spec(source="./" + self.pcb.name)
        self.assertEqual(prepare.fab_style(self.pcb)["soldermask"], "black")
        # 1 MiB size boundary: exact limit accepted, limit + 1 rejected.
        payload = json.dumps(dict(kind="pcb", source=self.pcb.name, options={"color": "black"})).encode()
        self.fab.write_bytes(payload + b" " * (1024 * 1024 - len(payload)))
        self.assertEqual(prepare.fab_style(self.pcb), {"soldermask": "black"})
        self.fab.write_bytes(payload + b" " * (1024 * 1024 + 1 - len(payload)))
        self.assertEqual(prepare.fab_style(self.pcb), {})
        other = self.fab.rename(self.fab.with_name("other.fab.json"))
        self.assertEqual(prepare.fab_style(self.pcb), {})
        self.fab.mkdir()
        self.assertEqual(prepare.fab_style(self.pcb), {})
        self.fab.rmdir()
        if os.name != "nt":
            self.fab.symlink_to(other)
            self.assertEqual(prepare.fab_style(self.pcb), {})
            self.fab.unlink()
            os.mkfifo(self.fab)
            self.assertEqual(prepare.fab_style(self.pcb), {})

    def test_cache_tracks_creation_changes_and_removal(self):
        def digest():
            return prepare._compute_digest(self.pcb, {}, 4096, False)

        self.assertIn(self.fab, prepare.source_fingerprint(self.pcb)[1])
        initial = digest()
        self.spec()
        black = digest()
        self.assertNotEqual(initial, black)
        self.spec(qty=10)
        self.assertEqual(digest(), black)
        self.spec(options={"color": "black", "finish": "osp"})
        self.assertNotEqual(digest(), black)
        self.spec(options={"color": "red", "finish": "enig"})
        self.assertNotEqual(digest(), black)
        self.fab.unlink()
        self.assertEqual(digest(), initial)

    def test_file_stamp_tracks_identity_and_ignores_non_regular_sidecars(self):
        self.assertIsNone(prepare.file_stamp(self.fab, regular_only=True))
        self.spec(options={"color": "black"})
        first = prepare.file_stamp(self.fab, regular_only=True)
        self.assertIsNotNone(first)
        self.assertEqual(len(first), 5)
        # Same-size atomic replacement with preserved mtime must change identity.
        staged = self.fab.with_name("fab.staged")
        staged.write_text(json.dumps(dict(kind="pcb", source=self.pcb.name, options={"color": "white"})))
        self.assertEqual(staged.stat().st_size, self.fab.stat().st_size)
        mtime = self.fab.stat().st_mtime_ns
        os.utime(staged, ns=(mtime, mtime))
        staged.replace(self.fab)
        second = prepare.file_stamp(self.fab, regular_only=True)
        self.assertIsNotNone(second)
        self.assertEqual(second[:2], first[:2])
        self.assertNotEqual(second, first)
        other = self.fab.rename(self.fab.with_name("other.fab.json"))
        self.fab.mkdir()
        self.assertIsNone(prepare.file_stamp(self.fab, regular_only=True))
        self.fab.rmdir()
        if os.name != "nt":
            self.fab.symlink_to(other)
            self.assertIsNone(prepare.file_stamp(self.fab, regular_only=True))
            self.fab.unlink()
            os.mkfifo(self.fab)
            self.assertIsNone(prepare.file_stamp(self.fab, regular_only=True))

    def test_windows_file_stamp_fallback_uses_mtime_and_rejects_reparse_points(self):
        class _FileTime(ctypes.Structure):
            _fields_ = [("dwLowDateTime", ctypes.c_uint32), ("dwHighDateTime", ctypes.c_uint32)]

        class _Info(ctypes.Structure):
            _fields_ = [
                ("dwFileAttributes", ctypes.c_uint32),
                ("ftCreationTime", _FileTime),
                ("ftLastAccessTime", _FileTime),
                ("ftLastWriteTime", _FileTime),
                ("dwVolumeSerialNumber", ctypes.c_uint32),
                ("nFileSizeHigh", ctypes.c_uint32),
                ("nFileSizeLow", ctypes.c_uint32),
                ("nNumberOfLinks", ctypes.c_uint32),
                ("nFileIndexHigh", ctypes.c_uint32),
                ("nFileIndexLow", ctypes.c_uint32),
            ]

        class _Basic(ctypes.Structure):
            _fields_ = [
                ("CreationTime", ctypes.c_int64),
                ("LastAccessTime", ctypes.c_int64),
                ("LastWriteTime", ctypes.c_int64),
                ("ChangeTime", ctypes.c_int64),
                ("FileAttributes", ctypes.c_uint32),
            ]

        # Distinct mtime_ns and ctime_ns to verify fallback uses mtime_ns (matching bp-plat windows.rs).
        fake_stat = types.SimpleNamespace(
            st_mode=stat.S_IFREG | 0o644,
            st_size=42,
            st_mtime_ns=1_700_000_123_456_789_000,
            st_ctime_ns=1_600_000_000_000_000_000,
            st_birthtime_ns=1_600_000_000_000_000_000,
            st_file_attributes=0,
        )

        def run_case(*, file_type=1, attrs=0, index=(0x12, 0x34), change_ok=0, change_time=0):
            closed = []

            class _FakeK32:
                def CreateFileW(self, *_args):
                    return 77

                def GetFileType(self, _h):
                    return file_type

                def GetFileInformationByHandle(self, _h, ptr):
                    obj = ctypes.cast(ptr, ctypes.POINTER(_Info)).contents
                    obj.dwFileAttributes = attrs
                    obj.nFileIndexHigh, obj.nFileIndexLow = index
                    return 1

                def GetFileInformationByHandleEx(self, _h, _cls, ptr, _size):
                    if not change_ok:
                        return 0
                    obj = ctypes.cast(ptr, ctypes.POINTER(_Basic)).contents
                    obj.ChangeTime = change_time
                    return 1

                def CloseHandle(self, h):
                    closed.append(h)
                    return 1

            with (
                mock.patch.object(prepare.os, "name", "nt"),
                mock.patch.object(prepare, "_win32_file_api", return_value=(_FakeK32(), _Info, _Basic, -1)),
                mock.patch.object(Path, "lstat", return_value=fake_stat),
            ):
                res = prepare.file_stamp(self.fab, regular_only=True)
            self.assertEqual(closed, [77])
            return res

        # GetFileInformationByHandleEx fails -> ctime falls back to mtime_ns, NOT ctime_ns.
        expected_id = (0x12 << 32) | 0x34
        self.assertEqual(
            run_case(change_ok=0),
            [42, 1_700_000_123_456_789_000, expected_id, 1_700_000_123, 456_789_000],
        )
        # ChangeTime == 0 -> same mtime_ns fallback.
        self.assertEqual(
            run_case(change_ok=1, change_time=0),
            [42, 1_700_000_123_456_789_000, expected_id, 1_700_000_123, 456_789_000],
        )
        # Non-zero ChangeTime -> converted from 100-ns FILETIME ticks.
        ft = 116_444_736_000_000_000 + 1_700_000_555 * 10_000_000 + 1_234_567
        self.assertEqual(
            run_case(change_ok=1, change_time=ft),
            [42, 1_700_000_123_456_789_000, expected_id, 1_700_000_555, 123_456_700],
        )
        # Reparse point or non-disk handle rejected cleanly with handle closed.
        self.assertIsNone(run_case(attrs=0x400))
        self.assertIsNone(run_case(file_type=3))


if __name__ == "__main__":
    unittest.main()
