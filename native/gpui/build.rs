#[path = "../winres.rs"]
mod winres;
use std::{env, fs, path::PathBuf};
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    // the commit of KiCad Blood the editor is built from: only a KiCad package of the same one is loaded (viewers/kicad_blood_package.rs)
    println!("cargo:rerun-if-changed=Cargo.toml");
    let pin = fs::read_to_string("Cargo.toml").unwrap();
    let pin = pin.lines().find(|l| l.starts_with("kicad-blood-sys = ")).and_then(|l| l.split("rev = \"").nth(1)?.split('"').next()).expect("kicad-blood-sys has no rev in Cargo.toml");
    println!("cargo:rustc-env=BACKPLANE_BLOOD_COMMIT={pin}");
    // the Files rows' drag out to other apps (built on Participant #1's bridges): AppKit's dragging session and the Shell's data object
    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        let source = "src/screens/filesui/drag_mac.m";
        let notify_source = "src/screens/notify_mac.m";
        println!("cargo:rerun-if-changed={source}");
        println!("cargo:rerun-if-changed={notify_source}");
        cc::Build::new().file(source).file(notify_source).flag("-fobjc-arc").compile("bp_files_drag");
        println!("cargo:rustc-link-lib=framework=AppKit");
        println!("cargo:rustc-link-lib=framework=UserNotifications");
    }
    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let source = "src/screens/filesui/drag_win.c";
        println!("cargo:rerun-if-changed={source}");
        cc::Build::new().file(source).compile("bp_files_drag_win");
        for lib in ["shell32", "ole32", "uuid"] { println!("cargo:rustc-link-lib={lib}"); }
    }
    // the cef feature links libcef.so dynamically; the cef crate copies it beside the binary, so find it there (docs/browser-cef.md)
    // (Linux only: Windows finds libcef.dll beside the .exe by itself; macOS loads the framework at run time, viewers/cef.rs)
    if env::var_os("CARGO_FEATURE_CEF").is_some() && env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("linux") {
        println!("cargo:rustc-link-arg-bins=-Wl,-rpath,$ORIGIN");
        let arch = env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();
        if arch == "x86_64" || arch == "aarch64" {
            build_linux_cef_delayload(&arch);
        }
    }
    // Windows (MSVC): libcef.dll is delay-loaded, so a client whose runtime is missing still starts and its Browser tab says why and shows the hub's
    // frames; viewers/cef.rs checks the runtime and argv before any CEF call (a gnullvm cross build, scripts/windows-check.sh, builds without cef)
    if env::var_os("CARGO_FEATURE_CEF").is_some() && env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") && env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        println!("cargo:rustc-link-arg-bin=backplane-gpui=/DELAYLOAD:libcef.dll");
    }
    // Windows: the window's main thread gets an 8 MB stack, as on Linux and macOS (Windows gives 1 MB): a debug build drawing Settings' MCP
    // servers page overflowed 1 MB and closed the window on CI's Windows sizes run (night n1128)
    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        if env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") { println!("cargo:rustc-link-arg-bin=backplane-gpui=/STACK:8388608"); }
        else { println!("cargo:rustc-link-arg-bin=backplane-gpui=-Wl,--stack,8388608"); }
    }
    // Windows: the app's icon as resource 1, the one gpui gives its windows (LoadImageW(module, 1)); also what the taskbar, Alt+Tab and Explorer show;
    // and its VERSIONINFO (native/winres.rs; assets/icon/backplane.ico is made by scripts/icons.sh)
    winres::embed("backplane-gpui.exe", "Backplane");
    let css_path=PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap()).join("../../assets/web/style.css");
    println!("cargo:rerun-if-changed={}",css_path.display());
    let css=fs::read_to_string(css_path).unwrap();
    let mut theme=String::new();
    for (selector, name) in [(":root {","DARK"),("html.light, .app.light, .bub-move.light {","LIGHT")] {
        let block=css.split(selector).nth(1).unwrap().split('}').next().unwrap();
        theme.push_str(&format!("pub const {name}: &[(&str,u32)] = &[\n"));
        for line in block.lines() {
            if let Some((key,value))=line.trim().strip_prefix("--").and_then(|l|l.split_once(": #")) {
                let value=value.trim_end_matches(';');
                if value.len()==6 && value.chars().all(|c|c.is_ascii_hexdigit()) {theme.push_str(&format!("(\"{key}\",0x{value}),\n"));}
            }
        }
        theme.push_str("];\n");
    }
    let theme_path = PathBuf::from(env::var("OUT_DIR").unwrap()).join("theme.rs");
    if fs::read_to_string(&theme_path).ok().as_deref() != Some(theme.as_str()) {
        fs::write(&theme_path, theme).unwrap();
    }
}

