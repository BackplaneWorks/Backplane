//! A program that runs in a Flatpak sandbox: the hub knows the sandbox's outer process, the X server the program itself, and the
//! program knows only its number inside. This finds the last two from the first (Linux, `/proc`).
use std::{path::Path, sync::Mutex, time::{Duration, Instant}};

/// The program's pid on this computer, and what it takes its own pid for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Inside { pub here: u32, pub there: u32 }

/// The program in the sandbox that `outer` runs; None for a process that is no sandbox, or while its program has not started. Asked at
/// every look at the desktop (25 a second): an answer is kept while its process runs, and `/proc` is searched 4 times a second at most.
pub fn inside(outer: u32) -> Option<Inside> {
    let comm = std::fs::read_to_string(format!("/proc/{outer}/comm")).unwrap_or_default();
    if !matches!(comm.trim(), "bwrap" | "flatpak") { return None }
    static LAST: Mutex<Vec<(u32, Option<Inside>, Instant)>> = Mutex::new(Vec::new());
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, was, at)) = last.iter().find(|x| x.0 == outer) {
        match was { Some(i) if Path::new(&format!("/proc/{}", i.here)).exists() => return *was, None if at.elapsed() < Duration::from_millis(250) => return None, _ => {} }
    }
    let all = std::fs::read_dir("/proc").into_iter().flatten().flatten()
        .filter(|e| e.file_name().to_string_lossy().bytes().all(|b| b.is_ascii_digit()))
        .filter_map(|e| std::fs::read_to_string(e.path().join("status")).ok()).collect::<Vec<_>>();
    let found = of(outer, &all);
    last.retain(|x| x.0 != outer && x.2.elapsed() < Duration::from_secs(3600));
    last.push((outer, found, Instant::now()));
    found
}
/// The same from the text of every `/proc/<pid>/status`: the descendant of `outer` with a number of its own inside that is not the
/// sandbox's own first process.
fn of(outer: u32, all: &[String]) -> Option<Inside> {
    struct P<'a> { name: &'a str, pid: u32, parent: u32, there: Option<u32> }
    let read = |s: &'_ String| -> Option<(String, u32, u32, Option<u32>)> {
        let f = |k: &str| s.lines().find_map(|l| l.strip_prefix(k)).map(str::trim);
        let ns: Vec<u32> = f("NSpid:").unwrap_or("").split_whitespace().filter_map(|n| n.parse().ok()).collect(); // i18n-ok: a field of /proc
        Some((f("Name:")?.to_string(), f("Pid:")?.parse().ok()?, f("PPid:")?.parse().ok()?, ns.get(1..).and_then(|n| n.last()).copied())) // i18n-ok: a field of /proc
    };
    let rows: Vec<_> = all.iter().filter_map(read).collect();
    let ps: Vec<P> = rows.iter().map(|(name, pid, parent, there)| P { name, pid: *pid, parent: *parent, there: *there }).collect();
    let under = |p: &P| { let mut at = p.parent; for _ in 0..16 { if at == outer { return true } match ps.iter().find(|x| x.pid == at) { Some(x) => at = x.parent, None => return false } } false };
    ps.iter().filter(|p| p.there.is_some() && p.name.starts_with("solidcraft") && under(p)).min_by_key(|p| p.there).and_then(|p| Some(Inside { here: p.pid, there: p.there? }))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn status(name: &str, pid: u32, parent: u32, ns: &str) -> String { format!("Name:\t{name}\nPid:\t{pid}\nPPid:\t{parent}\nNSpid:\t{ns}\n") }
    #[test]
    fn a_sandboxed_program_is_found_from_its_outer_process() {
        // as `flatpak run` leaves them: bwrap, the sandbox's first process, SolidCraft; and another sandbox where it is pid 2 as well
        let all = [status("bwrap", 100, 9, "100"), status("bwrap", 110, 100, "110\t1"), status("solidcraft", 112, 110, "112\t2"), status("solidcraft-help", 120, 112, "120\t9"),
            status("bwrap", 200, 9, "200"), status("bwrap", 210, 200, "210\t1"), status("solidcraft", 212, 210, "212\t2"), status("solidcraft", 300, 9, "300")];
        assert_eq!(of(100, &all), Some(Inside { here: 112, there: 2 }));
        assert_eq!(of(200, &all), Some(Inside { here: 212, there: 2 }));
        assert_eq!(of(300, &all), None, "a program with no sandbox is known by its own pid");
        assert_eq!(of(100, &all[..2]), None, "not started yet");
        assert_eq!(inside(std::process::id()), None);
    }
}
