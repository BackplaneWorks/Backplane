//! M6 files stream: the Files tab (`files.dir`), `/img`, and what follows (plots, git, KiCad IPC).
//! Registers its handlers with the hub through api.rs; the one line in main.rs is `files::start`.
pub mod dir;
pub(crate) mod history_guard;
pub(crate) mod others;
pub mod explore;
pub mod export10;
pub mod attach;
pub mod attach_http;
pub mod waiting;
pub(crate) mod room_images;
pub mod blob;
pub mod blobsmall;
mod jpegenc;
pub mod fm;
mod editor;
pub mod imgroutes;
pub mod mimg;
pub mod ops;
pub mod openlink;
pub mod watch_dir;
pub mod tools;
pub mod git;
pub mod reach;
mod idxmemo;
pub mod newindex;
mod oldindex;
#[cfg(test)] mod mend_tests;
mod mend;
mod swap;

pub(crate) mod exclusive;
pub mod stepcap;
pub mod hunks;
pub mod codeview;
pub mod snapshot;
pub mod mirrorfetch;
pub mod mirrorpush;
pub mod mirrorlist;
pub mod syncsafe;
pub mod reviewask;
mod mech_list;
mod filelist;
#[allow(dead_code)] // the desktop calls more of it
mod find_score;
pub mod misc;
pub mod rv;
pub mod serve;
pub mod share;
pub mod threadpath;
pub mod webimg;
#[path = "../kicad/mod.rs"]
pub mod kicad;
#[path = "../altium/mod.rs"]
pub mod altium;

use crate::{api::{Caller, Fut, HttpHandler, HttpReply, RpcHandler}, auth::Req, hub::Hub};
use serde_json::{json, Value};
use std::{path::{Path, PathBuf}, sync::Arc};

/// The file and git requests alone, on a test's hub (wire/beside_tests.rs).
#[cfg(test)] pub fn register_for_test(hub: &Hub) { hub.register_rpc(Arc::new(Files)); hub.register_rpc(Arc::new(GitRpc)); hub.register_rpc(Arc::new(misc::Misc)); }
pub fn start(hub: Arc<Hub>) {
    watch_dir::start(hub.clone());
    oldindex::start(&hub);
    mend::start(&hub);
    hub.register_http(Arc::new(Img));
    hub.register_http(Arc::new(webimg::WebImg));
    hub.register_http(Arc::new(blob::BlobHttp));
    hub.register_http(Arc::new(Downloads));
    hub.register_rpc(Arc::new(Files));
    hub.register_rpc(Arc::new(GitRpc));
    hub.register_rpc(Arc::new(misc::Misc));
    hub.register_rpc(Arc::new(rv::Rv));
    hub.register_rpc(Arc::new(export10::Export10));
    kicad::start(&hub);
    crate::solidcraft::start(&hub);
    imgroutes::start(&hub);
    share::start(&hub);
}

/// ThreadPath.of for the read model (threadpath.rs): the folder of a thread or `project-home-<id>`, None when it does not resolve.
pub async fn root_of(hub: &Arc<Hub>, id: &str) -> Option<PathBuf> {
    let m = hub.model().await;
    threadpath::resolve(id,
        |i| m.threads.get(i).map(|t| threadpath::T { project: &t.project, worktree: &t.worktree, deleted: t.deleted }),
        |i| m.projects.get(i).map(|p| threadpath::P { root: &p.root, removed: p.removed })).map(PathBuf::from)
}
/// Whether `d` is the thread's own worktree and `top`, where git found a repository for it, is another folder's: with its `.git` gone git goes on upwards, to the
/// main checkout most of the time, and would write there. Then what to say. It goes by the worktree the hub has for the thread: a project may well be a
/// folder of its repository, and its worktrees are then the same folder of theirs.
pub async fn strayed(hub: &Arc<Hub>, th: &str, d: &str, top: &str) -> Option<String> {
    let (wt, root) = { let m = hub.model().await; let t = m.threads.get(th)?; if t.project.is_empty() || t.project == crate::sidebar::CHATS { return None } (t.worktree.clone(), m.projects.get(&t.project).map(|p| p.root.clone()).unwrap_or_default()) };
    if wt.is_empty() || root.is_empty() || !same_folder(d, Path::new(&wt)) || same_folder(d, Path::new(&root)) { return None }
    let under = match snapshot::top_of(&root).await { Ok(Some(t)) => match (std::fs::canonicalize(&root), std::fs::canonicalize(&t)) { (Ok(r), Ok(t)) => r.strip_prefix(&t).map(|p| p.to_path_buf()).unwrap_or_default(), _ => Default::default() }, _ => Default::default() };
    if same_folder(d, Path::new(top)) || same_folder(d, &Path::new(top).join(under)) { return None }
    Some(lost(d, top, &root))
}
/// The command is one to copy: it works from any folder, whatever the project's is called.
fn lost(d: &str, top: &str, root: &str) -> String {
    let root = if cfg!(windows) { format!("\"{root}\"") } else { kicad::checkrun::shell_quote(root) };
    format!("this thread's worktree {d} has lost its own .git, and git takes it for a part of {top}. No file was changed. To mend it: `git -C {root} worktree repair`")
}
#[cfg(all(test, unix))] #[test] fn the_command_that_mends_a_worktree_works_as_it_is_printed() {
    let d = crate::plat::tmp::dir("lost-names"); let git = |at: &Path, a: &[&str]| { let o = crate::proc::std_cmd(crate::proc::Kind::Local, "git").arg("-C").arg(at).args(["-c", "user.name=t", "-c", "user.email=t@t"]).args(a).output().unwrap(); assert!(o.status.success(), "{a:?}: {}", String::from_utf8_lossy(&o.stderr)); String::from_utf8(o.stdout).unwrap() };
    for name in ["plain", "with a space", "größe 板", "it's $HOME"] {
        let root = d.join(name); std::fs::create_dir(&root).unwrap(); git(&root, &["init", "-q", "-b", "main"]); git(&root, &["commit", "-q", "--allow-empty", "-m", "i"]); let w = root.join("w t"); git(&root, &["worktree", "add", "-q", "--detach", "w t"]);
        std::fs::remove_file(w.join(".git")).unwrap(); let said = lost(&w.to_string_lossy(), &root.to_string_lossy(), &root.to_string_lossy()); let run = said.split('`').nth(1).unwrap();
        let o = crate::proc::std_cmd(crate::proc::Kind::Local, "sh").args(["-c", run]).current_dir("/").output().unwrap(); assert!(o.status.success(), "{run}: {}", String::from_utf8_lossy(&o.stderr));
        assert_eq!(std::fs::canonicalize(git(&w, &["rev-parse", "--show-toplevel"]).trim_end()).unwrap(), std::fs::canonicalize(&w).unwrap(), "{run}");
    }
}
/// Whether two paths name one folder, links and letter case aside.
pub fn same_folder(a: &str, b: &Path) -> bool { match (std::fs::canonicalize(a), b.canonicalize()) { (Ok(a), Ok(b)) => a == b, _ => false } }
/// The folder the Files tab shows and acts on: the thread's folder, or for a hardware project's thread the main checkout its design is
/// shown from (kicad/canonical.rs `design_root`, as the viewer's Files page lists it). The thread's code worktree holds none of the design
/// files, so a folder opened in place, a rename or a download read there missed what the tab lists (`mech/` showed no rows).
pub async fn pane_root(hub: &Arc<Hub>, id: &str) -> Option<PathBuf> {
    let root = root_of(hub, id).await?;
    // a folder that does not answer stays the thread's own here: who asks it next (reach.rs) says so
    let r = root.to_string_lossy().into_owned(); if reach::ask(&r).await.is_err() { return Some(root) }
    Some(PathBuf::from(reach::blocking(move || crate::files::kicad::canonical::design_root(&r)).await))
}

/// The rail's Diff badge (present/rail.rs): how many files each thread's diff holds, as the hub's info `rail.diff` (a JSON object of
/// thread to count, zero left out), so every client's rail says it without the Diff page having been opened. Counted when a turn ends
/// (agents/mod.rs, after its checkpoint) and whenever the Diff page reads the diff; at most RAIL_DIFF_KEPT threads, the oldest counted going first.
static RAIL_DIFF: std::sync::Mutex<Vec<(String, usize)>> = std::sync::Mutex::new(Vec::new());
const RAIL_DIFF_KEPT: usize = 200;
/// The files a unified diff names.
pub fn diff_files(diff: &str) -> usize { diff.lines().filter(|l| l.starts_with("diff --git ")).count() }
/// Keep `thread`'s count; the info's new text when it changed.
fn rail_diff_keep(thread: &str, n: usize) -> Option<String> {
    let mut kept = RAIL_DIFF.lock().unwrap();
    let was = kept.iter().position(|(t, _)| t == thread).map(|i| kept.remove(i).1).unwrap_or(0);
    if n > 0 { kept.push((thread.to_string(), n)); if kept.len() > RAIL_DIFF_KEPT { kept.remove(0); } }
    (was != n).then(|| Value::Object(kept.iter().map(|(t, n)| (t.clone(), json!(n))).collect()).to_string())
}
pub async fn rail_diff_set(hub: &Arc<Hub>, thread: &str, n: usize) {
    if let Some(text) = rail_diff_keep(thread, n) { hub.set_info("rail.diff", &text).await; }
}
/// A turn ended and its checkpoint is made (agents/mod.rs): count the files between the thread's first checkpoint and that one. It reads
/// refs only; the work tree is never snapshotted here, so the next turn's start and its checkpoint wait on nothing.
pub async fn rail_diff_count(hub: &Arc<Hub>, thread: &str, cwd: &str) {
    if cwd.is_empty() { return }
    let (c, t) = (cwd.to_string(), thread.to_string());
    let Ok(Some(diff)) = reach::apart(cwd, move || async move {
        if !git::is_repo(&c).await.unwrap_or(false) { return None }
        let n = git::checkpoint_count(&c, &t).await;
        if n < 2 { None } else { Some(git::checkpoint_diff(&c, &t, 0, n - 1).await) }
    }).await else { return };
    if !git::failed(&diff) { rail_diff_set(hub, thread, diff_files(&diff)).await; }
}

