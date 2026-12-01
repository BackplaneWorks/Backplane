//! M6 KiCad side: a project's design files, the plot actor behind `kicad.watch` / `kicad.info`, and (next) KiCad IPC.
//! `files::start` registers it (the one line main.rs calls); no signal is sent to any process here.
pub use bp_kicad_core::{
    bj, board, cad, checks, drawings, fl, glb, hostlibs, kexport, kipc, kserve,
    ksim_log, ksim_wave, locks, mem, mesh, nng, plot, png, proto, release,
    review, schematic, schlint, sexpr, stepglb, strokefont, strokefont_data,
};
pub mod ae_theme;
pub mod gerber;
pub mod ksim;
pub mod progress;
pub mod render;
pub mod solid;
pub mod bom;
pub mod canonical;
pub mod embed;
pub mod remote;
pub mod remote_embed;
pub mod ipc;
pub mod kedit;
pub mod knew;
pub mod ksim_parts;
pub mod ksim_tool;
pub mod kroute;
pub mod boards;
pub mod pcb3d;
pub mod plotgen;
pub mod plotread;
/// What the shared plot readers (plotgen, plotread; also built into bin/bp-plot, which has no altium/) ask of the Altium readers
pub mod altium_hook {
    use crate::files::altium::{pcb, prj, sch};
    pub fn is_cfb(b: &[u8]) -> bool { crate::files::altium::is_cfb(b) }
    /// a board (kind 0) or sheet's items and its board thickness (um; 0 for a sheet); `path` "" unknown
    pub fn items(kind: u32, b: &[u8], path: &str) -> Option<(Vec<super::board::Item>, u32)> {
        let its = if kind == 0 { pcb::items(b) } else if path.is_empty() { sch::items(b) } else { sch::items_in(b, sch::Ctx::of_path(path)) }?;
        Some((its, if kind == 0 { pcb::thickness_um(b) } else { 0 }))
    }
    pub fn sheets(b: &[u8]) -> Vec<(String, String)> { sch::sheets(b) }
    pub fn sheet_file(p: &str) -> String { crate::files::altium::sheet_file(p) }
    pub fn roots_for(file: &str) -> Vec<String> { prj::find_for(file).map(|p| prj::roots(&p)).unwrap_or_default() }
    pub fn sheet_boxes(b: &[u8]) -> Vec<(f32, f32, f32, f32)> { sch::sheet_boxes(b) }
    pub fn refdes(b: &[u8]) -> Vec<String> { sch::parts(b).into_iter().map(|p| p.refdes).collect() }
}
pub mod vrender;
pub mod solidread;
pub mod project;
pub mod tscircuit;
mod tscircuit_inputs;
pub mod watch;
pub mod xprobe;
pub mod reload;
pub mod comment;
pub mod findings;
pub mod checkrun;
pub mod savegate;
pub mod edchecks;
pub mod geomguard;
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

use crate::hub::Hub;
use std::sync::Arc;

pub fn start(hub: &Arc<Hub>) {
    let plots = watch::Plots::new(&hub.cfg.home);
    hub.register_rpc(Arc::new(watch::KicadRpc(plots)));
    pins::start(hub);
    ipc::start(hub);
    embed::start(hub);
    hub.register_rpc(Arc::new(remote::RemoteKicadRpc));
    remote_embed::start(hub);
    xprobe::start(hub);
    reload::start(hub);
    comment::start(hub);
    progress::start(hub);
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
pub async fn known_root(hub: &Arc<Hub>, root: &str, path: &str) -> bool {
    let mut roots: Vec<String> = { let m = hub.model().await; m.projects.values().filter(|p| !p.removed).map(|p| p.root.clone()).chain(m.threads.values().filter(|t| !t.worktree.is_empty()).map(|t| t.worktree.clone())).collect() };
    if let Some(mirror) = far_kicad_mirror_root(&hub.cfg.home, root) {
        roots.push(mirror);
    }
    // a board the agent wrote this session, including one outside the project (a sibling rigid-flex copy): the root is still a
    // project the hub knows, and the path is one that write recorded, never an arbitrary file
    if !path.is_empty() && (follow::is_written_board(path) || follow::is_written_sibling(path)) && allowed(&roots, root, "") { return true }
    // (a design file in no project the person opened by a link is drawn from the thread on show: present/filelink.rs `allow`)
    allowed(&roots, root, path) || (allowed(&roots, root, "") && crate::present::filelink::allowed(path))
}
pub fn allowed(roots: &[String], root: &str, path: &str) -> bool {
    let is_sep = |b: u8| b == b'/' || b == b'\\';
    let any_abs = |p: &str| {
        let b = p.as_bytes();
        p.starts_with(['/', '\\']) || (b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && is_sep(b[2]))
    };
    let under = |p: &str, r: &str| {
        let r = r.trim_end_matches(['/', '\\']);
        let p_trim = p.trim_end_matches(['/', '\\']);
        if r.is_empty() || p_trim.len() < r.len() || p.split(['/', '\\']).any(|x| x == "..") || p.contains('\0') { return false }
        let ci = cfg!(windows) || is_win_path(r);
        let prefix_ok = r.bytes().enumerate().all(|(i, a)| {
            let b = p_trim.as_bytes()[i];
            a == b || (is_sep(a) && is_sep(b)) || (ci && a.eq_ignore_ascii_case(&b))
        });
        prefix_ok && (p_trim.len() == r.len() || is_sep(p_trim.as_bytes()[r.len()]))
    };
    let known = |p: &str| roots.iter().any(|r| under(p, r));
    if !known(root) || root.is_empty() { return false }
    if path.is_empty() { return true }
    // every absolute path a version names (git dir, files) must be known; the commit is an opaque word
    let parts: Vec<&str> = path.split(|c| c == '\t' || c == '\n').collect();
    if parts.len() == 1 { return known(path) }
    parts.iter().filter(|p| any_abs(p)).all(|p| known(p)) && parts.iter().any(|p| any_abs(p))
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
        assert_eq!(
            far_kicad_mirror_root(home, "/home/user/.backplane/far-kicad/link1/p1/boards/amp").as_deref(),
            Some("/home/user/.backplane/far-kicad/link1/p1")
        );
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
        let mirror = far_kicad_mirror_root(home, "/home/user/.backplane/far-kicad/link1/p1/boards/amp").unwrap();
        let roots = vec![mirror];
        assert!(allowed(&roots, "/home/user/.backplane/far-kicad/link1/p1/boards/amp", "/home/user/.backplane/far-kicad/link1/p1/boards/amp/a.kicad_pcb"));
        assert!(!allowed(&roots, "/home/user/.backplane/far-kicad/link1/p1", "/home/user/.backplane/far-kicad/link2/p2/b.kicad_pcb"));
    }
}
