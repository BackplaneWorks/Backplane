//! Pictures of a model with no window: `solidcraft-cli snapshot --in <file> --out <png> --view <name> --width W --height H`.
//! Several views come from one program that opens the file once ([`in_one`]); what it does not give is drawn by a `snapshot` of its own.
//! Every step is bounded ([`LIMIT`]): a kernel that stalls on a file is killed and the caller falls back to the hub's own mesher
//! (`kicad::vrender`). The CLI never gets a display (it draws off screen), so nothing appears on the person's screen.
use crate::agents::solidcad::client::{self, CallErr, Client, Mode, Spawn};
use base64::Engine as _;
use serde_json::{json, Value};
use std::{ffi::OsString, path::{Path, PathBuf}, process::Stdio, time::Duration};

/// The longest one `snapshot` may take, and the one program for opening the file and all its pictures together (a 76 MB assembly's import is tens of seconds; past this the kernel is taken as stalled).
pub const LIMIT: Duration = Duration::from_secs(180);
/// The one program's start: it does nothing with a file yet.
const START: Duration = Duration::from_secs(20);
/// Its way out. Nobody waits for it: with a large file it works on for a minute after its input has ended, and is killed then.
const CLOSE: Duration = Duration::from_secs(5);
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
    let mut dirs = super::flatpak::around(src); dirs.extend(out.parent().map(Path::to_path_buf));
    let run = super::flatpak::launch(cli, &super::flatpak::Start { dirs: &dirs, ends: true, ..Default::default() });
    let mut c = crate::proc::tokio_cmd(crate::proc::Kind::Local, &run.program);
    c.args(&run.args).args(args(src, &part, view, w, h)).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped())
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
/// What one program gave: a picture's path or None for each view, or that the file could not even be opened in `limit`.
#[derive(Debug)]
enum One { Views(Vec<Option<String>>), Stalled }

