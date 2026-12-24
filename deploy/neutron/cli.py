#!/usr/bin/env python3
"""Runs Neutron from this folder, without installing it: `python3 -I deploy/neutron/cli.py --root <project>`."""
import sys
from pathlib import Path

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parent))

from neutron.server import main  # noqa: E402

sys.exit(main())
