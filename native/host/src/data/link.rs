//! `link.resolve {url, thread?, project?, basePath?}` (feature "links"): what a link or path in a message opens, decided here so clients hold no rule.
//! → `{kind: "thread", thread}` | `{kind: "project", project}` | `{kind: "room", room, swarm, name}` (`swarm`: the room is a swarm, its board opens) | `{kind: "share", route, name, size}`
//!   | `{kind: "file", thread, project?, path, absPath?, line, endLine?}` | `{kind: "download", path, name, size, project?}` | `{kind: "none", note}`.
//! `url` may be a `backplane://` link (including `backplane://file/<scope>/<path>`), a share route `/s/<48-hex>/<name>`, a bare id (`t...`, `lab~t9`),
//! a `file://` or `sandbox:/` URL, or a relative/absolute path (`src/x.rs:12`, `src/x.rs#L12`, bare filenames or partial subpaths inside the project).
//! Cross-project paths resolve against the owning project (preferring `project` hint, active thread/worktree, or falling back to `project-home-<pid>`).
//! Anything outside allowed roots or secrets returns `none` with a note.
use super::*;
use std::path::{Path, PathBuf};

fn none(note: &str) -> Result<Value, Value> { Ok(json!({"kind":"none","note":note})) }

/// `src/x.rs:12:3`, `src/x.rs#L12`, `src/x.rs#L12-L20` → (path, line). A colon followed by anything but digits belongs to the name.
pub(crate) fn split_line(t: &str) -> (&str, u64) {
    if let Some((p, f)) = t.rsplit_once("#L") { let n: String = f.chars().take_while(|c| c.is_ascii_digit()).collect(); if let Ok(l) = n.parse() { if !p.is_empty() { return (p, l) } } }
    let mut p = t; let mut line = 0;
    for _ in 0..2 {
        match p.rsplit_once(':') { Some((a, b)) if !a.is_empty() && !b.is_empty() && b.chars().all(|c| c.is_ascii_digit()) => { line = b.parse().unwrap_or(0); p = a } _ => break }
    }
    (p, line)
}

/// The path from the project's root, if `path` names a file inside `root` (relative, or absolute under it); never through `..`.
pub(crate) fn inside(root: &str, path: &str) -> Option<String> {
    if root.is_empty() || path.is_empty() || path.contains(['\0', '\n']) { return None }
    let root_c = std::fs::canonicalize(root).ok()?;
    let full = if crate::plat::fs::is_abs(path) { PathBuf::from(path) } else {
        if path.split('/').any(|x| x == "..") { return None }
        root_c.join(path)
    };
    let c = std::fs::canonicalize(&full).ok()?;
    if !c.is_file() { return None }
    let rel = c.strip_prefix(&root_c).ok()?;
    Some(rel.components().map(|x| x.as_os_str().to_string_lossy().into_owned()).collect::<Vec<_>>().join("/"))
}

/// Decodes a `file://` or `sandbox:/` URL into `(path, line)`. Returns `Some(Err(...))` when a `sandbox:` URL is not rooted.
fn parse_file_or_sandbox_url(url: &str) -> Option<Result<(String, u64), &'static str>> {
    let (is_sandbox, rest) = if url.get(..7).is_some_and(|s| s.eq_ignore_ascii_case("file://")) {
        (false, &url[7..])
    } else if url.get(..8).is_some_and(|s| s.eq_ignore_ascii_case("sandbox:")) {
        let r = &url[8..];
        let trimmed = if r.starts_with("//localhost/") {
            &r["//localhost".len()..]
        } else if r.starts_with("///") {
            &r[2..]
        } else {
            r
        };
        (true, trimmed)
    } else {
        return None;
    };
    let (before_frag, frag) = match rest.split_once('#') {
        Some((a, f)) if f.starts_with('L') && f[1..].chars().next().is_some_and(|c| c.is_ascii_digit()) => (a, Some(f)),
        Some((a, _)) => (a, None),
        None => (rest, None),
    };
    let before_query = before_frag.split('?').next().unwrap_or(before_frag);
    let decoded = crate::present::filelink::url_path(before_query);
    if decoded.is_empty() { return Some(Err("That file is not in this project.")) }
    if is_sandbox && !decoded.starts_with('/') && !decoded.starts_with("~/") && !crate::plat::fs::is_abs(&decoded) {
        return Some(Err("That file is not in this project."));
    }
    let combined = match frag {
        Some(f) => format!("{decoded}#{f}"),
        None => decoded,
    };
    let (path, line) = split_line(&combined);
    Some(Ok((path.to_string(), line)))
}

