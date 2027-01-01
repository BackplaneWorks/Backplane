#!/bin/sh
# build.sh OUT: the library KiCad is started with on macOS (kicadhost.dylib)
set -eu
cd "$(dirname "$0")"; mkdir -p "$1"
clang++ -std=c++17 -O2 -fno-objc-arc -Wall -Wno-deprecated-declarations -arch arm64 -mmacosx-version-min=13.0 -dynamiclib -install_name @rpath/kicadhost.dylib \
  -framework Cocoa -framework QuartzCore -framework IOSurface -framework OpenGL -framework Metal -framework CoreImage -framework ImageIO kicadhost.mm -o "$1/kicadhost.dylib"
codesign --force -s - "$1/kicadhost.dylib"
