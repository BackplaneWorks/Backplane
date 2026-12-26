#!/bin/sh
# Run on the staged Linux runtime only, never the distribution in Cargo's OUT_DIR.
set -eu
cd "${1:?expected a staged runtime directory}"
strip --strip-unneeded libcef.so
for lib in libvk_swiftshader.so libvulkan.so.1; do
  [ ! -f "$lib" ] || strip --strip-unneeded "$lib"
done
