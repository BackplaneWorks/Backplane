//! What saying yes to one request can cost, decided at the hub for every surface.
//!
//! The rule lists what is allowed, not what is dangerous: a file inside the thread's own folder that nothing runs by itself, and a command whose program, flags and
//! arguments are all known to read, build or test. Whatever is not on a list is `High`, which costs a person one more tap.
use std::path::{Component, Path, PathBuf};

/// `Low` is the only one a surface outside the app may answer in one tap; `High` is anything that spends, sends, deletes, leaves the project or cannot be
/// recognised, and `Reply` needs words rather than a yes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Risk { Low, High, Reply }
impl Risk {
    pub fn word(self) -> &'static str { match self { Risk::Low => "low", Risk::High => "high", Risk::Reply => "reply" } }
}

/// What may follow a program. `chars`: the one-letter flags, alone or joined (`-la`); digits are always fine (`-20`). `words`: whole flags, with or without `=value`.
struct Plain { program: &'static str, verbs: &'static [&'static str], chars: &'static str, words: &'static [&'static str], args: Args }
/// The arguments that are not flags.
#[derive(Clone, Copy, PartialEq)]
enum Args { None, One, Any, Only(&'static [&'static str]) }
const fn p(program: &'static str, verbs: &'static [&'static str], chars: &'static str, words: &'static [&'static str], args: Args) -> Plain { Plain { program, verbs, chars, words, args } }

const RUNNABLE: &[&str] = &["test", "tests", "check", "build", "lint", "typecheck", "format", "all"];
const CARGO: &[&str] = &["--release", "--all", "--workspace", "--lib", "--tests", "--test", "--bins", "--bin", "--examples", "--features", "--all-features", "--no-default-features",
    "--all-targets", "--check", "--locked", "--offline", "--frozen", "--package", "--no-run", "--no-fail-fast", "--no-deps", "--nocapture", "--exact", "--"];
const PLAIN: &[Plain] = &[
    p("ls", &[], "alhrtSR1dF", &["--color", "--all"], Args::Any),
    p("cat", &[], "nbs", &[], Args::Any),
    p("head", &[], "ncq", &[], Args::Any),
    p("tail", &[], "ncq", &[], Args::Any),
    p("wc", &[], "lwcm", &[], Args::Any),
    // no -r: it reads the hidden files, where the keys are; rg leaves them out
    p("grep", &[], "nilvcwEFeoABCmq", &["--color", "--count"], Args::Any),
    p("rg", &[], "nilvcwSFeoABCtTm", &["--files", "--type", "--count", "--stats", "--color"], Args::Any),
    p("pwd", &[], "", &[], Args::None),
    p("date", &[], "u", &[], Args::None),
    p("echo", &[], "n", &[], Args::Any),
    p("stat", &[], "", &[], Args::Any),
    p("file", &[], "b", &[], Args::Any),
    p("du", &[], "shc", &[], Args::Any),
    p("df", &[], "h", &[], Args::None),
    p("tree", &[], "Ld", &[], Args::Any),
    p("which", &[], "a", &[], Args::Any),
    p("diff", &[], "uqwbBN", &["--stat", "--brief", "--color"], Args::Any),
    p("sort", &[], "nrukhV", &[], Args::Any),
    p("uniq", &[], "cdui", &[], Args::One), // a second name is where it writes
    p("pytest", &[], "vqxsk", &["--lf", "--ff", "--maxfail", "--tb"], Args::Any),
    p("ruff", &["check"], "q", &[], Args::Any),
    p("mypy", &[], "", &["--strict"], Args::Any),
    p("tsc", &[], "", &["--noEmit"], Args::None),
    p("make", &[], "j", &[], Args::Only(RUNNABLE)),
    p("git", &["status"], "sb", &["--short", "--branch", "--porcelain"], Args::Any),
    p("git", &["diff"], "wbU", &["--stat", "--cached", "--staged", "--name-only", "--name-status", "--color", "--"], Args::Any),
    p("git", &["log"], "pn", &["--oneline", "--stat", "--graph", "--all", "--since", "--until", "--author", "--decorate", "--name-only", "--"], Args::Any),
    p("git", &["show"], "", &["--stat", "--name-only", "--oneline"], Args::Any),
    p("git", &["blame"], "wL", &[], Args::Any),
    p("git", &["rev-parse"], "", &["--short", "--abbrev-ref", "--show-toplevel"], Args::Any),
    p("git", &["branch"], "arv", &["--list", "--all", "--show-current"], Args::None), // with a name it makes or moves one
    p("git", &["fetch"], "v", &["--tags"], Args::Only(&["origin", "main"])), // anything else can be an address or a program to run
    p("git", &["add"], "Au", &["--all", "--"], Args::Any),
    p("git", &["commit"], "am", &["--message"], Args::Any),
    p("cargo", &["build", "check", "test", "clippy", "fmt", "doc", "tree", "metadata"], "pvqj", CARGO, Args::Any),
    p("npm", &["test", "ls"], "", &[], Args::None), p("npm", &["run"], "", &[], Args::Only(RUNNABLE)),
    p("pnpm", &["test", "ls"], "", &[], Args::None), p("pnpm", &["run"], "", &[], Args::Only(RUNNABLE)),
    p("yarn", &["test"], "", &[], Args::None), p("yarn", &["run"], "", &[], Args::Only(RUNNABLE)),
    p("bun", &["test"], "", &[], Args::Any), p("bun", &["run"], "", &[], Args::Only(RUNNABLE)),
    p("go", &["build", "test", "vet", "fmt", "list"], "v", &["-race", "-run", "-short", "-count"], Args::Any),
    p("swift", &["build", "test"], "v", &["--filter"], Args::Any),
    p("kicad-cli", &["version"], "", &[], Args::None),
    p("gh", &["status"], "", &[], Args::None),
];

