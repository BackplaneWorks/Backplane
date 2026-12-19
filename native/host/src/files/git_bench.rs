//! #2310: what the hub's git costs on the paths a person waits on, measured on this machine. Ignored (it times, it does not check):
//!   cargo test --bin backplane-hub git_bench -- --ignored --nocapture
//! For each path: the median wall time over BENCH_N runs (default 10), the git processes each run started (GIT_TRACE2_EVENT into a fresh
//! folder: one file per git, the ones git itself starts included) and, on Windows, every process (sh, awk and the rest: the job object's count).
use super::git;
use std::time::{Duration, Instant};

fn n_runs() -> usize { std::env::var("BENCH_N").ok().and_then(|v| v.parse().ok()).unwrap_or(10) }

#[cfg(windows)]
mod job {
    use windows_sys::Win32::System::JobObjects::*;
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    pub struct Job(isize);
    impl Job {
        /// This process in a job of its own: everything it starts, and what they start, is counted there.
        pub fn new() -> Option<Job> { unsafe { let h = CreateJobObjectW(std::ptr::null(), std::ptr::null()); if h.is_null() || AssignProcessToJobObject(h, GetCurrentProcess()) == 0 { return None } Some(Job(h as isize)) } }
        pub fn total(&self) -> u64 {
            unsafe {
                let mut info: JOBOBJECT_BASIC_ACCOUNTING_INFORMATION = std::mem::zeroed();
                QueryInformationJobObject(self.0 as _, JobObjectBasicAccountingInformation, &mut info as *mut _ as *mut _, std::mem::size_of_val(&info) as u32, std::ptr::null_mut());
                info.TotalProcesses as u64
            }
        }
    }
}

