#!/bin/bash
# GPU smoke test. Pass a Linux dev cut or a build-sexcrandr.sh output directory.
set -euo pipefail
bundle=$(realpath "${1:?expected the directory containing backplane-sexcrandr}")
cli=${KICAD_CLI:-$(command -v kicad-cli)}
python=${BACKPLANE_SEXCRANDR_PYTHON:-$bundle/sexcrandr-venv/bin/python}
cd "$(dirname "$0")/.."
. scripts/lib-bptmp.sh
scratch=$(mktemp -d)
trap 'rm -rf "${scratch:?}"' EXIT
export XDG_CONFIG_HOME="$scratch/config" XDG_CACHE_HOME="$scratch/cache" KICAD_CONFIG_HOME="$scratch/kiconfig"
fixture=test/files/fixtures/plot/ecc83-pp.kicad_pcb
git archive HEAD "$fixture" | tar -xC "$scratch"
cd "$scratch"
"$python" -I -B "$bundle/sexcrandr-py/cli.py" prepare --pcb "$scratch/$fixture" --kicad-cli "$cli" > meta.json
scene=$(jq -er 'select(.component_count > 0 and .layer_count == 2) | .scene_json' meta.json)
for mode in deferred pathtrace; do
  flags=()
  if [ "$mode" = pathtrace ]; then flags+=(--pathtrace --oidn); fi
  "$bundle/backplane-sexcrandr" --headless --scene "$scene" --shot hero --studio dark \
    --width 1280 --height 800 --samples 32 --no-dof "${flags[@]}" --out "$scratch/$mode.png"
done
"$python" -I -B - <<'PY'
from PIL import Image, ImageChops
a, b = (Image.open(name + ".png").convert("RGB") for name in ("deferred", "pathtrace"))
for image in (a, b):
    assert image.size == (1280, 800)
    assert all(high - low > 64 for low, high in image.getextrema())
assert ImageChops.difference(a, b).getbbox()
print("PASS: two distinct nonblank 1280x800 PCB renders")
PY
