//! Identify edits to local modules, project config, and lockfiles between compilations.
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

pub fn revision(root: &Path) -> String {
    fn visit(dir: &Path, inputs: &mut Vec<PathBuf>) {
        let Ok(entries) = dir.read_dir() else { return };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.starts_with('.') || matches!(name.as_ref(), "node_modules" | "target" | "dist" | "build" | "mfg") { continue }
            let path = entry.path();
            let Ok(kind) = entry.file_type() else { continue };
            if kind.is_dir() { visit(&path, inputs) }
            else if kind.is_file() && (matches!(path.extension().and_then(|s| s.to_str()), Some("ts" | "tsx" | "mts" | "cts" | "json" | "js" | "jsx" | "mjs" | "cjs"))
                    || matches!(name.as_ref(), "bun.lock" | "yarn.lock" | "pnpm-lock.yaml")) {
                inputs.push(path);
            }
        }
    }
    let mut files = Vec::new();
    visit(root, &mut files);
    files.sort();
    let mut digest = Sha256::new();
    for file in files {
        digest.update(file.as_os_str().as_encoded_bytes());
        digest.update([0]);
        let stamp = super::watch::stamp(&file.to_string_lossy());
        digest.update(stamp.rev.as_bytes());
        digest.update([0]);
    }
    format!("{:x}", digest.finalize())
}

#[cfg(test)]
mod tests {
    #[test]
    fn nested_source_edits_change_the_revision_but_compiler_outputs_do_not() {
        let root = crate::plat::tmp::dir("circuit-inputs");
        std::fs::create_dir(root.join("src")).unwrap();
        std::fs::write(root.join("src/part.tsx"), "first").unwrap();
        let initial = super::revision(&root);
        std::fs::create_dir(root.join("dist")).unwrap();
        std::fs::write(root.join("dist/circuit.json"), "[]").unwrap();
        assert_eq!(super::revision(&root), initial);
        std::fs::write(root.join("src/part.tsx"), "changed").unwrap();
        assert_ne!(super::revision(&root), initial);
        let after_tsx = super::revision(&root);
        std::fs::write(root.join("src/helper.mts"), "export const x = 1;").unwrap();
        let after_mts = super::revision(&root);
        assert_ne!(after_mts, after_tsx);
        std::fs::write(root.join("src/config.cjs"), "module.exports = {};").unwrap();
        assert_ne!(super::revision(&root), after_mts);
    }
}
