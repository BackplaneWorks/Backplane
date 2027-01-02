//! M6 KiCad side: a project's design files, the plot actor behind `kicad.watch` / `kicad.info`, and (next) KiCad IPC.
//! `files::start` registers it (the one line main.rs calls); no signal is sent to any process here.
pub use bp_kicad_core::{
    bj, board, cad, checks, drawings, fl, glb, hostlibs, kexport, kipc, kserve,
    ksim_log, ksim_wave, locks, mem, mesh, nng, plot, png, proto, release,
    review, schematic, schlint, sexpr, stepglb, strokefont,
};
pub mod ae_theme;
pub mod gerber;
pub mod ksim;
pub mod progress;
pub mod shellui;
pub mod render;
pub mod solid;
pub mod bom;
pub mod canonical;
pub mod embed;
pub mod remote;
pub mod remote_embed;
pub mod ipc;
pub(crate) mod blood;
pub mod bloodroute;
mod blood_events;
#[path = "review.rs"] pub(crate) mod review_focus;
pub mod kedit;
pub mod sch_sym;
pub mod sch_audit;
pub mod sch_plan;
pub mod sch_tool;
#[cfg(test)] pub(crate) mod sch_tests;
pub mod knew;
pub mod kimport;
pub mod ksim_parts;
pub mod ksim_tool;
pub mod kroute;
pub mod boards;
pub mod system;
pub mod pcb3d;
pub mod plotgen;
pub mod plotread;
/// What the shared plot readers (plotgen, plotread; also built into bin/bp-plot, which has no altium/) ask of the Altium readers
pub mod altium_hook {
    use crate::files::altium::{pcb, prj, sch};
    pub fn is_cfb(b: &[u8]) -> bool { crate::files::altium::is_cfb(b) }
    /// a board (kind 0 or NETCOLOR) or sheet's items and its board thickness (um; 0 for a sheet); `path` "" unknown
    pub fn items(kind: u32, b: &[u8], path: &str) -> Option<(Vec<super::board::Item>, u32)> {
        let is_board = kind == 0 || kind == super::plotgen::NETCOLOR;
        let its = if is_board { pcb::items(b) } else if path.is_empty() { sch::items(b) } else { sch::items_in(b, sch::Ctx::of_path(path)) }?;
        Some((its, if is_board { pcb::thickness_um(b) } else { 0 }))
    }
    pub fn sheets(b: &[u8]) -> Vec<(String, String)> { sch::sheets(b) }
    pub fn sheet_file(p: &str) -> String { crate::files::altium::sheet_file(p) }
    pub fn roots_for(file: &str) -> Vec<String> { prj::find_for(file).map(|p| prj::roots(&p)).unwrap_or_default() }
    pub fn sheet_boxes(b: &[u8]) -> Vec<(f32, f32, f32, f32)> { sch::sheet_boxes(b) }
    pub fn refdes(b: &[u8]) -> Vec<String> { sch::parts(b).into_iter().map(|p| p.refdes).collect() }
}
mod svgpic;
pub mod vrender;
pub mod solidread;
pub mod project;
pub mod tscircuit;
mod tscircuit_inputs;
pub mod watch;
mod redline;
pub mod xprobe;
pub mod reload;
pub mod comment;
pub mod findings;
pub mod checkrun;
pub mod savegate;
pub mod edchecks;
pub mod geomguard;
pub mod formal;
pub mod coedit;
pub mod follow;
pub mod histsteps;
pub mod open;
pub mod install;
pub mod pins;
pub mod mgmt;
pub mod bompanel;
pub mod bomedit;
pub mod parts;
pub mod parthist;
pub mod lifepanel;
pub mod libtables;
pub mod remote_libs;
pub mod libguard;
pub mod deeplayers;
pub mod klib;

use crate::hub::Hub;
use std::sync::Arc;

pub fn start(hub: &Arc<Hub>) {
    let plots = watch::Plots::new(&hub.cfg.home);
    hub.register_rpc(Arc::new(watch::KicadRpc(plots)));
    // once, well after the start, and slowly: there can be thousands
    #[cfg(not(test))] std::thread::spawn(|| {
        std::thread::sleep(std::time::Duration::from_secs(60));
        let (n, bytes) = pcb3d::stream::drop_old_glbs(std::path::Path::new(&stepglb::cache_dir()), std::time::Duration::from_secs(1));
        if n > 0 { eprintln!("pcb3d: {n} old board GLB files taken away, {:.0} MB", bytes as f64 / 1048576.0) }
    });
    pins::start(hub);
    ipc::start(hub);
    embed::start(hub);
    blood_events::start(hub);
    hub.register_rpc(Arc::new(remote::RemoteKicadRpc));
    remote_embed::start(hub);
    xprobe::start(hub);
    reload::start(hub);
    comment::start(hub);
    progress::start(hub);
    shellui::start(hub);
    coedit::start(hub);
    checkrun::start(hub);
    mgmt::start(hub);
    bompanel::start(hub);
    parts::start(hub);
    lifepanel::start(hub);
}

