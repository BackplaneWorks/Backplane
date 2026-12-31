//! Pictures of a message that is still being written (feature `attachPictures`): they go up when they are attached, and wait here until the
//! message that names them is sent. `POST /attach?thread&key&name&mime&of=<whole size>&at=<offset>`: the body is one piece, appended when it
//! starts where the file ends. Every answer is `{have, thread}`, the bytes the hub holds, so an upload cut anywhere goes on from there and a
//! piece sent twice is taken once; an empty body only asks. With `drop=1` the picture was taken out of the draft and goes.
//! `message.send` names a picture as `{key, name, mime, bytes}` where it otherwise carries `{name, mime, data}`: `take` moves it to where
//! `data` would have been written, under the same kind of name, so everything after that is the same for both.
//! What no message ever takes (a tab closed on its draft, a line that never came back) goes `KEEP` after its last piece.
use super::attach;
use crate::plat::fs::{DirBuilderExt, OpenOptionsExt};
use serde_json::{json, Value};
use std::{io::Write, path::{Path, PathBuf}, sync::Mutex, time::Duration};
use tokio::io::{AsyncRead, AsyncReadExt};

/// The whole picture, as for one inside a message.
pub const MAX: u64 = crate::data::MAX_ATTACH_BYTES as u64;
pub const PIECE: u64 = 2 << 20;
pub const KEEP: Duration = Duration::from_secs(48 * 3600);
/// One piece at a time: look at the length, then append.
static APPEND: Mutex<()> = Mutex::new(());

pub fn key_ok(key: &str) -> bool { key.len() == 16 && key.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) }
/// The stored name of a message's picture. Image numbers are derived from stored extensions: extensionless clipboard files and long names
/// truncated by `safe` keep the same slot.
pub fn stored(key: &str, name: &str, mime: &str) -> String {
    let mut stored = attach::stored(key, if name.is_empty() { "image" } else { name });
    if crate::data::mime_of(&stored) != mime && matches!(mime, "image/png" | "image/jpeg" | "image/gif" | "image/webp") {
        stored.push('.');
        stored.push_str(&mime[6..]);
    }
    stored
}
/// Beside the threads' folders: no thread's folder starts with a dot (`attach::safe`).
fn root(home: &Path) -> PathBuf { home.join("attachments").join(".waiting") }
fn waits(home: &Path, thread: &str, file: &str) -> PathBuf { root(home).join(attach::safe(thread)).join(file) }
/// A plain file's size; a link is no file here.
fn size(p: &Path) -> Option<u64> { std::fs::symlink_metadata(p).ok().filter(|m| m.is_file()).map(|m| m.len()) }

fn folder(d: &Path) -> std::io::Result<()> { std::fs::DirBuilder::new().recursive(true).mode(0o700).create(d) }

fn append(path: &Path, at: u64, of: u64, piece: &[u8]) -> std::io::Result<u64> {
    let _one = APPEND.lock().unwrap_or_else(|e| e.into_inner());
    let have = size(path).unwrap_or(0);
    if piece.is_empty() || at != have || have + piece.len() as u64 > of { return Ok(have) }
    if let Some(d) = path.parent() { folder(d)? }
    let mut f = std::fs::OpenOptions::new().append(true).create(true).mode(0o600).custom_flags(crate::plat::fs::O_NOFOLLOW as _).open(path)?;
    // a full disk leaves no half piece behind: the length is what the page goes on from
    if let Err(e) = f.write_all(piece) { let _ = f.set_len(have); return Err(e) }
    Ok(have + piece.len() as u64)
}

/// Whether this POST /attach is a waiting picture's (the other kind is one whole file).
pub fn asked(param: impl Fn(&str) -> String) -> bool { !param("of").is_empty() || param("drop") == "1" }
/// The caller has checked the credential, the thread and that `len` is the body's length.
pub async fn receive<R: AsyncRead + Unpin>(home: &Path, param: impl Fn(&str) -> String, len: u64, body: &mut R) -> (&'static str, Value) {
    let (thread, key, name, mime) = (param("thread"), param("key"), param("name"), param("mime"));
    let bad = |why: &str| ("400 Bad Request", attach::failed_plain(&thread, why));
    if !key_ok(&key) || !mime.starts_with("image/") || !crate::data::mime_ok(&mime) { return bad("invalid request") }
    let path = waits(home, &thread, &stored(&key, &name, &mime));
    if param("drop") == "1" {
        let _ = tokio::fs::remove_file(&path).await;
        return ("200 OK", json!({"have":0,"thread":thread}));
    }
    let (Ok(of), Ok(at)) = (param("of").parse::<u64>(), param("at").parse::<u64>()) else { return bad("invalid request") };
    if of == 0 || of > MAX { return ("413 Payload Too Large", attach::failure(&thread, "upload.cap", &(MAX >> 20).to_string())) }
    if len > PIECE { return bad("invalid request") }
    let mut piece = vec![0; len as usize];
    if body.read_exact(&mut piece).await.is_err() { return ("400 Bad Request", attach::failure(&thread, "upload.incomplete", "")) }
    match tokio::task::spawn_blocking(move || append(&path, at, of, &piece)).await {
        Ok(Ok(have)) => ("200 OK", json!({"have":have,"thread":thread})),
        _ => ("500 Internal Server Error", attach::failure(&thread, "upload.failed", "")),
    }
}