/// Normalizes a relative path into `(doc_relative, project_root_relative)`, enforcing no `..` escape above the project root.
fn normalize_rel(raw: &str, base_path: &str) -> Result<(Option<String>, Option<String>), &'static str> {
    let norm = raw.replace('\\', "/");
    let trimmed = norm.trim();
    if trimmed.is_empty() || trimmed.contains(['\0', '\n']) || trimmed.starts_with('/') {
        return Err("That file is not in this project.");
    }
    let has_parent = trimmed.split('/').any(|s| s == "..");
    let mut doc_rel = None;
    if !base_path.is_empty() {
        let bp = base_path.replace('\\', "/");
        let bp = bp.trim().trim_start_matches("./");
        if !bp.is_empty() && !bp.starts_with('/') && !bp.contains(['\0', '\n']) && !bp.split('/').any(|s| s == "..") {
            let dir = bp.rsplit_once('/').map_or("", |(d, _)| d);
            let mut stack: Vec<&str> = dir.split('/').filter(|s| !s.is_empty() && *s != ".").collect();
            for seg in trimmed.split('/') {
                match seg {
                    "" | "." => {}
                    ".." => {
                        if stack.pop().is_none() {
                            return Err("That file is not in this project.");
                        }
                    }
                    s => stack.push(s),
                }
            }
            if !stack.is_empty() {
                doc_rel = Some(stack.join("/"));
            }
        }
    }
    let root_rel = if has_parent {
        if doc_rel.is_none() {
            return Err("That file is not in this project.");
        }
        None
    } else {
        let clean: Vec<&str> = trimmed.split('/').filter(|s| !s.is_empty() && *s != ".").collect();
        if clean.is_empty() {
            return Err("That file is not in this project.");
        }
        Some(clean.join("/"))
    };
    Ok((doc_rel, root_rel))
}

fn map_share_err(e: &str) -> &'static str {
    match e {
        "that file is not shared" => "That file is not shared.",
        "that file is not in a project" => "That file is not in a project.",
        "no such file" => "That file was not found.",
        "not a file" => "That path is not a file.",
        _ => "That file is not in this project.",
    }
}

fn skip_search_dir(name: &str, want_first: &str) -> bool {
    if name == ".git" || name == ".backplane" {
        return true;
    }
    if name == want_first {
        return false;
    }
    name.starts_with('.')
        || matches!(
            name,
            "target"
                | "node_modules"
                | "build"
                | "dist"
                | "out"
                | "vendor"
                | "Pods"
                | "DerivedData"
                | "__pycache__"
                | "backup"
                | "backups"
                | "venv"
                | "cmake-build-debug"
                | "cmake-build-release"
        )
}

/// Bounded breadth-first search inside `root` for a bare filename (`main.kicad_sch`, `DataLinks.kt`) or partial relative subpath
/// (`src/data/link.rs`, `rev2/board.kicad_pcb`), validating every candidate through `validate` (`files::share::check`).
fn find_rel_in_root<T>(root: &Path, rel: &str, validate: &impl Fn(&Path) -> Option<T>) -> Option<T> {
    const MAX_DEPTH: usize = 10;
    const MAX_DIRS: usize = 3000;
    if rel.is_empty() || rel.contains('\0') {
        return None;
    }
    let want_first = rel.split('/').next().unwrap_or("");
    let is_bare = !rel.contains('/');
    let mut visited = 0usize;
    let mut level = vec![root.to_path_buf()];
    let mut ci_hit: Option<T> = None;

    for depth in 0..=MAX_DEPTH {
        if level.is_empty() || visited >= MAX_DIRS {
            break;
        }
        let mut next = Vec::new();
        for dir in level {
            if visited >= MAX_DIRS {
                break;
            }
            visited += 1;
            if !is_bare && depth > 0 {
                let cand = dir.join(rel);
                if cand.is_file() {
                    if let Some(hit) = validate(&cand) {
                        return Some(hit);
                    }
                }
            }
            let Ok(rd) = std::fs::read_dir(&dir) else { continue };
            let mut entries: Vec<_> = rd.flatten().collect();
            entries.sort_by_key(|e| e.file_name());
            for entry in entries {
                let Ok(ft) = entry.file_type() else { continue };
                let name = entry.file_name().to_string_lossy().into_owned();
                if is_bare && (ft.is_file() || (ft.is_symlink() && entry.path().is_file())) {
                    if name == rel {
                        if let Some(hit) = validate(&entry.path()) {
                            return Some(hit);
                        }
                    } else if ci_hit.is_none() && name.eq_ignore_ascii_case(rel) {
                        ci_hit = validate(&entry.path());
                    }
                }
                if ft.is_dir() && depth < MAX_DEPTH && !skip_search_dir(&name, want_first) {
                    next.push(entry.path());
                }
            }
        }
        level = next;
    }
    ci_hit
}