fn is_win_path(p: &str) -> bool {
    let b = p.as_bytes();
    (b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':') || p.starts_with("\\\\")
}

/// Extract the `<home>/far-kicad/<link>/<project>` mirror root if `root` lies inside a valid
/// synced remote KiCad mirror directory under `home`. Pure, cross-platform (`/` and `\`).
pub fn far_kicad_mirror_root(home: &std::path::Path, root: &str) -> Option<String> {
    if root.is_empty() || root.contains('\0') {
        return None;
    }
    let is_sep = |b: u8| b == b'/' || b == b'\\';
    let base_buf = home.join("far-kicad");
    let base_s = base_buf.to_string_lossy();
    let base = base_s.trim_end_matches(['/', '\\']);
    let r_trim = root.trim_end_matches(['/', '\\']);
    if base.is_empty() || r_trim.len() <= base.len() {
        return None;
    }
    let ci = cfg!(windows) || is_win_path(base);
    let prefix_ok = base.bytes().enumerate().all(|(i, a)| {
        let b = r_trim.as_bytes()[i];
        a == b
            || (is_sep(a) && is_sep(b))
            || (ci && a.eq_ignore_ascii_case(&b))
    });
    if !prefix_ok || !is_sep(r_trim.as_bytes()[base.len()]) {
        return None;
    }
    let rest = &r_trim[base.len() + 1..];
    let segs: Vec<&str> = rest.split(['/', '\\']).collect();
    if segs.len() < 2 {
        return None;
    }
    if segs.iter().any(|s| s.is_empty() || *s == "." || *s == "..") {
        return None;
    }
    let (link, project) = (segs[0], segs[1]);
    if !crate::net::botnet::safe(link) || !crate::net::botnet::safe(project) {
        return None;
    }
    Some(base_buf.join(link).join(project).to_string_lossy().into_owned())
}

/// Whether `root` is inside a valid `<home>/far-kicad/<link>/<project>` mirror directory.
pub fn is_far_kicad_root(home: &std::path::Path, root: &str) -> bool {
    far_kicad_mirror_root(home, root).is_some()
}

/// `kicad.watch` names a folder and maybe a file: both must lie under a folder the hub knows (a project's root, a
/// thread's worktree, or a synced remote KiCad mirror under `<home>/far-kicad/<link>/<project>`).
/// The JS hub trusts the client's `root`; this does not (a token holder could otherwise have the
/// hub read any file as a board). Versions (`git\t<gitdir>...`, `diff\n...`) must name only known folders too.
/// Validate `p` once (rejecting `..` path components and NUL bytes) and trim trailing separators,
/// so loops over candidate roots can call `is_under_clean` without re-splitting `p`.
#[inline]
pub(crate) fn clean_path_for_under(p: &str) -> Option<&str> {
    if p.contains('\0') || p.split(['/', '\\']).any(|x| x == "..") {
        return None;
    }
    Some(p.trim_end_matches(['/', '\\']))
}

#[inline]
pub(crate) fn is_under_clean(p_trim: &str, r: &str) -> bool {
    let is_sep = |b: u8| b == b'/' || b == b'\\';
    let r = r.trim_end_matches(['/', '\\']);
    if r.is_empty() || p_trim.len() < r.len() { return false }
    let ci = cfg!(windows) || is_win_path(r);
    let prefix_ok = r.bytes().enumerate().all(|(i, a)| {
        let b = p_trim.as_bytes()[i];
        a == b || (is_sep(a) && is_sep(b)) || (ci && a.eq_ignore_ascii_case(&b))
    });
    prefix_ok && (p_trim.len() == r.len() || is_sep(p_trim.as_bytes()[r.len()]))
}

fn is_under(p: &str, r: &str) -> bool {
    clean_path_for_under(p).is_some_and(|p_trim| is_under_clean(p_trim, r))
}

struct KicadRootsSnap {
    rev: u64,
    roots: std::sync::Arc<Vec<String>>,
}

static KICAD_ROOTS_CACHE: std::sync::LazyLock<
    std::sync::RwLock<std::collections::HashMap<std::path::PathBuf, KicadRootsSnap>>,
> = std::sync::LazyLock::new(Default::default);

/// Fast-path root set for boolean membership checks (`known_root`, `kicad.names`):
/// - `Full`: cached complete set (non-removed project roots + all thread worktrees, active & deleted).
/// - `Active`: O(|projects| + |active_worktrees|) snapshot taken on a `share_roots_rev` miss without
///   scanning 15k+ `m.threads.values()`. A match is guaranteed known; only a non-match falls back to
///   `kicad_roots(hub)` to check deleted threads' worktrees.
pub(crate) enum KicadRootsHint {
    Full(std::sync::Arc<Vec<String>>),
    Active(Vec<String>),
}

