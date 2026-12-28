"""The board pictures (deploy/sexcrandr textures.py) are made in strips: the strip height must never show in a file.

    <python with numpy, pillow, pymupdf> -I test/sexcrandr/strips_test.py

Needs no KiCad: the layers are drawn here. Files are compared with each other, never with a stored hash: NumPy's
last bits differ between processors.
"""

import hashlib
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "deploy/sexcrandr"))

import numpy as np  # noqa: E402
from PIL import Image, ImageDraw  # noqa: E402

from kicad_mcp.sexcrandr import textures  # noqa: E402

LAYERS = [f"{side}.{name}" for side in "FB" for name in ("Cu", "Mask", "SilkS")]


def board(w, h, mm_per_px):
    """Layers with diagonal copper, openings, ink and tented vias at every height, so across every strip edge."""
    rng = np.random.default_rng(11)
    rasters = {}
    for layer in LAYERS:
        image = Image.new("L", (w, h))
        draw = ImageDraw.Draw(image)
        for _ in range(60):
            x, y = rng.integers(0, w), rng.integers(0, h)
            dx, dy = rng.integers(-70, 70, 2)
            if layer.endswith("Mask"):
                draw.ellipse((x, y, x + abs(dx) // 4 + 3, y + abs(dy) // 4 + 3), fill=255)
            else:
                draw.line((x, y, x + dx, y + dy), fill=int(rng.integers(120, 256)), width=int(rng.integers(1, 9)))
        rasters[layer] = np.asarray(image)
    vias = [
        ["via", ["at", str(rng.uniform(0, w) * mm_per_px), str(rng.uniform(0, h) * mm_per_px)],
         ["drill", str(8 * mm_per_px)], ["layers", "F.Cu", "B.Cu"]]
        for _ in range(80)
    ]
    # parts of three heights on each face: contact shade
    p = rng.uniform(0, 1, (40, 3, 3)) * [w * mm_per_px / 1000, 0.003, h * mm_per_px / 1000]
    p[:, :, 1] -= 0.0007
    return {
        "pcb_path": Path("unused.kicad_pcb"), "kicad_cli": "unused", "bbox_mm": [0.0, 0.0, w * mm_per_px, h * mm_per_px],
        "style": {"soldermask": "green", "silkscreen": "white", "finish": "enig"},
        "components": p, "pcb_ast": ["kicad_pcb", *vias], "raster": (w, h, mm_per_px, rasters),
    }


def render(inputs, rows=None):
    """Hash of each file, and the size of the largest strip (halo included) in pixels."""
    sizes = []
    bowl = textures._meniscus

    def seen(vias, start, shape, *rest):
        sizes.append(shape[0] * shape[1])
        return bowl(vias, start, shape, *rest)

    height = mock.patch.object(textures, "_strip_rows", lambda *_: rows) if rows else mock.MagicMock()
    with tempfile.TemporaryDirectory() as out, height, mock.patch.object(textures, "_meniscus", seen):
        textures.synthesize_board_textures(out_dir=Path(out), **inputs)
        files = {f.name: hashlib.sha256(f.read_bytes()).hexdigest() for f in Path(out).iterdir()}
    return files, max(sizes)


class Strips(unittest.TestCase):
    def test_height_never_shows_in_the_files(self):
        # halo of 7, 10 and 50 rows (medium, small and tiny board); odd sizes; 256 is what the strips were before
        for w, h, mm_per_px in ((421, 397, 0.0246), (300, 531, 0.0127), (333, 301, 0.0015)):
            inputs = board(w, h, mm_per_px)
            whole, _ = render(inputs, h)
            self.assertEqual(len(whole), 8)
            for rows in (16, 64, 256, 37, None):
                with self.subTest(size=(w, h), mm_per_px=mm_per_px, rows=rows):
                    self.assertEqual(render(inputs, rows)[0], whole)

    def test_arrays_stay_small_at_full_width(self):
        # Large strips spent most of the time in page faults. 0.0246 mm/px: a 100 mm board. 256 rows were 1.1 Mpx.
        _, largest = render(board(4096, 300, 0.0246))
        self.assertLessEqual(largest, 80 * 4096)

    def test_height_follows_width_and_halo(self):
        for px_w, overlap, rows, mac in (
            (4096, 7, 32, 64), (4096, 19, 24, 256), (4096, 21, 256, 256), (4096, 300, 256, 256),
            (2048, 7, 64, 128), (247, 7, 256, 256),
        ):
            for platform, want in (("linux", rows), ("win32", rows), ("darwin", mac)):
                with mock.patch.object(textures.sys, "platform", platform):
                    self.assertEqual(textures._strip_rows(px_w, overlap), want)


if __name__ == "__main__":
    unittest.main()
