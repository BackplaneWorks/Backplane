//! Hub-private index for Python's content-addressed cache. Only index a successful
//! prepare, never discover manifests by scanning a project-controlled folder.
use bp_plat::plat::{file_stamp, FileStamp as Stamp};
use serde_json::Value;
use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

#[derive(PartialEq, serde::Serialize, serde::Deserialize)]
pub(super) struct Key(PathBuf, PathBuf, PathBuf, String, Vec<(String, String)>);

#[derive(serde::Serialize, serde::Deserialize)]
struct Entry {
    key: Key,
    files: Vec<(PathBuf, Stamp)>,
    summary: Value,
    /// A forced preparation began: never used again, and still what the board is compared with (`current`) until the new one is there. One that
    /// fails or is cancelled is no change of the board.
    #[serde(skip)]
    spent: std::sync::atomic::AtomicBool,
}

static RECENT: Mutex<VecDeque<Arc<Entry>>> = Mutex::new(VecDeque::new());

// Only opaque revisions cross data/1. Use the exact dependencies of the
// prepared frame, even if another save lands during GPU rendering.
fn revision(files: &[(PathBuf, Stamp)]) -> String {
    use sha2::{Digest, Sha256};
    hex::encode(Sha256::digest(
        serde_json::to_vec(files).unwrap_or_default(),
    ))
}

pub(crate) fn current(home: &Path, pcb: &Path) -> std::io::Result<String> {
    let entry = RECENT
        .lock()
        .unwrap()
        .iter()
        .find(|e| e.key.0 == home && e.key.2 == pcb)
        .cloned();
    let Some(entry) = entry else {
        let fab = pcb.with_extension("fab.json");
        let stamp = file_stamp(&fab)?;
        return Ok(revision(&[(pcb.into(), file_stamp(pcb)?), (fab, stamp)]));
    };
    // The steady-state check only stats files. Avoid copying a board's
    // model list or hashing it again unless something actually changed.
    let mut changed = None;
    for (i, (path, expected)) in entry.files.iter().enumerate() {
        let actual = file_stamp(path)?;
        if actual != *expected {
            changed.get_or_insert_with(|| entry.files.clone())[i].1 = actual;
        }
    }
    Ok(match changed {
        Some(files) => revision(&files),
        None => entry.summary["revision"].as_str().unwrap_or_default().to_owned(),
    })
}

impl Key {
    /// `models`: the model folders the scene is made with. One made before they were found is not this one.
    pub(super) fn new(home: &Path, cli: &Path, pcb: &Path, kicad: &str, models: &[(String, String)]) -> Self {
        Self(home.into(), cli.into(), pcb.into(), kicad.into(), models.into())
    }

    fn index_path(&self) -> Option<PathBuf> {
        use sha2::{Digest, Sha256};
        let digest = Sha256::digest(serde_json::to_vec(self).ok()?);
        Some(
            self.0
                // Older entries never watched the board's fabrication options.
                .join("cache/sexcrandr/v5")
                .join(format!("{digest:x}.json")),
        )
    }

    pub(super) fn lookup(&self, force: bool) -> Option<Value> {
        let entry = {
            let mut index = RECENT.lock().ok()?;
            if force {
                if let Some(e) = index.iter().find(|e| e.key == *self) {
                    e.spent.store(true, std::sync::atomic::Ordering::Relaxed);
                }
                if let Some(path) = self.index_path() {
                    let _ = std::fs::remove_file(path);
                }
                return None;
            }
            if let Some(entry) = index.iter().find(|e| e.key == *self) {
                if entry.spent.load(std::sync::atomic::Ordering::Relaxed) {
                    return None;
                }
                entry.clone()
            } else {
                let bytes = std::fs::read(self.index_path()?).ok()?;
                let saved: Entry = serde_json::from_slice(&bytes).ok()?;
                if saved.key != *self || saved.summary["schema"] != 4 || saved.files.is_empty() {
                    return None;
                }
                let entry = Arc::new(saved);
                index.push_front(entry.clone());
                index.truncate(32);
                entry
            }
        };
        if entry
            .files
            .iter()
            .all(|(path, expected)| file_stamp(path).ok() == Some(*expected))
        {
            return Some(entry.summary.clone());
        }
        None
    }

