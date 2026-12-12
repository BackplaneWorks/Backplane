"""Run the iOS catalog checker on small Swift inputs with the real messages."""
import importlib.util
import io
import tempfile
import unittest
from contextlib import redirect_stdout
from pathlib import Path

SCRIPT = Path(__file__).resolve().parents[2] / "scripts/check-ios-i18n.py"


class IOSCatalogTest(unittest.TestCase):
    def scan(self, swift):
        spec = importlib.util.spec_from_file_location("check_ios_i18n", SCRIPT)
        checker = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(checker)
        with tempfile.TemporaryDirectory() as tmp, redirect_stdout(io.StringIO()) as log:
            checker.IOS = Path(tmp)
            (checker.IOS / "i18n-allow.txt").touch()
            (checker.IOS / "Backplane").mkdir()
            (checker.IOS / "Backplane/Probe.swift").write_text(swift, encoding="utf8")
            try:
                checker.main()
            except SystemExit as exc:
                return exc.code, log.getvalue()
            return 0, log.getvalue()

    def test_helpers_and_generated_messages(self):
        code, log = self.scan('''Text(Tr.dateTime(ms: timestamp))
Text(Tr.said(labelKey, args) ?? "")
Text(Tr.ios_handoff_from(title: title))''')
        self.assertEqual(code, 0, log)

    def test_unknown_lookups_and_bare_words_still_fail(self):
        code, log = self.scan('''Text(Tr.dateTimes(ms: timestamp))
Text(Tr.saidMore(labelKey) ?? "")
Text(Tr.mobile_handoff_movd(machine: host, title: title))
Text(Tr.k("missing.probe"))
Text(Tr.t("Unknown probe text"))
Button("Retry") {}''')
        self.assertEqual(code, 1, log)
        for name in ("dateTimes", "saidMore", "mobile_handoff_movd"):
            self.assertIn(f"Tr.{name}: no such key with arguments", log)
        self.assertIn("no key 'missing.probe' in en.msg", log)
        self.assertIn('not an English catalog message: "Unknown probe text"', log)
        self.assertIn('words on screen without the catalog (Button): "Retry"', log)


if __name__ == "__main__":
    unittest.main()