struct Img;
impl HttpHandler for Img {
    fn routes(&self) -> &'static [&'static str] { &["/img"] }
    /// Img.serve: the hub already checked the pairing token. The path is `from_uri`-decoded, must be
    /// viewable (image, PDF or text note, absolute or `~/`), and is read without following a final link.
    fn call<'a>(&'a self, _hub: &'a Arc<Hub>, req: &'a Req) -> Fut<'a, HttpReply> {
        Box::pin(async move {
            let path = fm::from_uri(&req.param("path"));
            if !fm::viewable(&path) { return HttpReply::text("404 Not Found", "not an image") }
            let real = match path.strip_prefix("~/") {
                Some(rest) => format!("{}/{rest}", crate::plat::dirs::home_or_empty()),
                None => path.clone(),
            };
            let (ct, range, held) = (fm::ctype(&path), req.header("range").to_string(), req.header("if-none-match").to_string());
            tokio::task::spawn_blocking(move || serve::unless_held(serve::send(&real, ct, &range), &held)).await.unwrap_or_else(|_| HttpReply::text("500 Internal Server Error", "cannot read preview"))
        })
    }
}

struct Downloads;
impl HttpHandler for Downloads {
    fn routes(&self) -> &'static [&'static str] { &["/files/get", "/files/zip", "/view/get", "/view/ver", "/view/git"] }
    fn call<'a>(&'a self, hub: &'a Arc<Hub>, req: &'a Req) -> Fut<'a, HttpReply> {
        Box::pin(async move {
            let err = |status: &'static str, msg: &str| HttpReply {
                status,
                ctype: "text/plain; charset=utf-8".into(),
                extra: format!("Cache-Control: private, no-store\r\n{}", serve::MEDIA_SECURITY_HEADERS),
                body: msg.as_bytes().to_vec(),
            };
            let thread = fm::from_uri(&req.param("thread"));
            if req.route().starts_with("/files/") && !fm::files_safe(&fm::from_uri(&req.param("path"))) { return err("400 Bad Request", "that path is not in this project") }
            let Some(root) = root_of(hub, &thread).await else {
                // /view/*: Hub.bot.view's refusal; /files/*: FilesHttp.root
                return if req.route().starts_with("/view/") { err("403 Forbidden", "not a thread of this machine, or not a file the viewers read") } else { err("404 Not Found", "no such thread") };
            };
            if let Err(s) = reach::ask(&root.to_string_lossy()).await { return err("504 Gateway Timeout", &s.to_string()) }
            if req.route() == "/files/get" && req.param("inline") == "1" {
                // the explorer's viewers: a PDF, picture or video in place, with ranges (serve::send keeps the sandbox CSP on every reply)
                let (root, rel, range) = (pane_root(hub, &thread).await.unwrap(), fm::from_uri(&req.param("path")), req.header("range").to_string());
                return match ops::inline_path(&root, &rel) {
                    Ok((p, ct)) => tokio::task::spawn_blocking(move || serve::send(&p.to_string_lossy(), ct, &range)).await.unwrap_or_else(|_| err("500 Internal Server Error", "cannot read file")),
                    Err(e) => err("404 Not Found", &e),
                };
            }
            if req.route() == "/files/get" && req.param("raw") == "1" {
                // the hex, archive and font viewers: any file of the project as bytes, by range, never as a page
                let (root, rel, range) = (pane_root(hub, &thread).await.unwrap(), fm::from_uri(&req.param("path")), req.header("range").to_string());
                return match ops::raw_path(&root, &rel) {
                    Ok(p) => tokio::task::spawn_blocking(move || serve::send(&p.to_string_lossy(), "application/octet-stream", &range)).await.unwrap_or_else(|_| err("500 Internal Server Error", "cannot read file")),
                    Err(e) => err("404 Not Found", &e),
                };
            }
            if req.route() == "/files/get" {
                let (root, rel) = (pane_root(hub, &thread).await.unwrap(), fm::from_uri(&req.param("path")));
                return match tokio::task::spawn_blocking(move || ops::read(&root, &rel).map(|b| (b, rel))).await {
                    Ok(Ok((b, rel))) => HttpReply { status: "200 OK", ctype: "application/octet-stream".into(), extra: format!("Cache-Control: private, no-store\r\nContent-Disposition: attachment; filename=\"{}\"\r\n{}", fm::last(&rel).replace(['"', '\r', '\n', '\\'], "_"), serve::MEDIA_SECURITY_HEADERS), body: b },
                    Ok(Err(e)) => err("404 Not Found", &e),
                    Err(_) => err("500 Internal Server Error", "cannot read file"),
                };
            }
            if req.route() == "/files/zip" {
                let (root, rel) = (pane_root(hub, &thread).await.unwrap(), fm::from_uri(&req.param("path")));
                return match tokio::task::spawn_blocking(move || ops::zip_dir(&root, &rel).map(|b| (b, rel))).await {
                    Ok(Ok((b, rel))) => HttpReply { status: "200 OK", ctype: "application/zip".into(), extra: format!("Cache-Control: private, no-store\r\nContent-Disposition: attachment; filename=\"{}.zip\"\r\n{}", { let n = fm::last(&rel); if n.is_empty() { "project" } else { n } }.replace(['"', '\r', '\n', '\\'], "_"), serve::MEDIA_SECURITY_HEADERS), body: b },
                    Ok(Err(e)) => err("404 Not Found", &e),
                    Err(_) => err("500 Internal Server Error", "cannot zip"),
                };
            }
            err("501 Not Implemented", "this route is not served by this hub")
        })
    }
}

struct Files;
impl RpcHandler for Files {
    fn methods(&self) -> &'static [&'static str] { &["files.dir", "files.op", "files.read", "files.git", "files.reveal", "files.video", "files.tree"] }
    fn call<'a>(&'a self, hub: &'a Arc<Hub>, who: &'a Caller, id: &'a Value, method: &'a str, p: &'a Value) -> Fut<'a, Vec<Value>> {
        Box::pin(async move {
            match method {
                "files.dir" => vec![files_dir(hub, id, p).await],
                "files.op" | "files.read" => vec![files_op(hub, id, method, p).await],
                "files.git" => vec![files_git(hub, id, p).await],
                "files.reveal" => vec![files_reveal(hub, id, p).await],
                "files.video" => vec![files_video(hub, id, p).await],
                "files.tree" => vec![files_tree(hub, who, id, p).await],
                _ => vec![json!({"t":"reply","id":id,"ok":false,"error":"unknown method"})],
            }
        })
    }
}

/// DirJob.sent: `{fmEntries, fmDir, fmRoot, thread}` on success; on failure ok=false with
/// `{text, fmEntries:"", fmError, fmDir, thread}`.
async fn files_dir(hub: &Arc<Hub>, id: &Value, p: &Value) -> Value {
    let (thread, rel) = (p.get("thread").and_then(Value::as_str).unwrap_or(""), p.get("path").and_then(Value::as_str).unwrap_or(""));
    // Hub.dir.k: a path that fails Fm.files.safe is refused first, then a thread with no folder (Hub.folder.job)
    if !fm::files_safe(rel) { return json!({"t":"reply","id":id,"ok":false,"error":"that folder is not in this project"}) }
    let Some(root) = pane_root(hub, thread).await else { return threadpath::refusal(id) };
    if let Err(s) = reach::ask(&root.to_string_lossy()).await { let mut r = s.reply(id, thread); r["result"]["fmEntries"] = json!(""); r["result"]["fmError"] = json!(s.to_string()); r["result"]["fmDir"] = json!(rel); return r }
    let (r, rel_o) = (root.clone(), rel.to_string());
    let listed = tokio::task::spawn_blocking(move || dir::list(&r, &rel_o)).await.unwrap_or(Err(dir::UNAVAILABLE));
    match listed {
        Ok(text) => json!({"t":"reply","id":id,"ok":true,"result":{"fmEntries":text,"fmDir":rel,"fmRoot":root.to_string_lossy(),"thread":thread}}),
        Err(e) => json!({"t":"reply","id":id,"ok":false,"result":{"text":e,"fmEntries":"","fmError":e,"fmDir":rel,"thread":thread}}),
    }
}