    pub(super) fn remember(self, mut summary: Value) -> Value {
        let inputs = summary["inputs"].take();
        let assets = summary["assets"].take();
        if let Some(files) = self.dependencies(&summary, inputs, assets) {
            // The desktop can safely remap the same parked surface while
            // its new scene request is being validated by the hub.
            summary["revision"] = Value::String(revision(&files));
            summary["dependencies"] = serde_json::json!(files);
            if let Ok(mut index) = RECENT.lock() {
                index.retain(|e| e.key != self);
                let entry = Arc::new(Entry {
                    key: self,
                    files,
                    summary: summary.clone(),
                    spent: Default::default(),
                });
                if let (Some(path), Ok(bytes)) =
                    (entry.key.index_path(), serde_json::to_vec(&*entry))
                {
                    let _ = crate::ckpt::write_atomic(&path, &[&bytes]);
                }
                index.push_front(entry);
                index.truncate(32);
            }
        }
        summary
    }

    fn dependencies(
        &self,
        summary: &Value,
        inputs: Value,
        assets: Value,
    ) -> Option<Vec<(PathBuf, Stamp)>> {
        let board = crate::plat::fs::canonicalize(&self.2).ok()?;
        let scene = Path::new(summary["scene_json"].as_str()?);
        let dir = scene.parent()?;
        if summary["schema"] != 4
            || !dir.starts_with(board.parent()?.join(".kicad-mcp/sexcrandr"))
            || inputs.get(board.to_str()?)?.is_null()
        {
            return None;
        }
        let mut files = vec![];
        for (path, value) in inputs.as_object()? {
            let actual = file_stamp(Path::new(path)).ok()?;
            let matched = if value.is_null() {
                actual.is_none()
            } else if let Ok(full) = serde_json::from_value::<(u64, u64, u64, i64, i64)>(value.clone()) {
                actual == Some(full)
            } else {
                let legacy: (u64, u64) = serde_json::from_value(value.clone()).ok()?;
                actual.map(|t| (t.0, t.1)) == Some(legacy)
            };
            if !matched {
                return None;
            }
            files.push((path.into(), actual));
        }
        let mut outputs = vec![self.1.clone(), scene.into()];
        for name in assets.as_array()? {
            let name = name.as_str()?;
            if Path::new(name).file_name()?.to_str()? != name {
                return None;
            }
            outputs.push(dir.join(name));
        }
        for path in outputs {
            let st = file_stamp(&path).ok()??;
            files.push((path, Some(st)));
        }
        Some(files)
    }
}

