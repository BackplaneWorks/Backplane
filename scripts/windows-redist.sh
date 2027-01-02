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
# msvcp140_2.dll: the C++17 maths functions, the STEP mesher's std::hypot of three numbers among them
for dll in vcruntime140.dll vcruntime140_1.dll msvcp140.dll msvcp140_2.dll; do
  cp "${crt[0]}/$dll" "$dest/$dll"
done
cp "$vs/Licenses/1033/Redist.txt" "$dest/licenses/msvc/Redist.txt"
# Every Microsoft runtime DLL a program or DLL here asks for is here too. A build machine has them all from Visual Studio, so a missing one
# is seen only on a person's PC, where the program does not start (0xC0000135).
tools=$(tr -d '\r\n' < "$vs/VC/Auxiliary/Build/Microsoft.VCToolsVersion.default.txt")
dumpbin="$vs/VC/Tools/MSVC/$tools/bin/Hostx64/x64/dumpbin.exe"
bad=0; n=0
while IFS= read -r f; do
  n=$((n + 1))
  deps=$(MSYS2_ARG_CONV_EXCL='*' "$dumpbin" /nologo /dependents "$(cygpath -w "$f")" < /dev/null | tr -d '\r') || { echo "::error::dumpbin could not read $f" >&2; exit 1; }
  for need in $(grep -oiE '(msvcp|vcruntime|concrt|vcomp|vccorlib)[0-9][0-9a-z_]*[.]dll' <<< "$deps" | tr 'A-Z' 'a-z' | sort -u); do
    [[ -f "$dest/$need" ]] || { echo "::error::${f##*/} needs $need, which is not in the package" >&2; bad=1; }
  done
done < <(find "$dest" -type f \( -iname '*.exe' -o -iname '*.dll' \))
[[ $bad == 0 && $n -gt 0 ]] || exit 1
echo "windows-redist: all $n programs and DLLs have the Microsoft runtime files they need"
