#!/usr/bin/env python3
"""Run python3 scripts/check-cad-skills.py (requires PyYAML).

Measure all Markdown shipped per bundled CAD skill, including references.
Executable helpers and the IPC CSV schema are data, outside this prompt budget.
KiStack is a separate pinned dependency verified by scripts/kistack.py.
"""
import argparse
from pathlib import Path
import re
import sys
from urllib.parse import unquote, urlsplit

import yaml

ROOT = Path(__file__).resolve().parents[1]
# UTF-8 bytes, estimated tokens at 77757f0b8c. Keep this comparison reproducible
# even on shallow CI checkouts. Estimate one token per four Unicode
# characters, rounding up per skill.
BASE = {
    "altium": (44469, 11118),
    "blender-render": (5182, 1295),
    "fab-spec": (4833, 1209),
    "freecad": (2546, 637),
    "kicad-ipc": (3622, 904),
    "kicad-schematic-capture": (29009, 7252),
    "kicad-sim": (1403, 351),
    "manufacturing-review": (3494, 873),
    "mechanical-cad": (43055, 10740),
    "sendcutsend": (11063, 2756),
    "sexcrandr": (4097, 1021),
    "solidcraft-cad": (11477, 2869),
}
# Only these skills already had separate Markdown references at the baseline.
ENTRY_BASE = {
    **BASE,
    "altium": (17774, 4444),
    "kicad-schematic-capture": (11973, 2994),
    "mechanical-cad": (14744, 3682),
}
NON_CAD = {"add-custom-skill", "add-mcp-server", "skill-creator", "backplane-buy"}


def header_error(text, name):
    match = re.match(r"---\r?\n(.*?)^---[ \t]*\r?\n", text, re.M | re.S)
    if not match or not text[match.end():].strip():
        return "expected YAML frontmatter and a nonempty body"
    header = match[1]
    try:
        fields = yaml.safe_load(header)
    except yaml.YAMLError as exc:
        return f"invalid YAML: {exc}"
    # The hub reads literal field names at line starts.
    if not isinstance(fields, dict) or fields.get("name") != name:
        return f"expected name: {name}"
    for key in ("name", "description"):
        value = fields.get(key)
        if (len(re.findall(rf"^{key}:", header, re.M)) != 1
                or not isinstance(value, str) or not value.strip()):
            return f"expected one nonempty {key} string"


def targets(text, doc, folder):
    # Markdown inline links, images and reference definitions.
    for dest in re.findall(r"(?:\]\(|^\[[^\]\n]+\]:\s*)(<[^>]+>|[^\s)]+)", text, re.M):
        link = urlsplit(dest.strip("<>"))
        if not link.scheme and not link.netloc and link.path:
            yield doc.parent / unquote(link.path)
    # Many instructions use code spans or command examples for bundled files.
    for ref in re.findall(r"\b(?:references|recipes|scripts|examples)/[\w./-]+?\.(?:md|py|pas|txt)\b", text):
        yield folder / ref
    for ref in re.findall(r"`([\w-]+\.(?:md|pas|txt))`", text):
        if folder.name == "altium" and ref.endswith((".pas", ".txt")):
            yield folder / "recipes" / ref
        elif ref == "SKILL.md":
            yield folder / ref
        else:
            yield doc.parent / ref


def check(root, limits, *, entry_only=False):
    skills = root / "deploy/skills"
    manifest = (root / "native/host/crates/bp-bundled/src/lib.rs").read_text()
    bundled = set(re.findall(r'"skills/([^"]+)"', manifest))
    errors, sizes = [], {}
    for entry in skills.glob("*/SKILL.md"):
        if entry.parent.name not in limits.keys() | NON_CAD:
            errors.append(f"{entry.parent.name}: classify new skill and set its budget")
    for name, (byte_cap, token_cap) in limits.items():
        folder = skills / name
        docs = set(folder.rglob("*.md"))
        if folder / "SKILL.md" not in docs:
            errors.append(f"{name}: missing SKILL.md")
        for item in sorted(bundled):
            if item.startswith(name + "/") and not (skills / item).is_file():
                errors.append(f"{item}: missing bundled file")
        size = chars = 0
        for doc in sorted(docs):
            rel = doc.relative_to(skills).as_posix()
            if rel not in bundled:
                errors.append(f"{rel}: missing from bp-bundled")
            raw = doc.read_bytes()
            text = raw.decode("utf-8")
            if not entry_only or doc == folder / "SKILL.md":
                size += len(raw)
                chars += len(text)
            if doc == folder / "SKILL.md":
                error = header_error(text, name)
                if error:
                    errors.append(f"{rel}: {error}")
            elif not text.strip():
                errors.append(f"{rel}: empty reference")
            for target in sorted(set(targets(text, doc, folder))):
                dest = target.resolve()
                if (not dest.is_relative_to(skills)
                        or dest.relative_to(skills).as_posix() not in bundled
                        or not dest.is_file()):
                    errors.append(f"{rel}: unresolved bundle reference {target.name}")
        tokens = (chars + 3) // 4
        sizes[name] = size, tokens
        if size > byte_cap or tokens > token_cap:
            errors.append(f"{name}: exceeds {byte_cap} bytes or ~{token_cap} tokens")
    return sizes, errors


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=ROOT, help="checkout to measure")
    parser.add_argument("--min-savings", type=int, default=0, metavar="PERCENT",
                        help="require this percentage saved across all bytes and estimated tokens")
    parser.add_argument("--entry-only", action="store_true",
                        help="measure SKILL.md alone but still validate reference files")
    args = parser.parse_args()
    if not 0 <= args.min_savings <= 100:
        parser.error("--min-savings must be between 0 and 100")
    baseline = ENTRY_BASE if args.entry_only else BASE
    sizes, errors = check(args.root.resolve(), baseline, entry_only=args.entry_only)
    print("SKILL.md only" if args.entry_only else "All Markdown including references")
    print()
    print("Skill | Original bytes | Current bytes | Saved | Original ~tokens | Current ~tokens")
    print("---|---:|---:|---:|---:|---:")

    def row(name, before, after):
        b, t = before
        n, u = after
        print(f"{name} | {b} | {n} | {1 - n / b:.1%} | {t} | {u}")

    for name, before in baseline.items():
        row(name, before, sizes[name])
    original = tuple(map(sum, zip(*baseline.values())))
    current = tuple(map(sum, zip(*sizes.values())))
    row("Total", original, current)
    for unit, old, new in zip(("bytes", "estimated tokens"), original, current):
        if 100 * new > (100 - args.min_savings) * old:
            errors.append(f"Total {unit}: below {args.min_savings}% savings target")
    for error in errors:
        print(error, file=sys.stderr)
    return int(bool(errors))


if __name__ == "__main__":
    sys.exit(main())