/// The views from one headless `solidcraft-cli mcp`: the file is imported once, not once a view. Its pictures are `snapshot`'s, byte
/// for byte (both draw the model fitted to the view). `limit` is for the file and all pictures together; `Stalled` when it ran out.
async fn in_one(cli: &Path, env: &[(&'static str, OsString)], src: &Path, outs: &[(String, PathBuf)], w: u32, h: u32, limit: Duration) -> One {
    let spawn = Spawn { program: cli.to_path_buf(), mode: Mode::Headless, allow: src.parent().map(Path::to_path_buf).into_iter().collect(), env: env.to_vec() };
    let c = match Client::start_with(&spawn, START, true, |c| { super::die_with_hub_tokio(c); if let Some(d) = src.parent() { c.current_dir(d); } }).await {
        Ok(c) => c,
        Err(why) => { eprintln!("viewer_render: {why}"); return One::Views(vec![None; outs.len()]) }
    };
    let got = drawn(&c, src, outs, w, h, limit).await;
    tokio::spawn(async move { c.close(CLOSE).await });
    got
}
async fn drawn(c: &Client, src: &Path, outs: &[(String, PathBuf)], w: u32, h: u32, limit: Duration) -> One {
    let none = || One::Views(vec![None; outs.len()]);
    let end = tokio::time::Instant::now() + limit;
    let left = || end.saturating_duration_since(tokio::time::Instant::now());
    match c.call("open", &json!({"path": src}), left()).await {
        Ok(r) if !client::is_error(&r) => {}
        Err(CallErr::Timeout) => return One::Stalled,
        Ok(r) => { eprintln!("viewer_render: {} was not opened: {}", src.display(), client::first_text(&r)); return none() }
        Err(e) => { eprintln!("viewer_render: {} was not opened: {}", src.display(), client::say(&e)); return none() }
    }
    let mut got = vec![None; outs.len()];
    for ((view, out), got) in outs.iter().zip(&mut got) {
        match c.call("screenshot", &json!({"view": view, "width": w, "height": h, "source": "model"}), left()).await {
            Ok(r) if !client::is_error(&r) => *got = keep(&r, out),
            Err(CallErr::Timeout) => return One::Stalled,
            Err(CallErr::Exited(why)) => { eprintln!("viewer_render: SolidCraft ended while it drew {}: {}", src.display(), why.trim()); break }
            _ => {}
        }
    }
    One::Views(got)
}
/// A screenshot's picture written to `out` (through a part file, renamed when whole).
fn keep(reply: &Value, out: &Path) -> Option<String> {
    let data = reply["content"].as_array()?.iter().find(|b| b["type"] == "image")?["data"].as_str()?;
    let png = base64::engine::general_purpose::STANDARD.decode(data).ok()?;
    let part = out.with_extension(format!("part-{}.png", std::process::id()));
    let ok = std::fs::write(&part, png).is_ok() && is_png(&part) && crate::plat::fs::rename(&part, out).is_ok();
    if !ok { let _ = std::fs::remove_file(&part); }
    ok.then(|| out.to_string_lossy().into_owned())
}

/// Max concurrent `solidcraft-cli snapshot` subprocesses in `views()`.
const MAX_CONCURRENT_VIEWS: usize = 4;

/// Every view of `src` into `out_dir` as `<stem>.<view>.png`, in order. More than one view: from one program, and only what that did not
/// give from `snapshot`s of their own, up to `MAX_CONCURRENT_VIEWS` at once; the first of those to fail aborts the rest and returns Err.
/// `env`: the program's folders and switches (`embed::data_env`).
pub async fn views(cli: &Path, env: &[(&'static str, OsString)], src: &Path, out_dir: &Path, stem: &str, views: &[String], w: u32, h: u32) -> Result<Vec<String>, String> {
    views_within(cli, env, src, out_dir, stem, views, w, h, LIMIT).await
}
async fn views_within(cli: &Path, env: &[(&'static str, OsString)], src: &Path, out_dir: &Path, stem: &str, views: &[String], w: u32, h: u32, limit: Duration) -> Result<Vec<String>, String> {
    if let Some(v) = views.iter().find(|v| !VIEWS.contains(&v.as_str())) { return Err(format!("unknown view {v}")) }
    let outs: Vec<(String, PathBuf)> = views.iter().map(|v| (v.clone(), out_dir.join(format!("{stem}.{v}.png")))).collect();
    let mut got = vec![None; outs.len()];
    if outs.len() > 1 {
        match in_one(cli, env, src, &outs, w, h, limit).await {
            One::Views(v) => got = v,
            // every `snapshot` would import and draw the same file under the same limit
            One::Stalled => return Err(format!("solidcraft-cli did not open and draw the file within {} s and was stopped", limit.as_secs())),
        }
    }
    let sem = std::sync::Arc::new(tokio::sync::Semaphore::new(MAX_CONCURRENT_VIEWS));
    let mut set = tokio::task::JoinSet::new();
    for (idx, (v, out)) in outs.into_iter().enumerate().filter(|(i, _)| got[*i].is_none()) {
        let (permit, cli, src) = (sem.clone(), cli.to_path_buf(), src.to_path_buf());
        set.spawn(async move {
            let _p = permit.acquire_owned().await.map_err(|_| "snapshot semaphore closed".to_string())?;
            snapshot(&cli, &src, &out, &v, w, h, limit).await?;
            Ok::<(usize, String), String>((idx, out.to_string_lossy().into_owned()))
        });
    }
    while let Some(res) = set.join_next().await {
        match res {
            Ok(Ok((idx, path))) => got[idx] = Some(path),
            Ok(Err(e)) => { set.abort_all(); return Err(e); }
            Err(e) => { set.abort_all(); return Err(format!("snapshot task failed: {e}")); }
        }
    }
    Ok(got.into_iter().flatten().collect())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    /// A stand-in for both ways: `mcp` answers by tool name, `snapshot` writes a picture. Each logs a line. `$S/<name>` switches a fault on.
    const CLI: &str = r#"#!/bin/sh
S="__STATE__"; echo "$1" >> "$S/log"
P=iVBORw0KGgo=
if [ "$1" = snapshot ]; then
  while [ $# -gt 0 ]; do case "$1" in --out) o=$2;; --view) v=$2;; esac; shift; done
  echo "snapshot-of $v" >> "$S/log"; printf '%s' $P | base64 -d > "$o"; exit 0
fi
while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9]*\).*/\1/p'); [ -z "$id" ] && continue
  case "$line" in
    *'"initialize"'*) c='{"type":"text","text":"hi"}';;
    *'"name":"open"'*) [ -f "$S/die" ] && exit 3; [ -f "$S/stall" ] && exec sleep 60; c='{"type":"text","text":"{}"}';;
    *'"view":"front"'*) [ -f "$S/hang" ] && { echo hangs >> "$S/log"; exec sleep 60; }; [ -f "$S/die_drawing" ] && exit 3; c='{"type":"image","data":"'$P'"}';;
    *'"view":"top"'*) if [ -f "$S/no_top" ]; then printf '{"jsonrpc":"2.0","id":%s,"result":{"isError":true,"content":[]}}\n' "$id"; continue; fi; c='{"type":"image","data":"'$P'"}';;
    *) c='{"type":"image","data":"'$P'"}';;
  esac
  printf '{"jsonrpc":"2.0","id":%s,"result":{"content":[%s]}}\n' "$id" "$c"
done
echo ended >> "$S/log"
"#;
    /// The four views with `fault` on: the answer, and what the stand-in logged.
    async fn draw(fault: &str, limit: Duration) -> (Result<Vec<String>, String>, Vec<String>) {
        let tmp = crate::plat::tmp::dir("mechviews"); let d = tmp.path();
        let cli = d.join("solidcraft-cli"); crate::plat::tmp::exe(&cli, CLI.replace("__STATE__", &d.to_string_lossy()));
        if !fault.is_empty() { std::fs::write(d.join(fault), "").unwrap(); }
        let src = d.join("a.step"); std::fs::write(&src, "x").unwrap();
        let want: Vec<String> = ["iso", "front", "top", "right"].map(String::from).into();
        let r = views_within(&cli, &[], &src, d, "a", &want, 40, 30, limit).await;
        if let Ok(paths) = &r {
            assert_eq!(paths.iter().map(|p| Path::new(p).file_name().unwrap().to_str().unwrap()).collect::<Vec<_>>(), ["a.iso.png", "a.front.png", "a.top.png", "a.right.png"]);
            assert!(paths.iter().all(|p| is_png(Path::new(p))));
        }
        let log = || std::fs::read_to_string(d.join("log")).unwrap().lines().map(String::from).collect::<Vec<_>>();
        // the answer is there before the program is even told to end (this runtime has one thread: nothing else ran in between)
        if fault.is_empty() { assert_eq!(log(), ["mcp"], "the answer waited for the program's end"); }
        if matches!(fault, "" | "no_top") { for _ in 0..400 { if log().iter().any(|l| l == "ended") { break } tokio::time::sleep(Duration::from_millis(10)).await; } }
        (r, log())
    }
    #[tokio::test]
    async fn four_views_open_the_file_in_one_program_that_ends_by_itself_after_the_answer() {
        let (r, log) = draw("", LIMIT).await; r.unwrap();
        assert_eq!(log, ["mcp", "ended"]);
    }
    #[tokio::test]
    async fn a_view_the_one_program_fails_is_drawn_by_its_own_and_all_four_come() {
        let (r, mut log) = draw("no_top", LIMIT).await; r.unwrap();
        log.sort(); assert_eq!(log, ["ended", "mcp", "snapshot", "snapshot-of top"]);
    }
    #[tokio::test]
    async fn a_program_that_dies_leaves_every_view_to_snapshots() {
        let (r, log) = draw("die", LIMIT).await; r.unwrap();
        assert_eq!(log.iter().filter(|l| *l == "snapshot").count(), 4);
    }
    #[tokio::test]
    async fn a_program_that_dies_while_drawing_leaves_the_other_views_to_snapshots() {
        let (r, log) = draw("die_drawing", LIMIT).await; r.unwrap();
        assert_eq!(log.iter().filter(|l| *l == "snapshot").count(), 3); assert!(!log.contains(&"snapshot-of iso".into()), "{log:?}");
    }
    #[tokio::test]
    async fn a_program_that_hangs_at_a_picture_gets_no_second_round() {
        let (r, log) = draw("hang", Duration::from_secs(4)).await;
        assert!(r.unwrap_err().contains("did not open and draw the file within 4 s")); assert_eq!(log, ["mcp", "hangs"]);
    }
    #[tokio::test]
    async fn a_file_that_cannot_be_opened_in_time_is_not_imported_four_times_more() {
        let (r, log) = draw("stall", Duration::from_millis(400)).await;
        assert!(r.unwrap_err().contains("did not open and draw the file within")); assert_eq!(log, ["mcp"]);
    }
}