struct GitRpc;
impl RpcHandler for GitRpc {
    fn methods(&self) -> &'static [&'static str] { &["git.status", "git.diff", "git.revert", "history.refs", "git.act", "git.review", "git.hunk"] }
    fn call<'a>(&'a self, hub: &'a Arc<Hub>, _who: &'a Caller, id: &'a Value, method: &'a str, p: &'a Value) -> Fut<'a, Vec<Value>> {
        Box::pin(async move {
            let s = |k: &str| p.get(k).and_then(Value::as_str).unwrap_or("").to_string();
            let raw = |k: &str, d: &str| match p.get(k) { Some(Value::String(x)) => x.clone(), Some(Value::Number(n)) => n.to_string(), _ => d.to_string() };
            let thread = s("thread");
            let reply = |ok: bool, r: Value| json!({"t":"reply","id":id,"ok":ok,"result":r});
            // Hub.git -> Hub.folder.job: with no resolved folder nothing is scheduled (law thread_folder_refuses_job)
            let Some(cwd_p) = root_of(hub, &thread).await else { return vec![threadpath::refusal(id)] };
            let cwd = cwd_p.to_string_lossy().into_owned();
            // a folder that does not answer is said so, before anything asks it: never "not a repository", never nothing
            let available = match reach::ask(&cwd).await { Ok(found) => found, Err(s) => { let mut r = s.reply(id, &thread); if method == "git.diff" { r["result"]["diff"] = json!(format!("error: {s}")); } return vec![r] } };
            if method == "git.review" && !available {
                let mut page = no_repo_page(&cwd);
                page["summary"] = json!("Project folder is unavailable.");
                return vec![reply(true,json!({"review":page,"thread":thread,"nogit":cwd}))];
            }
            if method == "history.refs" {
                let (c, t) = (cwd.clone(), thread.clone());
                let out = match reach::apart(&cwd, move || async move { let dcwd = kicad::canonical::design_root(&c); git::refs(&dcwd, &t).await }).await.and_then(|r| r) { Ok(o) => o, Err(s) => return vec![s.reply(id, &thread)] };
                let ls: Vec<&str> = out.split('\n').collect(); let at = |i: usize| ls.get(i).copied().unwrap_or("");
                let f = kicad::canonical::for_cwd(&cwd); // history names main's canonical board, never the worktree twin
                return vec![reply(true, json!({"thread":thread,"git":at(0),"top":at(1),"refs":ls.iter().skip(2).copied().collect::<Vec<_>>().join("\n"),"pcb":f.pcb,"sch":f.sch}))];
            }
            if matches!(method, "git.act" | "git.revert" | "git.hunk") {
                if let Err(why) = history_guard::check(hub, &thread, None).await {
                    note(hub, &thread, "error", &why).await;
                    return vec![reply(false, json!({"text":why,"thread":thread}))];
                }
                // every one of these writes where git finds the repository
                let top = match snapshot::top_of(&cwd).await { Ok(t) => t, Err(s) => return vec![s.reply(id, &thread)] };
                if let Some(why) = match &top { Some(t) => strayed(hub, &thread, &cwd, t).await, None => None } {
                    note(hub, &thread, "error", &format!("Not done: {why}")).await;
                    return vec![reply(false, json!({"text":why,"thread":thread}))];
                }
            }
            let init = method == "git.act" && s("action") == "init";
            let repo = if init { true } else { match git::repo_probe(&cwd).await {
                Ok((_, Some(e))) => {
                    let mut result = json!({"thread":thread,"text":e});
                    if method == "git.diff" { result["diff"] = json!(format!("error: {e}")); }
                    return vec![json!({"t":"reply","id":id,"ok":false,"error":e,"result":result})]
                }
                Ok((r, None)) => r, Err(s) => return vec![s.reply(id, &thread)],
            } };
            if !repo {
                return vec![if method == "git.diff" { reply(true, json!({"diff":"","thread":thread,"nogit":cwd})) }
                    else if method == "git.review" { reply(true, json!({"review":no_repo_page(&cwd),"thread":thread,"nogit":cwd})) } else { reply(false, json!({"text":format!("not a git repository: {cwd}")})) }];
            }
            let scope = hunks::Scope::of(&s("scope")); let ctx: u64 = raw("context", "3").parse().unwrap_or(3);
            match method {
                // the Diff page as every client draws it, and what is done to its hunks: each in a function of its own, and boxed. This handler's
                // frame is on the stack of every git request (a phone's `viewer.diff` is served many futures deep, on a worker's 2 MiB): what
                // the page needs must not be in it.
                "git.review" => Box::pin(review_reply(hub, id, &thread, &cwd, scope, ctx)).await,
                "git.hunk" => Box::pin(hunk_reply(hub, id, p, &thread, &cwd, scope, ctx)).await,
                "git.status" => { let c = cwd.clone(); vec![match reach::apart(&cwd, move || async move { git::status(&c).await }).await { Ok(t) => reply(true, json!({"status":t,"thread":thread})), Err(s) => s.reply(id, &thread) }] }
                "git.diff" => {
                    // on a task of its own, as the page is (code_page_apart): a phone's `viewer.diff` reaches here as deep as its `viewer.review` does
                    let (c2, t2, a2, b2) = (cwd.clone(), thread.clone(), raw("from", "0"), raw("to", "-1"));
                    let r = reach::apart(&cwd, move || async move { git::diff(&c2, &t2, &a2, &b2).await }).await.unwrap_or_else(|s| format!("error: {s}"));
                    if !git::failed(&r) && raw("from", "0") == "0" && raw("to", "-1") == "-1" { rail_diff_set(hub, &thread, diff_files(&r)).await; }
                    vec![reply(!git::failed(&r), json!({"diff":r,"thread":thread}))] }
                "git.act" => { // GitJob 5n / AgentJob: no message means the thread's title (the model-written message is the agents stream's)
                    let action = if p.get("action").is_some() { s("action") } else { "commit".into() };
                    let title = { let m = hub.model().await; m.threads.get(&thread).map(|t| t.title.clone()).unwrap_or_default() };
                    let message = match p.get("message").and_then(Value::as_str) { Some(m) if !m.is_empty() => m.to_string(), _ => if action == "init" { "start".into() } else if title.is_empty() { "Backplane: changes from this thread".into() } else { title } };
                    let warning = others::unfinished(hub, &thread, &cwd, &action).await;
                    // (a bot's folder: its threads' folders stay out of its first commit too)
                    let bots = action == "init" && std::path::Path::new(&cwd).parent() == Some(crate::bots::relocate::root(&hub.cfg.home).as_path());
                    let (c, a) = (cwd.clone(), action.clone());
                    let r = reach::apart(&cwd, move || async move { if bots { git::init_without(&c, crate::bots::own::THREADS).await } else { git::act(&c, &a, &message, "", "").await } }).await.unwrap_or_else(|s| format!("error: {s}"));
                    note(hub, &thread, if git::failed(&r) { "error" } else { "info" }, &format!("{action}{}{}", if r.is_empty() { String::new() } else { format!(": {}", r.trim()) }, if r.starts_with("commit: ") && !r.starts_with("commit: nothing to commit") { &warning } else { "" })).await;
                    // GitJob.text.pr: a pull request just opened gets its parts change, after the answer's note
                    if !git::failed(&r) && git::last_line(&r).starts_with("pr: http") {
                        let w = rv::pr_note(&cwd, git::last_line(&r)[4..].trim()).await;
                        if !w.is_empty() { note(hub, &thread, "info", &w).await }
                    }
                    vec![reply(!git::failed(&r), json!({"text":r,"thread":thread}))]
                }
                _ => { // git.revert
                    let n: u64 = raw("turn", "0").parse().unwrap_or(0);
                    if let Err(why) = others::before(hub, &thread, &cwd, others::Back::Revert(n), _who.client > 0).await { return vec![reply(false, json!({"text":why,"thread":thread}))] }
                    let (c, t) = (cwd.clone(), thread.clone());
                    let (r, kept) = reach::apart(&cwd, move || async move { git::checkpoint_revert_kept(&c, &t, n).await }).await.unwrap_or_else(|s| (format!("error: {s}"), None));
                    if git::failed(&r) {
                        let why = r.trim().strip_prefix("error: ").unwrap_or(&r);
                        let hint = if why == "fatal: Needed a single revision" { " The checkpoint could not be read. Choose another turn." } else { "" };
                        note(hub, &thread, "error", &format!("Could not revert to turn {n}.{hint} {why}")).await;
                    } else {
                        others::after(hub, &thread, &cwd, others::Back::Revert(n), None, kept);
                        let detail = if r.is_empty() { String::new() } else { format!(": {}", r.trim()) };
                        note(hub, &thread, "info", &format!("reverted to turn {n}{detail}")).await;
                    }
                    vec![reply(!git::failed(&r), json!({"text":r,"thread":thread}))]
                }
            }
        })
    }
}
/// A thread's review comments, all of them, from the agents' world (agents/world.rs `reviews`): for `review.list`, the Diff page and a review being sent.
/// Waits for the world, so never called with it held.
pub async fn thread_comments(hub: &Arc<Hub>, th: &str) -> Vec<kicad::review::Comment> {
    if let Some(ag) = hub.agents.get().and_then(std::sync::Weak::upgrade) { return ag.review_list(th).await }
    // a hub whose agents did not start (safe mode, a step that failed): the log's tail, off the async workers
    let (h, t) = (hub.clone(), th.to_string());
    tokio::task::spawn_blocking(move || tail_comments(&h, &t)).await.unwrap_or_default()
}
/// The comments folded from the review acts in the last 300,000 lines of the log.
pub(crate) fn tail_comments(hub: &Arc<Hub>, th: &str) -> Vec<kicad::review::Comment> {
    use kicad::review as rv;
    let n = hub.store.len(); let from = n.saturating_sub(300_000);
    let Ok(lines) = hub.store.range(from, n) else { return vec![] };
    let mark = format!("\"thread\":{}", Value::String(th.to_string()));
    let ops: Vec<rv::Op> = lines.iter().filter(|l| l.contains("\"tone\":\"review\"") && l.contains(&mark)).filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .filter(|e| e["$"] == "ActivityLogged" && e["thread"] == th).filter_map(|e| rv::of(e["tone"].as_str().unwrap_or(""), e["kind"].as_str().unwrap_or(""), e["summary"].as_str().unwrap_or(""), e["at"].as_u64().unwrap_or(0))).collect();
    rv::fold(&ops)
}
/// The Diff page for a thread's folder in a scope (files/codeview.rs `page`), or git's own words when the diff could not be read.
/// The Diff page of a folder that is no repository: nothing to show, said in the page's own shape.
fn no_repo_page(cwd: &str) -> Value { codeview::page(&hunks::Parsed::default(), None, &[], &codeview::Opts { scope: hunks::Scope::Thread, context: 3, none: cwd, counts: (0, 0), undo: "" }) }
/// `git.review`: the Diff page as every client draws it (files/codeview.rs): the scope's diff with its hunks, what is staged, and the line comments.
async fn review_reply(hub: &Arc<Hub>, id: &Value, thread: &str, cwd: &str, scope: hunks::Scope, ctx: u64) -> Vec<Value> {
    match code_page_apart(hub, thread, cwd, scope, ctx).await {
        Ok(page) => { if scope == hunks::Scope::Thread { rail_diff_set(hub, thread, page["files"].as_array().map_or(0, Vec::len) + page["more"].as_u64().unwrap_or(0) as usize).await; }
            vec![json!({"t":"reply","id":id,"ok":true,"result":{"review":page,"thread":thread}})] }
        Err(e) => vec![json!({"t":"reply","id":id,"ok":false,"result":{"text":e,"thread":thread}})],
    }
}
/// `git.hunk`: Stage, Unstage, Discard (and Undo of the last Discard) of a hunk, some of its lines, or a file (files/hunks.rs); the page as it is after.
async fn hunk_reply(hub: &Arc<Hub>, id: &Value, p: &Value, thread: &str, cwd: &str, scope: hunks::Scope, ctx: u64) -> Vec<Value> {
    let s = |k: &str| p.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    let lines: Option<Vec<usize>> = p.get("lines").and_then(Value::as_array).map(|a| a.iter().filter_map(|x| x.as_u64().map(|n| n as usize)).collect());
    let action = s("action");
    // on a task of its own, as the page is (code_page_apart)
    let (c2, t2, a2, f2, h2) = (cwd.to_string(), thread.to_string(), action.clone(), s("file"), s("hunk"));
    let done = reach::apart(cwd, move || async move { hunks::act(&c2, &t2, scope, &a2, ctx, &hunks::Target { path: &f2, hunk: &h2, lines }).await }).await.unwrap_or_else(|s| Err(s.into()));
    // a Discard is said in the thread (it changed the files the agent works on); staging is the person's own bookkeeping
    if let Ok(what) = &done { if matches!(action.as_str(), "discard" | "undo") { note(hub, thread, "info", what).await } }
    let page = code_page_apart(hub, thread, cwd, scope, ctx).await.unwrap_or(Value::Null);
    match done { Ok(what) => vec![json!({"t":"reply","id":id,"ok":true,"result":{"text":what,"review":page,"thread":thread}})], Err(e) => vec![json!({"t":"reply","id":id,"ok":false,"error":e,"result":{"text":e,"review":page,"thread":thread}})] }
}
/// `code_page` on a task of its own. A request from a phone or a browser reaches here many futures deep (the data socket, its request, the
/// RPC it becomes), and reading and colouring a diff goes deeper still: polled in place, an unoptimised hub ran out of its worker's stack
/// (the abort the browser's Diff page showed as "Connection closed"). A task starts from the top of a stack.
pub async fn code_page_apart(hub: &Arc<Hub>, thread: &str, cwd: &str, scope: hunks::Scope, ctx: u64) -> Result<Value, String> {
    let (hub, thread, cwd) = (hub.clone(), thread.to_string(), cwd.to_string());
    let dir = cwd.clone(); reach::apart(&dir, move || async move { code_page(&hub, &thread, &cwd, scope, ctx).await }).await.unwrap_or_else(|s| Err(s.into()))
}
pub async fn code_page(hub: &Arc<Hub>, thread: &str, cwd: &str, scope: hunks::Scope, ctx: u64) -> Result<Value, String> {
    let (text, index, counts) = hunks::page_text(cwd, thread, scope, ctx).await?;
    let comments = thread_comments(hub, thread).await;
    let undo = hunks::undo_label(thread);
    // Reading and colouring a large diff is work for a thread of its own: off the workers that serve every connection, and on a stack that is its own
    // (the request can come in many futures deep: a browser's `viewer.review` is asked from inside the data connection's own handler).
    tokio::task::spawn_blocking(move || {
        let shown = hunks::parse(text.as_bytes());
        let staged = index.map(|b| hunks::staged_lines(&shown, &hunks::parse(&b)));
        codeview::page(&shown, staged.as_ref(), &comments, &codeview::Opts { scope, context: ctx, none: "", counts, undo: &undo })
    }).await.map_err(|_| "the diff could not be read".to_string())
}
/// GitJob.note: a line in the thread.
pub async fn note(hub: &Arc<Hub>, thread: &str, tone: &str, summary: &str) {
    let at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let seq = hub.store.len();
    let _ = hub.commit(&json!({"$":"ActivityLogged","thread":thread,"act":format!("g{at}-{seq}"),"tone":tone,"kind":"git","summary":summary,"at":at})).await;
}

