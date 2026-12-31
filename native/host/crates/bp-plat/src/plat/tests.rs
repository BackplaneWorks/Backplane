//! The platform layer end to end: what a child process gets on this system.
/// A script handed to the shell reaches it byte for byte (quotes, backslashes, a drive path), and so do its arguments.
#[test] fn a_script_and_its_arguments_reach_the_shell_unchanged() {
    let script = r#"case "$1" in [a-zA-Z]:[\\/]*) printf 'drive|%s|%s' "$1" "$2";; *) printf 'other|%s' "$1";; esac"#;
    let o = crate::proc::std_cmd(crate::proc::Kind::Local, "sh").args(["-c", script, "sh", r"C:\Users\RUNNER~1\x y", r#"[\\/] "q" \"#]).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&o.stdout), r#"drive|C:\Users\RUNNER~1\x y|[\\/] "q" \"#, "{}", String::from_utf8_lossy(&o.stderr));
}

/// A link of a repository to a device or a pipe is no file to read: the one never ends, the other never opens.
#[cfg(unix)] #[test] fn only_a_regular_file_of_a_project_is_read() {
    let d = crate::plat::tmp::dir("readfile"); std::fs::write(d.join("a"), "text").unwrap(); std::fs::write(d.join("empty"), "").unwrap(); std::os::unix::fs::symlink("a", d.join("link")).unwrap();
    std::os::unix::fs::symlink("/dev/zero", d.join("zero")).unwrap(); assert!(std::process::Command::new("mkfifo").arg(d.join("pipe")).status().unwrap().success());
    std::fs::File::create(d.join("long")).unwrap().set_len(crate::plat::READ_FILE_MAX + 1).unwrap(); // sparse
    let (tx, rx) = std::sync::mpsc::channel(); let at = d.to_path_buf();
    std::thread::spawn(move || { let r: Vec<_> = ["a", "empty", "link", "zero", "pipe", "long", "none", ""].iter().map(|n| crate::plat::read_text(at.join(n)).ok()).collect(); let _ = tx.send(r); });
    let t = |s: &str| Some(s.to_string());
    assert_eq!(rx.recv_timeout(std::time::Duration::from_secs(20)).expect("a read never ended"), [t("text"), t(""), t("text"), None, None, None, None, None]);
    let (tx, rx) = std::sync::mpsc::channel(); let at = d.to_path_buf();
    std::thread::spawn(move || { let r: Vec<_> = ["a", "empty", "zero", "pipe", "long"].iter().map(|n| crate::plat::read_head(at.join(n), 2).ok()).collect(); let _ = tx.send(r); });
    assert_eq!(rx.recv_timeout(std::time::Duration::from_secs(20)).expect("a read never ended"), [Some(b"te".to_vec()), Some(vec![]), None, None, Some(vec![0, 0])]);
}
