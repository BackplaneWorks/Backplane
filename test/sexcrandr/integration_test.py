"""Tests for sexcrandr integration helpers (find_kicad_cli fallback and missing-CLI error)."""

import os
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "deploy/sexcrandr"))

from kicad_mcp.sexcrandr import integration  # noqa: E402


class FindKicadCliTest(unittest.TestCase):
    def test_falls_back_to_backplane_home_when_standard_is_none(self):
        with tempfile.TemporaryDirectory() as tmp:
            home = Path(tmp)
            bundled = home / ".local/share/backplane/kicad/bin/kicad-cli"
            bundled.parent.mkdir(parents=True)
            bundled.write_text("#!/bin/sh\nexit 0\n")
            bundled.chmod(0o755)
            with (
                mock.patch.dict(os.environ, {}, clear=True),
                mock.patch.object(integration.cli_tools, "kicad_cli_path", return_value=None),
                mock.patch.object(integration.Path, "home", return_value=home),
            ):
                self.assertEqual(integration.find_kicad_cli(), str(bundled))

    def test_raises_file_not_found_when_no_kicad_cli_exists(self):
        with tempfile.TemporaryDirectory() as tmp:
            home = Path(tmp)
            with (
                mock.patch.dict(os.environ, {}, clear=True),
                mock.patch.object(integration.cli_tools, "kicad_cli_path", return_value=None),
                mock.patch.object(integration.Path, "home", return_value=home),
            ):
                with self.assertRaises(FileNotFoundError):
                    integration.find_kicad_cli()


    def test_raises_file_not_found_when_standard_is_not_executable(self):
        with tempfile.TemporaryDirectory() as tmp:
            home = Path(tmp)
            fake_cli = home / "kicad-cli"
            fake_cli.write_text("#!/bin/sh\nexit 0\n")
            fake_cli.chmod(0o644)
            with (
                mock.patch.dict(os.environ, {}, clear=True),
                mock.patch.object(integration.cli_tools, "kicad_cli_path", return_value=str(fake_cli)),
                mock.patch.object(integration.Path, "home", return_value=home),
            ):
                with self.assertRaises(FileNotFoundError):
                    integration.find_kicad_cli()


if __name__ == "__main__":
    unittest.main()
