//! The mail journal: one file per conversation, `<home>/mail/<pct(conversation)>.jsonl`, a body per line.
//! An append first looks at the end of the file: a torn body is cut off, a missing final newline is supplied, a terminated last line must be a valid body, and only then
//! the new body is added and fsynced (`sync_data`, plus parent directory fsync on creation) before returning so a durable receipt is never emitted for an un-fsynced body.
//! Files are opened without following links: the directory must be a real
//! directory, the file a regular file, and a file written to has exactly one link (a link at `<home>/mail/x.jsonl` would send mail text somewhere else).
//! A failed commit after an append leaves a body whose retry appends it again; recovery and the box (by id) make that harmless.
//! Errors say what kind of failure it was, never which conversation: a conversation id is an address.
use super::{body_line, body_parse, pct, Body, Conv, Hdr};
use std::{fs::OpenOptions, io::{Read, Seek, SeekFrom, Write}, path::{Path, PathBuf}}; use crate::plat::fs::OpenOptionsExt;
#[cfg(unix)] use crate::plat::fs::MetadataExt;

#[derive(Debug, PartialEq, Clone, Copy)]
pub enum StoreError { Io, Link, NotRegular, Hardlink, Malformed }
impl std::fmt::Display for StoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self { StoreError::Io => "mail journal i/o failed", StoreError::Link => "mail journal path is a link", StoreError::NotRegular => "mail journal is not a regular file",
            StoreError::Hardlink => "mail journal has more than one link", StoreError::Malformed => "malformed final completed body record" })
    }
}
impl std::error::Error for StoreError {}

pub fn path(home: &Path, conv: &str) -> PathBuf { home.join("mail").join(format!("{}.jsonl", pct(conv))) }

/// `<home>/mail` as a real directory (made if absent); a link in its place is refused
fn dir(home: &Path) -> Result<PathBuf, StoreError> {
    let d = home.join("mail");
    match std::fs::symlink_metadata(&d) {
        Ok(m) if m.file_type().is_symlink() => return Err(StoreError::Link),
        Ok(m) if !m.is_dir() => return Err(StoreError::NotRegular),
        Ok(_) => {}
        Err(_) => { std::fs::create_dir_all(&d).map_err(|_| StoreError::Io)?; if std::fs::symlink_metadata(&d).map_or(true, |m| m.file_type().is_symlink() || !m.is_dir()) { return Err(StoreError::Link) } }
    }
    Ok(d)
}
/// open a journal without following a link; a regular file, and for a write exactly one link
pub fn open(p: &Path, write: bool) -> Result<std::fs::File, StoreError> {
    let mut o = OpenOptions::new(); o.read(true);
    if write { o.append(true).create(true).mode(0o600); }
    checked_open(p, &mut o, write)
}

fn checked_open(p: &Path, o: &mut OpenOptions, write: bool) -> Result<std::fs::File, StoreError> {
    #[cfg(windows)]
    {
        // Opening a directory for append fails before we can inspect its handle.
        if std::fs::symlink_metadata(p).is_ok_and(|m| m.is_dir()) { return Err(StoreError::NotRegular) }
    }
    #[cfg(windows)]
    let file = crate::plat::fs::open_no_link(p, o);
    #[cfg(unix)]
    let file = o.custom_flags(crate::plat::fs::O_NOFOLLOW | crate::plat::fs::O_NONBLOCK).open(p);
    let f = file.map_err(|e| match e.raw_os_error() { Some(crate::plat::errno::ELOOP) => StoreError::Link, Some(crate::plat::errno::EISDIR) => StoreError::NotRegular, _ => StoreError::Io })?;
    let m = f.metadata().map_err(|_| StoreError::Io)?;
    #[cfg(windows)]
    {
        let info = crate::plat::fs::handle_info(&f).map_err(|_| StoreError::Io)?;
        if write && info.nNumberOfLinks != 1 { return Err(StoreError::Hardlink) }
    }
    if !m.is_file() { return Err(StoreError::NotRegular) }
    #[cfg(unix)]
    if write && m.nlink() != 1 { return Err(StoreError::Hardlink) }
    Ok(f)
}

