#!/usr/bin/env bash
# Pin the client's Backplane-eCAD editor, its runtime (scripts/build-kicad-blood.sh) and its notices to a reviewed commit of BackplaneWorks/Backplane-eCAD.
# RUNTIME=<commit>: the engine's packages stay those of an earlier commit, when only the editor's own code (gpui-app/src) changed since.
# Usage: scripts/pin-kicad-blood.sh COMMIT     (BACKPLANE_ECAD_SRC=<checkout>: read a commit that is not pushed yet)
# Changes native/gpui/Cargo.toml, native/gpui/no-blood/ (the stand-in a build without Blood uses) and deploy/licenses/kicad-blood/. Then update the
# lock file:  cd native/gpui && cargo metadata --format-version 1 > /dev/null
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd); . "$root/scripts/lib-blood.sh"
rev=${1:?provide a commit}
[[ $rev =~ ^[0-9a-f]{40}$ ]] || { echo "pin-kicad-blood: give the whole commit hash" >&2; exit 1; }
repo=$(blood_repo "$rev"); show() { git -C "$repo" show "$rev:$1"; }
runtime=${RUNTIME:-$rev}
[[ $runtime =~ ^[0-9a-f]{40}$ ]] || { echo "pin-kicad-blood: give the runtime's whole commit hash" >&2; exit 1; }
git -C "$repo" diff --quiet "$runtime" "$rev" -- . ':!gpui-app/src' || { echo "pin-kicad-blood: more than gpui-app/src changed since $runtime: the packages have to be built again" >&2; exit 1; }
stand=$root/native/gpui/no-blood
sed -i.bak "s/^\(kicad-blood-[a-z]* = .*rev = \"\)[0-9a-f]\{40\}/\1$rev/" "$root/native/gpui/Cargo.toml"; rm "$root/native/gpui/Cargo.toml.bak"
sed -i.bak "s/^runtime = \"[0-9a-f]\{40\}\"/runtime = \"$runtime\"/" "$root/native/gpui/Cargo.toml"; rm "$root/native/gpui/Cargo.toml.bak"
sed -i.bak "s/^rev = .*/rev = \"$rev\"/" "$stand/config.toml"; rm "$stand/config.toml.bak"
# Cargo reads an optional dependency's manifest even with its feature off: the stand-ins have Blood's manifests (so Cargo.lock holds) and no code.
for p in kicad-blood-gpui:gpui-app kicad-blood-sys:gpui-app/kicad-blood-sys; do
  d=$stand/${p%%:*}; mkdir -p "$d/src"
  show "${p#*:}/Cargo.toml" | awk '/^# Same patched|^\[patch|^\[profile/ { exit } /^default-run/ { next } /^\[/ { skip = /^\[\[/ } !skip' | sed -e '${/^[[:space:]]*$/d;}' > "$d/Cargo.toml"
  echo 'compile_error!("this is a build without Backplane-eCAD (no-blood/config.toml): add --no-default-features");' > "$d/src/lib.rs"
  echo '{"files":{},"package":null}' > "$d/.cargo-checksum.json"
done
mkdir -p "$root/deploy/licenses/kicad-blood"
for f in LICENSE LICENSE.README; do show "$f" > "$root/deploy/licenses/kicad-blood/$f"; done
echo "pinned Backplane-eCAD $rev"