/// Linux ELF delay-load trampoline for `libcef.so` (mirrors Windows `/DELAYLOAD:libcef.dll` and macOS
/// runtime framework loading): resolves `cef_*` via `dlopen("libcef.so")` on first Browser tab / CEF
/// helper call so normal desktop sessions never map `libcef.so` (-42 MB RSS).
fn build_linux_cef_delayload(arch: &str) {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let syms_path = manifest_dir.join("cef_delayload_syms.txt");
    println!("cargo:rerun-if-changed={}", syms_path.display());
    let syms_raw = fs::read_to_string(&syms_path).expect("read cef_delayload_syms.txt");
    let syms: Vec<&str> = syms_raw
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && l.starts_with("cef_"))
        .collect();

    let cef_rs = fs::read_to_string(manifest_dir.join("src/viewers/cef.rs")).unwrap_or_default();
    let version = cef_rs
        .lines()
        .find_map(|l| l.strip_prefix("pub const VERSION: &str = \"")?.strip_suffix("\";"))
        .unwrap_or("154.0.34");

    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());
    let c_path = out_dir.join("cef_delayload.c");
    let s_path = out_dir.join("cef_delayload.S");
    let c_obj = out_dir.join("cef_delayload_c.o");
    let s_obj = out_dir.join("cef_delayload_s.o");
    let lib_path = out_dir.join("libcef_delayload.a");

    let c_src = format!(
        r#"#define _GNU_SOURCE
#include <dlfcn.h>
#include <limits.h>
#include <pthread.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

static pthread_mutex_t g_cef_mu = PTHREAD_MUTEX_INITIALIZER;
static void *g_cef_handle = NULL;

static void *try_open(const char *path) {{
    if (!path || !path[0]) return NULL;
    return dlopen(path, RTLD_NOW | RTLD_GLOBAL);
}}

static void *load_libcef(void) {{
    if (g_cef_handle) return g_cef_handle;
    char buf[PATH_MAX];
    const char *env_cef = getenv("BACKPLANE_CEF");
    if (env_cef && env_cef[0]) {{
        snprintf(buf, sizeof(buf), "%s/libcef.so", env_cef);
        if ((g_cef_handle = try_open(buf))) return g_cef_handle;
    }}
    ssize_t n = readlink("/proc/self/exe", buf, sizeof(buf) - 1);
    if (n > 0) {{
        buf[n] = '\0';
        char *slash = strrchr(buf, '/');
        if (slash) {{
            snprintf(slash + 1, sizeof(buf) - (size_t)(slash + 1 - buf), "libcef.so");
            if ((g_cef_handle = try_open(buf))) return g_cef_handle;
        }}
    }}
    const char *xdg = getenv("XDG_CACHE_HOME");
    const char *home = getenv("HOME");
    if (xdg && xdg[0]) {{
        snprintf(buf, sizeof(buf), "%s/backplane/cef-runtime/{version}/libcef.so", xdg);
        if ((g_cef_handle = try_open(buf))) return g_cef_handle;
    }} else if (home && home[0]) {{
        snprintf(buf, sizeof(buf), "%s/.cache/backplane/cef-runtime/{version}/libcef.so", home);
        if ((g_cef_handle = try_open(buf))) return g_cef_handle;
    }}
    g_cef_handle = try_open("libcef.so");
    return g_cef_handle;
}}

void *__bp_cef_resolve(const char *name, void **slot) {{
    void *fn = __atomic_load_n(slot, __ATOMIC_ACQUIRE);
    if (fn) return fn;
    pthread_mutex_lock(&g_cef_mu);
    fn = __atomic_load_n(slot, __ATOMIC_RELAXED);
    if (!fn) {{
        void *h = load_libcef();
        if (!h) {{
            fprintf(stderr, "backplane-gpui: failed to lazy-load libcef.so for %s: %s\n", name, dlerror());
            abort();
        }}
        fn = dlsym(h, name);
        if (!fn) {{
            fprintf(stderr, "backplane-gpui: missing symbol %s in libcef.so: %s\n", name, dlerror());
            abort();
        }}
        __atomic_store_n(slot, fn, __ATOMIC_RELEASE);
    }}
    pthread_mutex_unlock(&g_cef_mu);
    return fn;
}}
"#
    );

    let mut s_src = String::new();
    if arch == "x86_64" {
        s_src.push_str(
            r#".text
.macro CEF_STUB name
.globl \name
.type \name, @function
\name:
    movq .Lptr_\name(%rip), %rax
    testq %rax, %rax
    jnz 1f
    pushq %rdi
    pushq %rsi
    pushq %rdx
    pushq %rcx
    pushq %r8
    pushq %r9
    subq $136, %rsp
    movdqu %xmm0,   0(%rsp)
    movdqu %xmm1,  16(%rsp)
    movdqu %xmm2,  32(%rsp)
    movdqu %xmm3,  48(%rsp)
    movdqu %xmm4,  64(%rsp)
    movdqu %xmm5,  80(%rsp)
    movdqu %xmm6,  96(%rsp)
    movdqu %xmm7, 112(%rsp)
    leaq .Lstr_\name(%rip), %rdi
    leaq .Lptr_\name(%rip), %rsi
    call __bp_cef_resolve
    movdqu   0(%rsp), %xmm0
    movdqu  16(%rsp), %xmm1
    movdqu  32(%rsp), %xmm2
    movdqu  48(%rsp), %xmm3
    movdqu  64(%rsp), %xmm4
    movdqu  80(%rsp), %xmm5
    movdqu  96(%rsp), %xmm6
    movdqu 112(%rsp), %xmm7
    addq $136, %rsp
    popq %r9
    popq %r8
    popq %rcx
    popq %rdx
    popq %rsi
    popq %rdi
1:
    jmp *%rax
.size \name, .-\name
.section .rodata
.Lstr_\name:
    .asciz "\name"
.section .bss
.align 8
.Lptr_\name:
    .quad 0
.text
.endm
"#,
        );
    } else {
        s_src.push_str(
            r#".text
.macro CEF_STUB name
.globl \name
.type \name, @function
\name:
    adrp x16, .Lptr_\name
    ldr x16, [x16, :lo12:.Lptr_\name]
    cbnz x16, 1f
    stp x29, x30, [sp, #-224]!
    stp x0, x1, [sp, #16]
    stp x2, x3, [sp, #32]
    stp x4, x5, [sp, #48]
    stp x6, x7, [sp, #64]
    str x8, [sp, #80]
    stp q0, q1, [sp, #96]
    stp q2, q3, [sp, #128]
    stp q4, q5, [sp, #160]
    stp q6, q7, [sp, #192]
    adrp x0, .Lstr_\name
    add x0, x0, :lo12:.Lstr_\name
    adrp x1, .Lptr_\name
    add x1, x1, :lo12:.Lptr_\name
    bl __bp_cef_resolve
    mov x16, x0
    ldp q0, q1, [sp, #96]
    ldp q2, q3, [sp, #128]
    ldp q4, q5, [sp, #160]
    ldp q6, q7, [sp, #192]
    ldr x8, [sp, #80]
    ldp x6, x7, [sp, #64]
    ldp x4, x5, [sp, #48]
    ldp x2, x3, [sp, #32]
    ldp x0, x1, [sp, #16]
    ldp x29, x30, [sp], #224
1:
    br x16
.size \name, .-\name
.section .rodata
.Lstr_\name:
    .asciz "\name"
.section .bss
.align 8
.Lptr_\name:
    .quad 0
.text
.endm
"#,
        );
    }
    for sym in &syms {
        s_src.push_str(&format!("CEF_STUB {sym}\n"));
    }
    s_src.push_str(".section .note.GNU-stack,\"\",@progbits\n");

    if fs::read_to_string(&c_path).ok().as_deref() != Some(c_src.as_str()) {
        fs::write(&c_path, &c_src).unwrap();
    }
    if fs::read_to_string(&s_path).ok().as_deref() != Some(s_src.as_str()) {
        fs::write(&s_path, &s_src).unwrap();
    }

    let cc = env::var("CC").unwrap_or_else(|_| "cc".to_string());
    let run = |prog: &str, args: &[&str]| {
        let st = std::process::Command::new(prog).args(args).status().expect(prog);
        assert!(st.success(), "{prog} {args:?} failed with {st}");
    };
    run(&cc, &["-O2", "-fPIC", "-c", c_path.to_str().unwrap(), "-o", c_obj.to_str().unwrap()]);
    run(&cc, &["-fPIC", "-c", s_path.to_str().unwrap(), "-o", s_obj.to_str().unwrap()]);
    run("ar", &["rcs", lib_path.to_str().unwrap(), c_obj.to_str().unwrap(), s_obj.to_str().unwrap()]);

    println!("cargo:rustc-link-search=native={}", out_dir.display());
    println!("cargo:rustc-link-lib=static=cef_delayload");
    println!("cargo:rustc-link-arg-bins=-Wl,--as-needed");
    println!("cargo:rustc-link-arg-bins=-ldl");
}
