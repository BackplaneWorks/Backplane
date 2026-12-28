"""Verify real Windows font discovery on a disposable Windows test VM.

Run beside blood-glyphs.py with glyph-data/fonts, the packaged kicad-blood
directory and scratch copies of issue14549 and the two glyph demo boards
in boards/. Optional langfix/{lato,missing}.kicad_sch are StickHub fixtures.
Optional fstype/data/fonts/FstestN.ttf and fstype/w/tN.kicad_sch use N=0,2,4,8.
"""
import os
from pathlib import Path
import re
import runpy
import shutil
import subprocess
import tempfile
import zlib

export_layers = runpy.run_path(str(Path(__file__).with_name("blood-glyphs.py")))["export_layers"]


def calibri(cli, boards, env):
    board, = boards.rglob("issue14549.kicad_pcb")
    with tempfile.TemporaryDirectory() as work:
        result = subprocess.run([cli, "pcb", "export", "gerbers", "-o", work, board],
                                capture_output=True, env=env, timeout=120)
        if result.returncode or b"calibri" in result.stderr.lower():
            raise RuntimeError((result.returncode, result.stderr[-1000:]))
        layers = {}
        for side in ("F", "B"):
            file, = Path(work).glob(f"*-{side}_Silkscreen.*")
            layers[side] = file.read_bytes()
            if b"G36*" not in layers[side]:
                raise ValueError(f"No glyph regions in {file.name}")
        return layers


def embedded_fonts(data):
    # Blood names BaseFont after the requested face even on substitution.
    # Compare the actual TrueType stream, using Blood's PDF object format.
    for number in re.findall(rb"/FontFile2 (\d+) 0 R", data):
        marker = b"\n" + number + b" 0 obj\n"
        start = data.index(marker) + len(marker)
        payload = data.index(b"stream\n", start) + len(b"stream\n")
        if b"/FlateDecode" in data[start:payload]:
            yield zlib.decompress(data[payload:])


def schematic_fonts(cli, fixtures, env, lato):
    problems = []
    for locale in ("en_US", "de_DE"):
        localized = dict(env, LANG=locale, LC_ALL=locale, FC_LANG=locale)
        for stem in ("lato", "missing"):
            with tempfile.TemporaryDirectory() as work:
                pdf = Path(work) / "plot.pdf"
                result = subprocess.run([cli, "sch", "export", "pdf", "-o", pdf,
                                         fixtures / f"{stem}.kicad_sch"],
                                        env=localized, timeout=120, capture_output=True)
                data = pdf.read_bytes() if pdf.is_file() else b""
                names = sorted(set(re.findall(rb"/BaseFont\s+/([^ /<>\r\n]+)", data)))
                notes = result.stderr.lower()
                print(locale, stem, result.returncode, names, result.stderr[-300:])
                if stem == "missing":
                    # A named refusal is safe but still a parity gap. Report it
                    # separately from silent substitution or an incomplete PDF.
                    if result.returncode == 2 and not pdf.exists() and b"nosuchfont" in notes:
                        problems.append((locale, "missing font refused"))
                        continue
                    ok = b"warning:" in notes and b"nosuchfont" in notes and bool(names)
                else:
                    ok = any(name.split(b"+")[-1] in (b"Lato", b"Lato-Regular") for name in names)
                    ok = ok and lato in embedded_fonts(data) and b"not installed" not in notes
                if result.returncode or not data.startswith(b"%PDF-") or not ok:
                    problems.append((locale, stem))
    if problems:
        raise ValueError(f"Schematic font checks failed: {problems}")


def pdf_text_and_fills(data):
    """Inspect the compressed content streams for the known one-page fixture."""
    words = []
    fills = 0
    for stream in re.finditer(rb"\bstream\r?\n", data):
        try:
            content = zlib.decompress(data[stream.end():])
        except zlib.error:
            continue
        if b"BT " not in content:
            continue
        fills += len(re.findall(rb"\bf\*?\s", content))
        for text in re.findall(rb"\bBT\b(.*?)\bET\b", content, re.S):
            if b"3 Tr" in text:
                words.extend(re.findall(rb"\(([^()]*)\)\s*Tj", text))
    return b" ".join(words), fills