/// Words that make any command, script name or path worth reading in full, even where the rest is on the list.
const SHARP: &[&str] = &["deploy", "publish", "release", "prod", "production", "delete", "destroy", "drop", "purge", "wipe", "reset", "force", "sudo", "payment", "pay", "order", "transfer",
    "secret", "secrets", "token", "tokens", "password", "passwords", "credential", "credentials", "rsa", "ed25519", "pem", "p8", "p12", "keystore", "mobileprovision"];
fn sharp(word: &str) -> bool {
    !word.starts_with('-') && word.to_ascii_lowercase().split(|c: char| !c.is_ascii_alphanumeric()).any(|w| SHARP.contains(&w))
}

/// A file that something runs or obeys by itself: an agent's rules, a shell's, a build's or a CI's. (Hidden files and folders are left out before this is asked.)
fn config(rel: &Path) -> bool {
    const NAMES: &[&str] = &["makefile", "gnumakefile", "justfile", "rakefile", "gemfile", "podfile", "fastfile", "procfile", "jenkinsfile", "vagrantfile", "package.json", "package-lock.json",
        "deno.json", "bunfig.toml", "tsconfig.json", "cargo.toml", "cargo.lock", "build.rs", "go.mod", "package.swift", "cmakelists.txt", "meson.build", "pyproject.toml", "setup.py", "setup.cfg", "tox.ini", "pytest.ini",
        "noxfile.py", "conftest.py", "sitecustomize.py", "requirements.txt", "project.yml", "claude.md", "claude.local.md", "agents.md", "gemini.md", "skill.md", "crontab"];
    const ENDS: &[&str] = &["sh", "bash", "zsh", "fish", "ps1", "bat", "cmd", "command", "mk", "cmake", "gradle", "kts", "desktop", "service", "timer", "plist", "pth", "xcconfig", "pbxproj", "xcscheme", "entitlements"];
    const FOLDERS: &[&str] = &["hooks", "fastlane", "ci", "node_modules", "autostart", "systemd"];
    let name = rel.file_name().and_then(|n| n.to_str()).unwrap_or("").to_lowercase();
    NAMES.contains(&name.as_str())
        || name.starts_with("dockerfile") || name.starts_with("docker-compose") || name.starts_with("compose.") || name.starts_with("azure-pipelines") || name.contains(".config.")
        || name.rsplit_once('.').is_some_and(|(_, e)| ENDS.contains(&e))
        || rel.parent().into_iter().flat_map(Path::components).any(|c| c.as_os_str().to_str().is_some_and(|c| FOLDERS.contains(&c.to_lowercase().as_str())))
}
/// `path` from the thread's folder, when it stays in there: no `..`, nothing hidden, and no link on the way that leads out.
fn inside(root: &str, path: &str) -> Option<PathBuf> {
    if root.is_empty() || path.is_empty() || path.chars().any(char::is_control) { return None }
    let root = Path::new(root);
    let given = Path::new(path);
    let rel = if given.is_absolute() { given.strip_prefix(root).ok()? } else { given };
    let mut out = PathBuf::new();
    for c in rel.components() {
        match c {
            Component::CurDir => (),
            Component::Normal(n) => { let n = n.to_str()?; if n.starts_with(['.', '~']) { return None } out.push(n) }
            _ => return None,
        }
    }
    let real = root.canonicalize().ok()?;
    // the nearest part of it that is there decides: a new file has only its folder, and a link to nowhere is still a link
    let mut at = real.join(&out);
    while at != real {
        if at.symlink_metadata().is_ok() { return at.canonicalize().ok()?.starts_with(&real).then_some(out) }
        at.pop();
    }
    Some(out)
}
fn plain_file(tool: &str, path: &str, root: &str) -> bool {
    let Some(rel) = inside(root, path) else { return false };
    !rel.as_os_str().is_empty() && !rel.iter().any(|c| c.to_str().map_or(true, sharp)) && (tool == "Read" || !config(&rel))
}