#[test]
fn index_rejects_changed_models_missing_assets_and_force() {
    use std::fs;
    let root = crate::plat::tmp::dir("studio-index");
    let dir = root.join(".kicad-mcp/sexcrandr/test");
    fs::create_dir_all(&dir).unwrap();
    let root = crate::plat::fs::canonicalize(&*root).unwrap();
    let dir = crate::plat::fs::canonicalize(&dir).unwrap();
    let board = root.join("test.kicad_pcb");
    let fab = root.join("test.fab.json");
    let model = root.join("model.step");
    let scene = dir.join("scene.json");
    let glb = dir.join("board.glb");
    for path in [&board, &scene, &glb] {
        fs::write(path, b"test").unwrap();
    }
    let key = || Key::new(&root, &board, &board, "", &[]);
    let summary = serde_json::json!({
        "inputs": {
            (board.to_str().unwrap()): file_stamp(&board).unwrap().map(|t| (t.0, t.1)),
            (model.to_str().unwrap()): null,
            (fab.to_str().unwrap()): null,
        },
        "scene_json":scene, "assets":["board.glb"], "schema":4
    });
    let cold = current(&root, &board).unwrap();
    fs::write(&fab, b"{}").unwrap();
    assert_ne!(current(&root, &board).unwrap(), cold);
    fs::remove_file(&fab).unwrap();
    let prepared = key().remember(summary.clone());
    let initial = current(&root, &board).unwrap();
    assert_eq!(prepared["revision"], initial);
    assert!(key().lookup(false).is_some());
    let models = [("KICAD10_3DMODEL_DIR".to_string(), "/models".to_string())];
    assert!(Key::new(&root, &board, &board, "", &models).lookup(false).is_none(), "made without the models");
    // Simulate a restarted hub, then invalidate both tiers.
    RECENT.lock().unwrap().retain(|e| e.key != key());
    assert!(key().lookup(false).is_some());
    fs::write(&fab, b"{}").unwrap();
    assert_ne!(current(&root, &board).unwrap(), initial);
    assert!(key().lookup(false).is_none());
    let mut with_fab = summary.clone();
    with_fab["inputs"][fab.to_str().unwrap()] = serde_json::json!(file_stamp(&fab).unwrap());
    key().remember(with_fab.clone());
    assert!(key().lookup(false).is_some());
    // Atomic replacement of .fab.json preserving size and mtime must invalidate
    // both cached lookups and a racing remember() using the pre-replace stamp.
    let fab_staged = root.join("fab.staged");
    fs::write(&fab_staged, b"[]").unwrap();
    let fab_when = fab.metadata().unwrap().modified().unwrap();
    fs::File::options()
        .write(true)
        .open(&fab_staged)
        .unwrap()
        .set_modified(fab_when)
        .unwrap();
    fs::rename(fab_staged, &fab).unwrap();
    assert!(key().lookup(false).is_none());
    let raced = key().remember(with_fab);
    assert!(raced["revision"].is_null());
    assert!(key().lookup(false).is_none());
    fs::write(&fab, br#"{"kind":"pcb"}"#).unwrap();
    assert!(key().lookup(false).is_none());
    fs::remove_file(&fab).unwrap();
    assert!(key().lookup(false).is_none());
    key().remember(summary.clone());
    #[cfg(unix)]
    {
        let other = root.join("other.fab.json");
        fs::write(&other, br#"{"kind":"pcb"}"#).unwrap();
        std::os::unix::fs::symlink(&other, &fab).unwrap();
        assert!(key().lookup(false).is_some());
        fs::remove_file(&fab).unwrap();
        std::os::unix::fs::symlink(&fab, &fab).unwrap();
        assert!(key().lookup(false).is_some());
        fs::remove_file(&fab).unwrap();
    }
    assert!(key().lookup(true).is_none());
    assert!(key().lookup(false).is_none());
    assert_eq!(current(&root, &board).unwrap(), initial, "a refresh is no change of the board");
    key().remember(summary);
    fs::write(&model, b"new").unwrap();
    assert_ne!(current(&root, &board).unwrap(), initial);
    assert!(key().lookup(false).is_none());
    fs::remove_file(model).unwrap();
    assert_eq!(current(&root, &board).unwrap(), initial);
    // Atomic replacements can preserve both mtime and size.
    let staged = root.join("staged");
    fs::write(&staged, b"edit").unwrap();
    let when = board.metadata().unwrap().modified().unwrap();
    fs::File::options()
        .write(true)
        .open(&staged)
        .unwrap()
        .set_modified(when)
        .unwrap();
    fs::rename(staged, &board).unwrap();
    assert_ne!(current(&root, &board).unwrap(), initial);
    assert!(key().lookup(false).is_none());
    key().remember(serde_json::json!({
        "inputs": {(board.to_str().unwrap()):file_stamp(&board).unwrap().map(|t| (t.0,t.1))},
        "scene_json":scene, "assets":["board.glb"], "schema":4
    }));
    assert!(key().lookup(false).is_some());
    fs::remove_file(glb).unwrap();
    assert!(key().lookup(false).is_none());
    key().lookup(true);
}