/// the bytes from the second-to-last line start (or the file start) to the end, where they start, and the offset just after the last newline: scans back in chunks
fn tail(f: &mut std::fs::File, size: u64) -> std::io::Result<(Vec<u8>, u64, u64)> {
    let mut buf: Vec<u8> = vec![]; let mut at = size; let chunk = 65536u64;
    loop {
        let from = at.saturating_sub(chunk); let mut part = vec![0u8; (at - from) as usize];
        f.seek(SeekFrom::Start(from))?; f.read_exact(&mut part)?; part.extend_from_slice(&buf); buf = part; at = from;
        let nl = buf.iter().filter(|b| **b == b'\n').count();
        if nl >= 2 || at == 0 { let after = buf.iter().rposition(|b| *b == b'\n').map_or(0, |p| p as u64 + 1) + at; return Ok((buf, at, after)) }
    }
}
/// On Windows, handles opened with `.append(true)` get `FILE_APPEND_DATA` without `FILE_WRITE_DATA`, so `File::set_len` fails with `ERROR_ACCESS_DENIED`.
/// Re-open with `.write(true)` (keeping the same regular-file and single-link checks) solely to truncate an incomplete trailing line.
#[cfg(windows)]
fn truncate_for_repair(p: &Path, cut: u64) -> Result<(), StoreError> {
    let mut o = OpenOptions::new();
    o.read(true).write(true);
    let f = checked_open(p, &mut o, true)?;
    f.set_len(cut).map_err(|_| StoreError::Io)?;
    f.sync_data().map_err(|_| StoreError::Io)?;
    Ok(())
}
/// Append a body to its conversation's file. Ok(true): the end of the journal needed repair.
pub fn append(home: &Path, b: &Body) -> Result<bool, StoreError> {
    let d = dir(home)?; let p = d.join(format!("{}.jsonl", pct(&b.conv.id)));
    let mut f = open(&p, true)?;
    let size = f.metadata().map_err(|_| StoreError::Io)?.len(); let mut repaired = false;
    if size > 0 {
        let (buf, off, cut) = tail(&mut f, size).map_err(|_| StoreError::Io)?;
        if cut != size { repaired = true }
        if cut > 0 { // the last complete line must be a valid body
            let end = (cut - off) as usize; let body = &buf[..end.saturating_sub(1)]; let start = body.iter().rposition(|b| *b == b'\n').map_or(0, |i| i + 1);
            if body_parse(&String::from_utf8_lossy(&body[start..])).is_none() { return Err(StoreError::Malformed) }
        }
        // Recovery accepts a complete body even when the write missed just the newline.
        if repaired && std::str::from_utf8(&buf[(cut - off) as usize..]).ok().and_then(body_parse).is_some() {
            f.write_all(b"\n").map_err(|_| StoreError::Io)?;
        } else if repaired {
            #[cfg(windows)]
            {
                drop(f);
                truncate_for_repair(&p, cut)?;
                f = open(&p, true)?;
            }
            #[cfg(not(windows))]
            {
                f.set_len(cut).map_err(|_| StoreError::Io)?;
            }
        }
    }
    f.write_all(body_line(b).as_bytes()).map_err(|_| StoreError::Io)?;
    f.flush().map_err(|_| StoreError::Io)?;
    f.sync_data().map_err(|_| StoreError::Io)?;
    if size == 0 {
        // Ensure the newly created directory entry is durable across power loss.
        #[cfg(unix)]
        if let Ok(df) = std::fs::File::open(&d) {
            let _ = df.sync_all();
        }
    }
    Ok(repaired)
}
/// The lines of a file that are text: a line that is not UTF-8 is skipped (the journal is the person's data; one bad line must not hide the rest)
pub fn text_lines(f: std::fs::File) -> impl Iterator<Item = String> {
    let mut r = std::io::BufReader::new(f); let mut buf = vec![];
    std::iter::from_fn(move || loop { buf.clear(); match std::io::BufRead::read_until(&mut r, b'\n', &mut buf) { Ok(0) | Err(_) => return None, Ok(_) => { if buf.last() == Some(&b'\n') { buf.pop(); } if let Ok(s) = String::from_utf8(buf.clone()) { return Some(s) } } } })
}
/// Every body of a file, in order; a malformed or incomplete line is skipped. (Whole bodies: for tests and small readers; start-up uses `headers`.)
pub fn read(path: &Path) -> Vec<Body> {
    let Ok(f) = open(path, false) else { return vec![] };
    text_lines(f).filter_map(|l| body_parse(&l)).collect()
}
/// The conversation and header of every body of a file, one line at a time: the text of a body is dropped as soon as its line is read
pub fn headers(path: &Path) -> Vec<(Conv, Hdr)> {
    let Ok(f) = open(path, false) else { return vec![] };
    text_lines(f).filter_map(|l| body_parse(&l)).map(|b| (b.conv, b.mail)).collect()
}

