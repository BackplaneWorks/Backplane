"""Build the relocatable console solver and XSPICE modules for Backplane-eCAD.

Run on the target with autotools, flex, Bison 3 and C/C++ compilers, or on Linux
with MinGW for Windows. NGSPICE_SOURCE can point to an offline source archive.
"""
import hashlib
import os
from pathlib import Path
import platform
import re
import shutil
import subprocess
import sys
import tempfile
import urllib.request

URL = "https://deb.debian.org/debian/pool/main/n/ngspice/ngspice_46+ds.orig.tar.gz"
SHA = "e8a848f52125e1ecedc27f7a5937ae8100e832dbd2a3ea4c4185ad700a8c4e7c"
MODELS = "analog digital spice2poly table tlines xtradev xtraevt".split()


def check_binary(target, item):
    if target.startswith("windows"):
        info = subprocess.check_output(["objdump", "-p", item], text=True)
        if "pei-x86-64" not in info:
            raise ValueError(f"Expected Windows x64: {item}")
        deps = re.findall(r"DLL Name: (\S+)", info)
        bad = [d for d in deps if not re.fullmatch(
            r"(kernel32|msvcrt|user32|shlwapi|shell32|advapi32|ws2_32|psapi|ucrtbase|api-ms-win-.*)\.dll", d, re.I)]
    elif target.startswith("linux"):
        info = subprocess.check_output(["readelf", "-hd", item], text=True)
        arch = "AArch64" if target.endswith("aarch64") else "X86-64"
        if arch not in info:
            raise ValueError(f"Wrong architecture for {target}: {item}")
        deps = re.findall(r"NEEDED.*?\[(.*?)\]", info)
        bad = [d for d in deps if not re.fullmatch(r"(lib(c|m|dl|pthread|rt)|ld-linux-(x86-64|aarch64))\.so\.\d+", d)]
    else:
        subprocess.run(["lipo", item, "-verify_arch", "arm64"], check=True)
        info = subprocess.check_output(["otool", "-L", item], text=True)
        bad = [s for s in info.splitlines()[1:] if not s.strip().startswith(("/usr/lib/", "/System/Library/"))]
    if bad:
        raise ValueError(f"Unbundled dependencies of {item}: {bad}")


def build(target, stage, work):
    archive = work / "source.tar.gz"
    if os.environ.get("NGSPICE_SOURCE"):
        shutil.copyfile(os.environ["NGSPICE_SOURCE"], archive)
    else:
        urllib.request.urlretrieve(URL, archive)
    if hashlib.sha256(archive.read_bytes()).hexdigest() != SHA:
        raise ValueError("Wrong ngspice source checksum")
    src = work / "source"
    src.mkdir()
    subprocess.run(["tar", "-xzf", archive, "-C", src, "--strip-components=1"], check=True)
    windows = target.startswith("windows")
    cross = windows and platform.system() == "Linux"
    options = ["--without-x", "--without-readline", "--disable-openmp", "--enable-xspice",
               "--enable-cider", "--prefix=/opt/backplane-ecad"]
    if windows:
        options.extend(["ac_cv_header__proc_meminfo=no", "LDFLAGS=-static-libgcc"])
    if cross:
        options.append("--host=x86_64-w64-mingw32")
    options.append(f"CFLAGS=-O2 -ffile-prefix-map={src}=.")
    options.append(f"CXXFLAGS=-O2 -ffile-prefix-map={src}=.")
    if target == "darwin-arm64":
        # Apple's system bison 2.3 cannot parse the ngspice grammar.
        tools = [f"/opt/homebrew/opt/{tool}/bin" for tool in ("bison", "flex")]
        os.environ["PATH"] = os.pathsep.join([*tools, os.environ["PATH"]])
    subprocess.run(["bash", "autogen.sh"], cwd=src, check=True)
    subprocess.run(["./configure", *options], cwd=src, check=True)
    make = ["make", "-j" + os.getenv("NGSPICE_JOBS", "8")]
    if cross:
        # cmpp runs on the builder. Upstream gives its host copy Windows
        # libraries and invokes it under two names in the model generator.
        helper = src / "src/xspice/cmpp"
        subprocess.run(["make", "build/cmpp", "cmpp_LDADD="], cwd=helper, check=True)
        (helper / "cmpp").symlink_to("build/cmpp")
    if windows:
        make.extend(["ngspice_LDFLAGS=-all-static", "ISMINGW=1"])
    if target.startswith("linux"):
        # Avoid a dependency on the builder's version of libstdc++.
        compat = src / "compat"
        compat.mkdir()
        archive = subprocess.check_output(["g++", "-print-file-name=libstdc++.a"], text=True).strip()
        (compat / "libstdc++.a").symlink_to(archive)
        flags = f"-L{compat} -static-libgcc -Wl,-z,nopack-relative-relocs"
        if target == "linux-x86_64":
            obj = compat / "compat.o"
            source = Path(__file__).resolve().with_name("ngspice-linux-compat.c")
            subprocess.run(["gcc", "-O2", "-c", source, "-o", obj], check=True)
            flags += f" {obj} -Wl,--wrap=fmod,--wrap=__isoc23_sscanf,--wrap=__isoc23_fscanf"
            flags += ",--wrap=__isoc23_strtol,--wrap=__isoc23_strtoul,--wrap=arc4random"
        make.append("ngspice_LDFLAGS=" + flags)
    subprocess.run(make, cwd=src, check=True)
    package(target, stage, src)
    if not cross:
        subprocess.run([sys.executable, Path(__file__).with_name("test-bundle-ngspice.py"), stage], check=True)


def package(target, stage, src):
    exe = "ngspice.exe" if target.startswith("windows") else "ngspice"
    models = stage / "lib/ngspice"
    licenses = stage / "licenses/ngspice"
    scripts = stage / "share/backplane/spice"
    for folder in (stage / "bin", models, licenses, scripts):
        folder.mkdir(parents=True, exist_ok=True)
    binary = stage / "bin" / ("ngspice_con.exe" if exe.endswith(".exe") else exe)
    shutil.copy2(src / "src" / exe, binary)
    if target.startswith("darwin"):
        # The linker lists where the objects built with debug symbols were, with the builder's home folder.
        subprocess.run(["strip", "-S", binary], check=True)
    check_binary(target, binary)
    commands = ["* Backplane-eCAD XSPICE models"]
    for name in MODELS:
        model = models / (name + ".cm")
        shutil.copy2(src / "src/xspice/icm" / name / model.name, model)
        check_binary(target, model)
        # ngspice expands a variable as one token, even for paths with spaces.
        commands.append(f"codemodel $BP_CM_{name}")
    (scripts / "spinit").write_text("\n".join(commands) + "\n")
    for name in ("COPYING", "AUTHORS"):
        shutil.copy2(src / name, licenses / name)
    (licenses / "SOURCE").write_text(f"ngspice 46\n{URL}\nSHA256 {SHA}\n")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(dir=os.environ.get("BP_TMP")) as tmp:
        build(sys.argv[1], Path(sys.argv[2]).resolve(), Path(tmp).resolve())
