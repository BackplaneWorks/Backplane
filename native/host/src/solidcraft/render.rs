//! Pictures of a model with no window: `solidcraft-cli snapshot --in <file> --out <png> --view <name> --width W --height H`.
//! One process per view, each bounded ([`LIMIT`]): a kernel that stalls on a file is killed and the caller falls back to the hub's
//! own mesher (`kicad::vrender`). The CLI never gets a display (it draws off screen), so nothing appears on the person's screen.
use std::{path::{Path, PathBuf}, process::Stdio, time::Duration};

/// The longest one view may take (a 76 MB assembly's import is tens of seconds; past this the kernel is taken as stalled).
pub const LIMIT: Duration = Duration::from_secs(180);
/// The views `snapshot --view` takes by name (the hub's mech views are the same seven).
pub const VIEWS: &[&str] = &["iso", "front", "back", "top", "bottom", "left", "right"];

/// The arguments for one view.
pub fn args(src: &Path, out: &Path, view: &str, w: u32, h: u32) -> Vec<String> {
    let s = |p: &Path| p.to_string_lossy().into_owned();
    vec!["snapshot".into(), "--in".into(), s(src), "--out".into(), s(out), "--view".into(), view.into(), "--width".into(), w.to_string(), "--height".into(), h.to_string()]
}
/// What the CLI said went wrong, in a line: its last `error:` line, else its last line.
pub fn failure(stderr: &str, code: Option<i32>) -> String {
    let lines: Vec<&str> = stderr.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    let l = lines.iter().rev().find(|l| l.to_ascii_lowercase().starts_with("error")).or(lines.last()).copied().unwrap_or("");
    if l.is_empty() { format!("solidcraft-cli stopped ({})", code.map_or("killed".into(), |c| format!("exit {c}"))) } else { l.chars().take(300).collect() }
}
/// A PNG's first bytes: what a finished snapshot must start with.
pub fn is_png(f: &Path) -> bool { let mut b = [0u8; 8]; std::fs::File::open(f).and_then(|mut r| std::io::Read::read_exact(&mut r, &mut b)).is_ok() && b == *b"\x89PNG\r\n\x1a\n" }

/// One view of `src` written to `out` (through a part file, renamed when whole). Err says why, and leaves nothing behind.
pub async fn snapshot(cli: &Path, src: &Path, out: &Path, view: &str, w: u32, h: u32, limit: Duration) -> Result<(), String> {
    if !VIEWS.contains(&view) { return Err(format!("unknown view {view}")) }
    let part: PathBuf = out.with_extension(format!("part-{}.png", std::process::id()));
    let mut c = crate::proc::tokio_cmd(crate::proc::Kind::Local, cli);
    c.args(args(src, &part, view, w, h)).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped())
        .env_remove("DISPLAY").env_remove("WAYLAND_DISPLAY").kill_on_drop(true);
    super::die_with_hub_tokio(&mut c);
    if let Some(d) = src.parent() { c.current_dir(d); }
    let child = c.spawn().map_err(|e| format!("could not start {}: {e}", cli.display()))?;
    let r = match tokio::time::timeout(limit, child.wait_with_output()).await {
        Err(_) => Err(format!("solidcraft-cli did not finish the {view} view within {} s and was stopped", limit.as_secs())), // dropped: killed
        Ok(Err(e)) => Err(e.to_string()),
        Ok(Ok(o)) if !o.status.success() => Err(failure(&String::from_utf8_lossy(&o.stderr), o.status.code())),
        Ok(Ok(_)) if !is_png(&part) => Err("solidcraft-cli wrote no picture".into()),
        Ok(Ok(_)) => crate::plat::fs::rename(&part, out).map_err(|e| format!("could not publish {}: {e}", out.display())),
    };
    if r.is_err() { let _ = std::fs::remove_file(&part); }
    r
}
/// Max concurrent `solidcraft-cli snapshot` subprocesses in `views()`.
const MAX_CONCURRENT_VIEWS: usize = 4;

/// Every view of `src` into `out_dir` as `<stem>.<view>.png`, in order. Runs up to
/// `MAX_CONCURRENT_VIEWS` snapshots concurrently; the first failure aborts remaining work and returns Err.
pub async fn views(cli: &Path, src: &Path, out_dir: &Path, stem: &str, views: &[String], w: u32, h: u32) -> Result<Vec<String>, String> {
    if views.len() <= 1 {
        let mut paths = Vec::with_capacity(views.len());
        for v in views {
            let out = out_dir.join(format!("{stem}.{v}.png"));
            snapshot(cli, src, &out, v, w, h, LIMIT).await?;
            paths.push(out.to_string_lossy().into_owned());
        }
        return Ok(paths);
    }
    let sem = std::sync::Arc::new(tokio::sync::Semaphore::new(MAX_CONCURRENT_VIEWS));
    let mut set = tokio::task::JoinSet::new();
    for (idx, v) in views.iter().enumerate() {
        let permit = sem.clone();
        let cli = cli.to_path_buf();
        let src = src.to_path_buf();
        let out = out_dir.join(format!("{stem}.{v}.png"));
        let v = v.clone();
        set.spawn(async move {
            let _p = permit.acquire_owned().await.map_err(|_| "snapshot semaphore closed".to_string())?;
            snapshot(&cli, &src, &out, &v, w, h, LIMIT).await?;
            Ok::<(usize, String), String>((idx, out.to_string_lossy().into_owned()))
        });
    }
    let mut ordered = vec![String::new(); views.len()];
    while let Some(res) = set.join_next().await {
        match res {
            Ok(Ok((idx, path))) => ordered[idx] = path,
            Ok(Err(e)) => { set.abort_all(); return Err(e); }
            Err(e) => { set.abort_all(); return Err(format!("snapshot task failed: {e}")); }
        }
    }
    Ok(ordered)
}

