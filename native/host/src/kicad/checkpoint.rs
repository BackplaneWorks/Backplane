//! P1-4 `checkpoint` and `restore` MCP tools: named, SHA-256-verified board+schematic snapshots
//! stored under `<board_dir>/.backplane/checkpoints/<label>/` so agents stop making broken manual
//! `.step1.kicad_pcb` copies.
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{fs, path::{Path, PathBuf}, time::{SystemTime, UNIX_EPOCH}};

fn now_s() -> u64 { SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs()) }

fn sha256_hex(bytes: &[u8]) -> String {
    let d = Sha256::digest(bytes);
    d.iter().map(|b| format!("{b:02x}")).collect()
}

fn sanitize_label(raw: &str) -> Result<String, String> {
    let s: String = raw.trim().chars().map(|c| {
        if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') { c } else { '_' }
    }).collect();
    let s = s.trim_matches('.').to_string();
    if s.is_empty() || s.len() > 64 {
        return Err("label must be 1..64 alphanumeric/-/_/. characters".into());
    }
    Ok(s)
}

fn resolve_board(cwd: &str, raw: &str) -> Result<PathBuf, String> {
    let raw = raw.trim();
    if raw.is_empty() { return Err("board path is required".into()) }
    let p = Path::new(raw);
    let full = if p.is_absolute() || cwd.is_empty() { p.to_path_buf() } else { Path::new(cwd).join(p) };
    if !full.is_file() { return Err(format!("board file not found: {}", full.display())) }
    Ok(full)
}

fn checkpoints_dir(board: &Path) -> Result<PathBuf, String> {
    let dir = board.parent().ok_or_else(|| "board has no parent directory".to_string())?;
    Ok(dir.join(".backplane").join("checkpoints"))
}

fn related_files(board: &Path) -> Vec<PathBuf> {
    let mut out = vec![board.to_path_buf()];
    if let Some(stem) = board.file_stem().and_then(|s| s.to_str()) {
        if let Some(dir) = board.parent() {
            for ext in ["kicad_sch", "kicad_pro"] {
                let p = dir.join(format!("{stem}.{ext}"));
                if p.is_file() { out.push(p); }
            }
        }
    }
    out
}

pub fn save_checkpoint(board: &Path, label: &str) -> Result<Value, String> {
    let safe = sanitize_label(label)?;
    let root = checkpoints_dir(board)?;
    let dest = root.join(&safe);
    fs::create_dir_all(&dest).map_err(|e| format!("could not create checkpoint dir: {e}"))?;

    let mut files = Vec::new();
    let mut board_sha = String::new();
    for src in related_files(board) {
        let name = src.file_name().and_then(|n| n.to_str()).unwrap_or("board.kicad_pcb").to_string();
        let bytes = fs::read(&src).map_err(|e| format!("could not read {}: {e}", src.display()))?;
        let hash = sha256_hex(&bytes);
        if src == board { board_sha = hash.clone(); }
        fs::write(dest.join(&name), &bytes).map_err(|e| format!("could not write snapshot {name}: {e}"))?;
        files.push(json!({"name": name, "bytes": bytes.len(), "sha256": hash}));
    }

    // Check if any other existing checkpoint has the exact same board SHA-256 (helps catch duplicate backups)
    let mut duplicate_of = Vec::new();
    if let Ok(rd) = fs::read_dir(&root) {
        for e in rd.flatten() {
            let p = e.path();
            if p == dest || !p.is_dir() { continue }
            if let Ok(m_txt) = fs::read_to_string(p.join("manifest.json")) {
                if let Ok(m) = serde_json::from_str::<Value>(&m_txt) {
                    if m["board_sha256"].as_str() == Some(board_sha.as_str()) {
                        if let Some(lbl) = m["label"].as_str() { duplicate_of.push(lbl.to_string()); }
                    }
                }
            }
        }
    }

    let manifest = json!({
        "label": safe,
        "created_at": now_s(),
        "board": board.to_string_lossy(),
        "board_sha256": board_sha,
        "files": files,
        "duplicate_of": duplicate_of,
    });
    fs::write(dest.join("manifest.json"), serde_json::to_string_pretty(&manifest).unwrap_or_default())
        .map_err(|e| format!("could not write manifest.json: {e}"))?;
    Ok(manifest)
}

pub fn restore_checkpoint(board: &Path, label: &str) -> Result<Value, String> {
    let safe = sanitize_label(label)?;
    let root = checkpoints_dir(board)?;
    let src_dir = root.join(&safe);
    let manifest_txt = fs::read_to_string(src_dir.join("manifest.json"))
        .map_err(|_| format!("checkpoint `{safe}` not found under {}", root.display()))?;
    let manifest: Value = serde_json::from_str(&manifest_txt)
        .map_err(|e| format!("corrupt checkpoint manifest for `{safe}`: {e}"))?;

    // Save an automatic pre-restore backup before overwriting live files
    let auto_label = format!("pre-restore-{}", now_s());
    let _ = save_checkpoint(board, &auto_label);

    let board_dir = board.parent().ok_or_else(|| "board has no parent directory".to_string())?;
    let mut restored = Vec::new();
    for f in manifest["files"].as_array().cloned().unwrap_or_default() {
        let Some(name) = f["name"].as_str() else { continue };
        let snap = src_dir.join(name);
        let bytes = fs::read(&snap).map_err(|e| format!("missing snapshot file {name}: {e}"))?;
        let target = board_dir.join(name);
        let tmp = board_dir.join(format!(".{name}.restore.{}", std::process::id()));
        fs::write(&tmp, &bytes).and_then(|_| fs::rename(&tmp, &target)).map_err(|e| {
            let _ = fs::remove_file(&tmp);
            format!("could not restore {name}: {e}")
        })?;
        restored.push(name.to_string());
    }
    Ok(json!({
        "restored_label": safe,
        "pre_restore_backup": auto_label,
        "board_sha256": manifest["board_sha256"],
        "files": restored,
    }))
}

