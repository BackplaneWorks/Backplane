//! STEP meshes shared by the viewer, read-ahead and still renders.
use super::{in_dir, revision, stepglb};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex, Weak};

// Keep the bundled converter and mesh recipe in the key. A stale mesh can
// otherwise outlive a converter upgrade indefinitely, even across worktrees.
static CONVERTER: LazyLock<[u8; 32]> = LazyLock::new(|| {
    let mut h = Sha256::new();
    h.update(include_bytes!("../../../../step2glb/step2glb.cpp"));
    h.update(include_bytes!("../../files/scripts/freecad_gui.py"));
    h.update(include_bytes!("../../files/scripts/freecad_console.py"));
    h.finalize().into()
});

type Keys = HashMap<(String, String), [u8; 32]>;
static KEYS: LazyLock<Mutex<Keys>> = LazyLock::new(Default::default);

fn digest(path: &str) -> Option<[u8; 32]> {
    let at = (path.to_owned(), revision(path));
    if at.1.is_empty() {
        return None;
    }
    if let Some(key) = KEYS.lock().unwrap_or_else(|e| e.into_inner()).get(&at) {
        return Some(*key);
    }
    // Bound scratch space even for assemblies hundreds of megabytes long.
    let mut file = std::fs::File::open(path).ok()?;
    let mut hash = Sha256::new();
    std::io::copy(&mut file, &mut hash).ok()?;
    if revision(path) != at.1 {
        return None;
    }
    let key = hash.finalize().into();
    let mut keys = KEYS.lock().unwrap_or_else(|e| e.into_inner());
    if keys.len() >= 4096 {
        keys.clear()
    }
    keys.insert(at, key);
    Some(key)
}

pub(super) fn model(dir: &str, path: &str, detail: stepglb::Detail) -> Option<String> {
    let mut key = Sha256::new();
    key.update(*CONVERTER);
    key.update(digest(path)?);
    key.update([stepglb::flat() as u8]);
    key.update(detail.args().join(" "));
    let suffix = if detail.fine.is_some() {
        "fine"
    } else {
        "normal"
    };
    Some(in_dir(
        dir,
        &format!("step8-{:x}.{suffix}.glb", key.finalize()),
    ))
}

// Wait only on the identical mesh. A failed producer leaves no file, so
// another caller (possibly with a different available tool) can retry.
type Gates = HashMap<String, Weak<Mutex<()>>>;
static GATES: LazyLock<Mutex<Gates>> = LazyLock::new(Default::default);

pub(super) fn produce<T>(out: &str, make: impl FnOnce() -> T) -> Option<T> {
    if stepglb::have(out) {
        return None;
    }
    let gate = {
        let mut gates = GATES.lock().unwrap_or_else(|e| e.into_inner());
        gates.retain(|_, g| g.strong_count() != 0);
        let entry = gates.entry(out.to_owned()).or_default();
        entry.upgrade().unwrap_or_else(|| {
            let gate = Arc::new(Mutex::new(()));
            *entry = Arc::downgrade(&gate);
            gate
        })
    };
    let _guard = gate.lock().unwrap_or_else(|e| e.into_inner());
    (!stepglb::have(out)).then(make)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copies_share_a_mesh_but_edits_and_detail_changes_do_not() {
        let dir = crate::plat::tmp::dir("step-key");
        let a = dir.join("a.step");
        let b = dir.join("b.stp");
        std::fs::write(&a, b"first").unwrap();
        std::fs::copy(&a, &b).unwrap();
        let key = |p: &std::path::Path, d| model("", p.to_str().unwrap(), d).unwrap();
        let first = key(&a, stepglb::NORMAL);
        assert_eq!(first, key(&b, stepglb::NORMAL));
        assert_ne!(first, key(&a, stepglb::Detail::refined([0.; 6])));
        assert_ne!(
            key(&a, stepglb::Detail::refined([1.; 6])),
            key(&a, stepglb::Detail::refined([0.; 6]))
        );
        let replacement = dir.join("replacement");
        std::fs::write(&replacement, b"other").unwrap();
        std::fs::rename(replacement, &a).unwrap();
        assert_ne!(first, key(&a, stepglb::NORMAL));
    }

    #[test]
    fn concurrent_misses_publish_once_and_failure_can_retry() {
        let dir = crate::plat::tmp::dir("step-gate");
        let out = dir.join("part.glb");
        let out = out.to_str().unwrap();
        assert_eq!(produce(out, || false), Some(false));
        let start = std::sync::Barrier::new(6);
        std::thread::scope(|s| {
            let jobs: Vec<_> = (0..6)
                .map(|_| {
                    s.spawn(|| {
                        start.wait();
                        produce(out, || std::fs::write(out, b"model").unwrap())
                    })
                })
                .collect();
            assert_eq!(
                jobs.into_iter().filter_map(|j| j.join().unwrap()).count(),
                1
            );
        });
    }
}
