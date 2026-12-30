#!/bin/sh
# Regression tests for scripts/check-linux-archive.sh: verifies both lazy-loaded (cef_delayload) and direct-linked
# Linux archives pass, and broken archives (no cef feature, missing $ORIGIN, symlinked/incomplete/external libcef.so) fail.
set -eu
here=$(cd "$(dirname "$0")/../.." && pwd)
check="$here/scripts/check-linux-archive.sh"
[ -f "$here/scripts/lib-bptmp.sh" ] && . "$here/scripts/lib-bptmp.sh"
fail() { echo "FAIL: $*" >&2; exit 1; }
command -v cc >/dev/null && command -v readelf >/dev/null || { echo "check_linux_archive_test: skipped (no cc or readelf)"; exit 0; }
T=$(realpath "$(mktemp -d "${BP_TMP:-${TMPDIR:-/tmp}}/bp-archcheck-test.XXXXXX")")
trap 'rm -rf "$T"' EXIT

# Minimal shared library exporting the CEF entrypoints checked by check-linux-archive.sh.
cat > "$T/libcef.c" <<'EOF'
const char *cef_api_hash(int version, int entry) { (void)version; (void)entry; return "test"; }
int cef_initialize(void *a, void *s, void *app, void *w) { (void)a; (void)s; (void)app; (void)w; return 1; }
int cef_execute_process(void *a, void *app, void *w) { (void)a; (void)app; (void)w; return -1; }
EOF
cc -shared -fPIC -s -Wl,-soname,libcef.so "$T/libcef.c" -o "$T/libcef.so"

# Shared library missing cef_initialize.
cat > "$T/libcef_nosym.c" <<'EOF'
const char *cef_api_hash(int version, int entry) { (void)version; (void)entry; return "test"; }
int cef_execute_process(void *a, void *app, void *w) { (void)a; (void)app; (void)w; return -1; }
EOF
cc -shared -fPIC -s -Wl,-soname,libcef.so "$T/libcef_nosym.c" -o "$T/libcef_nosym.so"

# Shared library with a missing transitive system dependency (simulates a minimal build container).
cat > "$T/dep.c" <<'EOF'
int bp_fake_host_dep(void) { return 7; }
EOF
cat > "$T/libcef_missdep.c" <<'EOF'
extern int bp_fake_host_dep(void);
const char *cef_api_hash(int version, int entry) { (void)version; (void)entry; return bp_fake_host_dep() ? "test" : ""; }
int cef_initialize(void *a, void *s, void *app, void *w) { (void)a; (void)s; (void)app; (void)w; return 1; }
int cef_execute_process(void *a, void *app, void *w) { (void)a; (void)app; (void)w; return -1; }
EOF
cc -shared -fPIC -Wl,-soname,libbp_missing_host_dep.so.99 "$T/dep.c" -o "$T/libbp_missing_host_dep.so.99"
cc -shared -fPIC -s -Wl,-soname,libcef.so "$T/libcef_missdep.c" -L"$T" -l:libbp_missing_host_dep.so.99 -o "$T/libcef_missdep.so"
rm -f "$T/libbp_missing_host_dep.so.99"

# Lazy-loaded client mimicking native/gpui/build.rs (cef_delayload) + viewers/cef.rs subprocess().
cat > "$T/gpui_lazy.c" <<'EOF'
#define _GNU_SOURCE
#include <dlfcn.h>
#include <limits.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

static void *load_libcef(void) {
    char buf[PATH_MAX];
    const char *env_cef = getenv("BACKPLANE_CEF");
    if (env_cef && env_cef[0]) {
        snprintf(buf, sizeof(buf), "%s/libcef.so", env_cef);
        void *h = dlopen(buf, RTLD_NOW | RTLD_GLOBAL);
        if (h) return h;
    }
    ssize_t n = readlink("/proc/self/exe", buf, sizeof(buf) - 1);
    if (n > 0) {
        buf[n] = '\0';
        char *slash = strrchr(buf, '/');
        if (slash) {
            snprintf(slash + 1, sizeof(buf) - (size_t)(slash + 1 - buf), "libcef.so");
            void *h = dlopen(buf, RTLD_NOW | RTLD_GLOBAL);
            if (h) return h;
        }
    }
    return dlopen("libcef.so", RTLD_NOW | RTLD_GLOBAL);
}