def check_permissions(fixtures, pdfs):
    _, baseline = pdf_text_and_fills(pdfs[0])
    for case, pdf in pdfs.items():
        if case in (0, 8):
            if (fixtures / f"data/fonts/Fstest{case}.ttf").read_bytes() not in embedded_fonts(pdf):
                raise ValueError(f"fsType {case}: expected exact embedded fixture")
        else:
            text, fills = pdf_text_and_fills(pdf)
            if b"/FontFile" in pdf or b"/Helvetica" not in pdf:
                raise ValueError(f"fsType {case}: expected Helvetica without an embedded font")
            if text != b"ESD caps at connectors / plug" or fills <= baseline:
                raise ValueError(f"fsType {case}: missing outlines or searchable text: {text!r}")
        print(f"fsType {case} passed")


def font_permissions(cli, fixtures, env):
    localized = dict(env, XDG_DATA_HOME=(fixtures / "data").as_posix(), FC_LANG="en_US")
    pdfs = {}
    with tempfile.TemporaryDirectory() as work:
        for case in (0, 2, 4, 8):
            pdf = Path(work) / f"plot{case}.pdf"
            subprocess.run([cli, "sch", "export", "pdf", "-o", pdf,
                            fixtures / f"w/t{case}.kicad_sch"],
                           env=localized, timeout=120, check=True)
            pdfs[case] = pdf.read_bytes()
    check_permissions(fixtures, pdfs)


def main():
    if os.name != "nt":
        raise SystemExit("Requires the Windows test VM")
    root = Path(__file__).resolve().parent
    cli = root / "kicad-blood/blood-kicad-cli.exe"
    boards = root / "boards"
    env = os.environ.copy()
    for key in ("BLOOD_KICAD_BRIDGE", "BLOOD_KICAD_UNVERIFIED", "XDG_DATA_HOME", "HOME"):
        env.pop(key, None)
    env["FC_LANG"] = "de"
    if (root / "fstype").is_dir():
        font_permissions(cli, root / "fstype", env)
    user = Path(env["LOCALAPPDATA"]) / "Microsoft/Windows/Fonts"
    system = Path(env["WINDIR"]) / "Fonts"
    # Do not install fonts, register them, or overwrite existing user files.
    expected = export_layers(cli, boards, dict(env, XDG_DATA_HOME=str(root / "glyph-data")))
    baseline = export_layers(cli, boards, env)
    if baseline == expected:
        raise ValueError("Already sees the fixture fonts before the user directory test")
    created = []
    try:
        for folder in (user.parent.parent, user.parent, user):
            if not folder.exists():
                folder.mkdir()
                created.append(folder)
        with tempfile.TemporaryDirectory(dir=user, prefix="Blood test ") as dest:
            shutil.copytree(root / "glyph-data/fonts", dest, dirs_exist_ok=True)
            if export_layers(cli, boards, env) != expected:
                raise ValueError("Real LOCALAPPDATA lookup failed")
            if (root / "langfix").is_dir():
                schematic_fonts(cli, root / "langfix", env, (Path(dest) / "Lato-Regular.ttf").read_bytes())
        print("LOCALAPPDATA matched four fixture layers")
    finally:
        for folder in reversed(created):
            folder.rmdir()
    if not (system / "calibrib.ttf").is_file():
        raise FileNotFoundError("Calibri Bold is absent from the system font folder")
    actual = calibri(cli, boards, env)
    with tempfile.TemporaryDirectory() as empty:
        isolated = dict(env, WINDIR=empty, LOCALAPPDATA=empty)
        try:
            control = calibri(cli, boards, isolated)
        except RuntimeError as error:
            code, stderr = error.args[0]
            if code not in (0, 2) or b"calibri" not in stderr.lower():
                raise
        else:
            if control == actual:
                raise ValueError("Hiding WINDIR did not affect Calibri lookup")
    print("WINDIR supplied Calibri Bold on both silkscreens")


if __name__ == "__main__":
    main()
