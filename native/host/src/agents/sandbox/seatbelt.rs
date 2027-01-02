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

/// Strict starts closed for data everywhere. Allow stat on the way to a grant, then the OS,
/// installed applications and toolchains. The shell needs to open the root directory
/// at startup. A literal grants that directory alone. Keep the data volume out of the system roots.
const STRICT_READS: &str = r#"(deny file-read*)
(allow file-read-metadata)
(allow file-read-data (literal "/"))
(allow file-read*
  (subpath "/bin") (subpath "/sbin") (subpath "/usr") (subpath "/dev")
  (subpath "/System/Library") (subpath "/System/Applications") (subpath "/System/Cryptexes")
  (subpath "/Applications") (subpath "/Library/Developer") (subpath "/Library/Preferences")
  (subpath "/Library/Frameworks") (subpath "/Library/Java") (subpath "/Library/Apple")
  (subpath "/Library/Application Support/ClaudeCode")
  (literal "/Library/Managed Preferences/com.anthropic.claudecode.plist")
  (subpath "/opt/homebrew") (subpath "/opt/local") (subpath "/opt/miniconda3") (subpath "/opt/anaconda3")
  (subpath "/nix/store") (subpath "/nix/var/nix/profiles")
  (literal "/private/var/run/resolv.conf")
  (literal "/etc") (literal "/var") (literal "/tmp") (subpath "/private/etc")
  (literal "/private/var/db/xcode_select_link") (subpath "/private/var/db/timezone"))
"#;

/// Managed preferences use the OS account's short name, which can differ from its home directory.
#[cfg(target_os = "macos")]
fn account_name() -> Option<String> {
    let mut entry = std::mem::MaybeUninit::<libc::passwd>::uninit();
    let mut buf = [0u8; 16384];
    let mut found = std::ptr::null_mut();
    // SAFETY: getpwuid_r fills entry and buf on success. Copy the name while both are live.
    unsafe {
        if libc::getpwuid_r(libc::geteuid(), entry.as_mut_ptr(), buf.as_mut_ptr().cast(), buf.len(), &mut found) != 0
            || found.is_null() || (*found).pw_name.is_null() { return None }
        Some(std::ffi::CStr::from_ptr((*found).pw_name).to_str().ok()?.to_owned())
    }
}

#[cfg(any(target_os = "macos", test))]
fn managed_preferences(name: &str) -> Option<String> {
    if matches!(name, "" | "." | "..") || name.contains('/') { return None }
    let file = format!("/Library/Managed Preferences/{name}/com.anthropic.claudecode.plist");
    Some(format!("(allow file-read* (literal {}))\n", quote(Path::new(&file))?))
}

pub fn profile(sp: &Spec) -> String {
    let mut out = String::from("(version 1)\n(allow default)\n(deny file-write*)\n");
    out.push_str(DEVICES);
    let rw: Vec<&Path> = sp.rw.iter().chain(sp.tmp.iter()).map(|p| p.as_path()).collect();
    out.push_str(&rule("allow", "file-write*", &rw));
    let deny: Vec<&Path> = sp.deny.iter().map(|p| p.as_path()).collect();
    if sp.strict {
        out.push_str(STRICT_READS);
        #[cfg(target_os = "macos")]
        if let Some(grant) = account_name().as_deref().and_then(managed_preferences) { out.push_str(&grant) }
        // Preserve the home restriction even when it sits in a system tree.
        out.push_str(&rule("deny", "file-read*", &[sp.home.as_path()]));
        if let Some(h) = quote(&sp.home) { out.push_str(&format!("(allow file-read-metadata (subpath {h}))\n")) }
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
        let grants = at(&p, "(allow file-read*\n  (subpath \"/Users/user/.cargo\")");
        assert!(at(&p, "(deny file-read*)") < at(&p, "(allow file-read*") && at(&p, "(allow file-read*") < hide);
        assert!(at(&p, "(deny file-read*)") < at(&p, "(allow file-read-data (literal \"/\"))"));
        assert!(!p.contains("(subpath \"/\")"));
        assert!(hide < grants && grants < at(&p, "(deny file-read*\n  (subpath \"/Users/user/.ssh\"))"));
        assert!(!profile(&spec(false, true)).contains("(deny file-read*)"), "Workspace reads everything");
        assert!(at(&p, "(deny network*)") < at(&p, "(allow network-outbound (remote ip \"localhost:4000\"))"));
        assert!(!profile(&Spec { hub_port: None, ..spec(true, false) }).contains("remote ip"));
    }
    #[cfg(unix)]
    #[test] fn strict_includes_system_toolchains_without_opening_their_parents() {
        let sp = spec(true, true);
        let p = profile(&sp);
        for dir in ["/Library/Frameworks", "/Library/Java", "/Library/Developer", "/Library/Application Support/ClaudeCode", "/nix/store", "/nix/var/nix/profiles"] {
            assert!(super::super::policy::check_path(dir, &sp.home).unwrap_err().contains("part of the system"));
            assert!(p.contains(&format!("(subpath \"{dir}\")")), "{dir}");
        }
        for dir in ["/opt/homebrew", "/opt/local", "/opt/miniconda3", "/opt/anaconda3"] {
            assert!(p.contains(&format!("(subpath \"{dir}\")")), "{dir}");
        }
        for dir in ["/Library", "/System", "/private/var", "/opt", "/nix"] {
            assert!(!p.contains(&format!("(subpath \"{dir}\")")), "{dir}");
        }
        let managed = "/Library/Managed Preferences/com.anthropic.claudecode.plist";
        assert!(super::super::policy::check_path(managed, &sp.home).unwrap_err().contains("part of the system"));
        assert!(p.contains(&format!("(literal \"{managed}\")")));
        assert!(!p.contains("(subpath \"/Library/Managed Preferences\")"));
        assert!(p.contains("(literal \"/private/var/run/resolv.conf\")"));
    }
    #[test] fn managed_preferences_grant_only_the_accounts_plist() {
        assert_eq!(managed_preferences("a\"b").unwrap(),
            "(allow file-read* (literal \"/Library/Managed Preferences/a\\\"b/com.anthropic.claudecode.plist\"))\n");
        for bad in ["", ".", "..", "a/b", "a\nb"] { assert!(managed_preferences(bad).is_none()) }
        #[cfg(target_os = "macos")]
        {
            let grant = managed_preferences(&account_name().unwrap()).unwrap();
            let p = profile(&spec(true, true));
            assert!(at(&p, &grant) < at(&p, "(deny file-read*\n  (subpath \"/Users/user\"))"));
            assert!(!profile(&spec(false, true)).contains(&grant));
        }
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