impl KicadRootsHint {
    #[inline]
    pub(crate) fn matches_clean(&self, p_trim: &str) -> bool {
        let slice: &[String] = match self {
            Self::Full(v) => v.as_slice(),
            Self::Active(v) => v.as_slice(),
        };
        slice.iter().any(|r| is_under_clean(p_trim, r))
    }

    #[inline]
    pub(crate) fn is_full(&self) -> bool {
        matches!(self, Self::Full(_))
    }
}

/// Returns `KicadRootsHint::Full` (~100ns under `model.read`) on a `KICAD_ROOTS_CACHE` hit, or an
/// O(|projects| + |active_worktrees|) `KicadRootsHint::Active` snapshot on a genuine `share_roots_rev`
/// miss so hot membership checks (`kicad.names`, `known_root`) avoid scanning 15k+ `m.threads.values()`.
pub(crate) async fn kicad_roots_hint(hub: &Hub) -> KicadRootsHint {
    let cached = KICAD_ROOTS_CACHE
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .get(&hub.cfg.home)
        .map(|s| (s.rev, std::sync::Arc::clone(&s.roots)));
    let m = hub.model().await;
    let rev = m.share_roots_rev;
    if let Some((c_rev, c_roots)) = cached {
        if c_rev == rev {
            return KicadRootsHint::Full(c_roots);
        }
    }
    let mut seen: crate::state::FastSet<&str> =
        crate::state::FastSet::with_capacity_and_hasher(m.projects.len() + m.active_worktrees.len(), Default::default());
    let mut out: Vec<String> = Vec::with_capacity(m.projects.len() + m.active_worktrees.len());
    for p in m.projects.values() {
        if !p.removed && !p.root.is_empty() && seen.insert(p.root.as_str()) {
            out.push(p.root.clone());
        }
    }
    for wt in m.active_worktrees.keys() {
        if !wt.is_empty() && seen.insert(wt.as_str()) {
            out.push(wt.clone());
        }
    }
    KicadRootsHint::Active(out)
}

