"""Fast correctness and regression checks. No hub or CAD runtime needed."""
import unittest
import zlib

from mech_bench import compare, metrics, summary, verify_edit


class BenchTests(unittest.TestCase):
    def test_stream_counts_parts_and_final_frame(self):
        frames = [b"parts", b"part" * 100, b"model" * 100]
        model = dict(mesh=b"geometry", n=12, box3=[0, 0, 0, 4000, 2500, 1200])
        row = metrics(5, model, frames)
        self.assertFalse(row["packed"])
        self.assertTrue(metrics(5, model | dict(packed=1), frames)["packed"])
        self.assertEqual(row["wire_bytes"], 905)
        self.assertEqual(row["zlib_bytes"], sum(len(zlib.compress(f)) for f in frames))
        self.assertEqual(row["triangles"], 12)
        for corrupt in (dict(n=0), dict(mesh=b""), dict(without="missing"), dict(same=b"x")):
            with self.assertRaises(ValueError):
                metrics(5, model | corrupt, frames)

    def test_edit_requires_new_mesh_and_correct_dimension(self):
        old = dict(mesh_sha256="a", box=[0, 0, 0, 4000, 2500, 1200])
        new = dict(mesh_sha256="b", box=[0, 0, 0, 5500, 2500, 1200])
        verify_edit(old, new)
        for stale in (old, new | dict(mesh_sha256="a"), new | dict(box=old["box"])):
            with self.assertRaises(ValueError):
                verify_edit(old, stale)

    def test_medians_keep_cold_warm_and_edit_separate(self):
        runs = [dict(step=dict(cold=dict(ms=t), warm=dict(ms=t / 2)), edit=dict(ms=t + 1))
                for t in (4, 100, 2)]
        self.assertEqual(summary(runs), {"step.cold.ms": 4, "step.warm.ms": 2, "edit.ms": 5})

    def test_threshold_direction_and_fixture_guard(self):
        base = dict(schema=1, step_sha256="a", median={"edit.ms": 100, "edit.wire_bytes": 100})
        new = base | dict(median={"edit.ms": 10, "edit.wire_bytes": 50})
        self.assertFalse(compare(new, base, 10, .5)["failed"])
        self.assertEqual(compare(new, base, 11, .4)["failed"], list(base["median"]))
        for mismatch in (dict(step_sha256="b"), dict(schema=2), dict(mbps=20), dict(median={})):
            with self.assertRaises(ValueError):
                compare(new, base | mismatch, 1, 1)


if __name__ == "__main__":
    unittest.main()