int main(int argc, char **argv) {
    for (int i = 1; i < argc; i++) {
        if (strncmp(argv[i], "--type=", 7) == 0) {
            void *h = load_libcef();
            if (!h) {
                fprintf(stderr, "backplane-gpui: failed to lazy-load libcef.so for %s: %s\n", "cef_api_hash", dlerror());
                abort();
            }
            const char *(*fn)(int, int) = dlsym(h, "cef_api_hash");
            if (!fn) {
                fprintf(stderr, "backplane-gpui: missing symbol %s in libcef.so: %s\n", "cef_api_hash", dlerror());
                abort();
            }
            (void)fn(15400, 0);
            return 6;
        }
    }
    return 3;
}
EOF
cc -O2 "$T/gpui_lazy.c" -Wl,-rpath,'$ORIGIN' -ldl -o "$T/gpui_lazy"
strip --strip-all "$T/gpui_lazy"

# Lazy-loaded binary without $ORIGIN runpath.
cc -O2 "$T/gpui_lazy.c" -ldl -o "$T/gpui_no_rpath"
strip --strip-all "$T/gpui_no_rpath"

# Lazy-loaded binary that loads an external libcef.so instead of the archive's own.
mkdir -p "$T/ext"
cp "$T/libcef.so" "$T/ext/libcef.so"
cat > "$T/gpui_ext.c" <<EOF
#include <dlfcn.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
int main(int argc, char **argv) {
    if (argc > 1 && strncmp(argv[1], "--type=", 7) == 0) {
        void *h = dlopen("$T/ext/libcef.so", RTLD_NOW | RTLD_GLOBAL);
        if (!h) { fprintf(stderr, "backplane-gpui: failed to lazy-load libcef.so for %s: %s\n", "cef_api_hash", dlerror()); abort(); }
        if (!dlsym(h, "cef_api_hash")) { fprintf(stderr, "backplane-gpui: missing symbol %s in libcef.so: %s\n", "cef_api_hash", dlerror()); abort(); }
        return 6;
    }
    return 3;
}
EOF
cc -O2 "$T/gpui_ext.c" -Wl,-rpath,'$ORIGIN' -ldl -o "$T/gpui_ext"
strip --strip-all "$T/gpui_ext"

# Lazy-loaded binary that looks up a symbol missing from libcef.so.
cat > "$T/gpui_badsym.c" <<'EOF'
#include <dlfcn.h>
#include <limits.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>
int main(int argc, char **argv) {
    if (argc > 1 && strncmp(argv[1], "--type=", 7) == 0) {
        char buf[PATH_MAX];
        ssize_t n = readlink("/proc/self/exe", buf, sizeof(buf) - 1);
        buf[n] = '\0';
        snprintf(strrchr(buf, '/') + 1, sizeof(buf) - (size_t)(strrchr(buf, '/') + 1 - buf), "libcef.so");
        void *h = dlopen(buf, RTLD_NOW | RTLD_GLOBAL);
        if (!h) { fprintf(stderr, "backplane-gpui: failed to lazy-load libcef.so for %s: %s\n", "cef_missing_fn", dlerror()); abort(); }
        if (!dlsym(h, "cef_missing_fn")) { fprintf(stderr, "backplane-gpui: missing symbol %s in libcef.so: %s\n", "cef_missing_fn", dlerror()); abort(); }
        return 6;
    }
    return 3;
}
EOF
cc -O2 "$T/gpui_badsym.c" -Wl,-rpath,'$ORIGIN' -ldl -o "$T/gpui_badsym"
strip --strip-all "$T/gpui_badsym"

# Direct-linked binary (NEEDED [libcef.so] + RUNPATH $ORIGIN).
cat > "$T/gpui_direct.c" <<'EOF'
extern const char *cef_api_hash(int, int);
int main(void) { return cef_api_hash(15400, 0) == 0; }
EOF
cc -O2 "$T/gpui_direct.c" -L"$T" -Wl,--no-as-needed -lcef -Wl,-rpath,'$ORIGIN' -o "$T/gpui_direct"
strip --strip-all "$T/gpui_direct"

# Binary built without --features cef.
cat > "$T/gpui_nocef.c" <<'EOF'
int main(void) { return 3; }
EOF
cc -O2 "$T/gpui_nocef.c" -o "$T/gpui_nocef"
strip --strip-all "$T/gpui_nocef"

# Minimal SexyRendr shared lib and binary with $ORIGIN/sexcrandr-lib RPATH.
cat > "$T/libwgpu.c" <<'EOF'
int wgpu_stub(void) { return 1; }
EOF
cc -shared -fPIC -s -Wl,-soname,libwgpu_native.so "$T/libwgpu.c" -o "$T/libwgpu_native.so"
cat > "$T/sexcrandr.c" <<'EOF'
extern int wgpu_stub(void);
int main(void) { return wgpu_stub() == 0; }
EOF
cc -O2 "$T/sexcrandr.c" -L"$T" -Wl,--no-as-needed -lwgpu_native -Wl,--disable-new-dtags,-rpath,'$ORIGIN/sexcrandr-lib' -o "$T/sexcrandr_ok"
strip --strip-all "$T/sexcrandr_ok"
cc -O2 "$T/sexcrandr.c" -L"$T" -Wl,--no-as-needed -lwgpu_native -o "$T/sexcrandr_norpath"
strip --strip-all "$T/sexcrandr_norpath"

