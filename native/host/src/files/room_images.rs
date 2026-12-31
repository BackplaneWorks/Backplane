//! Room images have portable content IDs. An ID resolves only in the current
//! room. No client or linked hub supplies a path to read, display or forward.
use super::mimg;
use crate::plat::fs::{DirBuilderExt, OpenOptionsExt};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};

pub const MAX: usize = 8 << 20;
pub const CHUNK: usize = 144 << 10;
const BAD: &str = "Invalid room image";
const IO: &str = "Room image unavailable";
fn directory(home: &Path, room: &str) -> PathBuf {
    home.join("room-images")
        .join(hex::encode(Sha256::digest(room.as_bytes())))
}
pub(crate) fn file(home: &Path, room: &str, id: &str) -> Result<PathBuf, &'static str> {
    let (hash, ext) = id.split_once('.').ok_or(BAD)?;
    if hash.len() != 64
        || !hash.bytes().all(|b| b.is_ascii_hexdigit())
        || !matches!(ext, "png" | "jpg" | "gif" | "webp")
    {
        return Err(BAD);
    }
    Ok(directory(home, room).join(id))
}
fn create_dir(home: &Path, room: &str) -> Result<PathBuf, &'static str> {
    let dir = directory(home, room);
    for d in [dir.parent().unwrap(), &dir] {
        if !d.exists() {
            fs::DirBuilder::new()
                .mode(0o700)
                .create(d)
                .or_else(|e| {
                    if e.kind() == std::io::ErrorKind::AlreadyExists {
                        Ok(())
                    } else {
                        Err(e)
                    }
                })
                .map_err(|_| IO)?;
        }
        if !fs::symlink_metadata(d).is_ok_and(|m| m.is_dir()) {
            return Err(IO);
        }
    }
    Ok(dir)
}
fn describe(bytes: &[u8]) -> Result<Value, &'static str> {
    if bytes.len() > MAX {
        return Err("Room images are limited to 8 MB");
    }
    let ext = mimg::image_type(bytes)?;
    if ext == "bmp" {
        return Err(BAD);
    }
    let mime = if ext == "jpg" { "jpeg" } else { ext };
    let id = format!("{}.{ext}", hex::encode(Sha256::digest(bytes)));
    Ok(json!({"id":id,"mime":format!("image/{mime}"),"bytes":bytes.len()}))
}
pub fn store(home: &Path, room: &str, bytes: &[u8]) -> Result<Value, &'static str> {
    let meta = describe(bytes)?;
    let id = meta["id"].as_str().unwrap();
    let dir = create_dir(home, room)?;
    let dest = dir.join(id);
    if dest.exists() {
        read(home, room, id)?;
        return Ok(meta);
    }
    let tmp = dir.join(hex::encode(crate::net::pairing::urandom(16)));
    let mut f = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)
        .map_err(|_| IO)?;
    let written = f.write_all(bytes);
    drop(f);
    if written
        .and_then(|_| crate::plat::fs::rename(&tmp, &dest))
        .is_err()
    {
        let _ = fs::remove_file(tmp);
        read(home, room, id)?;
    }
    Ok(meta)
}
pub fn read(home: &Path, room: &str, id: &str) -> Result<Vec<u8>, &'static str> {
    let path = file(home, room, id)?;
    let bytes = mimg::read_image(&mimg::source(&path.to_string_lossy())?)?;
    if describe(&bytes)?["id"] != id {
        return Err(BAD);
    }
    Ok(bytes)
}
/// data/1 carries base64 like message.send. Desktop and replication use IDs.
pub fn prepare(home: &Path, room: &str, list: &Value) -> Result<Vec<Value>, &'static str> {
    if list.is_null() {
        return Ok(vec![]);
    }
    let items = list.as_array().ok_or(BAD)?;
    if items.len() > 8 {
        return Err("At most 8 images per post");
    }
    let mut total = 0;
    let mut out = Vec::new();
    for item in items {
        let (bytes, uploaded) = if let Some(data) = item["data"].as_str() {
            if data.len() > MAX.div_ceil(3) * 4 {
                return Err(BAD);
            }
            (STANDARD.decode(data).map_err(|_| BAD)?, false)
        } else {
            (read(home, room, item["id"].as_str().ok_or(BAD)?)?, true)
        };
        if !uploaded {
            total += bytes.len().div_ceil(3) * 4;
        }
        if total > 36 << 20 {
            return Err("Attachments too large for one post");
        }
        let mut meta = describe(&bytes)?;
        if !uploaded {
            if item["mime"] != meta["mime"] {
                return Err(BAD);
            }
            store(home, room, &bytes)?;
        }
        meta["name"] = json!(super::attach::shown(
            item["name"].as_str().unwrap_or("image")
        ));
        out.push(meta);
    }
    Ok(out)
}
pub fn paths(home: &Path, room: &str, list: &Value) -> Vec<String> {
    list.as_array()
        .into_iter()
        .flatten()
        .filter_map(|a| {
            file(home, room, a["id"].as_str()?)
                .ok()
                .map(|p| p.to_string_lossy().into_owned())
        })
        .collect()
}
pub fn snapshot(home: &Path, room: &str, entry: &str, list: &Value) -> Result<(), &'static str> {
    for path in paths(home, room, list) {
        mimg::snapshot(home, entry, &path, &format!("room:{room}"))?;
    }
    Ok(())
}
pub fn append(text: &mut String, home: &Path, room: &str, list: &Value) {
    for path in paths(home, room, list) {
        text.push_str(&format!("\n[attachment: {path}]"))
    }
}