#[cfg(test)] mod git_once_tests;
#[cfg(test)] mod git_warn_tests;
/// PR #960 on the real handlers (8aa5a45900): every folder route, asked about a thread or project home that does not resolve, answers the one refusal and
/// schedules nothing; the same routes still work for a thread that does. The handlers are the registered ones, the hub is a real `Hub` on a temp home.
#[cfg(test)]
mod boundary_tests {

    use super::*;
    use crate::{hub::Cfg, presenter::Canned};
    #[tokio::test]
    async fn a_refused_revert_never_claims_success() {
        let (hub, root) = world().await;
        assert!(std::process::Command::new("git").args(["init", "-q"]).current_dir(&root).status().unwrap().success());
        for rebase in [false, true] {
            if rebase { std::fs::create_dir(root.join(".git/rebase-merge")).unwrap() }
            let reply = hub.hub.rpc_for("git.revert").unwrap().call(&hub.hub, &Caller { gen: "g".into(), client: 1 },
                &json!(5), "git.revert", &json!({"thread":"ok","turn":94})).await.remove(0);
            assert_eq!(reply["ok"], false);
            let store = &hub.hub.store;
            let row: Value = serde_json::from_str(&store.get(store.len() - 1).unwrap()).unwrap();
            let text = row["summary"].as_str().unwrap();
            assert_eq!(row["tone"], "error");
            assert!(text.starts_with("Could not revert to turn 94"), "{text}");
            assert!(text.contains(if rebase { "git rebase --continue" } else { "checkpoint" }), "{text}");
        }
    }

