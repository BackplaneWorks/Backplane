"""Guard tests ensuring SexyRendr (backplane-sexcrandr) is built, staged, signed, and verified on every desktop release target."""
import hashlib
import importlib.util
import io
import os
from pathlib import Path
import re
import struct
import subprocess
import tarfile
import tempfile
import unittest
from unittest import mock
import zipfile

ROOT = Path(__file__).resolve().parents[2]
RELEASE_YML = (ROOT / ".github/workflows/release.yml").read_text(encoding="utf-8")
BUILD_SCRIPT = (ROOT / "scripts/build-sexcrandr.sh").read_text(encoding="utf-8")
MAC_SIGN_SCRIPT = (ROOT / "scripts/mac-sign-payload.sh").read_text(encoding="utf-8")
MAC_DMG_SCRIPT = (ROOT / "scripts/mac-dmg.sh").read_text(encoding="utf-8")
LICENSES_SCRIPT = (ROOT / "scripts/licenses.sh").read_text(encoding="utf-8")
VERIFY_SCRIPT = (ROOT / "scripts/backplane-verify-release-assets.py").read_text(encoding="utf-8")
CMAKE_LISTS = (ROOT / "native/sexcrandr_wgpu/CMakeLists.txt").read_text(encoding="utf-8")

spec = importlib.util.spec_from_file_location(
    "backplane_verify_release_assets",
    ROOT / "scripts/backplane-verify-release-assets.py",
)
verifier = importlib.util.module_from_spec(spec)
spec.loader.exec_module(verifier)


def release_step(name: str) -> str:
    marker = f"      - name: {name}\n"
    if marker not in RELEASE_YML:
        raise AssertionError(f"release.yml missing step: {name}")
    return RELEASE_YML.split(marker, 1)[1].split("\n      - ", 1)[0]


spec = importlib.util.spec_from_file_location("trim_oidn", ROOT / "scripts/trim-oidn-weights.py")
oidn = importlib.util.module_from_spec(spec)
spec.loader.exec_module(oidn)


class OidnWeightsTest(unittest.TestCase):
    def test_filter_contract(self):
        src = ROOT / "native/sexcrandr_wgpu/src"
        context = (src / "WgpuContext.cpp").read_text(encoding="utf-8")
        self.assertEqual(oidn.KEEP, {"rt_hdr_calb_cnrm", "rt_hdr_calb_cnrm_small", "rt_hdr_calb_cnrm_large"})
        self.assertEqual(len(oidn.WEIGHTS), 23)
        self.assertEqual(re.findall(r'\.newFilter\((.*?)\)', context), ['"RT"'])
        self.assertEqual(re.findall(r'cache\.filter\.set\((.*?)\)', context),
                         ['"hdr", true', '"cleanAux", true'])  # default quality
        self.assertEqual(re.findall(r'cache\.filter\.setImage\("([^"]+)"', context),
                         ["color", "albedo", "normal", "output"])
        calls = [call for file in src.glob("*.cpp") for call in
                 re.findall(r'WgpuContext::denoiseOidn\(([^)]*)\)', file.read_text(encoding="utf-8"))
                 if not call.startswith("std::vector")]
        self.assertEqual(calls, ["beautyRgb, &albRgb, &nrmRgb, mWidth, mHeight"])

    def test_trim(self):
        # Tiny TZA fixtures with a payload byte and an empty tensor table.
        manifest = {}
        original = bytearray(b"\x7fELF".ljust(0x49C40, b"\0"))
        expected = original.copy()
        for i, name in enumerate(oidn.WEIGHTS):
            blob = oidn.MAGIC + struct.pack("<QBI", 13, i, 0)
            manifest[name] = (len(blob), hashlib.sha256(blob).hexdigest())
            original += blob.ljust(64, b"_")
            expected += (blob if name in oidn.KEEP else bytes(len(blob))).ljust(64, b"_")

        with tempfile.TemporaryDirectory() as tmp, mock.patch.object(oidn, "WEIGHTS", manifest):
            core = Path(tmp) / "core"
            core.write_bytes(original)
            oidn.main(core)
            self.assertEqual(core.read_bytes(), expected)
            with mock.patch.object(Path, "write_bytes", side_effect=AssertionError):
                oidn.main(core)
            corrupted = original.copy()
            corrupted[-64 + 12] ^= 1
            partial = expected.copy()
            partial[-64] = 1
            for bad in (b"wrong file", original[:-64], original + oidn.MAGIC, corrupted, partial):
                core.write_bytes(bad)
                with self.assertRaises(ValueError):
                    oidn.main(core)
                self.assertEqual(core.read_bytes(), bad)

    def test_windows_certificate(self):
        dll = bytearray(512)
        struct.pack_into("<I", dll, 60, 128)
        dll[128:132] = b"PE\0\0"
        opt = 128 + 24
        struct.pack_into("<H", dll, opt, 0x20b)
        struct.pack_into("<I", dll, opt + 64, 123)
        struct.pack_into("<II", dll, opt + 144, 496, 16)
        struct.pack_into("<IHH", dll, 496, 16, 0x200, 2)
        with self.assertRaises(ValueError):
            oidn.strip_certificate(dll + b"overlay", 480, False)
        oidn.strip_certificate(dll, 480, False)
        self.assertEqual(len(dll), 496)
        self.assertEqual(dll[opt+64:opt+68], bytes(4))
        self.assertEqual(dll[opt+144:opt+152], bytes(8))


