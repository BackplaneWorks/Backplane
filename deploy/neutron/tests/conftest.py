import shutil
import sys
from pathlib import Path

import pytest

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from neutron import kicli, libraries, safety, sdk, sexpr as sx  # noqa: E402
from neutron.runtime import Runtime  # noqa: E402

needs_cli = pytest.mark.skipif(not kicli.cli_path(), reason="needs kicad-cli")
needs_libs = pytest.mark.skipif(not kicli.cli_path() or not libraries.find_system_dirs()[1], reason="needs KiCad and its libraries")
needs_compiler = pytest.mark.skipif(not (shutil.which("clang++") or shutil.which("g++")), reason="needs a C++17 compiler")


@pytest.fixture(autouse=True)
def _private_cache(tmp_path_factory, monkeypatch):
    """Never touch the caches in the home folder."""
    monkeypatch.setenv("NEUTRON_CACHE_DIR", str(tmp_path_factory.getbasetemp() / "neutron-cache"))
    yield
    assert not safety._OPEN, "a transaction was left open"


def at(path):
    """`nt` with this board (or folder) open, reading the disk afresh."""
    p = Path(path)
    nt = sdk.Neutron(safety.ProjectCache(p if p.is_dir() else p.parent))
    if not p.is_dir():
        nt.open(p.name)
    return nt


@pytest.fixture
def nt(tmp_path):
    return at(tmp_path)


@pytest.fixture
def project(tmp_path):
    """A blank four-layer project, open, in the format every supported kicad-cli reads."""
    n = at(tmp_path)
    n.create(".", "demo", copper_layers=4, kicad_version=9)
    return n


@pytest.fixture
def worker(tmp_path):
    """A Runtime with a blank project open."""
    w = Runtime(tmp_path)
    r, _ = w.execute("nt.create('.', 'demo', copper_layers=4, kicad_version=9)")
    assert r["ok"], r
    return w


def read(path):
    return sx.parse(Path(path).read_text(encoding="utf-8"))


def design(tmp_path, body, version=20241229):
    path = tmp_path / "design.kicad_pcb"
    path.write_text(f"""(kicad_pcb (version {version}) (general (thickness 1.6))
        (layers (0 "F.Cu" signal)(4 "In1.Cu" power)(6 "In2.Cu" signal)(2 "B.Cu" signal))
        {body})""")
    return str(path)


def track(net, x, y, x2, y2, layer="F.Cu"):
    return f'(segment (start {x} {y}) (end {x2} {y2}) (layer "{layer}") (width 0.15) (net {net}))'


def pad(ref, net, x, y, layer="F.Cu", size="0.5 0.5", angle=0, value=""):
    return f'''(footprint "custom" (at {x} {y})(layer "{layer}")
        (property "Reference" "{ref}")(property "Value" "{value}")
        (pad "1" smd rect (at 0 0 {angle})(size {size})(layers "{layer}")(net {net})))'''


def zone(net, layer, points):
    pts = "(pts " + " ".join(f"(xy {x} {y})" for x, y in points) + ")"
    return f'(zone (net {net})(layer "{layer}")(polygon {pts})(filled_polygon (layer "{layer}") {pts}))'


RECT = [(0, 0), (10, 0), (10, 10), (0, 10)]