struct Count { trace: std::path::PathBuf, #[cfg(windows)] job: Option<job::Job> }
impl Count {
    fn new(root: &str) -> Count {
        let trace = std::path::Path::new(root).join("trace2");
        Count { trace, #[cfg(windows)] job: job::Job::new() }
    }
    fn all(&self) -> u64 { #[cfg(windows)] { self.job.as_ref().map_or(0, |j| j.total()) } #[cfg(not(windows))] { 0 } }
    /// `f` once, counted: (wall time, git processes, all processes).
    async fn once<F: std::future::Future>(&self, f: F) -> (Duration, u64, u64) {
        let _ = std::fs::remove_dir_all(&self.trace); std::fs::create_dir_all(&self.trace).unwrap();
        std::env::set_var("GIT_TRACE2_EVENT", &self.trace);
        let a0 = self.all(); let t0 = Instant::now();
        f.await;
        let t = t0.elapsed(); let a = self.all() - a0;
        std::env::remove_var("GIT_TRACE2_EVENT");
        let gits = std::fs::read_dir(&self.trace).map(|d| d.count() as u64).unwrap_or(0);
        (t, gits, a)
    }
}

fn median(mut v: Vec<Duration>) -> Duration { v.sort(); v[v.len() / 2] }
fn line(name: &str, runs: &[(Duration, u64, u64)]) {
    let ms = |d: Duration| d.as_secs_f64() * 1000.0;
    let t: Vec<Duration> = runs.iter().map(|r| r.0).collect();
    let (lo, hi) = (t.iter().min().copied().unwrap_or_default(), t.iter().max().copied().unwrap_or_default());
    let (g, a) = (runs.last().map_or(0, |r| r.1), runs.last().map_or(0, |r| r.2));
    println!("BENCH {name:<34} median {:>8.1} ms  (min {:>7.1}, max {:>7.1})  git {g:>3}  procs {a:>3}", ms(median(t)), ms(lo), ms(hi));
}

async fn sh_git(cwd: &str, a: &[&str]) -> git::Ran { git::proc("git", a, cwd, &[("GIT_AUTHOR_NAME", "t"), ("GIT_AUTHOR_EMAIL", "t@t"), ("GIT_COMMITTER_NAME", "t"), ("GIT_COMMITTER_EMAIL", "t@t")]).await }

/// A KiCad project in a repository much like a person's: 3 design files, 150 other files, 30 commits, an origin/main a few commits back, a tag.
async fn fixture(root: &str) -> String {
    let top = format!("{root}/proj");
    std::fs::create_dir_all(format!("{top}/src")).unwrap();
    sh_git(&top, &["init", "-q", "-b", "main"]).await;
    sh_git(&top, &["config", "core.autocrlf", "false"]).await;
    let pcb = format!("(kicad_pcb (version 20240108)\n{}\n)\n", "  (segment (start 1 2) (end 3 4) (width 0.25) (layer \"F.Cu\") (net 1))\n".repeat(4000));
    std::fs::write(format!("{top}/b.kicad_pcb"), &pcb).unwrap();
    std::fs::write(format!("{top}/b.kicad_sch"), "(kicad_sch (version 20231120))\n".repeat(2000)).unwrap();
    std::fs::write(format!("{top}/b.kicad_pro"), "{}\n").unwrap();
    for i in 0..150 { std::fs::write(format!("{top}/src/f{i}.txt"), format!("file {i}\n").repeat(50)).unwrap() }
    sh_git(&top, &["add", "-A"]).await; sh_git(&top, &["commit", "-qm", "start"]).await;
    for i in 0..30 {
        std::fs::write(format!("{top}/src/f{}.txt", i % 150), format!("edit {i}\n")).unwrap();
        if i % 3 == 0 { std::fs::write(format!("{top}/b.kicad_pcb"), format!("{pcb}; {i}\n")).unwrap() }
        sh_git(&top, &["commit", "-qam", &format!("edit {i}")]).await;
        if i == 25 { sh_git(&top, &["update-ref", "refs/remotes/origin/main", "HEAD"]).await; sh_git(&top, &["tag", "v1"]).await; }
    }
    top
}

/// The hub's own lines for each path; the numbers before and after #2310's change come from this one function.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore]
async fn git_bench() {
    let root = crate::plat::tmp::dir_str("git-bench");
    let top = fixture(&root).await;
    let c = Count::new(&root);
    let n = n_runs();
    let thread = "t1797000000-1";
    let reg = format!("{root}/history.trusted");
    println!("BENCH git {} on {}, {} runs each", git::proc_ro("git", &["--version"], &top, &[]).await.out.trim(), std::env::consts::OS, n);
    // a few turns first, so the history has steps, checkpoints and snapshots to list
    for i in 0..3 {
        std::fs::write(format!("{top}/b.kicad_pcb"), format!("(kicad_pcb)\n; warm {i}\n")).unwrap();
        let _ = git::step_capture(&top, thread, &reg).await;
        crate::agents::hist::checkpoint(top.clone(), thread.into()).await;
        let _ = super::snapshot::snapshot(&top, thread, &super::snapshot::snap_ref(thread, i + 1), "warm", true).await;
    }
    let steps_out = git::step_capture(&top, thread, &reg).await; let _ = steps_out;
    let commits: Vec<String> = git::proc_ro("git", &["rev-list", "-n", "8", "HEAD"], &top, &[]).await.out.lines().map(str::to_string).collect();

    // the PCB/schematic panel opening: history.refs, and history.steps' git (its folders and which step commits each has)
    let mut v = vec![]; for _ in 0..n { v.push(c.once(async { std::hint::black_box(git::refs(&top, thread).await); }).await) } line("panel: history.refs", &v);
    let mut v = vec![]; for _ in 0..n { v.push(c.once(async {
        let d = git::repo_dirs(&top).await; let gd = d.lines().next().unwrap_or("").to_string();
        std::hint::black_box(crate::files::kicad::histsteps::have_for_bench(&gd, &commits).await);
    }).await) } line("panel: history.steps (git)", &v);
    let mut v = vec![]; for _ in 0..n { v.push(c.once(async {
        let d = git::repo_dirs(&top).await; let gd = d.lines().next().unwrap_or("").to_string();
        let (a, _) = tokio::join!(git::refs(&top, thread), crate::files::kicad::histsteps::have_for_bench(&gd, &commits)); std::hint::black_box(a);
    }).await) } line("panel: open (both, as the client asks)", &v);

    // after each tool call: the design history step (nothing changed, and the board changed)
    let mut v = vec![]; for _ in 0..n { v.push(c.once(async { std::hint::black_box(git::step_capture(&top, thread, &reg).await); }).await) } line("tool call: step, unchanged", &v);
    let mut v = vec![]; for i in 0..n {
        std::fs::write(format!("{top}/b.kicad_pcb"), format!("(kicad_pcb)\n; step {i}\n")).unwrap();
        v.push(c.once(async { std::hint::black_box(git::step_capture(&top, thread, &reg).await); }).await)
    } line("tool call: step, board changed", &v);

    // a turn's start: the project snapshot (clean, and with an edit)
    let mut k = 100;
    let mut v = vec![]; for _ in 0..n { k += 1; v.push(c.once(async { std::hint::black_box(super::snapshot::snapshot(&top, thread, &super::snapshot::snap_ref(thread, k), "bench", true).await.ok()); }).await) } line("turn start: snapshot, clean", &v);
    let mut v = vec![]; for i in 0..n { k += 1;
        std::fs::write(format!("{top}/src/f1.txt"), format!("dirty {i}\n")).unwrap();
        v.push(c.once(async { std::hint::black_box(super::snapshot::snapshot(&top, thread, &super::snapshot::snap_ref(thread, k), "bench", true).await.ok()); }).await)
    } line("turn start: snapshot, one edit", &v);

    // a turn's end: its checkpoint and the rail's diff count
    let mut v = vec![]; for i in 0..n {
        std::fs::write(format!("{top}/src/f2.txt"), format!("turn {i}\n")).unwrap();
        v.push(c.once(async { crate::agents::hist::checkpoint(top.clone(), thread.into()).await; }).await)
    } line("turn end: checkpoint", &v);
    let mut v = vec![]; for _ in 0..n { v.push(c.once(async {
        if git::is_repo(&top).await { let m = git::checkpoint_count(&top, thread).await; if m >= 2 { std::hint::black_box(git::checkpoint_diff(&top, thread, 0, m - 1).await); } }
    }).await) } line("turn end: rail diff count", &v);
}
