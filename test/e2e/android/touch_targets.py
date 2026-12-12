"""Check the seeded Android --quick captures with python3 -I test/e2e/android/touch_targets.py OUT.

Check actual clickable bounds, including the first project choice at large type.
The folder icon and the text inside the folder row are also named proj.
"""
import json
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "layout"))
from android_check import parse

BANNER = "Don't ask again"
URL = "https://enterprise.backplaneworks.com"
TARGETS = {
    "home": {BANNER, "proj"},
    "bench": {BANNER, "proj"},
    "settings-improvements": {"● proj"},
    "settings-enterprise": {URL},
}


def check(directory, dpi):
    errors = []
    for screen, targets in TARGETS.items():
        tree = parse((directory / "trees" / (screen + ".xml")).read_text(), dpi=dpi)
        seen = set()
        for window in tree["windows"]:
            for n in window["nodes"]:
                text = n["text"]
                if text not in targets or not n["click"] or not n["enabled"]:
                    continue
                if text == URL and not n["edit"]:
                    continue
                seen.add(text)
                left, top, right, bottom = n["b"]
                # Expanded bounds can extend beyond the actual scroll viewport.
                parent = n["parent"]
                while parent is not None:
                    ancestor = window["nodes"][parent]
                    if ancestor["scroll"]:
                        x0, y0, x1, y1 = ancestor["b"]
                        left, top = max(left, x0), max(top, y0)
                        right, bottom = min(right, x1), min(bottom, y1)
                    parent = ancestor["parent"]
                if min(right - left, bottom - top) * 160 < 48 * dpi:
                    errors.append(f"{screen} {text}: {right - left}x{bottom - top} visible px at {dpi} dpi")
        # Home can start above the unread threads. Bench scrolls the same list to the links.
        required = targets
        if screen == "home" and not any(n["text"] == "Unread" for w in tree["windows"] for n in w["nodes"]):
            required = {BANNER}
        for text in required - seen:
            errors.append(f"{screen}: missing enabled target {text}")

    # Only the first tree is saved. Include findings from later scroll positions too.
    report = json.loads((directory / "findings.json").read_text())
    for f in report["new"] + report["known"]:
        if f["rule"] == "touch" and f["text"] in TARGETS.get(f["scenario"], ()):
            errors.append(f"{f['scenario']} {f['text']}: {f['detail']}")
    return errors


if __name__ == "__main__":
    if len(sys.argv) != 2:
        sys.exit("usage: touch_targets.py OUT")
    root = Path(sys.argv[1])
    failures = []
    for name, dpi in (("small-portrait-f1.3", 160), ("regular-portrait-f1", 420)):
        failures.extend(f"{name} {e}" for e in check(root / name, dpi))
    if failures:
        sys.exit("\n".join(failures))
    print("Android home and settings touch targets passed")
