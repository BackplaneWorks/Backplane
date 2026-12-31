//! The files of a thread's pictures as the hub sent them, kept on this device's disk while the window runs, so a picture that scrolls back
//! into view is not downloaded again (images.rs lets go of pictures out of view after a few MB), and beside each the smaller copy the thread
//! shows, so it is not decoded whole again either. One file of at most `DISK_BYTES`, written
//! round and round: the oldest pictures are written over. It has no name in any folder (`tempfile`), so nobody else opens it and it is gone when
//! the window ends, also after a crash. Any error here is a miss: the picture is fetched, as without this file.
use std::{collections::VecDeque, fs::File, io::{Read, Seek, SeekFrom, Write}, path::PathBuf};

/// The most the file may take on disk. In memory only the list of what is in it stays (`MAX_ITEMS` names).
pub const DISK_BYTES: u64 = 256 << 20;
const MAX_ITEMS: usize = 2048;

/// `own`: this window uploaded it, so the hub has nothing newer to give (`name`).
struct Item { key: String, at: u64, len: usize, own: bool }
pub struct Disk { file: Option<File>, cap: u64, next: u64, items: VecDeque<Item> }

impl Default for Disk {
    /// `BACKPLANE_GPUI_PICTURE_DISK=0` keeps nothing.
    fn default() -> Self {
        if std::env::var("BACKPLANE_GPUI_PICTURE_DISK").is_ok_and(|v| v == "0") { return Self::new(None, 0) }
        #[cfg(test)] let dir = Some(crate::tmp::base());
        // not the temporary folder: that one is memory on many Linux machines
        #[cfg(all(not(test), windows))] let dir = crate::plat::backplane_cache_dir().map(|d| d.join("cache"));
        #[cfg(all(not(test), not(windows)))] let dir = crate::plat::cache_base();
        Self::new(dir, DISK_BYTES)
    }
}
impl Disk {
    pub fn new(dir: Option<PathBuf>, cap: u64) -> Self {
        let file = dir.and_then(|d| { std::fs::create_dir_all(&d).ok()?; tempfile::tempfile_in(d).ok() });
        Self { file, cap, next: 0, items: VecDeque::new() }
    }
    pub fn get(&mut self, key: &str) -> Option<Vec<u8>> {
        let i = self.items.iter().position(|x| x.key == key)?;
        let (at, len) = (self.items[i].at, self.items[i].len);
        let mut b = vec![0; len];
        let f = self.file.as_mut()?;
        if f.seek(SeekFrom::Start(at)).and_then(|_| f.read_exact(&mut b)).is_err() { self.items.remove(i); return None }
        Some(b)
    }
    /// What was kept under `from` before its address was known gets it: a picture this window uploaded.
    pub fn name(&mut self, from: &str, to: &str) {
        if !self.items.iter().any(|x| x.key == from) { return }
        self.items.retain(|x| x.key != to);
        for x in self.items.iter_mut().filter(|x| x.key == from) { x.key = to.into(); x.own = true; }
    }
    pub fn own(&self, key: &str) -> bool { self.items.iter().any(|x| x.key == key && x.own) }
    pub fn forget(&mut self, key: &str) { self.items.retain(|x| x.key != key); }
    pub fn put(&mut self, key: &str, bytes: &[u8]) {
        let len = bytes.len() as u64;
        self.items.retain(|x| x.key != key);
        let Some(f) = self.file.as_mut().filter(|_| len > 0 && len <= self.cap) else { return };
        let at = if self.next + len > self.cap { 0 } else { self.next };
        // what lies where this goes is no longer whole
        self.items.retain(|x| x.at + x.len as u64 <= at || x.at >= at + len);
        if f.seek(SeekFrom::Start(at)).and_then(|_| f.write_all(bytes)).is_err() { return }
        self.next = at + len;
        if self.items.len() >= MAX_ITEMS { self.items.pop_front(); }
        self.items.push_back(Item { key: key.into(), at, len: bytes.len(), own: false });
    }
    #[cfg(test)] fn on_disk(&self) -> u64 { self.file.as_ref().map_or(0, |f| f.metadata().unwrap().len()) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    #[test] fn the_file_never_passes_its_limit_and_gives_back_only_whole_pictures() {
        let dir = crate::tmp::dir("picdisk");
        let mut d = Disk::new(Some(dir.to_path_buf()), 1000);
        let pic = |i: usize| vec![i as u8; 90 + (i * 37) % 300];
        for i in 0..200 {
            d.put(&format!("/{i}"), &pic(i));
            assert!(d.on_disk() <= 1000);
            assert_eq!(d.get(&format!("/{i}")).unwrap(), pic(i), "the newest is always there");
            for j in 0..=i { if let Some(b) = d.get(&format!("/{j}")) { assert_eq!(b, pic(j)); } }
        }
        assert!(d.items.iter().map(|x| x.len).sum::<usize>() <= 1000);
        d.put("/199", b"new"); assert_eq!(d.get("/199").unwrap(), b"new", "one name, its last content");
        d.put("/big", &[1; 1001]); assert!(d.get("/big").is_none());
        assert_eq!(std::fs::read_dir(&*dir).unwrap().count(), if cfg!(unix) { 0 } else { 1 }, "the file has no name");
        for i in 0..3 * MAX_ITEMS { d.put(&format!("/s{i}"), b"x"); }
        assert!(d.items.len() <= MAX_ITEMS);
        let mut off = Disk::new(None, 1000); off.put("/a", b"a"); assert!(off.get("/a").is_none());
    }
}