enum ResolveTarget {
    Absolute(String),
    Relative {
        search_roots: Vec<String>,
        direct_rels: Vec<String>,
        bfs_rels: Vec<String>,
    },
}

pub(crate) async fn resolve(hub: &Arc<Hub>, p: &Value) -> Result<Value, Value> { resolve_for(hub, p, false).await }
/// `browser`: the web app asks, which reads a file only by its thread (`/files/get`).
pub(crate) async fn resolve_for(hub: &Arc<Hub>, p: &Value, browser: bool) -> Result<Value, Value> {
    let mut result = resolve_target(hub, p, browser).await?;
    if result["kind"] == "file" {
        if let Some(end) = range_end(s(p, "url").trim(), result["line"].as_u64().unwrap_or(0)) {
            result["endLine"] = json!(end);
        }
    }
    Ok(result)
}

fn range_end(url: &str, start: u64) -> Option<u64> {
    let (_, frag) = url.rsplit_once("#L")?;
    let (a, b) = frag.split_once("-L")?;
    if start == 0 || a.parse::<u64>().ok()? != start || !b.bytes().all(|c| c.is_ascii_digit()) { return None }
    b.parse::<u64>().ok().filter(|end| *end >= start)
}

async fn resolve_target(hub: &Arc<Hub>, p: &Value, browser: bool) -> Result<Value, Value> {
    let url = s(p, "url").trim();
    let th = s(p, "thread");
    if url.len() > 4096 || th.len() > 1024 || s(p, "basePath").len() > 4096 { return none("That link is empty.") }
    let (base, line) = if url.starts_with("backplane://file/") { split_line(url) } else { (url, 0) };
    let mut dst = crate::present::linkopen::destination(base);
    let scope = dst.as_ref().filter(|r| r.kind == "file").and_then(|r| r.rest.first()).cloned().unwrap_or_default();
    let is_path = dst.as_ref().is_none_or(|r| r.kind == "file") && crate::files::share::share_route_parts(url).is_none();
    let project = s(p, "project");
    let target = if scope.contains('~') { scope.as_str() }
        else if !th.contains('~') && project.contains('~') { project } else { th };
    if is_path && target.contains('~') {
        // Route before interpreting drives, separators, or even the existence of a
        // local file. A missing/older peer must never cause a local fallback.
        let mirrors = hub.mirrors();
        let thread = mirrors.shown(|far| {
            crate::mirror::thread_ref(target, "", &|_| false, far).or_else(|| {
                far.iter().find_map(|(_, st)| st.threads.iter()
                    .filter(|(_, t)| !t.deleted && t.project == target)
                    .map(|(id, _)| id.clone()).min())
            })
        }).unwrap_or_else(|| target.to_string());
        let Some((link, local)) = thread.split_once('~') else { return none("That file is not in this project.") };
        if !safe_id(link) || !safe_id(local) { return none("That file is not in this project.") }
        let owner_url = if let Some(r) = &mut dst {
            if scope.contains('~') { r.rest[0] = crate::net::far::local(&scope) }
            let uri = crate::md::refs::uri(r);
            if line > 0 { format!("{uri}#L{line}") } else { uri }
        } else { url.to_string() };
        let q = json!({"thread":thread, "url":owner_url, "basePath":s(p, "basePath")});
        let Some(reply) = hub.far_ask(0, "files.resolve", &q).await else { return none("That machine is away.") };
        let result = &reply["result"];
        let rel = s(result, "path");
        let project = s(result, "project");
        if reply["ok"] != true || result["kind"] != "file" || result["thread"] != thread || !(project.is_empty() || safe_id(project))
            || rel.is_empty() || !crate::files::fm::files_safe(rel) || rel.chars().any(char::is_control)
            || rel.split('/').any(|v| v.is_empty() || v == ".") {
            return none("That file is not in this project.")
        }
        return Ok(json!({"kind":"file", "thread":thread, "project":crate::net::far::opt(link, project),
            "path":rel, "line":result["line"].as_u64().unwrap_or(0)}))
    }
    resolve_local(hub, p, browser).await
}