/// MailStore.read for a page: the bodies strictly before `before` (all when empty), newest first, at most `n`, and whether older ones remain.
/// One streaming pass over the journal that stops at the cursor, holding n+1 bodies; Err(None) when the cursor is not in the file.
pub fn page(path: &Path, before: &str, n: usize) -> Result<Option<(Vec<Body>, bool)>, PageError> {
    if n == 0 { return Ok(Some((vec![], false))) }
    let f = match open(path, false) { Ok(f) => f, Err(StoreError::Io) if !path.exists() => return Ok(None), Err(e) => return Err(PageError::Store(e)) };
    let mut ring: std::collections::VecDeque<Body> = std::collections::VecDeque::with_capacity(n + 2);
    let mut found = before.is_empty();
    for l in text_lines(f) {
        let Some(b) = body_parse(&l) else { continue };
        if !before.is_empty() && b.mail.id == before { found = true; break }
        ring.push_back(b); if ring.len() > n + 1 { ring.pop_front(); }
    }
    if !found { return Err(PageError::Cursor) }
    let more = ring.len() > n;
    Ok(Some((ring.into_iter().rev().take(n).collect(), more)))
}
#[derive(Debug, PartialEq)]
pub enum PageError { Cursor, Store(StoreError) }

/// One pass to the last requested id. As for a single ticket and recovery, the first body wins on retry.
pub fn exact(path: &Path, ids: &std::collections::HashSet<String>) -> std::collections::HashMap<String, Body> {
    let mut out = std::collections::HashMap::new();
    let Ok(f) = open(path, false) else { return out };
    for l in text_lines(f) { if let Some(b) = body_parse(&l) { if ids.contains(&b.mail.id) { out.entry(b.mail.id.clone()).or_insert(b); if out.len() == ids.len() { break } } } }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn append_fsyncs_and_repairs_incomplete_tail() {
        let dir = crate::plat::tmp::dir("mail-store-fsync");

        let body = Body {
            conv: Conv {
                id: "conv-1".into(),
                subject: "subject".into(),
                kind: "person".into(),
                ..Conv::default()
            },
            mail: Hdr {
                id: "m-1".into(),
                conv: "conv-1".into(),
                from: "person".into(),
                to: "bot:b1".into(),
                kind: "person".into(),
                want: "act".into(),
                at: 1_700_000_000,
                size: 12,
                ..Hdr::default()
            },
            text: "durable body".into(),
        };

        // First append creates and fsyncs both file and parent dir.
        assert_eq!(append(&dir, &body), Ok(false));
        let p = path(&dir, "conv-1");
        let got = read(&p);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].mail.id, "m-1");

        // Simulate a partial torn line from a crash mid-write.
        let mut f = OpenOptions::new().append(true).open(&p).unwrap();
        f.write_all(b"{\"partial_torn_line").unwrap();
        drop(f);

        // Next append truncates the incomplete tail, appends, and fsyncs.
        let mut body2 = body.clone();
        body2.mail.id = "m-2".into();
        body2.text = "second body".into();
        assert_eq!(append(&dir, &body2), Ok(true));
        let got2 = read(&p);
        assert_eq!(got2.len(), 2);
        assert_eq!(got2[1].mail.id, "m-2");

        // A restart indexes a complete last record without its delimiter. Keep its body too.
        let mut body3 = body.clone();
        body3.mail.id = "m-3".into();
        let mut f = OpenOptions::new().append(true).open(&p).unwrap();
        f.write_all(body_line(&body3).trim_end().as_bytes()).unwrap();
        drop(f);
        assert_eq!(headers(&p).last().unwrap().1.id, "m-3");
        body3.mail.id = "m-4".into();
        assert_eq!(append(&dir, &body3), Ok(true));
        let all = read(&p);
        assert_eq!(all.iter().map(|b| b.mail.id.as_str()).collect::<Vec<_>>(), ["m-1", "m-2", "m-3", "m-4"]);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
