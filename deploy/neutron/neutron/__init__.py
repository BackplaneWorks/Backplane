"""Neutron: a code-first KiCad toolset. One Python SDK (`nt`), one persistent process, recipes that grow with the project.

In any script: `from neutron import nt`, or `nt = neutron.open("board.kicad_pcb")`. `with neutron.open() as nt:` makes the block one
step to undo, put back when it raises. The same lines work inside `neutron_exec`.
"""
from typing import Any

__version__ = "0.2.0"

from .errors import NeutronError as NeutronError  # noqa: E402
from .host import open_project as open  # noqa: E402,F401,A004


def __getattr__(name: str) -> Any:
    if name == "nt":
        from .host import shared
        return shared()
    raise AttributeError(f"module 'neutron' has no attribute {name!r}")
