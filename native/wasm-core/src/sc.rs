//! Pure-Rust SolidCraft `.sc` container parser (ZIP + DEFLATE via `flate2`, zero OS syscalls).
//! Reads `container.json`, `document.json`, link graph, and discovers embedded geometry blobs
//! (`.glb`, `.step`, `.stp`, `.stl`) so Backplane Browser WASM can inspect and render `.sc` files
//! directly from OPFS without a native hub.

use crate::plot2d::base64_encode;
use flate2::read::DeflateDecoder;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::io::Read;

#[derive(Debug)]
pub struct ZipEntry {
    pub name: String,
    pub compression: u16,
    pub data: Vec<u8>,
}

fn u16_le(b: &[u8], o: usize) -> u16 {
    u16::from_le_bytes([b[o], b[o + 1]])
}

fn u32_le(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]])
}

/// Minimal, strict ZIP reader supporting Store (0) and Deflate (8) via Central Directory.
pub fn read_zip(bytes: &[u8]) -> Result<Vec<ZipEntry>, String> {
    if bytes.len() < 22 {
        return Err("Not a ZIP container (too short)".into());
    }
    // Locate End of Central Directory (EOCD) signature 0x06054b50 from the tail.
    let search_start = bytes.len().saturating_sub(65_557);
    let mut eocd: Option<usize> = None;
    for i in (search_start..=bytes.len() - 22).rev() {
        if bytes[i..i + 4] == [0x50, 0x4b, 0x05, 0x06] {
            eocd = Some(i);
            break;
        }
    }
    let eocd = eocd.ok_or_else(|| "Missing ZIP End-of-Central-Directory record".to_string())?;
    let total_entries = u16_le(bytes, eocd + 10) as usize;
    let cd_size = u32_le(bytes, eocd + 12) as usize;
    let cd_offset = u32_le(bytes, eocd + 16) as usize;
    if cd_offset + cd_size > bytes.len() {
        return Err("ZIP central directory out of bounds".into());
    }

    let mut entries = Vec::with_capacity(total_entries.min(4096));
    let mut pos = cd_offset;
    for _ in 0..total_entries {
        if pos + 46 > bytes.len() || bytes[pos..pos + 4] != [0x50, 0x4b, 0x01, 0x02] {
            return Err("Malformed ZIP central directory header".into());
        }
        let compression = u16_le(bytes, pos + 10);
        let comp_size = u32_le(bytes, pos + 20) as usize;
        let name_len = u16_le(bytes, pos + 28) as usize;
        let extra_len = u16_le(bytes, pos + 30) as usize;
        let comment_len = u16_le(bytes, pos + 32) as usize;
        let local_offset = u32_le(bytes, pos + 42) as usize;
        if pos + 46 + name_len > bytes.len() {
            return Err("ZIP filename out of bounds".into());
        }
        let name = String::from_utf8_lossy(&bytes[pos + 46..pos + 46 + name_len]).into_owned();
        pos += 46 + name_len + extra_len + comment_len;

        if name.ends_with('/') {
            continue;
        }
        if local_offset + 30 > bytes.len()
            || bytes[local_offset..local_offset + 4] != [0x50, 0x4b, 0x03, 0x04]
        {
            return Err(format!("Malformed local header for {name}"));
        }
        let l_name_len = u16_le(bytes, local_offset + 26) as usize;
        let l_extra_len = u16_le(bytes, local_offset + 28) as usize;
        let data_start = local_offset + 30 + l_name_len + l_extra_len;
        if data_start + comp_size > bytes.len() {
            return Err(format!("ZIP entry payload out of bounds for {name}"));
        }
        let raw = &bytes[data_start..data_start + comp_size];
        let data = match compression {
            0 => raw.to_vec(),
            8 => {
                let mut dec = DeflateDecoder::new(raw);
                let mut out = Vec::new();
                dec.read_to_end(&mut out)
                    .map_err(|e| format!("Deflate error in {name}: {e}"))?;
                out
            }
            c => return Err(format!("Unsupported ZIP compression {c} in {name}")),
        };
        entries.push(ZipEntry {
            name,
            compression,
            data,
        });
    }
    Ok(entries)
}