/// Signed peer requests terminate here. Only return files readable by the
/// peer file endpoint under this exact thread, never an absolute host path.
pub(crate) async fn peer_file(hub: &Arc<Hub>, p: &Value) -> Option<Value> {
    let th = s(p, "thread");
    let url = s(p, "url");
    if !safe_id(th) || url.len() > 4096 || s(p, "basePath").len() > 4096
        || crate::files::share::share_route_parts(url).is_some()
        || crate::present::linkopen::destination(url).is_some_and(|r| r.kind != "file") { return None }
    let q = json!({"thread":th,"url":url,"basePath":s(p, "basePath")});
    let v = resolve_local(hub, &q, true).await.ok()?;
    if v["kind"] != "file" || v["thread"] != th { return None }
    Some(json!({"kind":"file","thread":th,"project":v["project"],"path":v["path"],"line":v["line"]}))
}

/// `by_thread`: whoever asks reads a file by its thread only, so a bot's video or office file is named so too, never as a bare download.
async fn resolve_local(hub: &Arc<Hub>, p: &Value, by_thread: bool) -> Result<Value, Value> {
    let url = s(p, "url").trim(); let th = s(p, "thread"); let target_proj = s(p, "project").trim(); let base_path = s(p, "basePath").trim();
    if url.is_empty() || url.len() > 4096 { return none("That link is empty.") }

    // 1. Share links (`/s/<48-hex-token>/<name>`) resolve against the share store rather than the thread's project folder.
    if let Some((route, token)) = crate::files::share::share_route_parts(url) {
        let rate_key = format!("link.resolve:{th}");
        if crate::files::share::share_rate_limited(&rate_key) {
            return none("Too many unknown links; wait a minute.");
        }
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let found = crate::files::share::load(&hub.cfg.home).into_iter().find(|s| {
            s.expires > now
                && s.token.len() == token.len()
                && s.token.bytes().zip(token.bytes()).fold(0u8, |d, (x, y)| d | (x ^ y)) == 0
        });
        let Some(sh) = found else {
            crate::files::share::note_share_miss(&rate_key);
            return none("This link has ended or never was.");
        };
        let extra = hub.setting("files.share.roots").await.unwrap_or_default();
        let home = hub.cfg.home.clone();
        let roots = { let g = hub.model().await; crate::files::share::roots_of(&g, &home, &extra) };
        let share_path = sh.path.clone();
        let bot = crate::files::share::share_bot(hub, &sh.thread).await;
        let ok = tokio::task::spawn_blocking(move || {
            crate::files::share::open_share(crate::files::share::Who::Native, &roots, &home, &share_path, bot.as_deref())
                .ok()
                .filter(|o| o.real == Path::new(&share_path))
                .map(|o| o.md.len())
        }).await.ok().flatten();
        return match ok {
            Some(size) => Ok(json!({"kind": "share", "route": route, "name": sh.name, "size": size})),
            None => {
                crate::files::share::note_share_miss(&rate_key);
                none("This link has ended or never was.")
            }
        };
    }

    // 2. `backplane://` references (including `backplane://file/<project-or-thread>/<path...>`).
    let (bp_clean, bp_line) = if url.starts_with("backplane://file/") {
        let (base_u, l) = split_line(url);
        (base_u.split('#').next().unwrap_or(base_u), l)
    } else {
        (url, 0)
    };
    let parsed = crate::present::linkopen::destination(bp_clean);
    let mut bp_file: Option<(String, String, u64)> = None;
    if let Some(r) = parsed {
        if r.kind == "file" {
            let Some((scope, rest_parts)) = r.rest.split_first() else { return none("That file is not on this hub.") };
            if rest_parts.is_empty() || rest_parts.iter().any(|seg| seg.is_empty() || seg == "." || seg == ".." || seg.contains(['/', '\\', '\0'])) {
                return none("That file is not in this project.");
            }
            let g = hub.model().await;
            let resolved = if let Some(proj) = g.projects.get(scope).filter(|p| !p.removed && !scope.contains('~') && !p.root.is_empty()) {
                Some((scope.clone(), proj.root.clone()))
            } else if let Some(root) = crate::files::threadpath::resolve(
                scope,
                |i| g.threads.get(i).map(|t| crate::files::threadpath::T { project: &t.project, worktree: &t.worktree, deleted: t.deleted }),
                |i| g.projects.get(i).map(|p| crate::files::threadpath::P { root: &p.root, removed: p.removed }),
            ) {
                let pid = g.threads.get(scope).map(|t| t.project.clone()).unwrap_or_default();
                Some((pid, root))
            } else {
                None
            };
            let Some((pid, root)) = resolved else { return none("That file is not on this hub.") };
            let joined = format!("{}/{}", root.trim_end_matches('/'), rest_parts.join("/"));
            let (clean_joined, tail_line) = split_line(&joined);
            bp_file = Some((pid, clean_joined.to_string(), if bp_line > 0 { bp_line } else { tail_line }));
        } else {
            let id = r.rest.first().cloned().unwrap_or_default();
            let g = hub.model().await;
            return match r.kind.as_str() {
                "thread" => {
                    // (a linked machine's thread by its link id or that machine's name; this machine's own name is this machine: mirror::thread_ref)
                    let m = hub.mirrors(); let here = m.here();
                    let named = m.shown(|far| crate::mirror::thread_ref(&id, &here, &|t| g.threads.get(t).map_or(false, |x| !x.deleted), far));
                    if let Some(t) = named { Ok(json!({"kind":"thread","thread":t,"msg":r.frag})) }
                    else if id.contains('~') && hub.far().map_or(false, |f| f.has(&id)) { Ok(json!({"kind":"thread","thread":id,"msg":r.frag})) }
                    else if th.contains('~') {
                        if let Some((_, local_id)) = id.split_once('~').filter(|(_, l)| g.threads.get(*l).map_or(false, |x| !x.deleted)) {
                            Ok(json!({"kind":"thread","thread":local_id,"msg":r.frag}))
                        } else if id.contains('~') {
                            none("That thread is on a machine this hub does not mirror (yet).")
                        } else {
                            none("That thread is not on this hub.")
                        }
                    }
                    else if id.contains('~') { none("That thread is on a machine this hub does not mirror (yet).") } else { none("That thread is not on this hub.") }
                }
                "project" => if g.projects.get(&id).map_or(false, |p| !p.removed) { Ok(json!({"kind":"project","project":id})) } else if id.contains('~') && hub.mirrors().shown(|far| far.iter().any(|(_, st)| st.projects.get(&id).is_some_and(|p| !p.removed))) {
                    Ok(json!({"kind":"project","project":id}))
                } else if id.contains('~') { none("That project is on another machine.") } else { none("That project is not on this hub.") },
                "room" | "conv" | "bot" => {
                    drop(g);
                    // a conversation id: `room:<id>`, `bot:<id>`, `pair:bot:<id>|person` (the bot's own chat)
                    let (kind, bid) = if r.kind == "conv" { match id.split_once(':') { Some(("pair", rest)) => ("bot", rest.strip_prefix("bot:").unwrap_or(rest).split('|').next().unwrap_or("").to_string()), Some((k, rest)) => (k, rest.to_string()), None => ("", String::new()) } } else { (r.kind.as_str(), id.clone()) };
                    let bid = bid.strip_prefix("bot:").unwrap_or(&bid).to_string();
                    // a room by the bots world itself, swarms and bots' exchanges too (the directory lists neither): `swarm` says which screen opens it
                    if kind == "room" { let bid = bid.strip_prefix("room:").unwrap_or(&bid); return match crate::bots::api::room_link(hub, bid).await {
                        Some((swarm, name)) => Ok(json!({"kind":"room","room":bid,"swarm":swarm,"name":name})),
                        None => none("That room is not on this hub."),
                    } }
                    let dir = crate::bots::api::directory(hub).await;
                    if kind == "bot" { if let Some(b) = dir["bots"].as_array().and_then(|a| a.iter().find(|x| x["id"] == bid.as_str())) { return Ok(json!({"kind":"thread","thread":b["thread"]})) } return none("That conversation is not on this hub.") }
                    none("That conversation has no screen on the phone.")
                }
                "settings" => Ok(json!({"kind":"settings","page":id})),
                _ => none("The phone has no screen for that link."),
            };
        }
    }
    if bp_file.is_none() && url.starts_with("backplane://") { return none("That link is not one this hub knows.") }

    // 3. A path in a project: against `project`, `thread`, or any registered project / share root allowed by files::share::check.
    let (hint_proj, abs_input, line) = if let Some((pid, path, l)) = bp_file {
        (pid, path, l)
    } else if let Some(parsed_url) = parse_file_or_sandbox_url(url) {
        match parsed_url {
            Ok((path, line)) => (target_proj.to_string(), path, line),
            Err(note) => return none(note),
        }
    } else {
        let (no_line, line) = split_line(url);
        let no_frag = no_line.split('#').next().unwrap_or(no_line);
        let no_query = no_frag.split('?').next().unwrap_or(no_frag);
        (target_proj.to_string(), no_query.to_string(), line)
    };
    if !crate::present::filelink::local_spelling(&abs_input) { return none("That file is not in this project.") }
    let extra = hub.setting("files.share.roots").await.unwrap_or_default();
    let home = hub.cfg.home.clone();
    let home_dir = crate::plat::dirs::home_or_empty();
    let (roots, projects, target, cands) = {
        let g = hub.model().await;
        use crate::present::filelink as fl;
        let roots = crate::files::share::roots_of(&g, &home, &extra);
        let projects = crate::files::share::projects_of(&g);
        let project_home_pid = th.strip_prefix("project-home-").filter(|pid| !pid.is_empty() && !pid.contains('~'));
        let (th_unbound, th_root, th_proj_root, th_proj_id) = if let Some(pid) = project_home_pid {
            let root = g.projects.get(pid).filter(|p| !p.removed && !p.root.is_empty()).map(|p| p.root.clone()).unwrap_or_default();
            if root.is_empty() {
                (true, String::new(), String::new(), String::new())
            } else {
                (false, root.clone(), root, pid.to_string())
            }
        } else {
            let unbound = g.threads.get(th).map_or(true, |t| {
                t.deleted
                    || t.project.is_empty()
                    || t.project == crate::sidebar::CHATS || crate::bots::own::owned(&t.project)
                    || t.project == crate::sidebar::SCRATCH
                    || g.projects.get(&t.project).map_or(true, |p| p.removed || p.root.is_empty())
            }) || crate::data::bot_chat(th);
            if unbound {
                (true, String::new(), String::new(), String::new())
            } else {
                let root = crate::files::threadpath::resolve(
                    th,
                    |i| g.threads.get(i).map(|t| crate::files::threadpath::T { project: &t.project, worktree: &t.worktree, deleted: t.deleted }),
                    |i| g.projects.get(i).map(|p| crate::files::threadpath::P { root: &p.root, removed: p.removed }),
                ).unwrap_or_default();
                let pid = g.threads.get(th).filter(|t| !t.deleted).map(|t| t.project.clone()).unwrap_or_default();
                let proj_root = g.projects.get(&pid).filter(|p| !p.removed).map(|p| p.root.clone()).unwrap_or_default();
                (false, root, proj_root, pid)
            }
        };
        let hint_root = if !hint_proj.is_empty() && !hint_proj.contains('~') {
            g.projects.get(&hint_proj).filter(|p| !p.removed && !p.root.is_empty()).map(|p| p.root.clone()).unwrap_or_default()
        } else { String::new() };
        let base = if !hint_root.is_empty() {
            if !th_root.is_empty() && th_proj_id == hint_proj { th_root.clone() } else { hint_root.clone() }
        } else if !th_root.is_empty() {
            th_root.clone()
        } else {
            th_proj_root.clone()
        };
        let is_rel = !crate::plat::fs::is_abs(&abs_input) && !abs_input.starts_with("~/");
        let target = if is_rel {
            if base.is_empty() { return none("There is no project to look for that file in.") }
            let mut search_roots = vec![base.clone()];
            if !hint_root.is_empty() && !search_roots.iter().any(|r| r == &hint_root) {
                search_roots.push(hint_root.clone());
            }
            if hint_root.is_empty() && !th_proj_root.is_empty() && !search_roots.iter().any(|r| r == &th_proj_root) {
                search_roots.push(th_proj_root.clone());
            }
            let mut direct_rels: Vec<String> = Vec::new();
            let mut bfs_rels: Vec<String> = Vec::new();
            let push_unique = |list: &mut Vec<String>, val: String| {
                if !val.is_empty() && !list.iter().any(|x| x == &val) { list.push(val); }
            };
            let decoded_opt = if abs_input.contains('%') {
                let d = crate::md::refs::unpct(&abs_input);
                if d != abs_input { Some(d) } else { None }
            } else { None };
            // Check decoded path first for traversal/NUL so `%2e%2e/.env` is always rejected even if raw looked benign.
            let decoded_norm = match decoded_opt.as_deref() {
                Some(d) => Some(match normalize_rel(d, base_path) {
                    Ok(v) => v,
                    Err(note) => return none(note),
                }),
                None => None,
            };
            let (raw_doc, raw_root) = match normalize_rel(&abs_input, base_path) {
                Ok(v) => v,
                Err(note) => return none(note),
            };
            if let Some(dr) = raw_doc { push_unique(&mut direct_rels, dr); }
            if let Some((Some(dr), _)) = &decoded_norm { push_unique(&mut direct_rels, dr.clone()); }
            if let Some(rr) = raw_root {
                push_unique(&mut direct_rels, rr.clone());
                push_unique(&mut bfs_rels, rr);
            }
            if let Some((_, Some(rr))) = decoded_norm {
                push_unique(&mut direct_rels, rr.clone());
                push_unique(&mut bfs_rels, rr);
            }
            if bfs_rels.is_empty() {
                for dr in &direct_rels {
                    push_unique(&mut bfs_rels, dr.clone());
                }
            }
            if direct_rels.is_empty() { return none("That file is not in this project.") }
            ResolveTarget::Relative { search_roots, direct_rels, bfs_rels }
        } else {
            let Some(abs_path) = fl::absolute(&abs_input, &base, &home_dir) else { return none("That file is not in this project.") };
            ResolveTarget::Absolute(abs_path)
        };
        let mut cands: Vec<(String, String, String)> = vec![];
        let push_proj_threads = |cands: &mut Vec<(String, String, String)>, pid: &str, p: &crate::model::ProjectMeta| {
            let mut ts: Vec<(&String, &crate::model::ThreadMeta)> = g.threads.iter().filter(|(_, t)| !t.deleted && !t.archived && t.project == pid).collect();
            ts.sort_by(|a, b| {
                let ra = if !a.1.worktree.is_empty() { &a.1.worktree } else { &p.root };
                let rb = if !b.1.worktree.is_empty() { &b.1.worktree } else { &p.root };
                Path::new(rb).components().count().cmp(&Path::new(ra).components().count())
                    .then_with(|| b.1.activity.cmp(&a.1.activity))
                    .then_with(|| b.0.cmp(a.0))
            });
            for (tid, t) in ts {
                if cands.iter().any(|(x, _, _)| x == tid) { continue }
                let root = if !t.worktree.is_empty() { t.worktree.clone() } else { p.root.clone() };
                cands.push((tid.clone(), pid.to_string(), root));
            }
        };
        // Prefer the active thread when it belongs to the target project (or when no separate project hint overrides it).
        if !th_unbound && !th.is_empty() && !th_root.is_empty() && (hint_proj.is_empty() || th_proj_id == hint_proj) {
            if let Some(t) = g.threads.get(th).filter(|t| !t.deleted) {
                cands.push((th.to_string(), t.project.clone(), th_root.clone()));
            }
        }
        if !hint_proj.is_empty() && !hint_proj.contains('~') {
            if let Some(p) = g.projects.get(&hint_proj).filter(|p| !p.removed && !p.root.is_empty()) {
                push_proj_threads(&mut cands, &hint_proj, p);
            }
        }
        if !th_proj_id.is_empty() && th_proj_id != hint_proj {
            if let Some(p) = g.projects.get(&th_proj_id).filter(|p| !p.removed && !p.root.is_empty()) {
                push_proj_threads(&mut cands, &th_proj_id, p);
            }
        }
        if !th_unbound && !th.is_empty() && !th_root.is_empty() {
            if let Some(t) = g.threads.get(th).filter(|t| !t.deleted) {
                if !cands.iter().any(|(x, _, _)| x == th) {
                    cands.push((th.to_string(), t.project.clone(), th_root));
                }
            }
        }
        let mut projs: Vec<(&String, &crate::model::ProjectMeta)> = g.projects.iter().filter(|(id, p)| !p.removed && !id.contains('~') && !p.root.is_empty()).collect();
        projs.sort_by(|a, b| b.1.root.trim_end_matches('/').len().cmp(&a.1.root.trim_end_matches('/').len()));
        for (pid, p) in projs {
            push_proj_threads(&mut cands, pid, p);
        }
        (roots, projects, target, cands)
    };
    // a file the bot of this chat links from its own folder, which is in no project (files/botlink.rs)
    if let ResolveTarget::Absolute(path) = &target {
        if let Some((o, rel)) = crate::files::botlink::open(hub, th, path).await {
            let (abs, name) = (o.real.to_string_lossy(), rel.rsplit('/').next().unwrap_or("file"));
            return Ok(if by_thread || crate::files::botlink::viewed(name) { json!({"kind":"file", "thread":th, "project":"", "path":rel, "absPath":abs, "line":line}) }
                else { json!({"kind":"download", "path":abs, "name":name, "size":o.md.len()}) })
        }
    }
    let res = tokio::task::spawn_blocking(move || -> Result<Value, &'static str> {
        let (real, md) = match target {
            ResolveTarget::Absolute(abs_path) => {
                crate::files::share::check(&roots, &home, &abs_path).map_err(map_share_err)?
            }
            ResolveTarget::Relative { search_roots, direct_rels, bfs_rels } => {
                let mut found: Option<(PathBuf, std::fs::Metadata)> = None;
                let mut first_hard_err: Option<&'static str> = None;

                // Phase 1: exact direct lookup (document-relative, project-root-relative, and repo-folder-prefix stripped) across search roots.
                'direct: for root in &search_roots {
                    let root_path = Path::new(root);
                    let root_name = root_path.file_name().and_then(|n| n.to_str()).unwrap_or("");
                    for rel in &direct_rels {
                        let mut candidates = vec![root_path.join(rel)];
                        if !root_name.is_empty() {
                            if let Some((first, rest)) = rel.split_once('/') {
                                if first == root_name && !rest.is_empty() {
                                    candidates.push(root_path.join(rest));
                                }
                            }
                        }
                        for cand in candidates {
                            match crate::files::share::check(&roots, &home, &cand.to_string_lossy()) {
                                Ok(hit) => { found = Some(hit); break 'direct; }
                                Err("no such file") => {}
                                Err(e) => {
                                    if first_hard_err.is_none() {
                                        first_hard_err = Some(map_share_err(e));
                                    }
                                }
                            }
                        }
                    }
                }

                // Phase 2: bounded subdirectory search for bare filenames and partial subpaths (never bypassing a security refusal).
                if found.is_none() && first_hard_err.is_none() {
                    let validate = |cand: &Path| crate::files::share::check(&roots, &home, &cand.to_string_lossy()).ok();
                    'bfs: for root in &search_roots {
                        let root_path = Path::new(root);
                        for rel in &bfs_rels {
                            if let Some(hit) = find_rel_in_root(root_path, rel, &validate) {
                                found = Some(hit);
                                break 'bfs;
                            }
                        }
                    }
                }

                match found {
                    Some(hit) => hit,
                    None => return Err(first_hard_err.unwrap_or("That file was not found.")),
                }
            }
        };
        let real_str = real.to_string_lossy().into_owned();
        let owner = crate::files::share::owner_of(&projects, &real);
        let owner_pid = owner.as_ref().map(|(pid, _)| pid.as_str()).unwrap_or("");
        for (cand_th, cand_pid, cand_root) in &cands {
            if !owner_pid.is_empty() && cand_pid != owner_pid { continue }
            if let Some(rel) = inside(cand_root, &real_str) {
                let proj = if !owner_pid.is_empty() { owner_pid } else { cand_pid.as_str() };
                return Ok(json!({"kind": "file", "thread": cand_th, "project": proj, "path": rel, "absPath": real_str, "line": line}));
            }
        }
        if let Some((pid, rel)) = owner {
            return Ok(json!({"kind": "file", "thread": format!("project-home-{pid}"), "project": pid, "path": rel, "absPath": real_str, "line": line}));
        }
        let name = real.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "file".into());
        Ok(json!({"kind": "download", "path": real_str, "name": name, "size": md.len()}))
    }).await;
    match res {
        Ok(Ok(v)) => Ok(v),
        Ok(Err(note)) => none(note),
        Err(_) => none("That file is not in this project."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ranges_follow_the_resolved_start() {
        assert_eq!(range_end("src/main.rs#L3-L10", 3), Some(10));
        for bad in ["a#L4-L10", "a#L3-L1", "a#L3-L10x", "a#L3", "a:3:10"] {
            assert_eq!(range_end(bad, 3), None);
        }
    }
    #[test] fn inside_only_files_of_the_project() {
        let base = crate::plat::tmp::dir("link");
        let d = base.join("proj"); let out = base.join("out");
        std::fs::create_dir_all(d.join("src")).unwrap(); std::fs::write(d.join("src/x.rs"), "a\nb\n").unwrap(); std::fs::write(&out, "x").unwrap();
        let root = d.to_string_lossy().to_string();
        assert_eq!(inside(&root, "src/x.rs").as_deref(), Some("src/x.rs"));
        assert_eq!(inside(&root, &format!("{root}/src/x.rs")).as_deref(), Some("src/x.rs"));
        assert_eq!(inside(&root, "src"), None, "a folder is no file");
        assert_eq!(inside(&root, "src/none.rs"), None);
        assert_eq!(inside(&root, "../x"), None);
        assert_eq!(inside(&root, &out.to_string_lossy()), None, "an absolute path outside");
        assert_eq!(inside("", "src/x.rs"), None);
    }
}
