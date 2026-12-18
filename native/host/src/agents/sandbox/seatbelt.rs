//! macOS: the Seatbelt profile `sandbox-exec -p` applies to the agent and everything it starts. The profile is text in Apple's SBPL;
//! the last rule that matches wins, so it reads top to bottom from the general to the particular: everything allowed, then no writes,
//! then the writes the spec opens, then logins and keys closed again whatever opened them.
use super::Spec;
use std::path::Path;

pub const SANDBOX_EXEC: &str = "/usr/bin/sandbox-exec";

/// A path as an SBPL string, or None for one SBPL cannot carry (a control character: no such folder is an agent's workspace).
pub fn quote(p: &Path) -> Option<String> {
    let t = p.to_str()?;
    if t.chars().any(|c| c.is_control()) { return None }
    Some(format!("\"{}\"", t.replace('\\', "\\\\").replace('"', "\\\"")))
}
/// `(subpath "…")` for a folder, `(literal "…")` for a file, by what is on disk (a path that is gone is a folder: a subpath of nothing).
fn filter(p: &Path) -> Option<String> { let q = quote(p)?; Some(if p.is_file() { format!("(literal {q})") } else { format!("(subpath {q})") }) }
fn rule(verb: &str, op: &str, paths: &[&Path]) -> String {
    let f: Vec<String> = paths.iter().filter_map(|p| filter(p)).collect();
    if f.is_empty() { String::new() } else { format!("({verb} {op}\n  {})\n", f.join("\n  ")) }
}

/// Devices every program writes to (its terminal, /dev/null) without those being files of the person's.
const DEVICES: &str = "(allow file-write*\n  (literal \"/dev/null\") (literal \"/dev/zero\") (literal \"/dev/random\") (literal \"/dev/urandom\") (literal \"/dev/tty\") (literal \"/dev/dtracehelper\")\n  (regex #\"^/dev/ttys[0-9]+$\") (regex #\"^/dev/fd/[0-9]+$\") (regex #\"^/dev/ptmx$\"))\n";

/// Strict: where people keep files beside their own home. Names can be walked (a project on a second disk is reached through them), contents not.
const OTHER_PLACES: &str = "(deny file-read*\n  (subpath \"/Users\") (subpath \"/Volumes\"))\n(allow file-read-metadata (subpath \"/Users\") (subpath \"/Volumes\"))\n";

pub fn profile(sp: &Spec) -> String {
    let mut out = String::from("(version 1)\n(allow default)\n(deny file-write*)\n");
    out.push_str(DEVICES);
    let rw: Vec<&Path> = sp.rw.iter().chain(sp.tmp.iter()).map(|p| p.as_path()).collect();
    out.push_str(&rule("allow", "file-write*", &rw));
    let deny: Vec<&Path> = sp.deny.iter().map(|p| p.as_path()).collect();
    if sp.strict {
        // the home is not there, but for what the agent is given; the folders on the way to those can be walked (their names, not their contents)
        out.push_str(&rule("deny", "file-read*", &[sp.home.as_path()]));
        if let Some(h) = quote(&sp.home) { out.push_str(&format!("(allow file-read-metadata (subpath {h}))\n")) }
        // nor any other home or disk: another project is hidden wherever it is kept (another user's folder, a second disk), not only under this home
        out.push_str(OTHER_PLACES);
        let ro: Vec<&Path> = sp.ro.iter().chain(sp.rw.iter()).chain(sp.tmp.iter()).map(|p| p.as_path()).collect();
        out.push_str(&rule("allow", "file-read*", &ro));
        out.push_str(&rule("deny", "file-read*", &deny));
    }
    out.push_str(&rule("deny", "file-write*", &deny));
    let hide: Vec<&Path> = sp.hide.iter().map(|p| p.as_path()).collect();
    out.push_str(&rule("deny", "file-read*", &hide)); out.push_str(&rule("deny", "file-write*", &hide));
    if !sp.net {
        out.push_str("(deny network*)\n(allow network* (local unix-socket))\n(allow network-outbound (remote unix-socket))\n");
        if let Some(p) = sp.hub_port { out.push_str(&format!("(allow network-outbound (remote ip \"localhost:{p}\"))\n")) }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    fn spec(strict: bool, net: bool) -> Spec { Spec { strict, net, rw: vec!["/Users/user/proj".into(), "/Users/user/.claude".into()], tmp: vec!["/private/tmp".into()], ro: vec!["/Users/user/.cargo".into()], deny: vec!["/Users/user/.ssh".into()], hide: vec![], home: "/Users/user".into(), cwd: "/Users/user/proj".into(), hub_port: Some(4000), bridge: None } }
    fn at(p: &str, needle: &str) -> usize { p.find(needle).unwrap_or_else(|| panic!("{needle:?} in:\n{p}")) }
    #[test] fn workspace_denies_every_write_but_the_ones_it_opens_and_closes_logins_last() {
        let p = profile(&spec(false, true));
        assert!(p.starts_with("(version 1)\n(allow default)\n(deny file-write*)\n"));
        assert!(at(&p, "(deny file-write*)") < at(&p, "(allow file-write*\n  (subpath \"/Users/user/proj\")"));
        assert!(at(&p, "(subpath \"/private/tmp\")") < at(&p, "(deny file-write*\n  (subpath \"/Users/user/.ssh\"))"), "the last rule wins: logins are closed after everything is opened");
        assert!(!p.contains("network") && !p.contains("file-read"), "Workspace reads everything and keeps the network:\n{p}");
    }
    #[test] fn strict_hides_the_home_but_for_what_it_is_given_and_net_off_leaves_the_hub() {
        let p = profile(&spec(true, false));
        let hide = at(&p, "(deny file-read*\n  (subpath \"/Users/user\"))");
        assert!(hide < at(&p, "(allow file-read*\n  (subpath \"/Users/user/.cargo\")") && at(&p, "(allow file-read*") < at(&p, "(deny file-read*\n  (subpath \"/Users/user/.ssh\"))"));
        assert!(hide < at(&p, "(subpath \"/Users\") (subpath \"/Volumes\"))") && at(&p, "(subpath \"/Volumes\"))\n(allow file-read-metadata") < at(&p, "(allow file-read*\n"), "other homes and disks are closed before what the agent is given is opened");
        assert!(!profile(&spec(false, true)).contains("/Volumes"), "Workspace reads everything");
        assert!(at(&p, "(deny network*)") < at(&p, "(allow network-outbound (remote ip \"localhost:4000\"))"));
        assert!(!profile(&Spec { hub_port: None, ..spec(true, false) }).contains("remote ip"));
    }
    #[test] fn paths_cannot_break_out_of_their_string() {
        assert_eq!(quote(Path::new("/w/a \"b\" \\c")).unwrap(), "\"/w/a \\\"b\\\" \\\\c\"");
        assert_eq!(quote(Path::new("/w/a\nb")), None);
        let evil = Spec { rw: vec!["/w/x\")) (allow file-write* (subpath \"/".into(), "/w/new\nline".into()], ..spec(false, true) };
        let p = profile(&evil);
        assert!(p.contains("(subpath \"/w/x\\\")) (allow file-write* (subpath \\\"/\")"), "{p}");
        assert!(!p.contains("new"), "a path SBPL cannot carry is left out, never written raw");
        assert_eq!(p.matches("(allow file-write*").count(), 3, "the devices, the spec's folders, and the one inside a quoted string:\n{p}");
    }
}