    /// A folder that does not answer is said so by every request about it, with the words and the code, and none calls it "not a repository" or empty.
    #[tokio::test] async fn a_silent_folder_is_an_answer_of_its_own() {
        let (hub, proj) = world().await; let root = proj.to_string_lossy().into_owned();
        assert!(std::process::Command::new("git").args(["init", "-q"]).current_dir(&root).status().unwrap().success());
        let ask = |m: &'static str| { let hub = hub.clone(); async move { let who = Caller { gen: "g".into(), client: 1 };
            (m, hub.rpc_for(m).unwrap().call(&hub, &who, &json!(7), m, &json!({"thread":"ok","path":if m == "files.video" { "a.mp4" } else { "" },"ref":"HEAD","action":"commit","message":"x"})).await.remove(0)) } };
        const ALL: [&str; 23] = ["review.bom", "review.checks", "review.tick", "review.released", "files.op", "files.read", "files.tree", "files.video", "files.reveal", "boards.list", "mech.list", "file.open", "git.status", "git.diff", "git.review", "git.act", "git.revert", "git.hunk", "history.refs", "history.resolve", "files.git", "files.list", "files.dir"];
        for m in ALL { let r = ask(m).await.1; assert_ne!(r["code"], reach::CODE, "{m}"); }
        let needle = proj.file_name().and_then(|n| n.to_str()).unwrap_or(&root);
        let _ = misc::take_recorded_opens_containing(needle);
        let quiet = reach::tests::silence(&root); let words = reach::Silent(root.clone()).to_string();
        for round in 0..2 { let t = std::time::Instant::now(); let all: Vec<_> = ALL.iter().map(|m| tokio::spawn(ask(m))).collect();
            for a in all { let (m, r) = a.await.unwrap(); let text = r.to_string();
                assert!(r["ok"] == false && r["code"] == reach::CODE && r["errorCode"] == reach::CODE && r["error"] == words.as_str() && r["result"]["text"] == words.as_str() && r["result"]["thread"] == "ok", "{m}: {text}");
                assert!(!["not a git", "nogit", "\"files\"", "\"refs\"", "badges"].iter().any(|w| text.contains(w)), "{m}: {text}"); }
            if round == 1 { assert!(t.elapsed() < reach::tests::WAIT, "at once: {:?}", t.elapsed()) } }
        assert!(misc::take_recorded_opens_containing(needle).is_empty(), "a silent folder never dispatches file.open / files.reveal");
        let phone = crate::data::ext::design_of(&hub, "ok").await.unwrap_err(); assert_eq!((phone["message"].as_str(), phone["errorCode"].as_str()), (Some(words.as_str()), Some(reach::CODE)), "the phone's and the web's line");
        drop(quiet); while reach::ask(&root).await.is_err() { tokio::time::sleep(std::time::Duration::from_millis(5)).await }
        assert_eq!(ask("git.status").await.1["ok"], true, "and again once it is back");
    }
    #[tokio::test] async fn reveal_and_open_record_dispatches_without_spawning_os_openers() {
        let (hub, proj) = world().await;
        let root = proj.to_string_lossy().into_owned();
        // Match on the unique temp folder leaf name so Windows 8.3 short paths (RUNNER~1) and canonicalized long paths (runneradmin) both match.
        let needle = proj.file_name().and_then(|n| n.to_str()).unwrap_or(&root);
        let who = Caller { gen: "g".into(), client: 1 };
        let call = |m: &'static str, p: Value| {
            let (hub, who) = (hub.clone(), Caller { gen: who.gen.clone(), client: 1 });
            async move { hub.rpc_for(m).unwrap().call(&hub, &who, &json!(7), m, &p).await.remove(0) }
        };
        let _ = misc::take_recorded_opens_containing(needle);
        let r_reveal = call("files.reveal", json!({"thread":"ok","path":"a.txt","how":"reveal"})).await;
        let r_open = call("file.open", json!({"thread":"ok","path":"a.txt:12:3","how":"open"})).await;
        let recorded = misc::take_recorded_opens_containing(needle);
        #[cfg(all(unix, not(target_os = "macos")))]
        let expect_dispatch = !std::env::var("DISPLAY").unwrap_or_default().is_empty()
            || !std::env::var("WAYLAND_DISPLAY").unwrap_or_default().is_empty();
        #[cfg(not(all(unix, not(target_os = "macos"))))]
        let expect_dispatch = true;
        if expect_dispatch {
            assert_eq!(r_reveal["ok"], true, "{r_reveal}");
            assert_eq!(r_open["ok"], true, "{r_open}");
            assert_eq!(recorded.len(), 2, "{recorded:?}");
            assert!(recorded[0].reveal && recorded[0].resolved.ends_with("a.txt"), "{:?}", recorded[0]);
            assert!(!recorded[1].reveal && recorded[1].resolved.ends_with("a.txt"), "{:?}", recorded[1]);
        } else {
            assert_eq!(r_reveal["ok"], false, "{r_reveal}");
            assert_eq!(r_open["ok"], false, "{r_open}");
            assert!(recorded.is_empty(), "headless Linux must fail validation before recording: {recorded:?}");
        }
        // Missing file always fails validation without recording an open.
        let r_missing = call("file.open", json!({"thread":"ok","path":"missing.txt","how":"open"})).await;
        assert_eq!(r_missing["ok"], false, "{r_missing}");
        assert!(misc::take_recorded_opens_containing(needle).is_empty());
        // Cross-crate proc guard is active inside backplane-hub's test binary too.
        for p in ["xdg-open", "dbus-send", "open", "explorer.exe", "tailscale"] {
            assert!(crate::proc::std_cmd(crate::proc::Kind::Local, p).arg("--version").output().is_err(), "std_cmd ran real {p}");
            assert!(crate::proc::tokio_cmd(crate::proc::Kind::Local, p).arg("--version").output().await.is_err(), "tokio_cmd ran real {p}");
        }
    }
    /// a folder per call: tests of this module run side by side, and one sharing a folder wipes the other's files
    fn tmp(n: &str) -> crate::plat::tmp::TempDir { crate::plat::tmp::dir(&format!("boundary-{n}")) }
    async fn world() -> (crate::hub::TestHub, crate::plat::tmp::TempDir) {
        let (home, proj) = (tmp("home"), tmp("proj"));
        std::fs::write(proj.join("a.txt"), "x").unwrap();
        let cfg = Cfg { home: home.to_path_buf(), version: "0.14.0".into(), commit: "c".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() };
        let hub = Hub::start(cfg, Arc::new(Canned { reply: json!({}) })).await.unwrap();
        start(hub.clone());
        let root = proj.to_string_lossy().into_owned();
        let tc = |id: &str, project: &str, wt: &str| json!({"$":"ThreadCreated","id":id,"project":project,"title":"T","env":"local","branch":"","worktree":wt,"provider":"claude","model":"","at":2});
        hub.commit_many(&[json!({"$":"ProjectCreated","id":"p1","title":"P","root":root,"at":1}), json!({"$":"ProjectCreated","id":"p2","title":"Q","root":root,"at":1}), json!({"$":"ProjectCreated","id":"p3","title":"R","root":"relative/root","at":1}),
            tc("ok", "p1", ""), tc("gone", "p1", ""), tc("rm", "p2", ""), tc("badwt", "p1", "relative/wt"), tc("badroot", "p3", ""), tc("priv", "", ""),
            json!({"$":"ThreadDeleted","id":"gone","at":3}), json!({"$":"ProjectRemoved","id":"p2","at":3})]).await.unwrap();
        (crate::hub::TestHub { hub, _tmp: home }, proj)
    }
    #[tokio::test]
    async fn r152_commit_leaves_replacement_unstaged() {
        let (hub, proj) = world().await;
        let git = |args: &[&str]| {
            let r = std::process::Command::new("git").current_dir(proj.path())
                .args(["-c", "user.name=Test", "-c", "user.email=test@example.com", "-c", "commit.gpgSign=false"]).args(args).output().unwrap();
            assert!(r.status.success());
            String::from_utf8(r.stdout).unwrap()
        };
        git(&["init", "-q"]);
        git(&["commit", "--allow-empty", "-qm", "replacement"]);
        let oid = "1".repeat(40);
        hub.commit(&json!({"$":"SettingSet","key":"git.history.p1","value":format!("{oid} {oid}"),"at":5})).await.unwrap();
        let who = Caller { gen: "g".into(), client: 1 };
        let r = hub.rpc_for("git.act").unwrap().call(&hub, &who, &json!(7), "git.act",
            &json!({"thread":"ok","action":"commit","message":"wrong folder"})).await.remove(0);
        assert!(r["ok"] == false && r.to_string().contains("different Git history"), "{r}");
        assert_eq!(git(&["log","-1","--format=%s"]).trim(), "replacement");
        assert!(git(&["diff","--cached","--name-only"]).is_empty());
    }
    #[tokio::test]
    async fn r152_known_base_and_confirmation_bound_to_notice() {
        use super::history_guard::{check, notice, setting};
        let (hub, proj) = world().await;
        let git = |args: &[&str]| {
            let r = std::process::Command::new("git").current_dir(proj.path())
                .args(["-c", "user.name=Test", "-c", "user.email=test@example.com", "-c", "commit.gpgSign=false"]).args(args).output().unwrap();
            assert!(r.status.success());
            String::from_utf8(r.stdout).unwrap().trim().to_string()
        };
        check(&hub, "ok", None).await.unwrap();
        let other = "1".repeat(40);
        hub.commit(&setting("git.history.p1", &other)).await.unwrap();
        assert!(check(&hub, "ok", None).await.unwrap_err().contains("drive connected"));
        assert!(!proj.join(".git").exists());
        let empty = notice(&hub, "ok").await.unwrap();
        git(&["init", "-q"]);
        git(&["commit", "--allow-empty", "-qm", "replacement"]);
        assert!(check(&hub, "ok", Some(&empty)).await.is_err());
        let first = notice(&hub, "ok").await.unwrap();
        assert!(check(&hub, "badwt", None).await.is_err());
        // A routine cannot confirm, nor can a send after yet another change.
        assert!(check(&hub, "ok", None).await.is_err());
        git(&["commit", "--allow-empty", "-qm", "changed"]);
        assert!(check(&hub, "ok", Some(&first)).await.is_err());
        let current = notice(&hub, "ok").await.unwrap();
        check(&hub, "ok", Some(&current)).await.unwrap();
        check(&hub, "ok", None).await.unwrap();
        assert!(notice(&hub, "ok").await.is_none());
        check(&hub, "badwt", None).await.unwrap();
        assert!(notice(&hub, "badwt").await.is_none());
        let head = git(&["rev-parse","HEAD"]);
        for known in [super::history_guard::remember(&format!("{other} {other}"), &head), format!("{other} {head}"), format!("{head} {other}")] {
            hub.commit(&setting("git.history.p1", &known)).await.unwrap();
            check(&hub, "ok", None).await.unwrap();
        }
    }
    #[tokio::test]
    async fn r126_discovery_reports_gits_ownership_refusal() {
        // Keep Git's test switch out of the other parallel tests.
        if std::env::var_os("GIT_TEST_ASSUME_DIFFERENT_OWNER").is_none() {
            let child = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["files::boundary_tests::r126_discovery_reports_gits_ownership_refusal", "--exact", "--nocapture"])
                .env("GIT_TEST_ASSUME_DIFFERENT_OWNER", "1").env("GIT_CONFIG_NOSYSTEM", "1")
                .env("GIT_CONFIG_GLOBAL", crate::plat::tmp::dir("empty-config").join("missing")).output().unwrap();
            assert!(child.status.success(), "{}", String::from_utf8_lossy(&child.stderr));
            assert!(String::from_utf8_lossy(&child.stdout).contains("1 passed"));
            return
        }
        let (hub, root) = world().await;
        assert!(std::process::Command::new("git").env_remove("GIT_TEST_ASSUME_DIFFERENT_OWNER")
            .args(["init", "-q"]).current_dir(&*root).status().unwrap().success());
        for m in ["git.status", "git.review", "git.diff", "git.act", "files.git"] {
            let result = hub.hub.rpc_for(m).unwrap().call(&hub.hub, &Caller { gen: "g".into(), client: 1 },
                &json!(5), m, &json!({"thread":"ok","action":"commit"})).await.remove(0);
            assert_eq!(result["ok"], false, "{m}: {result}");
            assert!(result["result"]["text"].as_str().unwrap_or("").contains("git config --global --add safe.directory"), "{m}: {result}");
        }
        assert!(!root.join(".git/index").exists());
    }

    const ROUTES: &[&str] = &["files.dir", "files.op", "files.read", "files.list", "git.status", "git.diff", "git.act", "git.revert", "git.review", "git.hunk", "history.refs", "history.resolve", "kicad.components", "boards.list", "mech.list", "mech.render",
        "review.bom", "review.checks", "review.tick", "review.comment", "review.code", "review.release", "review.released", "kicad.export10", "pdf.page", "file.open"];
    #[tokio::test] async fn every_folder_route_refuses_what_does_not_resolve() {
        let (hub, _proj) = world().await;
        let who = Caller { gen: "g".into(), client: 1 };
        let refusal = threadpath::refusal(&json!(9));
        // empty, unknown, deleted thread, removed project, relative worktree, relative project root, no project and no folder, unknown and removed project homes
        for thread in ["", "nope", "gone", "rm", "badwt", "badroot", "priv", "project-home-", "project-home-nope", "project-home-p2", "project-home-p3"] {
            for m in ROUTES {
                if matches!(*m, "pdf.page" | "file.open") { continue } // explicit-path viewer APIs, not thread lookups (the doc's /img note)
                if matches!(*m, "review.comment" | "review.code") && thread.is_empty() { continue } // judged first: an empty thread is a malformed comment, not a folder (Rv.comment.k)
                let Some(h) = hub.rpc_for(m) else { panic!("{m} is not registered") };
                let r = h.call(&hub, &who, &json!(9), m, &json!({"thread":thread,"path":"a.txt","action":"commit","message":"x","from":"0","to":"-1","a":"x","b":"y","ref":"HEAD","n":1,"op":"add","text":"x"})).await;
                assert_eq!(r, vec![refusal.clone()], "{m} for {thread:?}");
            }
        }
        // a path outside the project is refused first, as the JS hub's Hub.dir.k does
        let r = hub.rpc_for("files.dir").unwrap().call(&hub, &who, &json!(9), "files.dir", &json!({"thread":"","path":"../etc"})).await;
        assert_eq!(r[0]["error"], "that folder is not in this project");
    }
    #[tokio::test] async fn files_op_writes_inside_the_project_and_files_get_and_zip_serve_it() {
        let (hub, proj) = world().await;
        let who = Caller { gen: "g".into(), client: 1 };
        let call = |m: &'static str, p: Value| { let (hub, who) = (hub.clone(), Caller { gen: "g".into(), client: 1 }); async move { hub.rpc_for(m).unwrap().call(&hub, &who, &json!(7), m, &p).await.remove(0) } };
        let _ = &who;
        assert_eq!(call("files.op", json!({"thread":"ok","op":"mkdir","path":"sub"})).await["ok"], true);
        let w = call("files.op", json!({"thread":"ok","op":"write","path":"sub/n.txt","data":"aGVsbG8="})).await; assert_eq!(w["ok"], true, "{w}");
        assert_eq!(call("files.op", json!({"thread":"ok","op":"write","path":"sub/n.txt","data":"aGVsbG8="})).await["ok"], false, "never replaces");
        assert_eq!(call("files.op", json!({"thread":"ok","op":"rename","path":"sub/n.txt","to":"m.txt"})).await["result"]["path"], "sub/m.txt");
        assert_eq!(call("files.read", json!({"thread":"ok","path":"sub/m.txt"})).await["result"]["text"], "hello");
        assert_eq!(call("files.op", json!({"thread":"ok","op":"write","path":"../x","data":"aA=="})).await["ok"], false);
        assert_eq!(call("files.op", json!({"thread":"nope","op":"mkdir","path":"z"})).await, threadpath::refusal(&json!(7)));
        let dl = |route: &'static str, path: &'static str| { let req = Req::new("GET", &format!("{route}?thread=ok&path={path}"), vec![]); let hub = hub.clone(); async move { hub.http_for(route).unwrap().call(&hub, &req).await } };
        let g = dl("/files/get", "sub/m.txt").await; assert!(g.status.starts_with("200") && g.body == b"hello", "{}", g.status);
        let z = dl("/files/zip", "sub").await; assert!(z.status.starts_with("200") && z.body.starts_with(b"PK"), "{}", z.status);
        assert!(dl("/files/get", "..%2Fetc").await.status.starts_with("400"));
        // inline: media only, with its type, ranges and the sandbox; a text file is never shown in place
        std::fs::write(proj.join("sub/p.pdf"), b"%PDF-1.4 hello").unwrap();
        let i = dl("/files/get", "sub/p.pdf&inline=1").await; assert!(i.status.starts_with("200") && i.ctype == "application/pdf" && i.extra.contains("sandbox"), "{} {}", i.status, i.ctype);
        assert!(dl("/files/get", "sub/m.txt&inline=1").await.status.starts_with("404"));
        // a sound plays in place; any file reads as bytes by range, never as a page; a secret stays refused
        std::fs::write(proj.join("sub/beep.wav"), b"RIFF0000WAVE").unwrap();
        let a = dl("/files/get", "sub/beep.wav&inline=1").await; assert!(a.status.starts_with("200") && a.ctype == "audio/wav" && a.extra.contains("Accept-Ranges: bytes"), "{} {}", a.status, a.ctype);
        let r = dl("/files/get", "sub/m.txt&raw=1").await; assert!(r.status.starts_with("200") && r.ctype == "application/octet-stream" && r.body == b"hello" && r.extra.contains("sandbox"), "{} {}", r.status, r.ctype);
        let ranged = Req::new("GET", "/files/get?thread=ok&path=sub/m.txt&raw=1", vec![("range".into(), "bytes=1-3".into())]);
        let g = hub.http_for("/files/get").unwrap().call(&hub, &ranged).await; assert!(g.status.starts_with("206") && g.body == b"ell" && g.extra.contains("Content-Range: bytes 1-3/5"), "{} {}", g.status, g.extra);
        // a page is never shown in place (share.rs `inline_ok`): the web previews it from its text, sanitised
        std::fs::write(proj.join("sub/p.html"), b"<p>hi</p>").unwrap();
        assert!(dl("/files/get", "sub/p.html&inline=1").await.status.starts_with("404"));
        std::fs::write(proj.join("sub/.env"), b"K=1").unwrap();
        assert!(dl("/files/get", "sub/.env&raw=1").await.status.starts_with("404"));
        assert!(dl("/files/get", "sub&raw=1").await.status.starts_with("404"));
        // the explorer's ops: guarded save, duplicate, new file, trash (into a test folder), git badges answer outside a repository
        let l = call("files.op", json!({"thread":"ok","op":"load","path":"sub/m.txt"})).await; let base = l["result"]["sha"].as_str().unwrap().to_string();
        let sv = call("files.op", json!({"thread":"ok","op":"save","path":"sub/m.txt","text":"bye","base":base})).await; assert_eq!(sv["ok"], true, "{sv}"); assert!(sv["result"]["conflict"].is_null());
        let cf = call("files.op", json!({"thread":"ok","op":"save","path":"sub/m.txt","text":"lost","base":base})).await; assert_eq!(cf["result"]["conflict"], true, "{cf}");
        assert_eq!(std::fs::read_to_string(proj.join("sub/m.txt")).unwrap(), "bye");
        assert_eq!(call("files.op", json!({"thread":"ok","op":"duplicate","path":"sub/m.txt"})).await["result"]["path"], "sub/m copy.txt");
        assert_eq!(call("files.op", json!({"thread":"ok","op":"newfile","path":"sub/new.rs"})).await["result"]["path"], "sub/new.rs");
        let g = call("files.git", json!({"thread":"ok"})).await; assert_eq!(g["ok"], true);
        assert_eq!(g["result"]["scope"]["label"], "Project", "the project's own folder, as the web's header names it: {g}");
        // the tree: a folder's rows as the listing has them, and every project file for the filter's search
        let t = call("files.tree", json!({"thread":"ok","path":"sub"})).await; let rows = t["result"]["rows"].as_array().unwrap();
        let m = rows.iter().find(|r| r["label"] == "m.txt").unwrap(); assert_eq!((m["value"].as_str(), m["action"].as_str(), m["kind"].as_str()), (Some("sub/m.txt"), Some("fm-open"), Some("text")), "{t}");
        assert_eq!(call("files.tree", json!({"thread":"ok","path":"../x"})).await["ok"], false);
        let f = call("files.tree", json!({"thread":"ok","find":true})).await; let found = f["result"]["rows"].as_array().unwrap();
        let n = found.iter().find(|r| r["value"] == "sub/new.rs").unwrap_or_else(|| panic!("{f}")); assert_eq!((n["label"].as_str(), n["detail"].as_str()), (Some("new.rs"), Some("sub"))); assert!(f["result"]["more"].is_null() && f["result"]["q"].is_null(), "{f}");
        // with a text: the hub's best matches among every file, and the text back (filelist.rs)
        let f = call("files.tree", json!({"thread":"ok","find":true,"q":"nwrs"})).await; let found = f["result"]["rows"].as_array().unwrap();
        assert_eq!((found.len(), found[0]["value"].as_str(), f["result"]["q"].as_str()), (1, Some("sub/new.rs"), Some("nwrs")), "{f}");
        // a committed secret's text never comes back as the Diff's `head`; an ordinary file's does
        std::fs::write(proj.join("tls.key"), "SECRET").unwrap(); std::fs::write(proj.join("plain.rs"), "fn a() {}\n").unwrap();
        let cwd = proj.to_string_lossy().into_owned();
        for a in [&["init", "-q"][..], &["add", "tls.key", "plain.rs"], &["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "x"]] { let r = git::run(&cwd, a).await; assert_eq!(r.code, 0, "{a:?} {}", r.out); }
        let h = call("files.git", json!({"thread":"ok","path":"tls.key"})).await; assert!(h["result"]["head"].is_null(), "{h}");
        assert_eq!(call("files.git", json!({"thread":"ok","path":"plain.rs"})).await["result"]["head"], "fn a() {}\n");
        let uri = call("files.reveal",json!({"thread":"ok","path":"plain.rs:42:9","how":"editor-uri-link"})).await;
        assert_eq!(uri["result"]["line"],42,"{uri}");
        assert_eq!(uri["result"]["col"],9);
        assert_eq!(uri["result"]["relative"],"plain.rs");
        assert_eq!(call("files.reveal",json!({"thread":"ok","path":"tls.key","how":"editor-uri"})).await["ok"],false);
        for (name,line) in [("plain.rs",json!(0)),("plain.rs",json!("1;echo")),("../x",json!(2)),("tls.key",json!(2))] {
            let r = call("files.reveal",json!({"thread":"ok","path":name,"how":"editor","line":line})).await;
            assert_eq!(r["ok"],false,"{r}");
        }
        #[cfg(unix)] {
            std::os::unix::fs::symlink(std::env::current_exe().unwrap(),proj.join("outside")).unwrap();
            let r=call("files.reveal",json!({"thread":"ok","path":"outside","how":"editor"})).await;
            assert_eq!(r["ok"],false,"{r}");
        }
        assert_eq!(call("files.reveal", json!({"thread":"ok","path":"../x"})).await["ok"], false);
        assert_eq!(call("files.reveal", json!({"thread":"l1~t","path":"a.txt"})).await["ok"], false, "a linked machine's file is never revealed here");
        assert_eq!(call("files.op", json!({"thread":"ok","op":"delete","path":"sub"})).await["ok"], true); assert!(!proj.join("sub").exists());
    }
    /// A comment written into a review and not sent, with 300,000 newer log lines after it: the Diff page still shows it and Send still hands it to the
    /// agent, with one written since; neither reads the log for it (both read its last 300,000 lines, so the old comment was left out of what was sent).
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn a_held_comment_older_than_the_logs_tail_is_shown_and_sent() {
        struct Turn(std::sync::Mutex<Vec<String>>);
        impl RpcHandler for Turn { fn methods(&self) -> &'static [&'static str] { &["turn.start"] }
            fn call<'a>(&'a self, _: &'a Arc<Hub>, _: &'a Caller, id: &'a Value, _: &'a str, p: &'a Value) -> Fut<'a, Vec<Value>> { self.0.lock().unwrap().push(p["text"].as_str().unwrap().into()); Box::pin(async move { vec![json!({"t":"reply","id":id,"ok":true})] }) } }
        let (home, proj, bin) = (tmp("held-home"), tmp("held-proj"), tmp("held-bin"));
        for a in [&["init", "-q"][..], &["-c", "user.name=t", "-c", "user.email=t@example.com", "commit", "-q", "--allow-empty", "-m", "a"][..]] { assert_eq!(git::plain(&proj.to_string_lossy(), "git", a).await.code, 0); }
        std::fs::write(proj.join("a.txt"), "x\n").unwrap();
        let held = |id: &str, text: &str| json!({"$":"ActivityLogged","thread":"ok","act":id,"tone":"review","kind":"add","at":3,"summary":json!({"id":id,"a":{"file":"a.txt","kind":"code","side":"new","l0":1,"l1":1},"text":text,"by":"person","parent":"","held":true}).to_string()});
        let mut log = [json!({"$":"ProjectCreated","id":"p1","title":"P","root":proj.to_string_lossy(),"at":1}), json!({"$":"ThreadCreated","id":"ok","project":"p1","title":"T","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":2}), held("old", "the old one")].map(|e| e.to_string() + "\n").concat();
        log += &"{\"$\":\"X\"}\n".repeat(300_000);
        log += &(held("new", "the new one").to_string() + "\n");
        std::fs::write(home.join("events.jsonl"), log).unwrap();
        let cfg = Cfg { home: home.to_path_buf(), version: "0.14.0".into(), commit: "c".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() };
        let hub = crate::hub::TestHub { hub: Hub::start(cfg, Arc::new(Canned { reply: json!({}) })).await.unwrap(), _tmp: home };
        start(hub.hub.clone());
        let _ag = crate::agents::Agents::start_with(hub.hub.clone(), crate::agents::proc::Cli::standin(&bin)).await.unwrap();
        let turn = Arc::new(Turn(Default::default())); hub.register_rpc(turn.clone());
        let call = |m: &'static str, p: Value| { let hub = hub.hub.clone(); async move { hub.rpc_for(m).unwrap().call(&hub, &Caller { gen: "g".into(), client: 1 }, &json!(5), m, &p).await.remove(0) } };
        let r0 = hub.store.range_lines();
        let page = call("git.review", json!({"thread":"ok","scope":"unstaged"})).await; let shown = page["result"]["review"].to_string();
        let r = call("review.code", json!({"thread":"ok","op":"send"})).await;
        let read = hub.store.range_lines() - r0;
        assert_eq!((r["ok"].clone(), r["result"]["sent"].clone()), (json!(true), json!(["old", "new"])), "{r}");
        let said = turn.0.lock().unwrap().join("\n"); assert!(said.contains("the old one") && said.contains("the new one"), "{said}");
        assert!(shown.contains("the old one") && shown.contains("the new one"), "{shown}");
        assert!(read < 100_000, "a page and a send read {read} log lines");
        assert_eq!(call("review.code", json!({"thread":"ok","op":"send"})).await["ok"], false, "sent once: nothing waits now");
    }
    /// A copy writes nothing into a project folder: mech.render (renders/), review.tick (.backplane/checklist.md) and both intent writers
    /// (fab.intent, the project home's intent op) are refused, and the folder is byte for byte what it was. Run in a child with BACKPLANE_COPY=1 (copy::on reads it once).
    #[test] fn copy_writes_probe() {
        if std::env::var("BP_COPY_PROBE").ok().as_deref() != Some("1") { return }
        assert!(crate::copy::on());
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
        rt.block_on(async {
            let (hub, proj) = world().await;
            // A valid project goal edit must stop before even creating .backplane on a copy.
            crate::commands::start(hub.clone());
            let (mut c, _) = hub.connect(true);
            let read = hub.request(&mut c, &json!({"id":1,"m":"project.home","p":{"project":"p1"}})).await;
            let snapshot = &read[0]["result"];
            assert_eq!(snapshot["intentBytes"], 0);
            assert!(snapshot["intentRevision"].is_string() && snapshot["root"].is_string());
            let save = hub.request(&mut c, &json!({"id":2,"m":"project.home","p":{"project":"p1","op":"intent",
                "revision":snapshot["intentRevision"],"intentRoot":snapshot["root"],"editor":0,"removeBytes":0,"text":"goal"}})).await;
            assert_eq!(save[0]["result"]["error"], crate::copy::HOME_ONLY);
            assert!(!proj.join(".backplane").exists());

            std::fs::write(proj.join("m.step"), "ISO-10303-21;").unwrap(); std::fs::create_dir_all(proj.join(".backplane")).unwrap();
            fn snap(d: &std::path::Path) -> Vec<(String, Vec<u8>)> { let mut v = vec![]; fn go(d: &std::path::Path, root: &std::path::Path, v: &mut Vec<(String, Vec<u8>)>) { for e in std::fs::read_dir(d).unwrap().flatten() { let p = e.path(); if p.is_dir() { go(&p, root, v) } else { v.push((p.strip_prefix(root).unwrap().to_string_lossy().into_owned(), std::fs::read(&p).unwrap())) } } } go(d, d, &mut v); v.sort(); v }
            let before = snap(&proj);
            let who = Caller { gen: "g".into(), client: 1 };
            let call = |m: &'static str, p: Value| { let (hub, who) = (hub.clone(), Caller { gen: who.gen.clone(), client: 1 }); async move { hub.rpc_for(m).unwrap().call(&hub, &who, &json!(5), m, &p).await } };
            let r = call("mech.render", json!({"thread":"ok","path":"m.step"})).await; assert_eq!(r[0]["ok"], false, "{r:?}"); assert_eq!(r[0]["result"]["text"], crate::copy::HOME_ONLY);
            let r = call("review.tick", json!({"thread":"ok","index":0})).await; assert_eq!(r[0]["ok"], false, "{r:?}");
            let r = crate::settings::fab::reply(&hub, &json!(5), "fab.intent", &json!({"thread":"ok","text":"# Goal\nx"})).await; assert_eq!(r["ok"], false, "{r:?}"); assert_eq!(r["error"], crate::copy::HOME_ONLY);
            let (v, _, _) = crate::commands::home::read_files_pub(&proj.to_string_lossy(), &json!({"op":"intent","text":"x","revision":"","editor":0,"removeBytes":0,"project":"p1"}));
            assert_eq!(v["error"], crate::copy::HOME_ONLY, "{v:?}");
            assert_eq!(snap(&proj), before, "something was written into the project");
            assert!(!proj.join("renders").exists());
        });
    }
    #[test] fn a_copy_writes_no_render_checklist_or_intent_into_a_project() {
        let o = std::process::Command::new(std::env::current_exe().unwrap()).args(["files::boundary_tests::copy_writes_probe", "--exact", "--nocapture", "--test-threads=1"])
            .env("BACKPLANE_COPY", "1").env("BP_COPY_PROBE", "1").env_remove("BACKPLANE_AGENTS").output().unwrap();
        assert!(o.status.success(), "{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
    }
}