make_archive() { # $1 out.tar.gz, $2 gpui bin, $3 libcef.so (or symlink target with "link:" prefix)
  d="$T/pkg"; rm -rf "$d"; mkdir -p "$d/locales" "$d/sexcrandr-lib" "$d/sexcrandr-assets/shaders" "$d/sexcrandr-py"
  cp "$2" "$d/backplane-gpui"; chmod +x "$d/backplane-gpui"
  cp "$T/sexcrandr_ok" "$d/backplane-sexcrandr"; chmod +x "$d/backplane-sexcrandr"
  cp "$T/libwgpu_native.so" "$d/sexcrandr-lib/libwgpu_native.so"
  echo x > "$d/sexcrandr-assets/shaders/pathtrace.wgsl"
  echo '{}' > "$d/sexcrandr-assets/ui_schema.json"
  echo x > "$d/sexcrandr-py/cli.py"
  case "$3" in
    link:*) ln -s "${3#link:}" "$d/libcef.so" ;;
    *) cp "$3" "$d/libcef.so" ;;
  esac
  for f in icudtl.dat resources.pak chrome_100_percent.pak chrome_200_percent.pak v8_context_snapshot.bin; do
    echo x > "$d/$f"
  done
  echo x > "$d/locales/en-US.pak"
  i=1; while [ $i -le 20 ]; do echo x > "$d/locales/loc-$i.pak"; i=$((i + 1)); done
  tar -C "$d" -czf "$1" .
}

# 1. Stripped lazy-loaded archive passes even with decoy LD_LIBRARY_PATH and BACKPLANE_CEF in caller env.
make_archive "$T/lazy.tar.gz" "$T/gpui_lazy" "$T/libcef.so"
out=$(LD_LIBRARY_PATH="$T/ext" BACKPLANE_CEF="$T/ext" sh "$check" "$T/lazy.tar.gz" 2>&1) || fail "lazy archive rejected: $out"
echo "$out" | grep -q 'libcef\.so (lazy)' || fail "expected lazy mode in ok output ($out)"

# 2. Direct-linked archive still passes.
make_archive "$T/direct.tar.gz" "$T/gpui_direct" "$T/libcef.so"
out=$(LD_LIBRARY_PATH="$T/ext" sh "$check" "$T/direct.tar.gz" 2>&1) || fail "direct archive rejected: $out"
echo "$out" | grep -q 'libcef\.so (direct)' || fail "expected direct mode in ok output ($out)"

# 3. Minimal build host missing a transitive dep of libcef.so still verifies archive path resolution and passes.
make_archive "$T/missdep.tar.gz" "$T/gpui_lazy" "$T/libcef_missdep.so"
out=$(sh "$check" "$T/missdep.tar.gz" 2>&1) || fail "lazy archive with missing host dep rejected: $out"

# 4. Binary built without cef feature fails.
make_archive "$T/nocef.tar.gz" "$T/gpui_nocef" "$T/libcef.so"
if out=$(sh "$check" "$T/nocef.tar.gz" 2>&1); then fail "accepted binary without cef feature"; fi
echo "$out" | grep -q 'built without the cef feature' || fail "missing cef-feature error ($out)"

# 5. Missing $ORIGIN runpath fails.
make_archive "$T/norpath.tar.gz" "$T/gpui_no_rpath" "$T/libcef.so"
if out=$(sh "$check" "$T/norpath.tar.gz" 2>&1); then fail "accepted binary without \$ORIGIN runpath"; fi
echo "$out" | grep -q '\$ORIGIN runpath' || fail "missing runpath error ($out)"

# 6. Symlinked libcef.so fails.
make_archive "$T/symlink.tar.gz" "$T/gpui_lazy" "link:$T/ext/libcef.so"
if out=$(sh "$check" "$T/symlink.tar.gz" 2>&1); then fail "accepted symlinked libcef.so"; fi
echo "$out" | grep -q 'libcef\.so is a link' || fail "missing symlink error ($out)"

# 7. libcef.so missing exported CEF symbol fails.
make_archive "$T/nosym.tar.gz" "$T/gpui_lazy" "$T/libcef_nosym.so"
if out=$(sh "$check" "$T/nosym.tar.gz" 2>&1); then fail "accepted libcef.so missing cef_initialize"; fi
echo "$out" | grep -q 'does not export cef_initialize' || fail "missing symbol export error ($out)"

