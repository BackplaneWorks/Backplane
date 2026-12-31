"""Run with python3 test/test_cad_skills.py (PyYAML)."""
from pathlib import Path
import runpy
import tempfile
import unittest

checker = runpy.run_path(str(Path(__file__).resolve().parents[1] / "scripts/check-cad-skills.py"))
check = checker["check"]
HEADER = "---\nname: part\ndescription: Measure a part\n---\n"


class CadSkills(unittest.TestCase):
    def test_shipped_skills(self):
        _, errors = check(checker["ROOT"], checker["BASE"])
        self.assertEqual(errors, [])
        _, errors = check(checker["ROOT"], checker["ENTRY_BASE"], entry_only=True)
        self.assertEqual(errors, [])

    def test_frontmatter(self):
        validate = checker["header_error"]
        self.assertIsNone(validate(HEADER + "Body", "part"))
        for bad in ("", HEADER, HEADER.replace("part", "other") + "Body",
                    HEADER.replace("Measure a part", "[") + "Body",
                    HEADER.replace("Measure a part", "false") + "Body",
                    HEADER.replace("Measure a part", "one\ndescription: two") + "Body"):
            with self.subTest(bad=bad):
                self.assertTrue(validate(bad, "part"))

    def test_references_and_caps(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            folder = root / "deploy/skills/part"
            (folder / "references").mkdir(parents=True)
            (folder / "scripts").mkdir()
            manifest = root / "native/host/crates/bp-bundled/src/lib.rs"
            manifest.parent.mkdir(parents=True)
            manifest.write_text('"skills/part/SKILL.md" "skills/part/references/fit.md" '
                                '"skills/part/scripts/check.py"')
            body = HEADER + "[Fit](references/fit.md) Ø"
            ref = "[Check](../scripts/check.py) or `scripts/check.py`."
            (folder / "SKILL.md").write_bytes(body.encode())
            (folder / "references/fit.md").write_bytes(ref.encode())
            (folder / "scripts/check.py").touch()
            size = len((body + ref).encode())
            tokens = (len(body + ref) + 3) // 4
            self.assertEqual(check(root, {"part": (size, tokens)}),
                             ({"part": (size, tokens)}, []))
            entry = len(body.encode()), (len(body) + 3) // 4
            self.assertEqual(check(root, {"part": entry}, entry_only=True),
                             ({"part": entry}, []))
            for cap in [(size - 1, tokens), (size, tokens - 1)]:
                self.assertIn("exceeds", check(root, {"part": cap})[1][0])
            (folder / "references/unshipped.md").write_text("unshipped")
            (folder / "SKILL.md").write_text(body + " [x](references/unshipped.md) `missing.md`")
            (folder / "scripts/check.py").unlink()
            errors = "\n".join(check(root, {"part": (1000, 1000)})[1])
            for filename in ["missing.md", "unshipped.md", "check.py"]:
                self.assertIn("unresolved bundle reference " + filename, errors)


if __name__ == "__main__":
    unittest.main()