/// files.op {thread, op: mkdir|rename|delete|write, path, to?, data?} and files.read {thread, path, max?}: the Files tab's writes (ops.rs).
/// Ok: `{ok:true, result:{path, thread, op}}` (files.read: `{text, path}`); a refusal says why in `result.text`. A hub on a copied log writes nothing.
async fn files_op(hub: &Arc<Hub>, id: &Value, method: &str, p: &Value) -> Value {
    let thread = p.get("thread").and_then(Value::as_str).unwrap_or("");
    let Some(root) = pane_root(hub, thread).await else { return threadpath::refusal(id) };
    // a hub on a copied log writes nothing; the editor's `load` is a read and stays
    if method == "files.op" && crate::copy::on() && p.get("op").and_then(Value::as_str) != Some("load") { let e = crate::copy::HOME_ONLY; return json!({"t":"reply","id":id,"ok":false,"error":e,"result":{"text":e,"thread":thread}}) }
    if let Err(s) = reach::ask(&root.to_string_lossy()).await { return s.reply(id, thread) }
    let (p2, m) = (p.clone(), method.to_string());
    let r = tokio::task::spawn_blocking(move || if m == "files.read" {
        let rel = p2.get("path").and_then(Value::as_str).unwrap_or("");
        ops::read_text(&root, rel, p2.get("max").and_then(Value::as_u64).unwrap_or(65536).min(1 << 20) as usize).map(|t| json!({"text":t,"path":rel}))
    } else if let Some(r) = explore::run(&root, &p2) { r } else { ops::run(&root, &p2).map(|path| json!({"path":path,"op":p2.get("op").cloned().unwrap_or(Value::Null)})) }).await.unwrap_or(Err("failed".into()));
    match r {
        Ok(mut v) => { v["thread"] = json!(thread); json!({"t":"reply","id":id,"ok":true,"result":v}) }
        Err(e) => json!({"t":"reply","id":id,"ok":false,"error":e,"result":{"text":e,"thread":thread}}),
    }
}