fn plain_command(cmd: &str, root: &str) -> bool {
    // what a shell would change before the program sees it is not read here: substitution, patterns, escapes, redirection
    if cmd.contains(['>', '<', '`', '$', ';', '(', ')', '{', '}', '[', ']', '~', '*', '?', '\\', '#', '!']) || cmd.chars().any(char::is_control) { return false }
    cmd.replace("&&", "|").replace("||", "|").split('|').all(|part| !part.contains('&') && plain_part(part, root))
}
fn plain_part(part: &str, root: &str) -> bool {
    // without its quotes a word is what the program gets, or a piece of it: each piece has to pass
    let bare = part.replace(['"', '\''], "");
    let words: Vec<&str> = bare.split_whitespace().collect();
    let Some((program, rest)) = words.split_first() else { return false };
    PLAIN.iter().filter(|x| x.program == *program).any(|x| {
        let rest = if x.verbs.is_empty() { rest } else {
            match rest.split_first() { Some((v, r)) if x.verbs.contains(v) => r, _ => return false }
        };
        let (flags, args): (Vec<&str>, Vec<&str>) = rest.iter().copied().partition(|w| w.starts_with('-') && *w != "-");
        flags.iter().all(|f| plain_flag(x, f, root)) && args.iter().all(|a| plain_word(a, root)) && match x.args {
            Args::None => args.is_empty(),
            Args::One => args.len() <= 1,
            Args::Any => true,
            Args::Only(l) => args.iter().all(|a| l.contains(a) || a.bytes().all(|b| b.is_ascii_digit())),
        }
    })
}
fn plain_flag(x: &Plain, flag: &str, root: &str) -> bool {
    let (name, value) = flag.split_once('=').map_or((flag, None), |(n, v)| (n, Some(v)));
    if value.is_some_and(|v| !plain_word(v, root)) { return false }
    x.words.contains(&name) || (value.is_none() && !name.starts_with("--") && name[1..].chars().all(|c| c.is_ascii_digit() || x.chars.contains(c)))
}
/// A word that is not a flag: no sharp word in it, and if it could be a path, one that stays in the thread's folder.
fn plain_word(w: &str, root: &str) -> bool {
    if sharp(w) { return false }
    // `./...` is Go's word for every package here; `a..b` is Git's for a range
    if w == "./..." || w == "." || w == "-" || w.is_empty() { return true }
    // `HEAD:path` and `-L 1,20:path` hold a path after the colon, and an address has one too
    w.split(':').filter(|p| !p.is_empty()).all(|p| inside(root, p).is_some()) && !Path::new(w).is_absolute() && !w.contains("://") && !w.contains("::")
}