class ReleaseSexcrandrPackagingTest(unittest.TestCase):
    def test_release_builds_sexcrandr_for_all_desktop_targets(self):
        syslibs = release_step("system libraries")
        for pkg in ("libegl-dev", "wayland-protocols", "libwayland-dev"):
            self.assertIn(pkg, syslibs, f"Linux system libraries missing {pkg} for SDL2 Wayland")

        step = release_step("SexyRendr")
        # Must not exclude Windows, Linux, or macOS via an `if:` filter.
        header = step.split("run:", 1)[0]
        self.assertNotIn("\n        if:", header)
        self.assertIn("scripts/build-sexcrandr.sh", step)
        self.assertIn("dist/sexcrandr/backplane-sexcrandr", step)
        self.assertIn("SEXCRANDR_STATIC_SDL2: ${{ runner.os != 'Windows' && '1' || '0' }}", step)
        self.assertIn("SEXCRANDR_PORTABLE", step)
        self.assertIn("SEXCRANDR_BUILD_DIR", step)
        self.assertIn('rm -rf "$SEXCRANDR_BUILD_DIR"', step)
        self.assertIn("Usage:", step)

    def test_windows_package_stages_verifies_and_signs_sexcrandr(self):
        pkg = release_step("package (Windows)")
        for token in (
            "dist/sexcrandr/backplane-sexcrandr.exe",
            "dist/sexcrandr/*.dll",
            "dist/sexcrandr/sexcrandr-assets",
            "dist/sexcrandr/sexcrandr-py",
            "licenses/sexcrandr/NOTICE.md",
            "Usage:",
        ) + tuple(f for f in verifier.SEXCRANDR_REQUIRED["windows-x64"] if not f.startswith("licenses/sexcrandr/")):
            self.assertIn(token, pkg, f"Windows package step missing {token}")

        sign = release_step("sign Windows binaries (Azure Trusted Signing)")
        self.assertIn(r"\pkg\backplane-sexcrandr.exe", sign)

        verify_sig = release_step("verify Windows Authenticode signatures")
        self.assertIn(r"pkg\backplane-sexcrandr.exe", verify_sig)

    def test_unix_package_stages_verifies_and_signs_sexcrandr(self):
        pkg = release_step("package")
        for token in (
            "dist/sexcrandr/backplane-sexcrandr",
            "dist/sexcrandr/sexcrandr-assets",
            "dist/sexcrandr/sexcrandr-lib",
            "dist/sexcrandr/sexcrandr-py",
            'find "$d/sexcrandr-lib" \\( -type l -o \\( -type f -links +1 \\) \\)',
            "licenses/sexcrandr/NOTICE.md",
            "Usage:",
        ):
            self.assertIn(token, pkg, f"Unix package step missing {token}")

        for target in ("linux-x64", "linux-arm64", "darwin-arm64"):
            for req in verifier.SEXCRANDR_REQUIRED[target]:
                if req.startswith("licenses/sexcrandr/") and req != "licenses/sexcrandr/NOTICE.md":
                    continue
                self.assertIn(req, pkg, f"Unix package step missing {req} for {target}")

        # macOS signing, verification, notarization, and DMG helper must cover SexyRendr.
        self.assertIn("backplane-sexcrandr", MAC_SIGN_SCRIPT)
        self.assertIn("sexcrandr-lib", MAC_SIGN_SCRIPT)
        self.assertIn("backplane-sexcrandr", MAC_DMG_SCRIPT)
        self.assertIn('"$d/sexcrandr-lib"', pkg)

    def test_build_script_and_cmake_pin_all_targets_and_prevent_symlinks(self):
        # All pinned SDKs and SDL2 packages must be present with 64-hex SHA-256 digests.
        for var in ("SDL2_VC_SHA", "SDL2_SRC_SHA"):
            m = re.search(rf'^{var}="([0-9a-f]{{64}})"$', BUILD_SCRIPT, re.M)
            self.assertIsNotNone(m, f"build-sexcrandr.sh missing 64-hex {var}")

        wgpu_shas = re.findall(r'^\s*WGPU_SHA="([0-9a-f]{64})"$', BUILD_SCRIPT, re.M)
        self.assertEqual(len(wgpu_shas), 4, "expected 4 pinned WGPU_SHA entries (win64, lin64, linarm64, macos)")
        oidn_shas = re.findall(r'^\s*OIDN_SHA="([0-9a-f]{64})"$', BUILD_SCRIPT, re.M)
        self.assertEqual(len(oidn_shas), 3, "expected 3 pinned OIDN_SHA entries (win64, lin64, macos)")

        for label in (
            "wgpu-windows-x86_64-msvc-release.zip",
            "wgpu-linux-x86_64-release.zip",
            "wgpu-linux-aarch64-release.zip",
            "wgpu-macos-aarch64-release.zip",
            "oidn-2.5.1.x64.windows.zip",
            "oidn-2.5.1.x86_64.linux.tar.gz",
            "oidn-2.5.1.arm64.macos.tar.gz",
            "SDL2-devel-${SDL2_VER}-VC.zip",
            "SDL2-${SDL2_VER}.tar.gz",
        ):
            self.assertIn(label, BUILD_SCRIPT, f"build-sexcrandr.sh missing {label}")

        # Windows must not blindly pass -G Ninja or -DSEXCRANDR_STATIC_SDL2=ON.
        self.assertIn('[ -z "$EXE" ] && command -v ninja', BUILD_SCRIPT)
        self.assertIn('[ -n "$EXE" ] || [ "${SEXCRANDR_STATIC_SDL2:-0}" != "1" ] || STATIC_SDL2_FLAGS=-DSEXCRANDR_STATIC_SDL2=ON', BUILD_SCRIPT)
        # Materialize libraries without symlinks (updater refuses symlinks).
        self.assertIn('find "$LIB_OUT" -type l', BUILD_SCRIPT)
        # Strict static SDL2 and portable path handling in CMake.
        self.assertIn("SEXCRANDR_STATIC_SDL2=ON requires SDL2::SDL2-static", CMAKE_LISTS)
        self.assertIn("SEXCRANDR_PORTABLE", CMAKE_LISTS)

        # Third-party notice files must exist and be staged by scripts/licenses.sh.
        self.assertIn("put sexcrandr", LICENSES_SCRIPT)
        for name in (
            "NOTICE.md",
            "SDL2-LICENSE.txt",
            "nlohmann-json-LICENSE.txt",
            "cgltf-LICENSE.txt",
            "stb-LICENSE.txt",
            "oidn-third-party-programs.txt",
            "oidn-third-party-programs-oneTBB.txt",
            "oidn-third-party-programs-DPCPP.txt",
        ):
            p = ROOT / "deploy/licenses/sexcrandr" / name
            self.assertTrue(p.is_file() and p.stat().st_size > 0, f"missing license file {p}")
        notice = (ROOT / "deploy/licenses/sexcrandr/NOTICE.md").read_text(encoding="utf-8")
        self.assertIn("SIL OFL-1.1", notice)
        self.assertNotIn("Roboto and Roboto Mono fonts (`sexcrandr-assets/fonts/`) | vendored | Apache-2.0", notice)

    def test_verify_release_assets_enforces_sexcrandr_and_rejects_malformed_archives(self):
        self.assertEqual(set(verifier.SEXCRANDR_REQUIRED), set(verifier.PLATFORMS))
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            for target, required in verifier.SEXCRANDR_REQUIRED.items():
                is_win = target == "windows-x64"
                arc = root / f"ok-{target}.{'zip' if is_win else 'tar.gz'}"
                self._write_archive(arc, is_win, required)
                verifier.verify_sexcrandr(arc, target)

                # Omitting any single required entry must fail verification.
                for drop in required:
                    with self.subTest(target=target, drop=drop):
                        bad = root / f"bad-{target}.{'zip' if is_win else 'tar.gz'}"
                        self._write_archive(bad, is_win, [f for f in required if f != drop])
                        with self.assertRaises(ValueError) as ctx:
                            verifier.verify_sexcrandr(bad, target)
                        self.assertIn(drop, str(ctx.exception))
                        self.assertIn(target, str(ctx.exception))

            # Reject symlinks (valid or dangling) and hardlinks in Unix tarballs.
            for link_kind, link_type in (("symlink", tarfile.SYMTYPE), ("hardlink", tarfile.LNKTYPE)):
                bad_tar = root / f"bad-{link_kind}.tar.gz"
                with tarfile.open(bad_tar, "w:gz") as tf:
                    for name in verifier.SEXCRANDR_REQUIRED["linux-x64"]:
                        info = tarfile.TarInfo("./" + name)
                        if name == "sexcrandr-lib/libOpenImageDenoise.so.2":
                            info.type = link_type
                            info.linkname = "libOpenImageDenoise.so.2.5.1"
                            tf.addfile(info)
                        else:
                            data = b"fixture"
                            info.size = len(data)
                            tf.addfile(info, io.BytesIO(data))
                with self.assertRaises(ValueError) as ctx:
                    verifier.verify_sexcrandr(bad_tar, "linux-x64")
                self.assertIn("symlink or hardlink", str(ctx.exception))

            # Reject duplicate empty executable or zero-byte entry in Windows ZIP.
            dup_zip = root / "dup-win.zip"
            with zipfile.ZipFile(dup_zip, "w") as zf:
                for name in verifier.SEXCRANDR_REQUIRED["windows-x64"]:
                    zf.writestr(name, b"fixture")
                zf.writestr("backplane-sexcrandr.exe", b"")
            with self.assertRaises(ValueError) as ctx:
                verifier.verify_sexcrandr(dup_zip, "windows-x64")
            self.assertIn("duplicate archive entry", str(ctx.exception))

            empty_zip = root / "empty-win.zip"
            with zipfile.ZipFile(empty_zip, "w") as zf:
                for name in verifier.SEXCRANDR_REQUIRED["windows-x64"]:
                    zf.writestr(name, b"" if name == "SDL2.dll" else b"fixture")
            with self.assertRaises(ValueError) as ctx:
                verifier.verify_sexcrandr(empty_zip, "windows-x64")
            self.assertIn("empty SexyRendr entry", str(ctx.exception))

            # Reject symlinks inside Windows ZIP archives.
            sym_zip = root / "sym-win.zip"
            with zipfile.ZipFile(sym_zip, "w") as zf:
                for name in verifier.SEXCRANDR_REQUIRED["windows-x64"]:
                    if name == "SDL2.dll":
                        zi = zipfile.ZipInfo(name)
                        zi.create_system = 3
                        zi.external_attr = (0o120777 << 16)
                        zf.writestr(zi, b"other.dll")
                    else:
                        zf.writestr(name, b"fixture")
            with self.assertRaises(ValueError) as ctx:
                verifier.verify_sexcrandr(sym_zip, "windows-x64")
            self.assertIn("contains symlink", str(ctx.exception))

    def test_actual_build_script_manifest_loop_handles_crlf(self):
        # Extract the real manifest-parsing block from scripts/build-sexcrandr.sh and run it
        # over a CRLF copy of native/sexcrandr/assets_src/hdris/manifest.txt.
        m = re.search(
            r'(while read -r fname res sha; do\n.*?done < "\$MANIFEST")',
            BUILD_SCRIPT,
            re.S,
        )
        self.assertIsNotNone(m, "could not locate manifest parsing loop in build-sexcrandr.sh")
        loop = m.group(1)
        real_manifest = (ROOT / "native/sexcrandr/assets_src/hdris/manifest.txt").read_text(encoding="utf-8")
        expected = []
        for line in real_manifest.splitlines():
            line = line.strip()
            if not line or line.startswith("#"):
                continue
            fname, res, sha = line.split()
            expected.append(f"{fname}|{sha}")
        self.assertEqual(len(expected), 13)

        with tempfile.TemporaryDirectory() as tmp:
            crlf_manifest = Path(tmp) / "manifest.txt"
            crlf_manifest.write_bytes(real_manifest.replace("\n", "\r\n").encode("utf-8"))
            harness = (
                f'MANIFEST="{crlf_manifest}"\n'
                'HDRIS="/tmp/unused"\n'
                'fetch_pinned() { printf "%s|%s\\n" "$(basename "$2")" "$3"; }\n'
                + loop
            )
            res = subprocess.run(["sh", "-eu", "-c", harness], capture_output=True, text=True, check=True)
            self.assertEqual(res.stdout.splitlines(), expected)

    def test_no_internal_host_leaks_in_modified_packaging_files(self):
        forbidden = re.compile(
            r"(\.ts\.net\b|/home/[A-Za-z0-9_.-]+/|/Users/[A-Za-z0-9_.-]+/|[A-Za-z]:\\Users\\[A-Za-z0-9_.-]+\\)",
            re.IGNORECASE,
        )
        for rel in (
            ".github/workflows/release.yml",
            "scripts/build-sexcrandr.sh",
            "scripts/backplane-verify-release-assets.py",
            "scripts/check-linux-archive.sh",
            "scripts/mac-sign-payload.sh",
            "scripts/mac-dmg.sh",
            "scripts/licenses.sh",
            "deploy/licenses/sexcrandr/NOTICE.md",
            "native/sexcrandr_wgpu/CMakeLists.txt",
        ):
            text = (ROOT / rel).read_text(encoding="utf-8")
            self.assertIsNone(forbidden.search(text), f"{rel} contains forbidden local host or home-path reference")

    @staticmethod
    def _write_archive(path: Path, is_zip: bool, entries):
        if is_zip:
            with zipfile.ZipFile(path, "w") as zf:
                for name in entries:
                    zf.writestr(name, b"fixture")
        else:
            with tarfile.open(path, "w:gz") as tf:
                for name in entries:
                    info = tarfile.TarInfo("./" + name)
                    data = b"fixture"
                    info.size = len(data)
                    tf.addfile(info, io.BytesIO(data))


if __name__ == "__main__":
    unittest.main()
