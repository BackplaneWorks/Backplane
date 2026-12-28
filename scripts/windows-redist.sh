#!/usr/bin/env bash
# Stage the x64 Visual C++ runtime beside the Windows programs. The guard
# and hub need it even before the first optional KiCad download.
set -euo pipefail
dest=${1:?usage: windows-redist.sh PACKAGE_DIR}
vswhere="$(cygpath -u "${PROGRAMFILES_X86:-C:\Program Files (x86)}")/Microsoft Visual Studio/Installer/vswhere.exe"
install=$("$vswhere" -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath | tr -d '\r')
[[ -n "$install" ]] || { echo "Missing Visual Studio C++ x64 tools" >&2; exit 1; }
vs=$(cygpath -u "$install")
version=$(tr -d '\r\n' < "$vs/VC/Auxiliary/Build/Microsoft.VCRedistVersion.default.txt")
crt=("$vs/VC/Redist/MSVC/$version/x64"/Microsoft.VC*.CRT)
[[ ${#crt[@]} == 1 && -d "${crt[0]}" ]] || { echo "Expected one x64 CRT for $version" >&2; exit 1; }
mkdir -p "$dest/licenses/msvc"
for dll in vcruntime140.dll vcruntime140_1.dll msvcp140.dll; do
  cp "${crt[0]}/$dll" "$dest/$dll"
done
cp "$vs/Licenses/1033/Redist.txt" "$dest/licenses/msvc/Redist.txt"