/// An owner mirror reads an already posted image on demand. Replies fit
/// within the signed peer response limit, even with base64 overhead.
pub fn posted_chunk(home: &Path, room: &str, p: &Value) -> Option<Value> {
    let path = file(home, room, p["id"].as_str()?).ok()?;
    let snap = mimg::lookup(home, p["entry"].as_str()?, path.to_str()?).ok()?;
    if snap.thread? != format!("room:{room}") {
        return None;
    }
    let bytes = mimg::read_image(&snap.path).ok()?;
    let offset = usize::try_from(p["offset"].as_u64()?).ok()?;
    if offset >= bytes.len() || bytes.len() > MAX {
        return None;
    }
    let end = bytes.len().min(offset + (600 << 10));
    Some(json!({"data":STANDARD.encode(&bytes[offset..end]),"last":end == bytes.len()}))
}

// The paired route accepts 256 KiB. Stage a bounded file and verify its full
// digest and image header before publishing the ID. A chunk does not say which
// transfer it is of, but two transfers of one ID carry the same bytes: they
// write one file together, and the first to end publishes it for both.
pub fn receive(home: &Path, room: &str, p: &Value) -> Result<(), &'static str> {
    let id = p["id"].as_str().ok_or(BAD)?;
    let path = file(home, room, id)?;
    let offset = usize::try_from(p["offset"].as_u64().ok_or(BAD)?).map_err(|_| BAD)?;
    let bytes = STANDARD
        .decode(p["data"].as_str().ok_or(BAD)?)
        .map_err(|_| BAD)?;
    if bytes.is_empty() || bytes.len() > CHUNK || offset > MAX - bytes.len() {
        return Err(BAD);
    }
    let there = || fs::symlink_metadata(&path).is_ok_and(|m| m.is_file());
    if there() {
        return Ok(());
    }
    create_dir(home, room)?;
    let tmp = path.with_extension("part");
    let opened = fs::OpenOptions::new()
        .create(offset == 0)
        .read(true)
        .write(true)
        .custom_flags(crate::plat::fs::O_NOFOLLOW | crate::plat::fs::O_NONBLOCK)
        .mode(0o600)
        .open(&tmp);
    let mut f = match opened {
        Ok(f) => f,
        // published between the two looks
        Err(_) if there() => return Ok(()),
        Err(_) => return Err(IO),
    };
    use std::io::{Read, Seek, SeekFrom};
    if !f
        .metadata()
        .is_ok_and(|m| m.is_file() && m.len() >= offset as u64)
    {
        return Err(BAD);
    }
    f.seek(SeekFrom::Start(offset as u64))
        .and_then(|_| f.write_all(&bytes))
        .map_err(|_| IO)?;
    if p["last"] == true {
        // (one given up earlier may have left more)
        let end = (offset + bytes.len()) as u64;
        let mut bytes = Vec::new();
        f.set_len(end)
            .and_then(|_| f.seek(SeekFrom::Start(0)))
            .and_then(|_| f.take(MAX as u64).read_to_end(&mut bytes))
            .map_err(|_| IO)?;
        let good = describe(&bytes).is_ok_and(|m| m["id"] == id);
        let stored = if good { store(home, room, &bytes).map(|_| ()) } else { Err(BAD) };
        let _ = fs::remove_file(&tmp);
        stored?;
    }
    Ok(())
}