/// A picture that a message names: its stored name, when all of it is here. It may stand in the thread's folder already: the hub went down between
/// `take` and the post, and the same send comes again.
pub fn whole(home: &Path, thread: &str, x: &Value) -> Option<String> {
    let t = |k: &str| x[k].as_str().unwrap_or("");
    if !key_ok(t("key")) || !t("mime").starts_with("image/") { return None }
    let (file, bytes) = (stored(t("key"), t("name"), t("mime")), x["bytes"].as_u64().filter(|n| (1..=MAX).contains(n))?);
    [waits(home, thread, &file), attach::dir(home, thread).join(&file)].iter().any(|p| size(p) == Some(bytes)).then_some(file)
}
/// From waiting into the thread's folder, where a message's pictures are; and whether this moved it there. False: it stood there already, and may be
/// the picture of a message that was sent.
pub fn take(home: &Path, thread: &str, file: &str) -> std::io::Result<(PathBuf, bool)> {
    let (from, to) = (waits(home, thread, file), attach::dir(home, thread).join(file));
    if size(&to).is_some() { let _ = std::fs::remove_file(from); return Ok((to, false)) }
    folder(&attach::dir(home, thread))?;
    std::fs::rename(from, &to)?;
    Ok((to, true))
}
/// The message was refused and is nowhere in the log: the picture `take` moved for it is a draft's again.
pub fn put_back(home: &Path, thread: &str, file: &str) {
    let to = waits(home, thread, file);
    if let Some(d) = to.parent() { let _ = folder(d); }
    let _ = std::fs::rename(attach::dir(home, thread).join(file), to);
}
/// The picture `whole` found for `from` goes with the first message of `to`: it waits there now.
pub fn rehome(home: &Path, from: &str, to: &str, file: &str) -> std::io::Result<()> {
    let (src, dst) = (waits(home, from, file), waits(home, to, file));
    if let Some(d) = dst.parent() { folder(d)? }
    if size(&src).is_some() { std::fs::rename(src, dst) } else { std::fs::copy(attach::dir(home, from).join(file), dst).map(|_| ()) }
}
/// Removes what has waited longer than `keep` since its last piece, and folders left empty.
pub fn sweep(home: &Path, keep: Duration) -> usize {
    let mut gone = 0;
    if !std::fs::symlink_metadata(root(home)).is_ok_and(|m| m.is_dir()) { return 0 }
    for d in std::fs::read_dir(root(home)).into_iter().flatten().flatten() {
        if !d.file_type().is_ok_and(|t| t.is_dir()) { continue }
        for f in std::fs::read_dir(d.path()).into_iter().flatten().flatten() {
            if !f.file_type().is_ok_and(|t| t.is_file()) { continue }
            let _one = APPEND.lock().unwrap_or_else(|e| e.into_inner());
            let old = std::fs::symlink_metadata(f.path()).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|e| e >= keep);
            if old && std::fs::remove_file(f.path()).is_ok() { gone += 1 }
        }
        let _ = std::fs::remove_dir(d.path()); // only when empty
    }
    gone
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    #[test] fn r120_waiting_sweep_stays_inside_real_folders() {
        let home = crate::plat::tmp::dir("waiting-link");
        let other = home.join("other");
        std::fs::create_dir_all(&other).unwrap();
        std::fs::write(other.join("original"), b"keep").unwrap();
        std::fs::create_dir_all(root(&home)).unwrap();
        std::os::unix::fs::symlink(&other, root(&home).join("t1")).unwrap();
        assert_eq!(sweep(&home, Duration::ZERO), 0);
        assert_eq!(std::fs::read(other.join("original")).unwrap(), b"keep");
    }
    const K: &str = "0123456789abcdef";
    async fn post(home: &Path, extra: &[(&str, &str)], body: &[u8], len: u64) -> (&'static str, Value) {
        let get = |k: &str| extra.iter().find(|(n, _)| *n == k).map(|(_, v)| v.to_string()).unwrap_or_else(|| match k { "thread" => "t1", "key" => K, "name" => "a b", "mime" => "image/png", _ => "" }.into());
        assert!(asked(get));
        receive(home, get, len, &mut &body[..]).await
    }
    #[tokio::test] async fn a_picture_goes_up_in_pieces_goes_on_after_a_cut_and_is_swept_when_nobody_sends_it() {
        let home = crate::plat::tmp::dir("waiting");
        let pic: Vec<u8> = (0..5000u32).map(|i| (i % 251) as u8).collect();
        let x = json!({"key":K,"name":"a b","mime":"image/png","bytes":5000});
        assert_eq!(post(&home, &[("of", "5000"), ("at", "0")], &pic[..3000], 3000).await.1["have"], 3000);
        assert_eq!(whole(&home, "t1", &x), None, "not all of it yet");
        // the line fell in the middle of a piece: nothing of it is kept, and the next one goes on
        assert_eq!(post(&home, &[("of", "5000"), ("at", "3000")], &pic[3000..3500], 2000).await.0, "400 Bad Request");
        assert_eq!(post(&home, &[("of", "5000"), ("at", "0")], &[], 0).await.1["have"], 3000);
        // the answer was lost: the same piece again is not a second copy
        for _ in 0..2 { assert_eq!(post(&home, &[("of", "5000"), ("at", "3000")], &pic[3000..], 2000).await.1["have"], 5000); }
        let file = whole(&home, "t1", &x).unwrap(); assert_eq!(file, format!("{K}-a_b.png"));
        assert_eq!(whole(&home, "t2", &x), None, "its own thread only");
        let (to, moved) = take(&home, "t1", &file).unwrap(); assert!(moved); assert_eq!(std::fs::read(&to).unwrap(), pic); assert_eq!(to, attach::dir(&home, "t1").join(&file));
        assert_eq!((whole(&home, "t1", &x), take(&home, "t1", &file).unwrap()), (Some(file.clone()), (to.clone(), false)), "the same send again moves nothing");
        std::fs::remove_dir_all(root(&home)).unwrap(); put_back(&home, "t1", &file); assert!(!to.exists());
        { use crate::plat::fs::{mode_bits, PermissionsExt}; for d in [root(&home), root(&home).join("t1")] { assert_eq!(mode_bits(d.metadata().unwrap().permissions().mode() & 0o777, 0o700), 0o700, "private: {d:?}") } }
        assert_eq!(sweep(&home, KEEP), 0, "a draft may wait"); assert_eq!(sweep(&home, Duration::ZERO), 1); assert_eq!(whole(&home, "t1", &x), None);
        // taken out of the draft
        post(&home, &[("of", "5000"), ("at", "0")], &pic[..3000], 3000).await;
        post(&home, &[("drop", "1")], &[], 0).await; assert_eq!(sweep(&home, Duration::ZERO), 0, "nothing is left");
    }
    #[tokio::test] async fn nothing_but_a_picture_of_a_messages_size_is_taken() {
        let home = crate::plat::tmp::dir("waiting-no");
        let big = (MAX + 1).to_string();
        for (extra, len, want) in [(vec![("of", big.as_str()), ("at", "0")], 1, "413"), (vec![("of", "10"), ("at", "x")], 1, "400"), (vec![("of", "10"), ("at", "0"), ("key", "../../x")], 1, "400"),
            (vec![("of", "10"), ("at", "0"), ("mime", "text/html")], 1, "400"), (vec![("of", "10"), ("at", "0")], PIECE + 1, "400")] {
            assert!(post(&home, &extra, b"x", len).await.0.starts_with(want), "{extra:?}");
        }
        assert_eq!(post(&home, &[("of", "3"), ("at", "0")], b"four", 4).await.1["have"], 0, "never more than was said");
        assert_eq!(post(&home, &[("of", "3"), ("at", "0"), ("thread", "../../up"), ("name", "../../etc")], b"abc", 3).await.1["have"], 3);
        assert_eq!(std::fs::read_dir(&*home).unwrap().count(), 1, "all of it under attachments");
        assert_eq!(whole(&home, "t1", &json!({"key":K,"name":"x","mime":"image/png","bytes":0})), None);
    }
}