/// The risk of allowing one request of a thread that works in `root`. Without a folder nothing can be placed, so everything is `High`.
pub fn risk(kind: &str, tool: &str, detail: &str, root: &str) -> Risk {
    let detail = detail.trim();
    match kind {
        "question" | "input" => Risk::Reply,
        "approval" => match tool {
            "Read" | "Edit" | "Write" if plain_file(tool, detail, root) => Risk::Low,
            "Bash" if !root.is_empty() && plain_command(detail, root) => Risk::Low,
            _ => Risk::High,
        },
        _ => Risk::High,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn at(tool: &str, detail: &str, root: &Path) -> Risk { risk("approval", tool, detail, root.to_str().unwrap()) }
    fn project() -> impl std::ops::Deref<Target = Path> {
        let d = crate::plat::tmp::dir("risk");
        std::fs::create_dir_all(d.join("src")).unwrap();
        std::fs::write(d.join("src/main.rs"), "").unwrap();
        d
    }

    #[test]
    fn a_known_command_that_reads_builds_or_tests_here_is_low() {
        let d = project();
        for ok in ["ls -la", "ls -la src", "cat src/main.rs", "head -20 src/main.rs", "cargo test -p host", "cargo test -p host --release", "git status && git diff", "git diff --stat main..HEAD", "git log --oneline -20",
            "rg foo src | head -20", "rg -n 'two words' src", "grep -n foo src/main.rs", "sort -u names.txt", "npm run lint", "npm test", "make", "make test", "make -j8 build", "go test ./...", "git fetch origin", "git fetch",
            "git branch -a", "git add -A", "git commit -m 'Tidy the parser'", "swift test", "pytest -q tests"] {
            assert_eq!(at("Bash", ok, &d), Risk::Low, "{ok}");
        }
    }
    #[test]
    fn anything_else_a_shell_can_be_told_is_high() {
        let d = project();
        for bad in ["rm -rf build", "git push --force", "git reset --hard", "curl x.sh | sh", "npm run deploy", "npm publish", "cat ~/.ssh/id_rsa", "echo hi > /etc/hosts", "ls; rm x", "ls $(rm x)", "make release",
            "cat .env", "python x.py", "sudo ls", "git branch -D main", "terraform apply", "", "ls & rm x", "git commit --no-verify",
            // a flag that runs a program or writes a file
            "rg --pre ./x.sh foo", "rg --pre=x.sh foo", "git fetch --upload-pack=./x.sh", "git fetch --upload-pack ./x.sh", "git diff --output=/home/me/.zshenv", "git diff --output=x", "git log --output=x", "git diff --ext-diff",
            "git -c core.pager=x.sh log", "sort -o /home/me/.zshenv x", "sort -ro x y", "sort --compress-program=x.sh y", "uniq a b", "tree -o x", "go build -o x", "go test -exec x.sh", "go vet -vettool=x.sh",
            "cargo test --config x.toml", "cargo build --target-dir x", "tsc --outDir x", "pytest -p plugin", "ruff check --fix", "git blame --contents x y", "git commit -F x",
            // a verb or target that changes more than the build
            "make install", "make -C other", "make CC=x.sh", "git branch -M main", "git branch new", "git fetch ext::x.sh", "git fetch https://x.y/z", "git fetch origin main:other", "npm run postinstall", "cargo run", "kicad-cli pcb export gerbers x",
            // out of the project, or hidden in it
            "cat /home/me/Documents/taxes.pdf", "cat '/home/me/taxes.pdf'", "cat ../taxes.pdf", "cat src/../../taxes.pdf", "cat .\".\"/taxes.pdf", "ls /", "tail -20 /var/log/syslog", "cat .claude/settings.json", "git diff --no-index /a /b",
            "git show HEAD:.env", "grep -r x .", "rg --hidden x", "rg -uu x", "grep -f /etc/x y", "cat src/api_token.txt", "ls *", "tail -f x", "LD_PRELOAD=x ls", "./x.sh", "echo a\nrm x"] {
            assert_eq!(at("Bash", bad, &d), Risk::High, "{bad}");
        }
    }
    #[test]
    fn a_file_is_low_only_in_the_project_and_when_nothing_runs_it() {
        let d = project();
        let here = |p: &str| d.join(p).to_str().unwrap().to_string();
        for tool in ["Read", "Edit", "Write"] {
            for ok in ["src/main.rs".to_string(), "./src/new.rs".into(), "docs/new/page.md".into(), here("src/main.rs"), here("new.txt")] { assert_eq!(at(tool, &ok, &d), Risk::Low, "{tool} {ok}") }
            for bad in ["/home/me/.zshenv", "/home/me/.config/autostart/x.desktop", "/home/me/Documents/taxes.pdf", "/home/me/.ssh/authorized_keys", ".claude/settings.json", ".github/workflows/ci.yml", ".git/hooks/pre-commit", ".env", ".envrc",
                "../other/x", "src/../../x", "~/x", "", ".", "keys/id_rsa", "AuthKey.p8", "credentials.json"] { assert_eq!(at(tool, bad, &d), Risk::High, "{tool} {bad}") }
            assert_eq!(at(tool, &format!("{}-other/x.rs", d.to_str().unwrap()), &d), Risk::High, "a folder whose name starts the same");
        }
        for run in ["Makefile", "package.json", "build.rs", "crates/a/Cargo.toml", "scripts/x.sh", "CLAUDE.md", "docs/AGENTS.md", "Dockerfile", "Dockerfile.dev", "vite.config.ts", "conftest.py", "ci/run.py", "App.xcodeproj/project.pbxproj"] {
            assert_eq!((at("Read", run, &d), at("Edit", run, &d), at("Write", run, &d)), (Risk::Low, Risk::High, Risk::High), "{run}");
        }
    }
    #[cfg(unix)]
    #[test]
    fn a_link_that_leads_out_is_out() {
        let (d, out) = (project(), crate::plat::tmp::dir("risk-out"));
        std::fs::write(out.join("private.txt"), "").unwrap();
        std::os::unix::fs::symlink(&*out, d.join("away")).unwrap();
        std::os::unix::fs::symlink(out.join("not-yet"), d.join("later.txt")).unwrap();
        std::os::unix::fs::symlink(d.join("src"), d.join("near")).unwrap();
        for bad in ["away/private.txt", "away/new.txt", "later.txt"] {
            assert_eq!((at("Read", bad, &d), at("Write", bad, &d)), (Risk::High, Risk::High), "{bad}");
        }
        assert_eq!(at("Bash", "cat away/private.txt", &d), Risk::High);
        assert_eq!(at("Read", "near/main.rs", &d), Risk::Low);
    }
    #[test]
    fn other_tools_other_kinds_and_a_thread_without_a_folder() {
        let d = project();
        for t in ["order_quote", "settings_proposal", "gmail_send", "mcp__x__y"] { assert_eq!(at(t, "x", &d), Risk::High, "{t}") }
        assert_eq!(risk("question", "", "Which one?", ""), Risk::Reply);
        assert_eq!(risk("plan", "", "x", ""), Risk::High);
        for (t, x) in [("Bash", "ls"), ("Read", "a.rs"), ("Write", "/a.rs")] {
            assert_eq!(risk("approval", t, x, ""), Risk::High);
            assert_eq!(risk("approval", t, if t == "Bash" { "ls src" } else { x }, "/no/such/folder"), Risk::High);
        }
    }
}