/// `files.git {thread}` -> `{badges: {path: letter}, branch}`: the explorer's git badges (explore::badges); a folder that is not a
/// repository answers no badges.
async fn files_git(hub: &Arc<Hub>, id: &Value, p: &Value) -> Value {
    let thread = p.get("thread").and_then(Value::as_str).unwrap_or("");
    let Some(root) = root_of(hub, thread).await else { return threadpath::refusal(id) };
    let (h, i, q) = (hub.clone(), id.clone(), p.clone());
    reach::apart(&root.to_string_lossy(), move || async move { files_git_now(&h, &i, &q).await }).await.unwrap_or_else(|s| s.reply(id, thread))
}
async fn files_git_now(hub: &Arc<Hub>, id: &Value, p: &Value) -> Value {
    let thread = p.get("thread").and_then(Value::as_str).unwrap_or("");
    let Some(root) = pane_root(hub, thread).await else { return threadpath::refusal(id) };
    let cwd = root.to_string_lossy().into_owned();
    // what the folder is called (the GPUI trail's first crumb, present/viewer.rs files_root_crumb): the web's header says the same
    let title = hub.model().await.threads.get(thread).map(|t| t.title.clone()).unwrap_or_default();
    let scope = crate::present::viewer::files_root_crumb(&cwd, &title);
    let repo = match git::repo_probe(&cwd).await {
        Ok((_, Some(e))) => return json!({"t":"reply","id":id,"ok":false,"error":e,"result":{"text":e,"thread":thread}}),
        Ok((r, None)) => r, Err(s) => return s.reply(id, thread),
    };
    if !repo { return json!({"t":"reply","id":id,"ok":true,"result":{"badges":{},"repo":false,"root":cwd,"head":null,"thread":thread,"scope":scope}}) }
    let r = git::run_ro_env(&cwd, &["-c", "core.quotepath=false", "status", "--porcelain=v1", "-z", "--ignored=matching", "--untracked-files=normal"], &[("GIT_OPTIONAL_LOCKS", "0")]).await;
    if r.code != 0 { return json!({"t":"reply","id":id,"ok":false,"error":r.out.trim(),"result":{"text":r.out.trim(),"thread":thread}}) }
    // `path`: the editor's Diff also wants the file as the last commit has it (`head`, null for a file git does not hold)
    let rel = p.get("path").and_then(Value::as_str).unwrap_or("");
    // never a secret's committed text (ops::read_forbidden: what files.read refuses, the diff refuses too)
    let head = if !rel.is_empty() && fm::files_safe(rel) && !rel.starts_with('-') && !ops::read_forbidden(rel) {
        match git::run_stdout_bytes(&cwd, &["show", &format!("HEAD:./{rel}")]).await { Ok(b) if !explore::is_binary(&b) && b.len() <= explore::MAX_EDIT => json!(String::from_utf8_lossy(&b)), _ => Value::Null }
    } else { Value::Null };
    let b = git::run_ro(&cwd, &["rev-parse", "--abbrev-ref", "HEAD"]).await;
    json!({"t":"reply","id":id,"ok":true,"result":{"badges":explore::badges(&r.out),"repo":true,"branch":b.answer(),"head":head,"path":rel,"root":cwd,"thread":thread,"scope":scope}})
}