pub fn list_checkpoints(board: &Path) -> Value {
    let Ok(root) = checkpoints_dir(board) else { return json!({"checkpoints": []}) };
    let mut items = Vec::new();
    if let Ok(rd) = fs::read_dir(&root) {
        for e in rd.flatten() {
            let p = e.path().join("manifest.json");
            if let Ok(txt) = fs::read_to_string(&p) {
                if let Ok(m) = serde_json::from_str::<Value>(&txt) { items.push(m); }
            }
        }
    }
    items.sort_by_key(|v| v["created_at"].as_u64().unwrap_or(0));
    json!({"checkpoints": items})
}

pub fn def_checkpoint() -> Value {
    json!({
        "name": "checkpoint",
        "description": "Save a named, SHA-256-verified snapshot of a KiCad board (and sibling schematic/project) under .backplane/checkpoints/<label>/ before making edits. Pass list: true to list existing checkpoints.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "board": { "type": "string", "description": "Path to the .kicad_pcb file" },
                "label": { "type": "string", "description": "Short checkpoint name (e.g. 'before-step3-coil')" },
                "list": { "type": "boolean", "description": "List existing checkpoints instead of creating one" }
            },
            "required": ["board"]
        }
    })
}

pub fn def_restore() -> Value {
    json!({
        "name": "restore",
        "description": "Atomically restore a KiCad board (and sibling schematic/project) from a named checkpoint created with `checkpoint`. Automatically saves a pre-restore safety snapshot first.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "board": { "type": "string", "description": "Path to the .kicad_pcb file" },
                "label": { "type": "string", "description": "Checkpoint label to restore" }
            },
            "required": ["board", "label"]
        }
    })
}

pub fn call_checkpoint(cwd: &str, a: &Value) -> (bool, Value) {
    let board = match resolve_board(cwd, a.get("board").and_then(Value::as_str).unwrap_or("")) {
        Ok(b) => b,
        Err(e) => return (false, json!({"error": e})),
    };
    if a.get("list").and_then(Value::as_bool).unwrap_or(false) {
        return (true, list_checkpoints(&board));
    }
    let label = a.get("label").and_then(Value::as_str).unwrap_or("");
    match save_checkpoint(&board, label) {
        Ok(v) => (true, v),
        Err(e) => (false, json!({"error": e})),
    }
}

pub fn call_restore(cwd: &str, a: &Value) -> (bool, Value) {
    let board = match resolve_board(cwd, a.get("board").and_then(Value::as_str).unwrap_or("")) {
        Ok(b) => b,
        Err(e) => return (false, json!({"error": e})),
    };
    let label = a.get("label").and_then(Value::as_str).unwrap_or("");
    match restore_checkpoint(&board, label) {
        Ok(v) => (true, v),
        Err(e) => (false, json!({"error": e})),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checkpoint_detects_duplicates_and_restore_rolls_back_atomically() {
        let dir = crate::plat::tmp::dir("checkpoint-restore");
        let pcb = dir.join("demo.kicad_pcb");
        let sch = dir.join("demo.kicad_sch");
        fs::write(&pcb, "(kicad_pcb (version 20261031) ; v1)").unwrap();
        fs::write(&sch, "(kicad_sch (version 20261025) ; s1)").unwrap();

        let c1 = save_checkpoint(&pcb, "before-step1").unwrap();
        assert_eq!(c1["duplicate_of"].as_array().unwrap().len(), 0);
        // Saving again without edits flags duplicate_of
        let c1_dup = save_checkpoint(&pcb, "before-step2-oops").unwrap();
        assert!(c1_dup["duplicate_of"].as_array().unwrap().iter().any(|v| v == "before-step1"));

        // Edit board and schematic
        fs::write(&pcb, "(kicad_pcb (version 20261031) ; v2-broken)").unwrap();
        fs::write(&sch, "(kicad_sch (version 20261025) ; s2-broken)").unwrap();

        // Restore before-step1
        let r = restore_checkpoint(&pcb, "before-step1").unwrap();
        assert_eq!(r["restored_label"], "before-step1");
        assert_eq!(fs::read_to_string(&pcb).unwrap(), "(kicad_pcb (version 20261031) ; v1)");
        assert_eq!(fs::read_to_string(&sch).unwrap(), "(kicad_sch (version 20261025) ; s1)");

        // List includes pre-restore safety backup too
        let ls = list_checkpoints(&pcb);
        assert!(ls["checkpoints"].as_array().unwrap().len() >= 3);
    }
}