# 8. Lazy loader opening an external libcef.so outside the archive fails.
make_archive "$T/ext.tar.gz" "$T/gpui_ext" "$T/libcef.so"
if out=$(sh "$check" "$T/ext.tar.gz" 2>&1); then fail "accepted lazy loader using external libcef.so"; fi
echo "$out" | grep -q "not the archive's own" || fail "missing external-libcef error ($out)"

# 9. Runtime missing-symbol failure in lazy loader fails.
make_archive "$T/badsym.tar.gz" "$T/gpui_badsym" "$T/libcef.so"
if out=$(sh "$check" "$T/badsym.tar.gz" 2>&1); then fail "accepted lazy loader failing dlsym"; fi
echo "$out" | grep -q 'failed' || fail "missing lazy-load failure error ($out)"

# 10. Reject loose fonts and unstripped libraries, then stage the same files as a release.
make_archive "$T/base.tar.gz" "$T/gpui_lazy" "$T/libcef.so"
mkdir -p "$d/assets/fonts/noto-sans-cjk-jp" "$d/assets/fonts/jetbrains-mono"
touch "$d/assets/fonts/noto-sans-cjk-jp/test.otf" "$d/assets/fonts/jetbrains-mono/test.ttf"
echo notice > "$d/assets/fonts/noto-sans-cjk-jp/OFL.txt"
cc -shared -fPIC -g "$T/libcef.c" -o "$d/libvk_swiftshader.so"
cp "$d/libvk_swiftshader.so" "$d/libvulkan.so.1"
tar -C "$d" -czf "$T/untrimmed.tar.gz" .
if out=$(sh "$check" "$T/untrimmed.tar.gz" 2>&1); then fail "accepted untrimmed archive"; fi
for reason in 'libvk_swiftshader.so is unstripped' 'libvulkan.so.1 is unstripped' test.otf test.ttf; do
  echo "$out" | grep -Fq "$reason" || fail "missing $reason ($out)"
done
stage="$T/stage"
"$here/scripts/cef-runtime-files.sh" "$d" "$stage" linux
"$here/scripts/stage-assets.sh" "$d/assets" "$stage"
[ -s "$stage/assets/fonts/noto-sans-cjk-jp/OFL.txt" ] || fail "dropped the font notice"
[ -f "$d/assets/fonts/noto-sans-cjk-jp/test.otf" ] || fail "removed a source font"
cp "$d/backplane-gpui" "$stage/"
cp "$d/backplane-sexcrandr" "$stage/"
cp -a "$d/sexcrandr-lib" "$d/sexcrandr-assets" "$d/sexcrandr-py" "$stage/"
for lib in libvk_swiftshader.so libvulkan.so.1; do
  [ -s "$stage/$lib" ] || fail "dropped $lib"
  readelf -SW "$d/$lib" | grep -q '\.debug_info' || fail "stripped the source $lib"
done
tar -C "$stage" -czf "$T/trimmed.tar.gz" .
out=$(sh "$check" "$T/trimmed.tar.gz" 2>&1) || fail "staged archive rejected: $out"

# 11. Missing backplane-sexcrandr or missing $ORIGIN/sexcrandr-lib rpath fails.
make_archive "$T/nosexcrandr.tar.gz" "$T/gpui_lazy" "$T/libcef.so"
rm -f "$d/backplane-sexcrandr"
tar -C "$d" -czf "$T/nosexcrandr.tar.gz" .
if out=$(sh "$check" "$T/nosexcrandr.tar.gz" 2>&1); then fail "accepted archive missing backplane-sexcrandr"; fi
echo "$out" | grep -q 'backplane-sexcrandr missing' || fail "missing sexcrandr error ($out)"

make_archive "$T/sexc_norpath.tar.gz" "$T/gpui_lazy" "$T/libcef.so"
cp "$T/sexcrandr_norpath" "$d/backplane-sexcrandr"
tar -C "$d" -czf "$T/sexc_norpath.tar.gz" .
if out=$(sh "$check" "$T/sexc_norpath.tar.gz" 2>&1); then fail "accepted backplane-sexcrandr without \$ORIGIN/sexcrandr-lib rpath"; fi
echo "$out" | grep -q 'sexcrandr-lib rpath' || fail "missing sexcrandr rpath error ($out)"

make_archive "$T/sexc_symlink.tar.gz" "$T/gpui_lazy" "$T/libcef.so"
ln -s libwgpu_native.so "$d/sexcrandr-lib/liboidn_link.so"
tar -C "$d" -czf "$T/sexc_symlink.tar.gz" .
if out=$(sh "$check" "$T/sexc_symlink.tar.gz" 2>&1); then fail "accepted symlink inside sexcrandr-lib"; fi
echo "$out" | grep -q 'sexcrandr-lib contains symlinks' || fail "missing sexcrandr-lib symlink error ($out)"

echo "check_linux_archive_test: ok"
