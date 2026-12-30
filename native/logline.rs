//! A log line that cannot be written is lost, and nothing else is. std's `eprintln!` panics when the write fails: with the disk full (hub.log and
//! guard.log are on it) each line ended the task it stood in and poisoned the locks held there, so that no window could connect until the hub was
//! started again; the guard and the window ended whole. These two take the names of std's in every module declared after this one (textual scope),
//! so it has to be the first `mod` of a program, with `#[macro_use]`. The text is the same; it is made first and written in one piece.
//! The next line that can be written says how many were lost.
//! `println!` stays std's: what a command prints is its result, and the command must fail when it cannot give it.
#![allow(unused_macros)] // (not every program uses both)

macro_rules! eprint { ($($t:tt)*) => { $crate::logline::say(format_args!($($t)*), "") }; }
macro_rules! eprintln {
    () => { $crate::logline::say(format_args!(""), "\n") };
    ($($t:tt)*) => { $crate::logline::say(format_args!($($t)*), "\n") };
}

use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

pub fn say(text: std::fmt::Arguments, end: &str) {
    // a test's lines are the test's: only std's own macro is captured with it
    #[cfg(test)] if std::env::var_os("BP_TEST_REAL_STDERR").is_none() { return std::eprint!("{text}{end}") }
    put(&mut std::io::stderr(), format!("{text}{end}"), &LOST)
}
/// Lines this program could not write since the last one it could.
static LOST: AtomicU32 = AtomicU32::new(0);
/// The first text that can be written again says how many were lost before it, on a line of its own: the last one may have stopped half way.
fn put(to: &mut impl std::io::Write, text: String, lost: &AtomicU32) {
    let n = lost.swap(0, Relaxed);
    let text = if n == 0 { text } else { format!("\n[{n} log lines could not be written]\n{text}") };
    if to.write_all(text.as_bytes()).is_err() { lost.fetch_add(n + 1, Relaxed); }
}

#[cfg(test)]
mod tests {
    #[test] fn the_first_line_written_again_says_how_many_were_lost() {
        /// Takes this many bytes, then nothing.
        struct Disk { room: usize, has: Vec<u8> }
        impl std::io::Write for Disk {
            fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
                let n = b.len().min(self.room); if n == 0 { return Err(std::io::Error::other("full")) }
                self.room -= n; self.has.extend(&b[..n]); Ok(n)
            }
            fn flush(&mut self) -> std::io::Result<()> { Ok(()) }
        }
        let (mut d, lost) = (Disk { room: 9, has: vec![] }, super::AtomicU32::new(0));
        for l in ["one\n", "two and more\n", "three\n"] { super::put(&mut d, l.into(), &lost); }
        d.room = 1000;
        for l in ["four\n", "five\n"] { super::put(&mut d, l.into(), &lost); }
        assert_eq!(String::from_utf8(d.has).unwrap(), "one\ntwo a\n[2 log lines could not be written]\nfour\nfive\n");
    }
    #[cfg(target_os = "linux")]
    #[test] fn a_log_that_takes_no_line_ends_nothing() {
        let name = concat!(module_path!(), "::says_with_a_lock_held"); let name = name.split_once("::").unwrap().1;
        let full = std::fs::OpenOptions::new().write(true).open("/dev/full").unwrap(); // (every write to it fails as on a full disk)
        let o = std::process::Command::new(std::env::current_exe().unwrap()).args(["--ignored", "--exact", name, "--nocapture"]).env("BP_TEST_REAL_STDERR", "1").stderr(full).output().unwrap();
        let out = String::from_utf8_lossy(&o.stdout); assert!(o.status.success() && out.contains("1 passed"), "{out}");
    }
    #[cfg(target_os = "linux")]
    #[test] #[ignore = "a_log_that_takes_no_line_ends_nothing runs it with a stderr that is full"]
    fn says_with_a_lock_held() {
        static L: std::sync::Mutex<u8> = std::sync::Mutex::new(7);
        let ended = std::thread::spawn(|| { let n = L.lock().unwrap(); eprintln!("a line {n} {}", 1); eprintln!(); eprint!("{n:?}"); }).join().is_err();
        assert!(!ended && !L.is_poisoned(), "a line that could not be written ended the thread, and the lock it held is poisoned");
    }
}
