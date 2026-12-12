"""Check the two project thread captures from layout/android.py --quick --only composer-keyboard.
Run python3 test/e2e/android/composer_layout.py OUT after capture. No device needed for replay.
"""
from pathlib import Path
import re
import sys
import unittest
import xml.etree.ElementTree as ET


def bounds(node):
    return tuple(map(int, re.findall(r'-?\d+', node.attrib['bounds'])))


class ComposerLayout(unittest.TestCase):
    def test_keyboard_open(self):
        for size, density, font in [('small', 1, 1.3), ('regular', 420 / 160, 1)]:
            capture = OUT / f'{size}-portrait-f{font}' / 'trees' / 'composer-keyboard.xml'
            tree = ET.parse(capture)
            app = tree.find(".//window[@type='TYPE_APPLICATION'][@focused='true']")
            ime = tree.find(".//window[@type='TYPE_INPUT_METHOD']")
            self.assertIsNotNone(app, size)
            self.assertIsNotNone(ime, size)

            def node(query):
                match = app.find(".//node" + query)
                self.assertIsNotNone(match, query)
                return match

            field = node("[@class='android.widget.EditText'][@text='typing with the keyboard open']")
            target = round(48 * density)
            with self.subTest(size=size, control='draft'):
                for key in ('enabled', 'clickable', 'focusable', 'focused'):
                    self.assertEqual('true', field.get(key), key)
                left, top, right, bottom = bounds(field)
                self.assertGreaterEqual(min(right - left, bottom - top), target)
                usage = node("[@text='Usage ›']/..")
                self.assertLessEqual(bottom, bounds(usage)[1])
            with self.subTest(size=size, control='send'):
                send = node("[@text='Send']/..")
                self.assertEqual('true', send.get('clickable'))
                self.assertEqual('true', send.get('enabled'))
                left, top, right, bottom = bounds(send)
                self.assertGreaterEqual(min(right - left, bottom - top), target)
                self.assertLessEqual(bounds(field)[3], top)
                self.assertLessEqual(bottom, bounds(ime)[1])
            with self.subTest(size=size, control='project'):
                title = node("[@text='e2e thread 2']")
                project = node("[@text='proj']")
                link = node("[@content-desc='Open project home']/..")
                self.assertIn(project, link)
                self.assertEqual('true', link.get('clickable'))
                _, y, _, end = bounds(title)
                _, py, _, pend = bounds(project)
                self.assertGreaterEqual(end - y, round(15 * density * font))
                self.assertLessEqual(end, py)
                # Compare the 11 sp label itself to the 15 sp title. Even a clipped label has a full-size link.
                self.assertGreaterEqual(pend - py, round((end - y) * 11 / 15))
                self.assertLessEqual(pend, bounds(node("[@text='STATE']"))[1])


if __name__ == '__main__':
    if len(sys.argv) < 2:
        sys.exit(__doc__)
    OUT = Path(sys.argv.pop(1))
    unittest.main()
