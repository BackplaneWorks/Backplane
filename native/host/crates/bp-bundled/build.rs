//! KiStack's pinned skills (deploy/kistack, deploy/kistack.lock) and Neutron (deploy/neutron) compiled into this crate so hub edits never
//! re-embed or re-hash them.
use std::{env, fs, path::Path};

fn write_if_changed(path: &Path, content: &str) {
    if fs::read_to_string(path).ok().as_deref() == Some(content) {
        return;
    }
    fs::write(path, content).unwrap();
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let root = Path::new(&env::var("CARGO_MANIFEST_DIR").unwrap())
        .join("../../../../deploy")
        .canonicalize()
        .expect("deploy/");
    let lock = root.join("kistack.lock");
    println!("cargo:rerun-if-changed={}", lock.display());
    let text = fs::read_to_string(&lock).expect("deploy/kistack.lock");
    let field = |k: &str| {
        text.lines()
            .filter_map(|l| {
                let mut p = l.split_whitespace();
                (p.next() == Some(k)).then(|| p.next()).flatten()
            })
            .next()
            .unwrap_or_else(|| panic!("deploy/kistack.lock names no {k}"))
            .to_string()
    };
    let src = root.join("kistack");
    let mut files = vec![];
    fn walk(d: &Path, out: &mut Vec<std::path::PathBuf>) {
        println!("cargo:rerun-if-changed={}", d.display());
        let mut es: Vec<_> = fs::read_dir(d)
            .unwrap_or_else(|e| panic!("{}: {e}", d.display()))
            .flatten()
            .map(|e| e.path())
            .collect();
        es.sort();
        for p in es {
            let t = fs::symlink_metadata(&p).unwrap().file_type();
            if t.is_dir() {
                walk(&p, out);
            } else if t.is_file() {
                println!("cargo:rerun-if-changed={}", p.display());
                out.push(p);
            } else {
                panic!("{}: only files and folders in deploy/kistack", p.display());
            }
        }
    }
    walk(&src.join("skills"), &mut files);
    files.push(src.join("LICENSE"));
    println!("cargo:rerun-if-changed={}", src.join("LICENSE").display());
    let mut out = format!(
        "pub const REV: &str = {:?};\npub const TREE: &str = {:?};\n/// (path under the copy, contents, executable)\npub const FILES: &[(&str, &[u8], bool)] = &[\n",
        field("rev"),
        field("skills")
    );
    for p in files {
        let rel = p.strip_prefix(&src).unwrap().to_string_lossy().replace('\\', "/");
        #[cfg(unix)]
        let x = {
            use std::os::unix::fs::PermissionsExt;
            fs::metadata(&p).unwrap().permissions().mode() & 0o111 != 0
        };
        #[cfg(not(unix))]
        let x = rel.ends_with(".sh");
        out.push_str(&format!("    ({rel:?}, include_bytes!({:?}), {x}),\n", p.to_string_lossy()));
    }
    out.push_str("];\n");
    write_if_changed(&Path::new(&env::var("OUT_DIR").unwrap()).join("kistack_files.rs"), &out);

    // Neutron: its program and package, not its tests, project files or bytecode
    let src = root.join("neutron");
    println!("cargo:rerun-if-changed={}", src.join("neutron").display());
    let mut files: Vec<_> = fs::read_dir(src.join("neutron"))
        .expect("deploy/neutron/neutron")
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|x| x == "py" || x == "json" || x == "md"))
        .chain(["cli.py", "LICENSE"].map(|n| src.join(n)))
        .collect();
    files.sort();
    let mut out = "/// (path under the copy, contents)\npub const FILES: &[(&str, &str)] = &[\n".to_string();
    for p in files {
        println!("cargo:rerun-if-changed={}", p.display());
        let rel = p.strip_prefix(&src).unwrap().to_string_lossy().replace('\\', "/");
        out.push_str(&format!("    ({rel:?}, include_str!({:?})),\n", p.to_string_lossy()));
    }
    out.push_str("];\n");
    write_if_changed(&Path::new(&env::var("OUT_DIR").unwrap()).join("neutron_files.rs"), &out);
}
