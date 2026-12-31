#[test]
fn asking_for_help_succeeds_and_a_typo_still_fails() {
    for command in ["", "open", "hub", "hub run", "pair", "--headless", "builds keep"] {
        for flag in ["--help", "-h", "--misspelled"] {
            let out = std::process::Command::new(env!("CARGO_BIN_EXE_backplane"))
                .args(command.split_whitespace()).arg(flag).output().unwrap();
            let help = flag != "--misspelled";
            assert_eq!(out.status.code(), Some(if help { 0 } else { 2 }), "{command} {flag}");
            let (usage, empty) = if help { (out.stdout, out.stderr) } else { (out.stderr, out.stdout) };
            assert!(usage.starts_with(b"usage: backplane") && empty.is_empty(), "{command} {flag}");
        }
    }
}
