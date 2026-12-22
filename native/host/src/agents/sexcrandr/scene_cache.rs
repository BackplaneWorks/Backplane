//! Hub-private index for Python's content-addressed cache. Only index a successful
//! prepare, never discover manifests by scanning a project-controlled folder.
use serde_json::Value;
use std::{
    collections::VecDeque,
    io::ErrorKind,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::UNIX_EPOCH,
};

#[derive(PartialEq, serde::Serialize, serde::Deserialize)]
pub(super) struct Key(PathBuf, PathBuf, PathBuf, String);

type Stamp = Option<(u64, u64)>;
#[derive(serde::Serialize, serde::Deserialize)]
struct Entry {
    key: Key,
    files: Vec<(PathBuf, Stamp)>,
    summary: Value,
}

static RECENT: Mutex<VecDeque<Arc<Entry>>> = Mutex::new(VecDeque::new());

fn stamp(path: &Path) -> Option<Stamp> {
    match path.metadata() {
        Ok(m) if m.is_file() => {
            let time = m.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
            Some(Some((m.len(), time.as_nanos().try_into().ok()?)))
        }
        Err(e) if e.kind() == ErrorKind::NotFound => Some(None),
        _ => None,
    }
}

impl Key {
    pub(super) fn new(home: &Path, cli: &Path, pcb: &Path, kicad: &str) -> Self {
        Self(home.into(), cli.into(), pcb.into(), kicad.into())
    }

    fn index_path(&self) -> Option<PathBuf> {
        use sha2::{Digest, Sha256};
        let digest = Sha256::digest(serde_json::to_vec(self).ok()?);
        Some(
            self.0
                .join("cache/sexcrandr/v4")
                .join(format!("{digest:x}.json")),
        )
    }

    pub(super) fn lookup(&self, force: bool) -> Option<Value> {
        let entry = {
            let mut index = RECENT.lock().ok()?;
            if force {
                index.retain(|e| e.key != *self);
                if let Some(path) = self.index_path() {
                    let _ = std::fs::remove_file(path);
                }
                return None;
            }
            if let Some(entry) = index.iter().find(|e| e.key == *self) {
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
            .all(|(path, expected)| stamp(path) == Some(*expected))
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
            summary["dependencies"] = serde_json::json!(files);
            if let Ok(mut index) = RECENT.lock() {
                index.retain(|e| e.key != self);
                let entry = Arc::new(Entry {
                    key: self,
                    files,
                    summary: summary.clone(),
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
        let board = self.2.canonicalize().ok()?;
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
            let expected: Stamp = serde_json::from_value(value.clone()).ok()?;
            if stamp(Path::new(path))? != expected {
                return None;
            }
            files.push((path.into(), expected));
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
            let st = stamp(&path)??;
            files.push((path, Some(st)));
        }
        Some(files)
    }
}

#[test]
fn index_rejects_changed_models_missing_assets_and_force() {
    use std::fs;
    let root = std::env::temp_dir().join(format!("studio-index-{}", std::process::id()));
    let dir = root.join(".kicad-mcp/sexcrandr/test");
    fs::create_dir_all(&dir).unwrap();
    let root = root.canonicalize().unwrap();
    let dir = dir.canonicalize().unwrap();
    let board = root.join("test.kicad_pcb");
    let model = root.join("model.step");
    let scene = dir.join("scene.json");
    let glb = dir.join("board.glb");
    for path in [&board, &scene, &glb] {
        fs::write(path, b"test").unwrap();
    }
    let key = || Key::new(&root, &board, &board, "");
    let summary = serde_json::json!({
        "inputs": {(board.to_str().unwrap()):stamp(&board), (model.to_str().unwrap()):null},
        "scene_json":scene, "assets":["board.glb"], "schema":4
    });
    key().remember(summary.clone());
    assert!(key().lookup(false).is_some());
    // Simulate a restarted hub, then invalidate both tiers.
    RECENT.lock().unwrap().retain(|e| e.key != key());
    assert!(key().lookup(false).is_some());
    assert!(key().lookup(true).is_none());
    assert!(key().lookup(false).is_none());
    key().remember(summary);
    fs::write(&model, b"new").unwrap();
    assert!(key().lookup(false).is_none());
    fs::remove_file(model).unwrap();
    fs::remove_file(glb).unwrap();
    assert!(key().lookup(false).is_none());
    key().lookup(true);
    fs::remove_dir_all(root).unwrap();
}
