"""Run under mac-heavy with the renderer venv's Python and Pillow.

mac_blood_metal.py BUNDLE_DIR BLOOD_CLI BOARD.kicad_pcb [BOARD...]
Pass --components with BACKPLANE_STEP2GLB and KICAD10_3DMODEL_DIR for an assembly check.
"""
import argparse
import json
import os
from pathlib import Path
import shutil
import struct
import subprocess
import tempfile

from PIL import Image, ImageChops


def read_glb(glb):
    with glb.open('rb') as stream:
        magic, version, _, length, kind = struct.unpack('<4sIII4s', stream.read(20))
        assert (magic, version, kind) == (b'glTF', 2, b'JSON')
        return json.loads(stream.read(length))


def render(exe, cli, board, out, components):
    src = out / board.name
    shutil.copyfile(board, src)
    glb = out / 'board.glb'
    subprocess.run([cli, 'pcb', 'export', 'glb', '--board-only', '--force',
                    '-o', glb, src], check=True, timeout=120)
    doc = read_glb(glb)
    attr = doc['meshes'][0]['primitives'][0]['attributes']
    pos = doc['accessors'][attr['POSITION']]
    assert pos['count'] >= 3
    low, high = pos['min'], pos['max']
    scene = out / 'scene.json'
    scene.write_text(json.dumps({
        'board_size_mm': [(high[i] - low[i]) * 1000 for i in (0, 2)],
        'board_center_mm': [(high[i] + low[i]) * 500 for i in (0, 2)],
        'board_y_mm': [low[1] * 1000, high[1] * 1000],
        'assets': {'board_glb': glb.name},
    }))
    images = []
    modes = ['deferred', 'pathtrace']
    if components:
        modes.append('assembled')
    for mode in modes:
        if mode == 'assembled':
            for model in board.parent.rglob('*'):
                if model.is_file() and model.suffix.lower() in ('.step', '.stp', '.wrl'):
                    copy = out / model.relative_to(board.parent)
                    copy.parent.mkdir(parents=True, exist_ok=True)
                    shutil.copyfile(model, copy)
            parts = out / 'components.glb'
            result = subprocess.run([cli, 'pcb', 'export', 'glb', '--no-board-body',
                                     '--subst-models', '--force', '--no-dnp', '-o', parts, src],
                                    check=True, timeout=300, stderr=subprocess.PIPE, text=True)
            assert 'using a box' not in result.stderr, result.stderr
            assembly = read_glb(parts)
            count = sum('mesh' in node for node in assembly['nodes'])
            assert count > 0, assembly['nodes']
            print(board.name, count, 'placements', len(assembly['meshes']), 'meshes', flush=True)
        dest = out / (mode + '.png')
        flags = ['--pathtrace', '--oidn'] if mode == 'pathtrace' else []
        subprocess.run([exe, '--headless', '--scene', scene, '--shot', 'hero',
                        '--studio', 'dark', '--width', '640', '--height', '400',
                        '--samples', '4', '--no-dof', '--out', dest, *flags],
                       check=True, timeout=180)
        with Image.open(dest) as source:
            image = source.convert('RGB')
        assert image.size == (640, 400)
        assert all(h - l > 64 for l, h in image.getextrema()), image.getextrema()
        images.append(image)
    assert ImageChops.difference(images[0], images[1]).getbbox()
    if components:
        assert ImageChops.difference(images[0], images[2]).getbbox(), 'components invisible'
    print('PASS', board.name, pos['count'], 'vertices', flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('bundle', type=Path)
    parser.add_argument('cli', type=Path)
    parser.add_argument('boards', type=Path, nargs='+')
    parser.add_argument('--components', action='store_true')
    args = parser.parse_args()
    os.environ.pop('BLOOD_KICAD_UNVERIFIED', None)
    os.environ.pop('BLOOD_KICAD_BRIDGE', None)
    os.environ.pop('SEXCRANDR_ASSETS_DIR', None)
    os.environ['PATH'] = '/usr/bin:/bin:/usr/sbin:/sbin'
    exe = args.bundle.resolve() / 'backplane-sexcrandr'
    subprocess.run(['codesign', '--verify', exe], check=True)
    for line in subprocess.check_output(['otool', '-l', exe], text=True).splitlines():
        if line.strip().startswith(('name ', 'path ')):
            assert '/opt/homebrew/' not in line and '/Users/' not in line, line
    scratch = Path(os.environ.get('BP_TMP', Path.home() / '.cache/bp-tmp'))
    scratch.mkdir(parents=True, exist_ok=True)
    for board in args.boards:
        with tempfile.TemporaryDirectory(dir=scratch) as output:
            render(exe, args.cli.resolve(), board, Path(output), args.components)


if __name__ == '__main__':
    main()