/// `files.tree {thread, path}` -> `{path, rows}`: a folder's rows exactly as the Files listing has them (present/viewer.rs `rows_of`: kind,
/// open action, size, download), for a folder the desktop's tree expands in place. `{thread, find: true}` -> `{find, rows}`: every project
/// file (files.list: git's view, else a bounded walk; the first 3,000, and `more` when there are more) as a row with its folder, for the
/// filter's search of the whole project; with `q`, the best matches among all files instead.
/// A reply only: the Files page on show stays where it is (files.dir's reply moves it).
async fn files_tree(hub: &Arc<Hub>, who: &Caller, id: &Value, p: &Value) -> Value {
    let (thread, rel) = (p.get("thread").and_then(Value::as_str).unwrap_or(""), p.get("path").and_then(Value::as_str).unwrap_or(""));
    if p.get("find") == Some(&Value::Bool(true)) {
        let Some(h) = hub.rpc_for("files.list") else { return json!({"t":"reply","id":id,"ok":false,"error":"no file list"}) };
        let mut r = h.call(hub, who, id, "files.list", &json!({"thread": thread, "pane": true, "q": p["q"]})).await.remove(0);
        if r["ok"] != true { return r }
        let rows: Vec<Value> = r["result"]["files"].as_array().into_iter().flatten().filter_map(Value::as_str).filter(|f| fm::files_safe(f)).map(|f| crate::present::viewer::found_row(thread, f)).collect();
        let mut out = json!({"find": true, "rows": rows, "thread": thread});
        for k in ["more", "q"] { if !r["result"][k].is_null() { out[k] = r["result"][k].take(); } }
        r["result"] = out;
        return r
    }
    // every refusal names the folder asked for (`result.path`): the client closes it and says why, never a folder left open with no rows
    let no = |e: &str| json!({"t":"reply","id":id,"ok":false,"error":e,"result":{"text":e,"path":rel,"thread":thread}});
    if !fm::files_safe(rel) { return no("that folder is not in this project") }
    // a project on another machine: its folder is listed there (net/farfiles.rs, as the Files page lists it) and the rows made here, so
    // a file downloads through this hub; a folder's zip does not come over the link
    if crate::net::far::is(thread) {
        for _ in 0..60 {
            match crate::net::farfiles::listing(thread, rel) {
                Some(Ok(text)) => {
                    let mut rows = crate::present::viewer::rows_of(&text, thread, rel);
                    for r in rows.iter_mut() { if r["kind"] == "folder" { r["down"] = json!(""); } }
                    return json!({"t":"reply","id":id,"ok":true,"result":{"path":rel,"rows":rows,"thread":thread}})
                }
                Some(Err(e)) => return json!({"t":"reply","id":id,"ok":false,"error":e,"result":{"text":e,"path":rel,"thread":thread}}),
                None => tokio::time::sleep(std::time::Duration::from_millis(150)).await,
            }
        }
        return json!({"t":"reply","id":id,"ok":false,"error":"that machine has not answered","result":{"text":"that machine has not answered","path":rel,"thread":thread}})
    }
    let Some(root) = pane_root(hub, thread).await else { return no(threadpath::NO_FOLDER) };
    if let Err(s) = reach::ask(&root.to_string_lossy()).await { let mut r = s.reply(id, thread); r["result"]["path"] = json!(rel); return r }
    let (r, rel_o) = (root.clone(), rel.to_string());
    match tokio::task::spawn_blocking(move || dir::list(&r, &rel_o)).await.unwrap_or(Err(dir::UNAVAILABLE)) {
        Ok(text) => json!({"t":"reply","id":id,"ok":true,"result":{"path":rel,"rows":crate::present::viewer::rows_of(&text, thread, rel),"thread":thread}}),
        Err(e) => json!({"t":"reply","id":id,"ok":false,"error":e,"result":{"text":e,"path":rel,"thread":thread}}),
    }
}

/// One video decoded at a time (a decode takes every core for seconds); the next waits its turn.
static VIDEO: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
const VIDEO_SH: &str = include_str!("scripts/video.sh");
/// `files.video {thread, path}` -> `{path, dir, frames, fps, durationMs|null, capped}`: a project video's first minute as JPEG frames (8 a second, at
/// most 640 px wide, ffmpeg once per file version, kept in the hub's `video/` cache, the 12 newest), which the desktop plays in the pane
/// through `/img`. Local files only: a linked machine's video plays after Download. No ffmpeg: a reply saying so (the client offers the system player).
async fn files_video(hub: &Arc<Hub>, id: &Value, p: &Value) -> Value {
    let (thread, rel) = (p.get("thread").and_then(Value::as_str).unwrap_or(""), p.get("path").and_then(Value::as_str).unwrap_or(""));
    let no = |e: &str| json!({"t":"reply","id":id,"ok":false,"error":e,"result":{"text":e,"path":rel,"thread":thread}});
    if crate::net::far::is(thread) { return no("that video is on another machine: download it to play it here") }
    if !fm::files_safe(rel) || rel.is_empty() || ops::read_forbidden(rel) { return no("that path is not in this project") }
    let Some(root) = pane_root(hub, thread).await else { return threadpath::refusal(id) };
    if let Err(s) = reach::ask(&root.to_string_lossy()).await { let mut r = s.reply(id, thread); r["result"]["path"] = json!(rel); return r }
    let Some(abs) = fm::contained(&root, &fm::parent(rel)).map(|d| d.join(fm::last(rel))) else { return no(dir::UNAVAILABLE) };
    let cache = hub.cfg.home.join("video");
    let Ok(_turn) = VIDEO.acquire().await else { return no("busy") };
    let (a, c) = (abs.to_string_lossy().into_owned(), cache.to_string_lossy().into_owned());
    let Ok(r) = tokio::time::timeout(std::time::Duration::from_secs(120), git::proc_ro("sh", &["-c", VIDEO_SH, "sh", &a, &c], "/", &[])).await else { return no("the video took too long to decode") };
    if r.code != 0 { return no(if r.out.contains("noffmpeg") { "videos play here with ffmpeg (the ffmpeg package); open it in the system's player instead" } else { r.out.trim() }) }
    let f: Vec<&str> = r.out.trim_end().split('\t').collect();
    let secs = f.get(3).and_then(|d| d.trim().parse::<f64>().ok()).filter(|d| d.is_finite() && *d > 0.);
    json!({"t":"reply","id":id,"ok":true,"result":{"path":rel,"thread":thread,"dir":f.first().copied().unwrap_or(""),"frames":f.get(1).and_then(|n| n.parse::<u32>().ok()).unwrap_or(0),
        "fps":8,"durationMs":secs.map(|d| (d * 1000.).round() as u64),"capped":secs.map_or(false, |d| d > 60.)}})
}

/// `files.reveal {thread, path, how: "reveal"|"open"}`: the file shown in this machine's file manager (selected), or opened with its
/// default app: `file.open` on the path from the thread's folder, checked inside the project first. Never sent to a linked machine
/// (net/far.rs does not list it): a file there has no window here; the clients offer Download for it instead.
async fn files_reveal(hub: &Arc<Hub>, id: &Value, p: &Value) -> Value {
    let (thread, rel) = (p.get("thread").and_then(Value::as_str).unwrap_or(""), p.get("path").and_then(Value::as_str).unwrap_or(""));
    if crate::net::far::is(thread) { return json!({"t":"reply","id":id,"ok":false,"error":"that file is on another machine: download it to open it here"}) }
    let Some(root) = pane_root(hub, thread).await else { return threadpath::refusal(id) };
    if p["how"] == "editor-info" {
        let name = tokio::task::spawn_blocking(editor::selected_name).await.ok().flatten();
        return json!({"t":"reply","id":id,"ok":true,"result":{"editor":name}});
    }
    if let Err(s) = reach::ask(&root.to_string_lossy()).await { return s.reply(id, thread) }
    let resolve_only = p["how"] == "editor-uri" || p["how"] == "editor-uri-link";
    let editor = resolve_only || p["how"] == "editor" || p["how"] == "editor-link";
    let refuse = |msg: &str| json!({"t":"reply","id":id,"ok":false,"error":msg});
    let linked;
    let (rel, line, col) = if p["how"] == "editor-link" || p["how"] == "editor-uri-link" {
        let (file,line,col) = editor::location(rel);
        let Some(found) = crate::data::link::inside(&root.to_string_lossy(),&file) else {return refuse(dir::UNAVAILABLE)};
        linked = found;
        (linked.as_str(),line,col)
    } else {
        let coord = |key: &str| if p[key].is_null() { 1 } else { p[key].as_u64().unwrap_or(0) };
        (rel,coord("line"),coord("col"))
    };
    if !fm::files_safe(rel) { return refuse("that path is not in this project") }
    if editor {
        let Some(path) = fm::contained(&root, rel) else {return refuse(dir::UNAVAILABLE)};
        if !(path.is_file() || path.is_dir()) || rel.chars().any(char::is_control) || path.file_name().and_then(|n|n.to_str()).is_some_and(share::secret_name) {return refuse(dir::UNAVAILABLE)}
        if ![line,col].iter().all(|v|(1..=i32::MAX as u64).contains(v)) {return refuse("Invalid editor location")}
        if resolve_only {
            return json!({"t":"reply","id":id,"ok":true,"result":{"path":path,"relative":rel,"line":line,"col":col,"folder":path.is_dir()}});
        }
        let file = path.file_name().and_then(|n|n.to_str()).unwrap_or_default();
        let location = if path.is_dir() { file.to_owned() } else { format!("{file}:{line}:{col}") };
        match tokio::task::spawn_blocking(move||editor::launch(path,line,col).map(|opened|(opened,editor::selected_name()))).await {
            Ok(Ok((true,name)))=>return json!({"t":"reply","id":id,"ok":true,"result":{"opened":true,"editor":name,"location":location}}),
            Ok(Ok((false,_)))=>{},
            Ok(Err(e))=>return refuse(&format!("{location} · {e}")),
            Err(_)=>return refuse("Could not start editor"),
        }
    }
    let Some(abs) = fm::contained(&root, &fm::parent(rel)).map(|d| if rel.is_empty() { d } else { d.join(fm::last(rel)) }) else { return json!({"t":"reply","id":id,"ok":false,"error":dir::UNAVAILABLE}) };
    let how = if editor || p.get("how").and_then(Value::as_str) == Some("open") { "open" } else { "reveal" };
    let m = "file.open"; let who = Caller { gen: "files".into(), client: 0 };
    let Some(h) = hub.rpc_for(m) else { return json!({"t":"reply","id":id,"ok":false,"error":"no opener"}) };
    let mut r = h.call(hub, &who, id, m, &json!({"path": abs.to_string_lossy(), "how": how})).await.remove(0);
    if r["ok"] != true { let t = r["result"]["text"].clone(); r["error"] = t; }
    r
}