/// Parse a SolidCraft `.sc` file (either `solidcraft-container/1` ZIP OR `solidcraft/15` raw JSON)
/// and return structured catalog + geometry metadata.
pub fn parse_sc_container(bytes: &[u8]) -> Value {
    // Support SolidCraft's native JSON format (`{"format": "solidcraft/15", ...}`, e.g. pi-case.sc)
    let trimmed = bytes.iter().position(|b| !b.is_ascii_whitespace()).map(|i| &bytes[i..]).unwrap_or(&[]);
    if trimmed.starts_with(b"{") {
        if let Ok(doc) = serde_json::from_slice::<Value>(trimmed) {
            let fmt = doc
                .get("format")
                .and_then(|v| v.as_str())
                .unwrap_or("solidcraft/json");
            let title = doc
                .get("name")
                .and_then(|v| v.as_str())
                .or_else(|| doc.get("title").and_then(|v| v.as_str()))
                .unwrap_or("SolidCraft Design");
            let units = doc.get("units").and_then(|v| v.as_str()).unwrap_or("mm");
            let features: Vec<Value> = doc
                .get("features")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .take(128)
                        .map(|f| {
                            json!({
                                "id": f.get("id").and_then(|v| v.as_str()).unwrap_or(""),
                                "type": f.get("type").or_else(|| f.get("kind")).and_then(|v| v.as_str()).unwrap_or("feature"),
                                "name": f.get("name").and_then(|v| v.as_str()).unwrap_or(""),
                                "params": f.get("params").cloned().unwrap_or(Value::Null),
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            let parameters = doc.get("parameters").cloned().unwrap_or_else(|| json!({}));
            return json!({
                "ok": true,
                "format": fmt,
                "role": "part",
                "title": title,
                "units": units,
                "links": [],
                "occurrences": 0,
                "features": features,
                "parameters": parameters,
                "files": [{ "name": "document.json", "bytes": bytes.len() }],
                "embeddedAssets": [],
                "documentJson": String::from_utf8_lossy(bytes),
            });
        }
    }

    let entries = match read_zip(bytes) {
        Ok(e) => e,
        Err(err) => {
            return json!({
                "ok": false,
                "role": "broken",
                "error": err,
            });
        }
    };

    let mut by_name: BTreeMap<String, &[u8]> = BTreeMap::new();
    let mut file_list: Vec<Value> = Vec::new();
    let mut embedded_assets: Vec<Value> = Vec::new();

    for e in &entries {
        by_name.insert(e.name.clone(), &e.data);
        file_list.push(json!({
            "name": e.name,
            "bytes": e.data.len(),
        }));
        let lower = e.name.to_ascii_lowercase();
        let kind = if lower.ends_with(".glb") {
            Some("glb")
        } else if lower.ends_with(".step") || lower.ends_with(".stp") {
            Some("step")
        } else if lower.ends_with(".stl") {
            Some("stl")
        } else {
            None
        };
        if let Some(kind) = kind {
            // Cap inline base64 payload at 8 MB per embedded mesh asset.
            if e.data.len() <= 8 * 1024 * 1024 {
                embedded_assets.push(json!({
                    "name": e.name,
                    "kind": kind,
                    "bytes": e.data.len(),
                    "dataBase64": base64_encode(&e.data),
                }));
            }
        }
    }

    let container: Value = by_name
        .get("container.json")
        .and_then(|b| serde_json::from_slice(b).ok())
        .unwrap_or(Value::Null);

    let Some(doc_bytes) = by_name.get("document.json") else {
        return json!({
            "ok": false,
            "role": "broken",
            "error": "Missing document.json inside .sc container",
            "files": file_list,
        });
    };

    let doc: Value = match serde_json::from_slice(doc_bytes) {
        Ok(v) => v,
        Err(e) => {
            return json!({
                "ok": false,
                "role": "broken",
                "error": format!("Invalid document.json: {e}"),
                "files": file_list,
            });
        }
    };

    let mut links: Vec<Value> = Vec::new();
    if let Some(obj) = doc.get("links").and_then(|v| v.as_object()) {
        for (comp, info) in obj {
            let path = info.get("path").and_then(|v| v.as_str()).unwrap_or("");
            let sha = info.get("file_sha256").and_then(|v| v.as_str()).unwrap_or("");
            links.push(json!({
                "component": comp,
                "path": path,
                "sha256": sha,
            }));
        }
    }

    let occurrences = doc
        .get("occurrences")
        .and_then(|v| v.as_array())
        .map(|a| a.len())
        .or_else(|| doc.get("instances").and_then(|v| v.as_array()).map(|a| a.len()))
        .unwrap_or(0);

    let features: Vec<Value> = doc
        .get("features")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .take(128)
                .map(|f| {
                    json!({
                        "id": f.get("id").and_then(|v| v.as_str()).unwrap_or(""),
                        "type": f.get("type").and_then(|v| v.as_str()).unwrap_or("feature"),
                        "name": f.get("name").and_then(|v| v.as_str()).unwrap_or(""),
                        "params": f.get("params").cloned().unwrap_or(Value::Null),
                    })
                })
                .collect()
        })
        .unwrap_or_default();

    let parameters = doc
        .get("parameters")
        .cloned()
        .unwrap_or_else(|| json!({}));

    let role = if !links.is_empty() { "assembly" } else { "part" };
    let title = doc
        .get("name")
        .and_then(|v| v.as_str())
        .or_else(|| doc.get("title").and_then(|v| v.as_str()))
        .unwrap_or("SolidCraft Design");
    let units = doc
        .get("units")
        .and_then(|v| v.as_str())
        .unwrap_or("mm");

    json!({
        "ok": true,
        "format": container.get("format").and_then(|v| v.as_str()).unwrap_or("solidcraft-container/1"),
        "role": role,
        "title": title,
        "units": units,
        "links": links,
        "occurrences": occurrences,
        "features": features,
        "parameters": parameters,
        "files": file_list,
        "embeddedAssets": embedded_assets,
        "documentJson": String::from_utf8_lossy(doc_bytes),
    })
}