/// Cached, deduplicated list of non-removed project roots and all thread worktree paths (active + deleted)
/// for `hub`, keyed solely by `m.share_roots_rev` (which every project/worktree mutation already bumps).
/// Never acquires `KICAD_ROOTS_CACHE` while holding `model.read`, and keeps `model.read` to a ~100ns rev check
/// on cache hits instead of scanning 15k+ `m.threads.values()` on every KiCad boundary/root check.
pub(crate) async fn kicad_roots(hub: &Hub) -> std::sync::Arc<Vec<String>> {
    let cached = KICAD_ROOTS_CACHE
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .get(&hub.cfg.home)
        .map(|s| (s.rev, std::sync::Arc::clone(&s.roots)));
    let (rev, roots) = {
        let m = hub.model().await;
        let rev = m.share_roots_rev;
        if let Some((c_rev, c_roots)) = cached {
            if c_rev == rev {
                return c_roots;
            }
        }
        let mut seen: crate::state::FastSet<&str> =
            crate::state::FastSet::with_capacity_and_hasher(m.projects.len() + m.active_worktrees.len(), Default::default());
        let mut out: Vec<String> = Vec::with_capacity(m.projects.len() + m.active_worktrees.len());
        for p in m.projects.values() {
            if !p.removed && !p.root.is_empty() && seen.insert(p.root.as_str()) {
                out.push(p.root.clone());
            }
        }
        for t in m.threads.values() {
            if !t.worktree.is_empty() && seen.insert(t.worktree.as_str()) {
                out.push(t.worktree.clone());
            }
        }
        (rev, std::sync::Arc::new(out))
    };
    let mut cache = KICAD_ROOTS_CACHE.write().unwrap_or_else(|e| e.into_inner());
    if cache.len() >= 64 {
        cache.clear();
    }
    cache.insert(
        hub.cfg.home.clone(),
        KicadRootsSnap { rev, roots: std::sync::Arc::clone(&roots) },
    );
    roots
}
fn is_any_abs(p: &str) -> bool {
    let is_sep = |b: u8| b == b'/' || b == b'\\';
    let b = p.as_bytes();
    p.starts_with(['/', '\\']) || (b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && is_sep(b[2]))
}
/// How long a window's other requests may wait for the folder of one of `silent`: a sleeping disk is back within it.
const PATIENT: std::time::Duration = std::time::Duration::from_secs(10);
/// The project folder or worktree a request is about, as far as the hub knows it: by the path it names, else its thread's;
/// none for another machine's. No disk is asked.
pub(crate) async fn folder_of(hub: &Hub, p: &serde_json::Value) -> Option<String> {
    let s = |k: &str| p[k].as_str().unwrap_or("");
    // another machine's: its own hub asks
    if !crate::net::far::params_link(p).is_empty() || remote_embed::parse_remote_target(s("project"), p).is_some() { return None }
    let key = s("key").split('|').nth(1).unwrap_or(""); // watch.rs `key`: kind|root|path
    if let Some(f) = [s("project"), s("root"), key, s("path")].into_iter().find(|f| is_any_abs(f)) {
        let f_trim = clean_path_for_under(f)?;
        let roots = kicad_roots(hub).await;
        return roots.iter().filter(|r| is_under_clean(f_trim, r)).max_by_key(|r| r.len()).cloned()
    }
    let m = hub.model().await;
    let t = m.threads.get(s("thread"))?;
    if t.worktree.is_empty() { m.projects.get(&t.project).filter(|x| !x.removed).map(|x| x.root.clone()) } else { Some(t.worktree.clone()) }
}
/// The requests of the KiCad editor, its panels and checks that look for the project's files, nearly all of them first of all and on a hub worker. None of
/// them comes with a pointer's or a key's movement: `kicad.blood.edit` is a finished edit.
const ASKS: &[&str] = &[
    "editor.kicad.attach", "editor.kicad.show", "editor.kicad.close", "editor.kicad.restart", "editor.kicad.prewarm", "editor.kicad.warm", "editor.kicad.lock",
    "editor.kicad.save_continue", "editor.kicad.coedit_keep", "editor.kicad.capture", "editor.kicad.resolve", "editor.kicad.cancel", "editor.kicad.select",
    "kicad.names", "kicad.open", "kicad.optimize", "kicad.redline", "kicad.blood.scene", "kicad.blood.edit", "kicad.blood.takeover", "kicad.blood.review_focus",
    "kicad.checks.watch", "kicad.checks.run", "kicad.checks.list", "kicad.checks.focus", "kicad.checks.fix", "kicad.checks.set",
    "mgmt.watch", "mgmt.panel", "mgmt.refresh", "mgmt.bom.edit", "mgmt.bom.alts", "mgmt.bom.search", "mgmt.bom.recheck",
];
/// Those that look for the files as well but come while a person works in the pane (its place on the screen, a button held down) or leaves it: no check is
/// started for them, they only go no further while one is waited for.
const HEEDS: &[&str] = &[
    "editor.kicad.host", "editor.kicad.touched", "editor.kicad.frames", "editor.kicad.dialogs", "editor.kicad.theme", "editor.kicad.chose", "editor.kicad.leave", "editor.kicad.apart",
    "editor.kicad.detach", "editor.kicad.notice.dismiss",
];
/// Asked before a request's handler: that its folder does not answer (files/reach.rs). A watch says it on its page (watch.rs `away`).
pub async fn silent(hub: &Hub, m: &str, p: &serde_json::Value) -> Option<crate::files::reach::Silent> {
    let asks = ASKS.contains(&m);
    if !asks && !HEEDS.contains(&m) { return None }
    let dir = folder_of(hub, p).await?;
    if asks { crate::files::reach::ask_for(&dir, PATIENT).await.err() } else { crate::files::reach::waited(&dir) }
}
pub async fn known_root(hub: &Arc<Hub>, root: &str, path: &str) -> bool {
    if root.is_empty() { return false }
    let Some(root_trim) = clean_path_for_under(root) else { return false };
    let mirror = far_kicad_mirror_root(&hub.cfg.home, root);
    let mut hint = kicad_roots_hint(hub).await;
    let check_clean = |h: &KicadRootsHint, pt: &str| {
        mirror.as_deref().is_some_and(|r| is_under_clean(pt, r)) || h.matches_clean(pt)
    };
    let mut root_ok = check_clean(&hint, root_trim);
    if !root_ok && !hint.is_full() {
        hint = KicadRootsHint::Full(kicad_roots(hub).await);
        root_ok = check_clean(&hint, root_trim);
    }
    if !root_ok { return false }
    if path.is_empty() { return true }
    let parts: Vec<&str> = path.split(|c| c == '\t' || c == '\n').collect();
    let check_path = |h: &KicadRootsHint| {
        let known = |p: &str| clean_path_for_under(p).is_some_and(|pt| check_clean(h, pt));
        if parts.len() == 1 {
            known(path)
        } else {
            parts.iter().filter(|p| is_any_abs(p)).all(|p| known(p)) && parts.iter().any(|p| is_any_abs(p))
        }
    };
    let mut path_ok = check_path(&hint);
    if !path_ok && !hint.is_full() {
        hint = KicadRootsHint::Full(kicad_roots(hub).await);
        path_ok = check_path(&hint);
    }
    // (a design file in no project the person opened by a link is drawn from the thread on show: present/filelink.rs `allow`)
    path_ok || crate::present::filelink::allowed(path)
}
#[cfg(test)]
pub fn allowed(roots: &[String], root: &str, path: &str) -> bool {
    let known = |p: &str| roots.iter().any(|r| is_under(p, r));
    if !known(root) || root.is_empty() { return false }
    if path.is_empty() { return true }
    // every absolute path a version names (git dir, files) must be known; the commit is an opaque word
    let parts: Vec<&str> = path.split(|c| c == '\t' || c == '\n').collect();
    if parts.len() == 1 { return known(path) }
    parts.iter().filter(|p| is_any_abs(p)).all(|p| known(p)) && parts.iter().any(|p| is_any_abs(p))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn allowed_roots_and_paths() {
        let roots = vec!["/home/p".to_string(), "/home/p/.backplane/worktrees/w".to_string(), r"C:\bp\proj".to_string()];
        assert!(allowed(&roots, "/home/p", "")); assert!(allowed(&roots, "/home/p/sub", "/home/p/sub/b.kicad_pcb")); assert!(allowed(&roots, "/home/p", "git\t/home/p/.backplane/history.git\tabc\t7\t/home/p/b.kicad_pcb"));
        assert!(allowed(&roots, "/home/p", "diff\ngit\t/home/p/.git\ta\t7\t/home/p/b\ngit\t/home/p/.git\tb\t7\t/home/p/b"));
        assert!(allowed(&roots, r"C:\bp\proj\boards\amp", r"C:\bp\proj\boards\amp\amp.kicad_pcb"));
        assert!(allowed(&roots, r"c:\bp\proj\", r"git	C:\bp\proj\.git	abc	7	c:\bp\proj\amp.kicad_pcb"));
        let win_roots = vec![r"C:\Users\Dev\Backplane\Project".to_string()];
        assert!(allowed(&win_roots, r"c:\users\dev\backplane\project", ""));
        assert!(allowed(&win_roots, "c:/users/dev/backplane/project", ""));
        assert!(allowed(&win_roots, r"c:\users\dev\backplane\project", r"c:\users\dev\backplane\project\mech\case.sc"));
        assert!(allowed(&win_roots, "c:/users/dev/backplane/project", "c:/users/dev/backplane/project/mech/case.sc"));
        assert!(!allowed(&win_roots, r"c:\users\dev\backplane\project2", ""));
        assert!(!allowed(&win_roots, r"c:\users\dev\backplane\project", r"c:\users\dev\backplane\project\..\other\case.sc"));
        #[cfg(not(windows))]
        {
            let posix_roots = vec!["/home/Dev/Backplane/Project".to_string()];
            assert!(!allowed(&posix_roots, "/home/dev/backplane/project", ""));
        }
        for (r, p) in [("/etc", ""), ("/home/pp", ""), ("", ""), ("/home/p", "/etc/passwd"), ("/home/p", "/home/p/../../etc/x"), ("/home/p", "/home/pq/b.kicad_pcb"), ("/home/p", "git\t/tmp/evil.git\tabc\t7\t/home/p/b"), ("/home/p/..", ""), ("/home/p", "git\tabc\t7"), (r"C:\bp\proj2", ""), (r"C:\bp\proj", r"C:\bp\proj\..\evil.kicad_pcb")] { assert!(!allowed(&roots, r, p), "{r} {p}") }
    }
    #[test] fn far_kicad_mirror_roots_are_scoped_and_reject_traversal() {
        let home = std::path::Path::new("/home/user/.backplane");
        assert!(is_far_kicad_root(home, "/home/user/.backplane/far-kicad/link1/p1"));
        assert!(is_far_kicad_root(home, "/home/user/.backplane/far-kicad/link1/p1/boards/amp"));
        let mirror = far_kicad_mirror_root(home, "/home/user/.backplane/far-kicad/link1/p1/boards/amp").unwrap();
        assert_eq!(mirror, home.join("far-kicad").join("link1").join("p1").to_str().unwrap());
        // Reject shallow or invalid mirror paths
        for bad in [
            "/home/user/.backplane/far-kicad",
            "/home/user/.backplane/far-kicad/",
            "/home/user/.backplane/far-kicad/link1",
            "/home/user/.backplane/far-kicad/link1/",
            "/home/user/.backplane/far-kicad/link1/../p1",
            "/home/user/.backplane/far-kicad/link1/p1/../p2",
            "/home/user/.backplane/far-kicad/link1/./p1",
            "/home/user/.backplane/far-kicad/bad space/p1",
            "/home/user/.backplane/far-kicad/link1/p1\0x",
            "/home/user/.backplane/far-kicad2/link1/p1",
        ] {
            assert!(!is_far_kicad_root(home, bad), "must reject {bad}");
        }
        // Cross-mirror path traversal is blocked by scoping `roots` to the single mirror dir
        let roots = vec![mirror];
        assert!(allowed(&roots, "/home/user/.backplane/far-kicad/link1/p1/boards/amp", "/home/user/.backplane/far-kicad/link1/p1/boards/amp/a.kicad_pcb"));
        assert!(!allowed(&roots, "/home/user/.backplane/far-kicad/link1/p1", "/home/user/.backplane/far-kicad/link2/p2/b.kicad_pcb"));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn sheet_boundary_and_known_root_parity_across_mutations_and_deletes() {
        use serde_json::json;
        let home = crate::plat::tmp::dir("kicad-roots-parity");
        let hub = crate::hub::Hub::start(
            crate::hub::Cfg {
                home: home.to_path_buf(),
                version: "0.1.0-dev".into(),
                commit: "c".into(),
                listen: "x".into(),
                os: "linux".into(),
                arch: "x64".into(),
            },
            std::sync::Arc::new(crate::presenter::Canned { reply: json!({}) }),
        )
        .await
        .unwrap();
        hub.commit_many(&[
            json!({"$":"ProjectCreated","id":"p1","title":"P1","root":"/work/p1","at":1}),
            json!({"$":"ProjectCreated","id":"p2","title":"P2","root":"/work/p2","at":2}),
            json!({"$":"ProjectRemoved","id":"p2","at":3}),
            json!({"$":"ThreadCreated","id":"t1","project":"p1","title":"T1","worktree":"/work/p1/.backplane/worktrees/w1","at":4}),
            json!({"$":"ThreadCreated","id":"t2","project":"p1","title":"T2","worktree":"/work/p1/.backplane/worktrees/w2","at":5}),
            json!({"$":"ThreadDeleted","id":"t2","at":6}),
        ])
        .await
        .unwrap();

        let ref_boundary = |m: &crate::model::Model, path: &str| -> Option<std::path::PathBuf> {
            let mirror = far_kicad_mirror_root(&hub.cfg.home, path);
            let root = m.projects.values().filter(|p| !p.removed).map(|p| p.root.as_str())
                .chain(m.threads.values().map(|t| t.worktree.as_str()))
                .chain(mirror.as_deref())
                .filter(|r| is_under(path, r))
                .max_by_key(|r| r.len())?;
            Some(std::path::PathBuf::from(root))
        };

        let probes = [
            "/work/p1/boards/a/a.kicad_sch",
            "/work/p1/.backplane/worktrees/w1/boards/a/a.kicad_sch",
            "/work/p1/.backplane/worktrees/w2/boards/a/a.kicad_sch", // deleted thread worktree
            "/work/p2/boards/b/b.kicad_sch",                         // removed project
            "/work/p1/../etc/passwd",                                // traversal
            "/work/p1/a\0b.kicad_sch",                               // NUL byte
            "/outside/a.kicad_sch",
        ];
        for path in probes {
            let exp = { let m = hub.model().await; ref_boundary(&m, path) };
            let got = super::ipc::sheet_boundary(&hub, path).await;
            assert_eq!(got, exp, "sheet_boundary parity for {path}");
            let exp_known = exp.is_some();
            assert_eq!(known_root(&hub, path, "").await, exp_known, "known_root parity for {path}");
        }

        // Mutate worktree via WorktreeSet and verify cache invalidation
        hub.commit(&json!({"$":"WorktreeSet","id":"t1","branch":"b1","worktree":"/work/p1/.backplane/worktrees/w1-moved","at":7})).await.unwrap();
        let moved = "/work/p1/.backplane/worktrees/w1-moved/boards/a/a.kicad_sch";
        let old_w1 = "/work/p1/.backplane/worktrees/w1/boards/a/a.kicad_sch";
        assert_eq!(
            super::ipc::sheet_boundary(&hub, moved).await,
            Some(std::path::PathBuf::from("/work/p1/.backplane/worktrees/w1-moved"))
        );
        // old w1 still falls back to /work/p1 project root
        assert_eq!(
            super::ipc::sheet_boundary(&hub, old_w1).await,
            Some(std::path::PathBuf::from("/work/p1"))
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn bench_sheet_boundary_prod_scale() {
        use serde_json::json;
        let home = crate::plat::tmp::dir("kicad-roots-bench");
        let hub = crate::hub::Hub::start(
            crate::hub::Cfg {
                home: home.to_path_buf(),
                version: "0.1.0-dev".into(),
                commit: "c".into(),
                listen: "x".into(),
                os: "linux".into(),
                arch: "x64".into(),
            },
            std::sync::Arc::new(crate::presenter::Canned { reply: json!({}) }),
        )
        .await
        .unwrap();
        // Seed 112 projects + 15,670 threads (50 unique worktrees) directly into the model
        {
            let mut m = hub.model.write().await;
            for i in 0..112usize {
                m.projects.insert(
                    format!("p{i}"),
                    crate::model::ProjectMeta {
                        title: format!("Proj {i}"),
                        root: format!("/home/user/work/proj-{i:03}"),
                        removed: false,
                    },
                );
            }
            for i in 0..15_670usize {
                let wt = if i < 200 {
                    format!("/home/user/work/proj-000/.backplane/worktrees/wt-{:02}", i % 50)
                } else {
                    String::new()
                };
                if !wt.is_empty() {
                    *m.active_worktrees.entry(wt.clone()).or_insert(0) += 1;
                }
                m.threads.insert(
                    format!("t-{i:05}"),
                    crate::model::ThreadMeta {
                        project: format!("p{}", i % 112),
                        title: format!("T {i}"),
                        worktree: wt,
                        ..Default::default()
                    },
                );
            }
        }
        let target = "/home/user/work/proj-000/.backplane/worktrees/wt-25/boards/main/sub/power.kicad_sch";
        // Warm cache
        let got0 = super::ipc::sheet_boundary(&hub, target).await;
        assert_eq!(got0, Some(std::path::PathBuf::from("/home/user/work/proj-000/.backplane/worktrees/wt-25")));

        let iters = 100;
        let t0 = std::time::Instant::now();
        for _ in 0..iters {
            let m = hub.model().await;
            let root = m.projects.values().filter(|p| !p.removed).map(|p| p.root.as_str())
                .chain(m.threads.values().map(|t| t.worktree.as_str()))
                .filter(|r| is_under(target, r))
                .max_by_key(|r| r.len())
                .map(std::path::PathBuf::from);
            assert_eq!(root, got0);
        }
        let before_us = t0.elapsed().as_secs_f64() * 1e6 / iters as f64;

        let t1 = std::time::Instant::now();
        for _ in 0..iters {
            let root = super::ipc::sheet_boundary(&hub, target).await;
            assert_eq!(root, got0);
        }
        let after_us = t1.elapsed().as_secs_f64() * 1e6 / iters as f64;
        eprintln!(
            "BENCH kicad::ipc::sheet_boundary (15,670 threads, 112 projects): before={before_us:.1} us, after={after_us:.1} us ({:.1}x faster)",
            before_us / after_us.max(0.01)
        );
    }

    #[tokio::test]
    async fn kicad_roots_cache_ignores_non_worktree_threads_and_reflects_mutations_and_deleted_worktrees() {
        let d = crate::plat::tmp::dir("kicad-roots-rev-cache");
        let hub = crate::hub::Hub::start(
            crate::hub::Cfg { home: d.to_path_buf(), version: "0.1.0-dev".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() },
            std::sync::Arc::new(crate::presenter::Canned { reply: serde_json::json!({}) }),
        ).await.unwrap();

        // Create initial project + worktree thread.
        hub.commit_many(&[
            serde_json::json!({"$": "ProjectCreated", "id": "p1", "title": "P1", "root": "/home/user/proj1", "at": 1}),
            serde_json::json!({"$": "ThreadCreated", "id": "t-wt", "project": "p1", "title": "WT", "worktree": "/home/user/wt1", "at": 2}),
        ]).await.unwrap();

        // Warm full cache.
        let r0 = kicad_roots(&hub).await;
        assert!(r0.iter().any(|r| r == "/home/user/proj1"));
        assert!(r0.iter().any(|r| r == "/home/user/wt1"));
        let rev_after_warm = KICAD_ROOTS_CACHE.read().unwrap().get(&hub.cfg.home).unwrap().rev;

        // (a) Creating non-worktree threads must NOT invalidate KICAD_ROOTS_CACHE.
        for i in 0..20 {
            hub.commit_many(&[
                serde_json::json!({"$": "ThreadCreated", "id": format!("t-plain-{i}"), "project": "p1", "title": "Chat", "worktree": "", "at": 10 + i}),
            ]).await.unwrap();
            let r = kicad_roots(&hub).await;
            assert!(std::sync::Arc::ptr_eq(&r0, &r), "non-worktree thread must not invalidate KICAD_ROOTS_CACHE");
        }
        assert_eq!(
            KICAD_ROOTS_CACHE.read().unwrap().get(&hub.cfg.home).unwrap().rev,
            rev_after_warm,
            "KICAD_ROOTS_CACHE rev unchanged after 20 non-worktree threads"
        );

        // (b) Project/worktree add/change/remove reflects immediately AND active fast-path avoids full rebuild.
        hub.commit_many(&[
            serde_json::json!({"$": "ProjectCreated", "id": "p2", "title": "P2", "root": "/home/user/proj2", "at": 100}),
        ]).await.unwrap();
        assert!(known_root(&hub, "/home/user/proj2/boards", "/home/user/proj2/boards/a.kicad_pcb").await);
        assert_eq!(
            KICAD_ROOTS_CACHE.read().unwrap().get(&hub.cfg.home).unwrap().rev,
            rev_after_warm,
            "active fast path in known_root must not scan all threads or rebuild KICAD_ROOTS_CACHE on share_roots_rev bump"
        );

        // Change worktree via WorktreeSet.
        hub.commit_many(&[
            serde_json::json!({"$": "WorktreeSet", "id": "t-wt", "branch": "b2", "worktree": "/home/user/wt2", "at": 101}),
        ]).await.unwrap();
        assert!(known_root(&hub, "/home/user/wt2", "").await);
        assert!(!known_root(&hub, "/home/user/wt1", "").await);

        // Remove project p2.
        hub.commit_many(&[
            serde_json::json!({"$": "ProjectRemoved", "id": "p2", "at": 102}),
        ]).await.unwrap();
        assert!(!known_root(&hub, "/home/user/proj2", "").await);

        // (c) Deleted thread's worktree is STILL accepted via full fallback even after a share_roots_rev bump.
        hub.commit_many(&[
            serde_json::json!({"$": "ThreadDeleted", "id": "t-wt", "at": 103}),
        ]).await.unwrap();
        assert!(known_root(&hub, "/home/user/wt2/boards", "/home/user/wt2/boards/a.kicad_pcb").await);
    }

    #[tokio::test]
    async fn kicad_roots_and_hint_bench_15900_threads() {
        let d = crate::plat::tmp::dir("kicad-roots-bench-15900");
        let hub = crate::hub::Hub::start(
            crate::hub::Cfg { home: d.to_path_buf(), version: "0.1.0-dev".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() },
            std::sync::Arc::new(crate::presenter::Canned { reply: serde_json::json!({}) }),
        ).await.unwrap();
        {
            let mut m = hub.model.write().await;
            for i in 0..115usize {
                m.projects.insert(
                    format!("p{i}"),
                    crate::model::ProjectMeta {
                        title: format!("Proj {i}"),
                        root: format!("/home/user/work/proj-{i:03}"),
                        removed: false,
                    },
                );
            }
            for i in 0..15_900usize {
                let wt = if i < 200 {
                    format!("/home/user/work/proj-000/.backplane/worktrees/wt-{:02}", i % 50)
                } else {
                    String::new()
                };
                if !wt.is_empty() {
                    *m.active_worktrees.entry(wt.clone()).or_insert(0) += 1;
                }
                m.threads.insert(
                    format!("t-{i:05}"),
                    crate::model::ThreadMeta {
                        project: format!("p{}", i % 115),
                        title: format!("T {i}"),
                        worktree: wt,
                        ..Default::default()
                    },
                );
            }
        }
        let target = "/home/user/work/proj-000/.backplane/worktrees/wt-25/boards/amp.kicad_pcb";
        let target_trim = clean_path_for_under(target).unwrap();
        let _ = kicad_roots(&hub).await;

        let iters = 50usize;
        // BEFORE: full m.threads.values() scan (triggered on every non-worktree thread creation previously)
        let t0 = std::time::Instant::now();
        for _ in 0..iters {
            let m = hub.model().await;
            let mut seen: crate::state::FastSet<&str> =
                crate::state::FastSet::with_capacity_and_hasher(m.projects.len() + m.active_worktrees.len(), Default::default());
            let mut out: Vec<String> = Vec::with_capacity(m.projects.len() + m.active_worktrees.len());
            for p in m.projects.values() {
                if !p.removed && !p.root.is_empty() && seen.insert(p.root.as_str()) {
                    out.push(p.root.clone());
                }
            }
            for t in m.threads.values() {
                if !t.worktree.is_empty() && seen.insert(t.worktree.as_str()) {
                    out.push(t.worktree.clone());
                }
            }
            assert!(out.iter().any(|r| is_under_clean(target_trim, r)));
        }
        let before_us = t0.elapsed().as_secs_f64() * 1e6 / iters as f64;

        // AFTER (steady-state after non-worktree thread creations): cache hit
        let t1 = std::time::Instant::now();
        for _ in 0..iters {
            let hint = kicad_roots_hint(&hub).await;
            assert!(hint.matches_clean(target_trim));
        }
        let after_hit_us = t1.elapsed().as_secs_f64() * 1e6 / iters as f64;

        // AFTER (on genuine share_roots_rev bump): active fast path
        let t2 = std::time::Instant::now();
        for i in 0..iters {
            {
                let mut m = hub.model.write().await;
                m.share_roots_rev = m.share_roots_rev.wrapping_add(1 + i as u64);
            }
            let hint = kicad_roots_hint(&hub).await;
            assert!(!hint.is_full());
            assert!(hint.matches_clean(target_trim));
        }
        let after_miss_us = t2.elapsed().as_secs_f64() * 1e6 / iters as f64;
        eprintln!(
            "BENCH kicad_roots_hint (15,900 threads, 115 projects): before={before_us:.1} us, after_hit={after_hit_us:.2} us ({:.0}x faster), after_rev_bump={after_miss_us:.1} us ({:.1}x faster)",
            before_us / after_hit_us.max(0.01),
            before_us / after_miss_us.max(0.01)
        );
    }
}
