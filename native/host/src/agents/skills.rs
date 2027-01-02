//! Skills the person has installed, found where each provider keeps them, for the composer's `$` popup, the chips under a sent message and the turn's text.
//! Claude: ~/.claude/skills, <project>/.claude/skills (the folder and its parents), the plugins `installed_plugins.json` lists (named `plugin:skill`; a plugin
//! `settings.json` turns off is left out; a directory marketplace of a missing install is read in place). Codex: ~/.codex/skills (or $CODEX_HOME/skills),
//! ~/.agents/skills, <project>/.agents/skills. Backplane's own: KiStack's skills, <hub home>/skills and the bundled ones (<hub home>/bundled/skills, bundled.rs).
//! A skill the thread's provider loads itself is "native": Claude gets `/name`, Codex its own `$name`. Any other is "read": the turn's text names the SKILL.md to read first.
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

// ---- skills ----
#[derive(Clone, Debug, Default, PartialEq)]
pub struct USkill { pub name: String, pub description: String, pub path: String, pub model: bool, pub user: bool, pub provider: String, pub model_pattern: String }

fn unquote(s: &str) -> String { if s.starts_with('"') && s.ends_with('"') && s.len() >= 2 { s[1..s.len() - 1].to_string() } else { s.to_string() } }
fn field(line: &str, key: &str) -> Option<String> { line.strip_prefix(&format!("{key}:")).map(|r| unquote(r.trim())) }
/// Front.join / Front.cont / Front.fold: a value carried on to indented lines is read whole on its key's line.
fn fold(ls: &[&str]) -> Vec<String> {
    let mut acc: Vec<String> = vec![]; let mut open = true;
    for l in ls {
        let cont = open && (l.starts_with(' ') || l.starts_with('\t')) && !l.trim().is_empty() && l.trim() != "---";
        if cont && !acc.is_empty() {
            let h = acc.pop().unwrap().trim_end().to_string(); let s = l.trim();
            let one = h.ends_with(": >") || h.ends_with(": |"); let two = [": >-", ": |-", ": >+", ": |+"].iter().any(|e| h.ends_with(e));
            acc.push(if one { format!("{}{s}", &h[..h.len() - 1]) } else if two { format!("{}{s}", &h[..h.len() - 2]) } else { format!("{h} {s}") });
        } else { acc.push(l.to_string()) }
        if l.trim() == "---" { open = false }
    }
    acc
}
/// USkill.parse: the leading --- block's name, description, disable-model-invocation, user-invocable.
pub fn parse_skill(text: &str, dflt: &str, path: &str) -> USkill {
    let ls: Vec<&str> = text.split('\n').collect();
    let (mut n, mut d, mut m, mut u) = (dflt.to_string(), String::new(), String::new(), String::new());
    let (mut provider, mut model_pattern) = (String::new(), String::new());
    if ls.first().map_or(false, |l| l.trim() == "---") {
        for l in fold(&ls[1..]) { if l.trim() == "---" { break }
            if let Some(v) = field(&l, "provider") { provider = v }
            if let Some(v) = field(&l, "model") { model_pattern = v }
            if let Some(v) = field(&l, "name") { n = v } if let Some(v) = field(&l, "description") { d = v }
            if let Some(v) = field(&l, "disable-model-invocation") { m = v } if let Some(v) = field(&l, "user-invocable") { u = v } }
    }
    let flag = |v: &str, dv: bool| match v.to_lowercase().as_str() { "true" => true, "false" => false, _ => dv };
    USkill { name: n, description: d, path: path.into(), model: !flag(&m, false), user: flag(&u, true), provider, model_pattern }
}
fn namec(c: char) -> bool { c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == ':' }
/// Mention.name: "$pcb-review," -> "pcb-review"; "" for a word that is no mention.
pub fn mention_name(w: &str) -> String { match w.strip_prefix('$') { Some(r) => r.chars().take_while(|c| namec(*c)).collect(), None => String::new() } }
/// Mention.expand for Claude: `$name` of a skill the user may invoke becomes `/name`, any other `$word` stays.
pub fn expand_claude(text: &str, ss: &[USkill]) -> String {
    if !text.contains('$') { return text.to_string() }
    text.split('\n').map(|l| l.split(' ').map(|w| { let n = mention_name(w); if !n.is_empty() && ss.iter().any(|s| s.user && s.name == n) { format!("/{}", &w[1..]) } else { w.to_string() } }).collect::<Vec<_>>().join(" ")).collect::<Vec<_>>().join("\n")
}

/// The `<skill_invocations>` lines for the skills `text` names (once each, in order).
fn invocations(text: &str, ss: &[USkill]) -> Vec<String> {
    if !text.contains('$') { return vec![] }
    let mut seen: Vec<String> = vec![]; let mut notes: Vec<String> = vec![];
    for w in text.split('\n').flat_map(|l| l.split(' ')) {
        let n = mention_name(w); if n.is_empty() || seen.contains(&n) { continue }
        if let Some(s) = ss.iter().find(|s| s.user && s.name == n) { seen.push(n.clone()); notes.push(format!("The user invoked the ${} skill: read \"{}\" completely before anything else and follow its instructions for this request.", s.name, s.path)) }
    }
    notes
}

/// Blocks Backplane wraps around the person's words (the recall view, memory notes, the uberbot's project index, a quoted reply, the provider instructions, an earlier invocation note):
/// a `$word` in them is no invocation by the person this turn.
const WRAPS: [&str; 11] = ["machines", "tasks", "recent_private_triage_assessments", "coordinator_context", "owner_preferences", "chat", "memory", "projects", "in_reply_to", "backplane_instructions", "skill_invocations"];
/// A Backplane notice (mailroom, handover, review note...) runs from its `[Backplane]` line to the end of the text, or to the line a handover ends with.
const NOTICE: &str = "[Backplane]";
const NOTICE_END: &str = "[End of the handed-over context. The user's message follows.]";
/// The length of the injected block `rest` (a line's start) begins with, if it begins with one.
fn injected_len(rest: &str) -> Option<usize> {
    if rest.starts_with(NOTICE) { return Some(rest.find(NOTICE_END).map_or(rest.len(), |i| i + NOTICE_END.len())) }
    let tag = WRAPS.iter().find(|t| rest.strip_prefix('<').and_then(|r| r.strip_prefix(**t)).map_or(false, |r| r.starts_with('>') || r.starts_with(' ')))?;
    if *tag == "in_reply_to" { if let Some(n) = quote_len(rest) { return Some(n) } } // exact by its chars=N, even when the quote holds a close tag
    let close = format!("</{tag}>");
    rest.find(&close).map(|i| i + close.len())
}
/// The text as (the person's own words?, piece), in order; the pieces join back to the text. A recall view leads the text, so all before its `<chat>` (the view's doc) is injected too.
pub(super) fn pieces(text: &str) -> Vec<(bool, &str)> {
    let (mut out, mut i, mut own): (Vec<(bool, &str)>, usize, usize) = (vec![], 0, 0);
    while i < text.len() {
        if i == 0 || text.as_bytes()[i - 1] == b'\n' {
            if let Some(n) = injected_len(&text[i..]) {
                let chat = text[i..].starts_with("<chat>");
                if own < i { out.push((!chat, &text[own..i])) }
                if chat { for p in out.iter_mut() { p.0 = false } }
                out.push((false, &text[i..i + n])); i += n; own = i; continue
            }
        }
        i = text[i..].find('\n').map_or(text.len(), |j| i + j + 1);
    }
    if own < text.len() { out.push((true, &text[own..])) }
    out
}
/// A reply block `<in_reply_to msg=ID chars=N>\nQUOTE\n</in_reply_to>` (bots/reply.rs), measured by its N: the bytes it takes, when it is whole.
fn quote_len(rest: &str) -> Option<usize> {
    let head = rest.find(">\n")?; let n: usize = rest[..head].rsplit_once(" chars=")?.1.parse().ok()?;
    let q = head + 2; let end = rest[q..].char_indices().nth(n).map_or(rest.len(), |(i, _)| q + i);
    rest[end..].starts_with("\n</in_reply_to>").then(|| end + "\n</in_reply_to>".len())
}
/// The person's own words in `text`, without the blocks Backplane wraps around them.
pub fn own_words(text: &str) -> String { pieces(text).into_iter().filter(|p| p.0).map(|p| p.1).collect() }

#[cfg(test)] mod injected_tests {
    use super::*;
    fn f(n: &str, kind: Kind) -> Found { Found { name: n.into(), bare: n.into(), description: String::new(), path: format!("/s/{n}/SKILL.md"), group: "g".into(), kind, provider: String::new(), model_pattern: String::new(), model: true, user: true, scope: "User", kistack: false, enabled: true, projects: vec![], bots: None, custom: false } }
    fn rto(q: &str, body: &str) -> String { format!("<in_reply_to msg=m1 chars={}>\n{q}\n</in_reply_to>\n\n{body}", q.chars().count()) } // the shape bots/reply.rs `wrap` makes
    fn ss() -> Vec<Found> { vec![f("kaggle-review", Kind::Codex), f("pcb", Kind::Hub), f("unslop", Kind::ClaudeUser)] }
    const VIEW: &str = "# Your memory: one conversation that never ends\n\nEach turn starts fresh, inside <chat> tags.\n\n<chat>\n0+4|user: run $kaggle-review on the router\n5+1|you: done with $pcb and $unslop\n</chat>";
    #[test] fn a_skill_in_the_recall_view_is_no_invocation() {
        for prov in ["claude", "codex", "opencode"] { for said in ["ok i did it", "ya please do"] {
            let t = format!("{VIEW}\n\n{said}"); assert_eq!(prepare(&t, &ss(), prov, false), t, "{prov}: the text is left as it was, with no <skill_invocations>");
        } }
    }
    #[test] fn audit_dynamic_recall_context_cannot_invoke_skills() {
        for view in ["", VIEW] {
            let blocks = format!("{view}\n\n<machines>\n- $pcb on the peer\n</machines>\n\n<tasks>\n- run $kaggle-review and $unslop\n</tasks>");
            let text = format!("{blocks}\n\ncontinue");
            assert_eq!(own_words(&text).trim(), "continue");
            for provider in ["claude", "codex", "opencode"] {
                assert_eq!(prepare(&text, &ss(), provider, false), text);
                let request = format!("{blocks}\n\nuse $pcb");
                let prepared = prepare(&request, &ss(), provider, false);
                if provider == "claude" { assert!(prepared.ends_with("use /pcb")); }
                else { assert!(prepared.contains("The user invoked the $pcb skill")); }
                assert!(!prepared.contains("The user invoked the $kaggle-review skill"));
                assert!(prepared.contains(&blocks));
            }
        }
    }
    #[test] fn only_the_said_words_name_skills_whatever_is_around_them() {
        let said = |t: &str, lead| vec![Said { text: t.into(), lead }]; let around = |t: &str| format!("<live_state>\nt1 needs you: $unslop had no text\n</live_state>\n\n{t}\n\n<references>\nabout $unslop\n</references>");
        for prov in ["claude", "codex", "opencode"] {
            let t = around("use $pcb here"); let p = |said: &[Said]| prepare_said(&t, said, &ss(), &[], prov, false);
            assert_eq!(p(&[]), t, "{prov}: nobody said it"); assert_eq!(p(&said("another $pcb", false)), t, "{prov}: not in this text"); assert_eq!(p(&said("use $pcb here", true)), t, "{prov}: a prompt that only quotes it");
            let got = p(&said("use $pcb here", false)); assert!(got.contains("$unslop had no text") && !got.contains("the $unslop skill") && got.ends_with("about $unslop\n</references>"), "{got}");
            if prov == "claude" { assert!(got.contains("use /pcb here")) } else { assert!(got.contains("The user invoked the $pcb skill")) }
            let t = around("$pcb the board, then $unslop"); let got = prepare_said(&t, &said("$pcb the board, then $unslop", true), &ss(), &[], prov, false);
            assert!(got.contains("then $unslop") && !got.contains("the $unslop skill") && (got.contains("/pcb the board") || got.contains("the $pcb skill")), "{got}");
        }
        assert_eq!(prepare_said("see $pcb-two", &said("$pcb", false), &ss(), &[], "claude", false), "see $pcb-two", "part of another word");
    }
    /// Codex reads `$name` itself wherever it stands: in what is data the name is kept apart from its `$`, and code is left alone.
    #[test] fn codex_finds_no_skill_name_in_what_is_data() {
        let all: Vec<String> = ["unslop", "pcb", "imagegen"].map(String::from).into(); let t = "<live_state>\n\"$unslop\", ($pcb) [$x](/s/pcb/SKILL.md) $imagegen. echo $HOME/$args $pcb-two\n</live_state>\n\nuse $pcb";
        let got = prepare_said(t, &[Said { text: "use $pcb".into(), lead: false }], &ss(), &all, "codex", false);
        assert!(got.contains("\"$\u{2060}unslop\", ($\u{2060}pcb) [$\u{2060}x](/s/pcb/SKILL.md) $\u{2060}imagegen. echo $HOME/$args $pcb-two\n") && got.ends_with("\n\nuse $pcb"), "{got}");
        assert_eq!(got.replace(APART, "").split_once("</skill_invocations>\n\n").unwrap().1, t, "it reads the same"); assert_eq!(prepare_said(t, &[], &ss(), &all, "claude", false), t);
    }
    #[test] fn a_skill_in_a_quote_memory_instructions_or_notice_is_no_invocation() {
        let quote = rto("try $kaggle-review\n</in_reply_to>\nand $pcb", "ya please do");
        let mem = "<memory>\n- the person likes $kaggle-review for big features\n</memory>\n\nya please do";
        let ins = "<backplane_instructions>\nUse $pcb when asked.\n</backplane_instructions>\n\nya please do";
        let old = "<skill_invocations>\nThe user invoked the $pcb skill: read it\n</skill_invocations>\n\nya please do";
        let note = "[Backplane] Incoming messages, sent to you while this turn ran:\n\nbot: use $kaggle-review now";
        let hand = "[Backplane] Recent conversation:\n\nuser: $pcb\n\n[End of the handed-over context. The user's message follows.]\n\nya please do";
        let all = format!("{VIEW}\n\n{mem}\n\n{quote}");
        for t in [quote.as_str(), mem, ins, old, note, hand, all.as_str()] { for prov in ["claude", "codex"] { assert_eq!(prepare(t, &ss(), prov, false), t, "{prov}") } }
    }
}

#[cfg(test)]
mod parsing_tests {
    use super::*;
    #[test] fn dollar_mentions_become_slash_commands_for_known_user_skills_only() {
        let ss = vec![USkill { name: "pcb-review".into(), description: "".into(), path: "".into(), model: true, user: true, ..Default::default() }, USkill { name: "secret".into(), description: "".into(), path: "".into(), model: true, user: false, ..Default::default() }];
        assert_eq!(expand_claude("run $pcb-review, then $secret and $other\nnext $pcb-review", &ss), "run /pcb-review, then $secret and $other\nnext /pcb-review");
        assert_eq!(expand_claude("cost is 5", &ss), "cost is 5"); assert_eq!(mention_name("$a:b-c_d."), "a:b-c_d"); assert_eq!(mention_name("a$b"), "");
    }
}


#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind { ClaudeUser, ClaudeProject, ClaudePlugin, Codex, Agents, Gemini, Cursor, Universal, Pi, Omp, Grok, Hub, HubLocal }

#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub name: String,
    pub bare: String,
    pub description: String,
    pub path: String,
    pub group: String,
    pub kind: Kind,
    pub provider: String,
    pub model_pattern: String,
    pub model: bool,
    pub user: bool,
    pub scope: &'static str,
    pub kistack: bool,
    pub enabled: bool,
    pub projects: Vec<String>,
    pub bots: Option<Vec<String>>,
    pub custom: bool,
}

/// Where to look: the person's home, the hub's home, KiStack, and Codex's own home when set.
#[derive(Clone, Debug, Default)]
pub struct Env { pub home: String, pub hub_home: PathBuf, pub kistack: Option<PathBuf>, pub codex_home: Option<String> }

static ENV: OnceLock<Env> = OnceLock::new();
/// Set once at start (HostInfo::probe) for the popup, which has no host in reach.
pub fn set_env(e: Env) { let _ = ENV.set(e); }
pub fn env_from(home: &str, hub_home: &Path, kistack: Option<&Path>) -> Env { Env { home: home.into(), hub_home: hub_home.into(), kistack: kistack.map(Path::to_path_buf), codex_home: std::env::var("CODEX_HOME").ok().filter(|s| !s.is_empty()) } }

/// A linked worktree has a .git file. Its parent checkout is outside its scope.
pub fn directories(cwd: &Path) -> Vec<PathBuf> {
    if cwd.as_os_str().is_empty() || !cwd.is_absolute() { return vec![] }
    let cwd = crate::plat::fs::canonicalize(cwd).unwrap_or_else(|_| cwd.to_path_buf());
    let mut dirs = vec![cwd.clone()];
    if let Some(root) = cwd.ancestors().find(|p| p.join(".git").exists()) {
        dirs = cwd.ancestors().take_while(|p| *p != root).map(Path::to_path_buf).collect();
        dirs.push(root.to_path_buf());
        dirs.reverse();
    }
    dirs
}

struct Root { dir: PathBuf, kind: Kind, group: String, plugin: String, scope: &'static str, kistack: bool }

fn read_json(p: &Path) -> Value { std::fs::read_to_string(p).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null) }

/// Every folder skills may sit in, for a thread working in `cwd`.
fn roots(env: &Env, cwd: &str) -> Vec<Root> {
    let home = PathBuf::from(&env.home); let mut v: Vec<Root> = vec![];
    let mut add = |dir: PathBuf, kind: Kind, group: &str, plugin: &str, scope, kistack| if !v.iter().any(|r| r.dir == dir) { v.push(Root { dir, kind, group: group.into(), plugin: plugin.into(), scope, kistack }) };
    // `directories` answers with real paths: the home is compared as its real path too, or a home reached through a link (macOS /var, a short
    // Windows name, a linked /home) would be read as a project folder and its skills would beat Backplane's pinned copies.
    let real_home = crate::plat::fs::canonicalize(&home).unwrap_or_else(|_| home.clone());
    for dir in directories(Path::new(cwd)).into_iter().rev().filter(|d| *d != home && *d != real_home) {
        for (rel, kind, group) in locations(true) { add(dir.join(rel), kind, group, "", "Project", false); }
    }
    // Backplane's pinned KiStack copy takes precedence over user-level copies (such as stale ~/.agents/skills/kicad-*),
    // while project-local overrides above still win.
    if let Some(k) = &env.kistack { add(k.join("skills"), Kind::Hub, "Backplane", "", "Bundled", true); }
    add(env.hub_home.join("kistack/skills"), Kind::Hub, "Backplane", "", "Bundled", true);
    for (rel, kind, group) in locations(false) { add(home.join(rel), kind, group, "", "User", false); }
    let enabled = read_json(&home.join(".claude/settings.json"));
    let installed = read_json(&home.join(".claude/plugins/installed_plugins.json"));
    for (key, list) in installed["plugins"].as_object().into_iter().flatten() {
        if enabled["enabledPlugins"][key.as_str()] == json!(false) { continue }
        let (plugin, market) = key.split_once('@').unwrap_or((key, ""));
        let group = format!("Claude · plugin {plugin}");
        let mut any = false;
        for i in list.as_array().into_iter().flatten() {
            let p = PathBuf::from(i["installPath"].as_str().unwrap_or("")); if !p.is_dir() { continue }
            any = true; add(p.join("skills"), Kind::ClaudePlugin, &group, plugin, "User", false);
        }
        if !any { // the install is gone: a directory marketplace is read where it is
            if let Some(m) = enabled["extraKnownMarketplaces"][market]["source"]["path"].as_str() { add(PathBuf::from(m).join("skills"), Kind::ClaudePlugin, &group, plugin, "User", false); add(PathBuf::from(m), Kind::ClaudePlugin, &group, plugin, "User", false); }
        }
    }
    let codex = env.codex_home.as_ref().map(PathBuf::from).unwrap_or_else(|| home.join(".codex"));
    add(codex.join("skills"), Kind::Codex, "Codex · yours", "", "User", false);
    add(env.hub_home.join("skills"), Kind::HubLocal, "Backplane", "", "Bundled", false); add(env.hub_home.join("bundled/skills"), Kind::Hub, "Backplane", "", "Bundled", false); // bundled.rs dir()
    v
}

fn locations(project: bool) -> [(&'static str, Kind, &'static str); 11] {
    let (claude, group, agents, pi, omp) = if project {
        (Kind::ClaudeProject, "Claude · project", "Agents · project", ".pi/skills", ".omp/skills")
    } else { (Kind::ClaudeUser, "Claude · yours", "Agents · yours", ".pi/agent/skills", ".omp/agent/skills") };
    [
        (".backplane/skills", Kind::Universal, "Backplane"),
        (".agents/skills", Kind::Agents, agents),
        (".claude/skills", claude, group),
        (".claude/commands", claude, group),
        (".codex/skills", Kind::Codex, if project { "Codex · project" } else { "Codex · yours" }),
        (".cursor/skills", Kind::Cursor, "Cursor"),
        (".gemini/skills", Kind::Gemini, "Gemini"),
        (".gemini/config/skills", Kind::Gemini, "Gemini"),
        (pi, Kind::Pi, "Pi"), (omp, Kind::Omp, "Oh My Pi"), (".grok/skills", Kind::Grok, "Grok"),
    ]
}

fn skill_path(root: &Path, entry: &str) -> PathBuf {
    let path = root.join(entry);
    if root.ends_with(".claude/commands") && entry.ends_with(".md") { path }
    else { path.join("SKILL.md") }
}

fn child_dirs(dir: &Path) -> Vec<String> { let mut ns: Vec<String> = std::fs::read_dir(dir).map(|r| r.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| !n.starts_with('.')).collect()).unwrap_or_default(); ns.sort(); ns }

/// Every skill a thread in `cwd` may be given, the first of a name in a group order winning nothing: a name two places hold is listed in both (the group tells them apart).
fn read_skill(path: &Path) -> Option<String> {
    use std::io::Read;
    if !path.metadata().ok()?.is_file() { return None }
    let mut bytes = Vec::new();
    std::fs::File::open(path).ok()?.take(16 * 1024).read_to_end(&mut bytes).ok()?;
    if bytes.is_empty() { return None }
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

fn matches_scope(spec: &str, value: &str) -> bool {
    spec.is_empty() || spec.trim_matches(['[', ']']).split(',').any(|s| {
        let s = s.trim().trim_matches(['"', '\'']);
        s == "*" || s == value || s.strip_suffix('*').is_some_and(|prefix| value.starts_with(prefix))
    })
}

pub fn provider_scope(f: &Found) -> &str {
    let implied = match f.kind {
        Kind::Codex => "codex", Kind::Gemini => "antigravity", Kind::Cursor => "cursor",
        Kind::Pi => "pi", Kind::Omp => "omp", Kind::Grok => "grok",
        Kind::ClaudeUser | Kind::ClaudeProject | Kind::ClaudePlugin => "claude",
        _ => "",
    };
    if f.provider.is_empty() { implied } else { &f.provider }
}

/// Whether the person lets this project's (and bot's) threads know of the skill at all, whatever their agent and model.
pub fn for_project(f: &Found, project: &str, bot: &str) -> bool {
    (f.projects.is_empty() || (!project.is_empty() && f.projects.iter().any(|p| p == project)))
        && (bot.is_empty() || f.bots.as_ref().map_or(true, |b| b.iter().any(|x| x == bot)))
}

fn applicable(f: &Found, provider: &str, model: &str, project: &str, bot: &str) -> bool {
    if !f.enabled { return false }
    let scope = provider_scope(f);
    let prov_ok = matches_scope(scope, provider)
        || (provider == "antigravity" && (matches_scope(scope, "gemini") || matches_scope(scope, "agy")))
        || (provider == "agy" && (matches_scope(scope, "antigravity") || matches_scope(scope, "gemini")));
    prov_ok && matches_scope(&f.model_pattern, model) && for_project(f, project, bot)
}

pub fn for_thread(ss: &[Found], provider: &str, model: &str, project: &str, bot: &str) -> Vec<Found> {
    let mut candidates: Vec<_> = ss.iter().filter(|f| applicable(f, provider, model, project, bot)).collect();
    // Stable sort keeps the closest directory ahead of its ancestors within the same scope;
    // Project > pinned KiStack > Custom > User > other Bundled so stale user copies never shadow KiStack or custom skills.
    candidates.sort_by_key(|f| (
        if f.scope == "Project" { 0 } else if f.kistack { 1 } else if f.custom { 2 } else if f.scope == "User" { 3 } else { 4 },
        f.provider.is_empty() && matches!(f.kind, Kind::Universal | Kind::Agents | Kind::Hub | Kind::HubLocal),
        f.model_pattern.is_empty(),
    ));
    let mut seen = std::collections::HashSet::new();
    candidates.into_iter().filter(|f| seen.insert(&f.name)).cloned().collect()
}



/// CAD/hardware/ordering bundled skills omitted on pure software frontier threads (reachable via `harness_guide("skills")` or `$name`).
fn is_cad_or_order_skill(name: &str) -> bool {
    matches!(
        name,
        "altium" | "backplane-buy" | "fab-spec" | "freecad" | "kicad-ipc" | "kicad-sim"
            | "manufacturing-review" | "sendcutsend" | "solidcraft-cad" | "mechanical-cad"
            | "layout-placement" | "pcb-product-render"
    ) || name.starts_with("kicad-")
}

/// Where a skill's file is: the folder that holds it (`<folder>/<dir>/SKILL.md`) and the skill's own directory in it; a file kept otherwise is ("", whole path).
fn place(path: &str) -> (&str, &str) {
    let cut = |p: &str| p.rfind(['/', '\\']);
    let Some(dir) = ["/SKILL.md", "\\SKILL.md"].iter().find_map(|e| path.strip_suffix(*e)) else { return ("", path) };
    match cut(dir) { Some(i) if i > 0 => (&dir[..i], &dir[i + 1..]), _ => ("", path) }
}

/// `<available_skills>`: the skills this provider does not load itself, each folder named once. The project's and the person's own come before Backplane's;
/// what does not fit is counted and the way to it named, never left out in silence.
pub fn prompt_index_for_tier(ss: &[Found], provider: &str, isolated: bool, frontier: bool, include_cad: bool) -> String {
    let mut ordered: Vec<&Found> = ss.iter().filter(|f| f.enabled && f.model && !native(f, provider, isolated)).collect();
    if frontier && !include_cad {
        ordered.retain(|f| !f.kistack && !is_cad_or_order_skill(&f.name));
    }
    let rank = |f: &Found| if f.scope == "Project" { 0u8 } else if f.custom { 1 } else if f.scope != "Bundled" { 2 } else { 3 };
    // a folder's skills stand together, where its first one would
    let mut first: HashMap<(u8, &str), usize> = HashMap::new();
    for (i, f) in ordered.iter().enumerate() { first.entry((rank(f), place(&f.path).0)).or_insert(i); }
    ordered.sort_by_key(|f| { let r = rank(f); (r, first[&(r, place(&f.path).0)]) });
    let safe = |s: String| s.replace('<', "\\u003c").replace('>', "\\u003e");
    let cap = if frontier { 6 * 1024 } else { 16 * 1024 };
    let (mut lines, mut folder, mut shown) = (String::new(), "", 0);
    for f in &ordered {
        let (dir, own) = place(&f.path);
        // the file's directory is said only where the skill's name does not
        let at = if own == f.name { "" } else { own };
        let mut entry = if dir == folder { String::new() } else if dir.is_empty() { "By whole path:\n".to_string() } else { safe(format!("In `{dir}`:\n")) };
        if frontier {
            let desc: String = f.description.chars().take(110).collect();
            entry += &format!("- {}: {}", f.name, desc.trim());
            if !at.is_empty() { entry += &format!(" (`{at}`)") }
        } else {
            let description: String = f.description.chars().take(300).collect();
            let mut row = json!({"name":f.name, "description":description});
            if !at.is_empty() { row["path"] = json!(at) }
            entry += &safe(row.to_string());
        }
        if lines.len() + entry.len() > cap { break }
        lines.push_str(&entry); lines.push('\n');
        folder = dir; shown += 1;
    }
    if ordered.is_empty() { return String::new() }
    let left = &ordered[shown..];
    if !left.is_empty() {
        lines += &if frontier { format!("{} more are not listed here: `harness_guide(\"skills\")` names them all.\n", left.len()) } else {
            let mut dirs: Vec<&str> = vec![];
            for f in left { let d = place(&f.path).0; let d = if d.is_empty() { f.path.as_str() } else { d }; if !dirs.contains(&d) { dirs.push(d) } }
            let more = dirs.len().saturating_sub(8); dirs.truncate(8);
            safe(format!("{} more are not listed here; the head of each SKILL.md says what it is for. They are in {}{}.\n", left.len(), dirs.iter().map(|d| format!("`{d}`")).collect::<Vec<_>>().join(", "), if more > 0 { format!(" and {more} other places") } else { String::new() }))
        };
    }
    let how = if frontier { "Read a skill's file before applying it" } else { "Read the matching skill file completely before applying it" };
    format!("<available_skills>\n{how}: `<folder>/<name>/SKILL.md`, or with the directory given after it in place of the name.\n{lines}</available_skills>")
}

pub fn scan_all(env: &Env, cwd: &str) -> Vec<Found> {
    let mut out: Vec<Found> = vec![];
    let reg = crate::skillx::model::Registry::load(&env.hub_home);
    let mut registered_ids = std::collections::HashSet::new();

    for entry in &reg.skills {
        registered_ids.insert(entry.id.clone());
        let p = crate::skillx::model::skill_md(&env.hub_home, &entry.id);
        let Some(t) = read_skill(&p) else { continue };
        let s = parse_skill(&t, &entry.id, &p.to_string_lossy());
        let description = if !entry.description.is_empty() { entry.description.clone() } else { s.description };
        let provider = if !entry.providers.is_empty() { entry.providers.join(",") } else { s.provider };
        let model_pattern = if !entry.model_pattern.is_empty() { entry.model_pattern.clone() } else { s.model_pattern };
        out.push(Found {
            name: entry.id.clone(),
            bare: entry.id.clone(),
            description,
            path: s.path,
            group: "Backplane · custom".into(),
            kind: Kind::HubLocal,
            provider,
            model_pattern,
            model: s.model,
            user: s.user,
            scope: "Custom",
            kistack: false,
            enabled: entry.enabled,
            projects: entry.projects.clone(),
            bots: entry.bots.clone(),
            custom: true,
        });
    }

    for r in roots(env, cwd) {
        for d in child_dirs(&r.dir) {
            if r.kind == Kind::HubLocal && registered_ids.contains(&d) { continue }
            let p = skill_path(&r.dir, &d);
            let Some(t) = read_skill(&p) else { continue };
            let s = parse_skill(&t, d.strip_suffix(".md").unwrap_or(&d), &p.to_string_lossy());
            let name = if r.plugin.is_empty() { s.name.clone() } else { format!("{}:{}", r.plugin, s.name) };
            if out.iter().any(|f| f.path == s.path) { continue }
            let enabled = !(r.kind == Kind::Hub && !r.kistack && reg.disabled_bundled.iter().any(|b| b == &name || b == &d));
            out.push(Found {
                name,
                bare: s.name,
                description: s.description,
                path: s.path,
                group: r.group.clone(),
                kind: r.kind,
                provider: s.provider,
                model_pattern: s.model_pattern,
                model: s.model,
                user: s.user,
                scope: r.scope,
                kistack: r.kistack,
                enabled,
                projects: vec![],
                bots: None,
                custom: false,
            });
        }
    }
    out
}

/// What the folders look like now (modified times of each folder, skill folder and SKILL.md): changes when a skill is added, edited or removed.
fn fingerprint(env: &Env, cwd: &str) -> u64 {
    use std::hash::{Hash, Hasher}; let mut h = std::collections::hash_map::DefaultHasher::new();
    let mt = |p: &Path| crate::plat::fs::change_stamp(p);
    mt(&crate::skillx::model::path(&env.hub_home)).hash(&mut h);
    for f in ["settings.json", "plugins/installed_plugins.json"] { mt(&Path::new(&env.home).join(".claude").join(f)).hash(&mut h) }
    for r in roots(env, cwd) {
        r.dir.hash(&mut h); mt(&r.dir).hash(&mut h);
        for d in child_dirs(&r.dir) { mt(&r.dir.join(&d)).hash(&mut h); mt(&skill_path(&r.dir, &d)).hash(&mut h) }
    }
    h.finish()
}

static CACHE: OnceLock<Mutex<HashMap<String, (u64, Arc<Vec<Found>>)>>> = OnceLock::new();
static POPUP_CACHE: OnceLock<Mutex<HashMap<String, (std::time::Instant, Arc<Vec<Found>>)>>> = OnceLock::new();
static POPUP_REFRESHING: OnceLock<Mutex<std::collections::HashSet<String>>> = OnceLock::new();
const POPUP_TTL: std::time::Duration = std::time::Duration::from_secs(30);
/// The skills for `cwd`, rescanned only when a folder changed, filtered by active Enterprise policy.
pub fn index(env: &Env, cwd: &str) -> Arc<Vec<Found>> {
    let fp = fingerprint(env, cwd); let key = format!("{}|{}|{cwd}", env.home, env.hub_home.display());
    let m = CACHE.get_or_init(Default::default);
    let base = if let Some((f, v)) = m.lock().unwrap().get(&key) {
        if *f == fp { Some(v.clone()) } else { None }
    } else {
        None
    };
    let v = match base {
        Some(v) => v,
        None => {
            let v = Arc::new(scan_all(env, cwd));
            let mut g = m.lock().unwrap();
            if g.len() > 64 { g.clear() }
            g.insert(key, (fp, v.clone()));
            v
        }
    };
    let ent = crate::enterprise::policy::state_for(&env.hub_home);
    if !ent.is_enforced() {
        return v;
    }
    if ent.check_capability(crate::enterprise::policy::Capability::ToolsSkillsRun).is_err() {
        return Arc::new(Vec::new());
    }
    let filtered: Vec<Found> = v
        .iter()
        .filter(|f| {
            let is_bundled = f.kind == Kind::Hub && !f.custom && !f.kistack;
            ent.check_skill_run(&f.bare, is_bundled).is_ok()
        })
        .cloned()
        .collect();
    Arc::new(filtered)
}
static POPUP_CACHE_GEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static POPUP_CALLBACKS: OnceLock<std::sync::Mutex<HashMap<String, Vec<Box<dyn FnOnce() + Send>>>>> = OnceLock::new();

std::thread_local! {
    static NONBLOCKING_SKILLS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}
/// While held on the presenter thread, `popup_index(cwd)` never runs synchronous disk scans on a
/// cold cache miss; it triggers background warming and returns an empty list until warm.
pub struct NonblockingSkillsGuard(bool);
impl NonblockingSkillsGuard {
    pub fn enter() -> Self { Self(NONBLOCKING_SKILLS.with(|c| c.replace(true))) }
}
impl Drop for NonblockingSkillsGuard {
    fn drop(&mut self) { NONBLOCKING_SKILLS.with(|c| c.set(self.0)); }
}
/// Monotonic generation bumped whenever `POPUP_CACHE` discovers non-empty or changed skills.
pub fn popup_cache_gen() -> u64 { POPUP_CACHE_GEN.load(std::sync::atomic::Ordering::Relaxed) }

/// Clear the short-lived popup/render skill cache so newly added/edited skills appear immediately.
pub fn invalidate_popup_cache() {
    if let Some(m) = POPUP_CACHE.get() { m.lock().unwrap().clear(); }
    POPUP_CACHE_GEN.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
}
/// True when `popup_index(cwd)` can be served from `POPUP_CACHE` without synchronous disk I/O
/// (or when no skills environment is configured).
pub fn popup_index_cached(cwd: &str) -> bool {
    if ENV.get().is_none() { return true }
    POPUP_CACHE.get().is_some_and(|m| m.lock().unwrap().contains_key(cwd))
}
/// The popup's index, over the environment set at start, cached in memory with stale-while-revalidate so rapid keystrokes, sends and picture renders never block on filesystem stats once warm.
pub fn popup_index(cwd: &str) -> Arc<Vec<Found>> {
    let Some(e) = ENV.get() else { return Arc::new(vec![]) };
    let now = std::time::Instant::now();
    let m = POPUP_CACHE.get_or_init(Default::default);
    if let Some((at, v)) = m.lock().unwrap().get(cwd).cloned() {
        if now.saturating_duration_since(at) < POPUP_TTL { return v }
        let r = POPUP_REFRESHING.get_or_init(Default::default);
        if r.lock().unwrap().insert(cwd.to_string()) {
            let cwd_owned = cwd.to_string();
            let _ = std::thread::Builder::new().name("skills-refresh".into()).spawn(move || {
                let fresh = index(e, &cwd_owned);
                let changed = {
                    let mut g = m.lock().unwrap();
                    if g.len() > 64 { g.clear() }
                    let prev = g.insert(cwd_owned.clone(), (std::time::Instant::now(), fresh.clone()));
                    prev.map_or(!fresh.is_empty(), |(_, old)| *old != *fresh)
                };
                if changed { POPUP_CACHE_GEN.fetch_add(1, std::sync::atomic::Ordering::Relaxed); }
                r.lock().unwrap().remove(&cwd_owned);
            });
        }
        return v;
    }
    if NONBLOCKING_SKILLS.with(|nb| nb.get()) {
        warm_popup_index(cwd.to_string());
        return Arc::new(vec![]);
    }
    let v = index(e, cwd);
    let changed = {
        let mut g = m.lock().unwrap();
        if g.len() > 64 { g.clear() }
        let prev = g.insert(cwd.to_string(), (now, v.clone()));
        prev.map_or(!v.is_empty(), |(_, old)| *old != *v)
    };
    if changed { POPUP_CACHE_GEN.fetch_add(1, std::sync::atomic::Ordering::Relaxed); }
    v
}
/// Warm the popup skill index for `cwd` on a background thread so the first `$` sigil keystroke in a newly opened thread is instant.
pub fn warm_popup_index(cwd: String) {
    warm_popup_index_then(cwd, || {});
}
/// Like `warm_popup_index`, invoking `on_changed` if the newly warmed skill index is non-empty or changed.
pub fn warm_popup_index_then(cwd: String, on_changed: impl FnOnce() + Send + 'static) {
    let Some(e) = ENV.get() else { return };
    let m = POPUP_CACHE.get_or_init(Default::default);
    if m.lock().unwrap().get(&cwd).is_some_and(|(at, _)| at.elapsed() < POPUP_TTL) { return }
    {
        let cbs = POPUP_CALLBACKS.get_or_init(Default::default);
        let mut g = cbs.lock().unwrap_or_else(|e| e.into_inner());
        let list = g.entry(cwd.clone()).or_default();
        if list.len() < 8 { list.push(Box::new(on_changed)); }
    }
    let r = POPUP_REFRESHING.get_or_init(Default::default);
    if !r.lock().unwrap().insert(cwd.clone()) { return }
    let work = move || {
        let fresh = index(e, &cwd);
        let changed = {
            let mut g = m.lock().unwrap();
            if g.len() > 64 { g.clear() }
            let prev = g.insert(cwd.clone(), (std::time::Instant::now(), fresh.clone()));
            prev.map_or(!fresh.is_empty(), |(_, old)| *old != *fresh)
        };
        if changed {
            POPUP_CACHE_GEN.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        r.lock().unwrap().remove(&cwd);
        let cbs = POPUP_CALLBACKS.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner()).remove(&cwd).unwrap_or_default();
        if changed {
            for cb in cbs { cb(); }
        }
    };
    if let Ok(h) = tokio::runtime::Handle::try_current() {
        h.spawn_blocking(work);
    } else {
        let _ = std::thread::Builder::new().name("skills-warm".into()).spawn(work);
    }
}

/// Whether `provider` loads this skill itself. `isolated`: the turn runs under an account profile or the person mode, whose Claude reads neither the person's skills nor their plugins.
pub fn native(f: &Found, provider: &str, isolated: bool) -> bool {
    match (provider, f.kind) {
        ("claude", Kind::Hub | Kind::ClaudeProject) => true,
        ("claude", Kind::ClaudeUser | Kind::ClaudePlugin) => !isolated,
        ("codex", Kind::Codex) => !isolated && f.scope != "Project",
        ("codex" | "pi" | "omp" | "opencode" | "deepseek", Kind::Agents) => true,
        ("antigravity", Kind::Agents) => f.scope == "Project",
        ("antigravity", Kind::Gemini) => f.scope == "User",
        ("pi", Kind::Pi) | ("omp", Kind::Omp | Kind::ClaudeUser | Kind::ClaudeProject | Kind::ClaudePlugin | Kind::Codex) |
        ("grok", Kind::Grok) | ("opencode", Kind::ClaudeUser | Kind::ClaudeProject) => true,
        ("pi", Kind::Hub) => f.kistack || f.path.replace('\\', "/").contains("/kistack/skills/"),
        _ => false,
    }
}
/// A skill word (`$name`, `kistack:<bare>`, or the bare name of a plugin's skill when only one has it) to its skill.
pub fn lookup<'a>(ss: &'a [Found], name: &str) -> Option<&'a Found> {
    ss.iter().find(|f| f.name == name)
        .or_else(|| name.strip_prefix("kistack:").and_then(|bare| ss.iter().find(|f| f.kistack && f.bare == bare)))
        .or_else(|| { let m: Vec<&Found> = ss.iter().filter(|f| f.bare == name).collect(); if m.len() == 1 { Some(m[0]) } else { None } })
}
fn as_u(f: &Found) -> USkill { USkill { name: f.name.clone(), description: f.description.clone(), path: f.path.clone(), model: f.model, user: f.user, ..Default::default() } }
fn canon(text: &str, ss: &[Found]) -> String { // a bare plugin skill word becomes its full name
    if !text.contains('$') { return text.to_string() }
    text.split('\n').map(|l| l.split(' ').map(|w| { let n = mention_name(w); match lookup(ss, &n) { Some(f) if !n.is_empty() && f.name != n => format!("${}{}", f.name, &w[1 + n.len()..]), _ => w.to_string() } }).collect::<Vec<_>>().join(" ")).collect::<Vec<_>>().join("\n")
}

/// The skill folders Claude loads as plugins: Backplane's and KiStack's, none for a mail run, which lists no CAD skills.
pub fn plugins_for(thread: &str, own: Vec<String>) -> Vec<String> { if crate::state::is_mail_run_id(thread) { vec![] } else { own } }

/// Words in a turn's text that may name a skill: what the person typed, or an agent's prompt for a thread it launched (`lead`: only a skill it begins with, any other is quoted).
/// Without the message's attachments, which go to the end of the turn's text. All else in it (memory, live state, mail, another's message, a webhook's body) is data, whatever tags are around it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Said { pub text: String, pub lead: bool }
/// Where `said` stands in `text`, the last time it does as words of its own (what goes around the person's message goes ahead of it).
fn stands(text: &str, said: &str) -> Option<(usize, usize)> {
    let t = said.trim(); if t.is_empty() { return None }
    text.rmatch_indices(t).map(|(i, _)| (i, i + t.len())).find(|&(i, e)| text[..i].chars().next_back().map_or(true, char::is_whitespace) && !text[e..].chars().next().map_or(false, namec))
}
/// `prepare` for a text of which only `said` may name skills. Codex looks for `$name` itself in all it is given, so there a skill's name in the rest is broken up.
/// `all`: every skill the provider may know, also those this thread is not offered.
pub fn prepare_said(text: &str, said: &[Said], ss: &[Found], all: &[String], provider: &str, isolated: bool) -> String {
    if !text.contains('$') { return text.to_string() }
    let data = |t: &str| if provider == "codex" { unnamed(t, all) } else { t.to_string() };
    let mut at: Vec<(usize, usize)> = vec![];
    for s in said.iter().filter(|s| s.text.contains('$')) {
        let Some((i, mut e)) = stands(text, &s.text) else { continue };
        if s.lead { if !text[i..e].starts_with('$') { continue } e = text[i..e].find(char::is_whitespace).map_or(e, |n| i + n) }
        at.push((i, e));
    }
    at.sort(); let (mut notes, mut body, mut from): (Vec<String>, String, usize) = (vec![], String::new(), 0);
    for (i, e) in at {
        let i = i.max(from); if i >= e { continue }
        body += &data(&text[from..i]); from = e;
        for (own, p) in pieces(&text[i..e]) {
            if !own { body += &data(p); continue }
            let (n, b) = prepared(p, ss, provider, isolated); body += &b;
            for l in n { if !notes.contains(&l) { notes.push(l) } }
        }
    }
    body += &data(&text[from..]);
    if notes.is_empty() { body } else { format!("<skill_invocations>\n{}\n</skill_invocations>\n\n{body}", notes.join("\n")) }
}
/// A mark that is no part of a name and takes no room: `$name` with it after the `$` reads the same and names no skill.
const APART: char = '\u{2060}';
/// `text` with the `$` of every skill of `all`, and of a `[$name](path)` link, kept apart from its name.
fn unnamed(text: &str, all: &[String]) -> String {
    let mut out = String::with_capacity(text.len()); let mut rest = text;
    while let Some(i) = rest.find('$') {
        let (head, tail) = (&rest[..i], &rest[i + 1..]); let name = &tail[..tail.find(|c| !namec(c)).unwrap_or(tail.len())];
        out += head; out.push('$');
        if !name.is_empty() && (head.ends_with('[') && tail[name.len()..].starts_with("](") || all.iter().any(|n| n == name.trim_end_matches(':'))) { out.push(APART) }
        out += name; rest = &tail[name.len()..];
    }
    out + rest
}
/// The names Codex may know a skill by: every one found, and those it brings itself (`.system`).
pub fn codex_names(ss: &[Found], env: &Env) -> Vec<String> {
    let own = env.codex_home.as_ref().map(PathBuf::from).unwrap_or_else(|| Path::new(&env.home).join(".codex")).join("skills/.system");
    ss.iter().flat_map(|f| [f.name.clone(), f.bare.clone()]).chain(child_dirs(&own)).collect()
}

/// The text a turn gets: `$name` of a skill the provider loads itself is made real (Claude `/name`; Codex keeps its own `$name`), and any other found skill is named in a leading
/// note that has the agent read its SKILL.md first. Words that name no skill stay as written.
#[cfg(test)] pub fn prepare(text: &str, ss: &[Found], provider: &str, isolated: bool) -> String { prepare_said(text, &[Said { text: text.into(), lead: false }], ss, &[], provider, isolated) }
/// One piece of the words that may name skills: the lines of the note, and the piece as it goes to the agent.
fn prepared(own: &str, ss: &[Found], provider: &str, isolated: bool) -> (Vec<String>, String) {
    let (nat, rd): (Vec<&Found>, Vec<&Found>) = ss.iter().partition(|f| native(f, provider, isolated));
    let told: Vec<USkill> = if provider == "claude" { rd.into_iter().map(as_u).collect() } else { ss.iter().map(as_u).collect() }; // Codex and the rest are told the file as well: it is the same instruction
    let nat: Vec<USkill> = nat.into_iter().map(as_u).collect(); let c = canon(own, ss); let notes = invocations(&c, &told);
    (notes, if provider == "claude" { expand_claude(&c, &nat) } else { c })
}

/// How a mentioned skill stands for the thread's provider: "" loaded by the provider, "read from file" named to the agent, and None for a word that is no skill.
pub fn status(ss: &[Found], word: &str, provider: &str, isolated: bool) -> Option<(Found, &'static str)> {
    let f = lookup(ss, word).filter(|f| f.user)?; Some((f.clone(), if native(f, provider, isolated) { "" } else { "read from file" }))
}

/// The `$name` words of `text` as byte ranges (the `$` to the name's end), in order: a `$` at the start, after white space or after an opening bracket or
/// quote, then the name (`namec`), ended by the end, white space or closing punctuation, so `$HOME/x`, `$a.md` and `a$b` are no words. The clients cut a
/// message and a draft with the same rule (test/fixtures/skill_pills.json holds the cases they all pass).
pub fn mention_tokens(text: &str) -> Vec<(usize, usize)> {
    let b = text.as_bytes(); let mut out = vec![]; let mut i = 0;
    let closes = |at: usize| match text[at..].chars().next() {
        None => true,
        Some('.') => !b.get(at + 1).is_some_and(u8::is_ascii_alphanumeric),
        Some(c) => c.is_whitespace() || matches!(c, ',' | ';' | '!' | '?' | ')' | ']' | '}' | '"' | '\'' | '`'),
    };
    while i < b.len() {
        // i is zero or follows an ASCII dollar sign or name.
        let Some(skip) = text[i..].find('$') else { break };
        i += skip;
        if !text[..i].chars().next_back().map_or(true, |c| c.is_whitespace() || matches!(c, '(' | '[' | '"' | '\'' | '`')) { i += 1; continue }
        let mut e = i + 1; while e < b.len() && namec(b[e] as char) { e += 1 }
        if e > i + 1 && closes(e) { out.push((i, e)) }
        i = e.max(i + 1);
    }
    out
}

/// What a client says of a mentioned skill when the pointer is over its pill: the description, kept to a few lines.
pub(crate) fn pill_desc(d: &str) -> String { let d = d.split_whitespace().collect::<Vec<_>>().join(" "); if d.chars().count() > 280 { format!("{}…", d.chars().take(279).collect::<String>().trim_end()) } else { d } }

/// The `$skill` words of a sent message or a draft, once each: `{word, kind:"skill", id:"", label, name, note, state, desc, path}`. `word` is the word as
/// written (the clients draw a pill in its place), `name` the skill's full name, and `state` how it stands for the thread's provider: `ok` (the provider
/// loads it), `file` (the agent is told to read its SKILL.md; `note` says so) or `missing`: a lower-case word with a dash or colon that names nothing
/// (`$HOME` and `$5` are left alone).
pub fn chips(ss: &[Found], text: &str, provider: &str, isolated: bool) -> Vec<Value> {
    let mut out: Vec<Value> = vec![]; let mut seen: Vec<&str> = vec![];
    for (a, e) in mention_tokens(text) {
        let (word, n) = (&text[a..e], &text[a + 1..e]);
        if seen.contains(&word) { continue } seen.push(word);
        match status(ss, n, provider, isolated) {
            Some((f, note)) => out.push(json!({"word": word, "kind": "skill", "id": "", "label": f.name, "name": f.name, "note": note, "state": if note.is_empty() { "ok" } else { "file" }, "desc": pill_desc(&f.description), "path": f.path})),
            None if n.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == ':') && (n.contains('-') || n.contains(':')) =>
                out.push(json!({"word": word, "kind": "skill", "id": "", "label": n, "name": n, "note": "no such skill here", "state": "missing", "desc": "", "path": ""})),
            None => {}
        }
    }
    out
}

fn score(f: &Found, q: &str) -> u32 {
    if q.is_empty() { return 1 }
    let n = f.name.to_ascii_lowercase().replace(':', "-");
    if f.bare.to_ascii_lowercase().starts_with(q) { return 100 } if n.starts_with(q) { return 90 }
    if n.split('-').any(|p| p.starts_with(q)) { return 60 } if n.contains(q) { return 40 }
    if f.description.to_ascii_lowercase().contains(q) { return 20 }
    let mut it = n.chars(); if q.chars().all(|c| it.any(|x| x == c)) { 10 } else { 0 }
}
pub const MAX: usize = 12;

/// The `$` popup rows for the word being typed (`$` and then a slug), best matches first, a source's skills together: `{word, label, desc, group, note}`.
/// A pasted address (`$https://…/SKILL.md`) is one row that offers to install it.
pub fn rows(ss: &[Found], word: &str, provider: &str, isolated: bool) -> Vec<Value> {
    let Some(q) = word.strip_prefix('$') else { return vec![] };
    if let Some(url) = q.strip_prefix("install?") {
        let name = install_name(url); let dir = if provider == "codex" { "~/.agents/skills" } else { "~/.claude/skills" };
        let have = ENV.get().map_or(false, |e| install_dir(&e.home, provider).join(&name).join("SKILL.md").exists()); // the skill is there already: the confirm says it replaces it
        if have { return vec![json!({"word": format!("$replace!{url}"), "label": format!("confirm: replace {name}"), "desc": format!("{dir}/{name} is installed already; this overwrites its SKILL.md with {url}"), "group": "Install from a link", "note": "replaces"})] }
        return vec![json!({"word": format!("$install!{url}"), "label": format!("confirm: install {name}"), "desc": format!("writes {dir}/{name}/SKILL.md from {url}"), "group": "Install from a link", "note": ""})];
    }
    if q.starts_with("http://") || q.starts_with("https://") {
        let name = install_name(q);
        return vec![json!({"word": format!("$install:{q}"), "label": format!("install {name}"), "desc": format!("from {q}"), "group": "Install from a link", "note": ""})];
    }
    if !q.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | ':')) { return vec![] }
    let q = q.to_ascii_lowercase().replace(':', "-");
    let mut c: Vec<(u32, bool, usize, &Found)> = ss.iter().filter(|f| f.enabled && f.user).map(|f| (score(f, &q), native(f, provider, isolated), 0, f)).filter(|x| x.0 > 0).collect();
    let rank = |g: &str| -> usize { let pre = match provider { "claude" => "Claude", "codex" => "Codex", _ => "" }; if g == "Backplane · custom" { 1 } else if g == "Backplane" { 2 } else if g.starts_with("Agents") && provider == "codex" { 1 } else if !pre.is_empty() && g.starts_with(pre) { 0 } else { 3 } };
    for x in c.iter_mut() { x.2 = rank(&x.3.group) }
    c.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.cmp(&a.1)).then(a.3.name.cmp(&b.3.name))); c.truncate(MAX);
    // a source's skills stay together, and the source of the best match comes first, so the top row (Enter, Tab) is the best match:
    // `$kag` offers $kaggle-review first, not a loose match from a source ranked ahead of it. Stable: score order stays within a source.
    let mut best: HashMap<&str, u32> = HashMap::new();
    for x in &c { let b = best.entry(x.3.group.as_str()).or_default(); *b = (*b).max(x.0) }
    c.sort_by_key(|x| (std::cmp::Reverse(best[x.3.group.as_str()]), x.2, x.3.group.clone()));
    c.into_iter().map(|(_, nat, _, f)| { let note = if nat { "" } else { "read from file" };
        json!({"word": format!("${}", f.name), "label": format!("${}", f.name), "desc": f.description, "group": f.group, "note": note}) }).collect()
}

// ---- installing from a link ----
/// A GitHub page address to the file's raw address; any other address as it is.
pub fn raw_url(url: &str) -> String {
    let u = url.trim();
    if let Some(r) = u.strip_prefix("https://github.com/") { let p: Vec<&str> = r.split('/').collect(); if p.len() >= 5 && p[2] == "blob" { return format!("https://raw.githubusercontent.com/{}/{}/{}", p[0], p[1], p[3..].join("/")) } }
    u.to_string()
}
/// The skill's folder name from its address: `…/skills/unslop/SKILL.md` is "unslop".
pub fn install_name(url: &str) -> String {
    let parts: Vec<&str> = url.split(['?', '#']).next().unwrap_or("").trim_end_matches('/').split('/').collect();
    let mut i = parts.len(); if parts.last().map_or(false, |l| l.eq_ignore_ascii_case("skill.md")) { i -= 1 }
    let n = parts.get(i.wrapping_sub(1)).copied().unwrap_or("skill");
    let s: String = n.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c.to_ascii_lowercase() } else { '-' }).collect();
    let s = s.trim_matches('-').to_string(); if s.is_empty() || s.starts_with("http") { "skill".into() } else { s }
}
/// Where a skill for `provider` is installed: Codex reads ~/.agents/skills, every other provider's skills go to ~/.claude/skills.
pub fn install_dir(home: &str, provider: &str) -> PathBuf { PathBuf::from(home).join(if provider == "codex" { ".agents/skills" } else { ".claude/skills" }) }
/// The checks before a downloaded file is written: a SKILL.md with a front block, not large, and a name that is a plain folder name.
pub fn check_download(body: &str, url: &str) -> Result<(String, String), String> {
    if body.len() > 256 * 1024 { return Err("the file is over 256 KB".into()) }
    if !body.trim_start().starts_with("---") { return Err("not a SKILL.md: no front block".into()) }
    let s = parse_skill(body, &install_name(url), url);
    let name: String = s.name.chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_')).collect();
    if name.is_empty() || name != s.name { return Err("the skill's name is not a plain folder name".into()) }
    Ok((name, s.description))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn put(d: &Path, rel: &str, body: &str) { let p = d.join(rel); std::fs::create_dir_all(p.parent().unwrap()).unwrap(); std::fs::write(p, body).unwrap(); }
    fn sk(n: &str, d: &str) -> String { format!("---\nname: {n}\ndescription: {d}\n---\nbody") }
    fn tmp(tag: &str) -> crate::plat::tmp::TempDir { crate::plat::tmp::dir(&format!("skills-{tag}")) }

    #[test] fn skill_offsets_stay_on_byte_boundaries_after_skips() {
        let text = format!("{} $badé $ ($one), $$two x$three $four:ok. $", "🚀".repeat(4096));
        let found: Vec<_> = mention_tokens(&text).into_iter().map(|(a, b)| &text[a..b]).collect();
        assert_eq!(found, ["$one", "$four:ok"]);
    }

    #[test] fn the_index_names_a_folder_once_puts_the_persons_own_first_and_says_what_it_leaves_out() {
        let f = |name: &str, path: &str, scope: &'static str| Found { name: name.into(), bare: name.into(), description: format!("Use for {name}."), path: path.into(), group: String::new(), kind: Kind::HubLocal, provider: String::new(),
            model_pattern: String::new(), model: true, user: true, scope, kistack: false, enabled: true, projects: vec![], bots: None, custom: false };
        let mut ss = vec![f("ours-a", "/hub/bundled/skills/ours-a/SKILL.md", "Bundled"), f("mine", "/home/u/.agents/skills/mine/SKILL.md", "User"), f("ours-b", "/hub/bundled/skills/ours-b/SKILL.md", "Bundled"),
            f("theirs", "/work/p/.agents/skills/other-dir/SKILL.md", "Project"), f("note", "/work/p/note.md", "Project")];
        for frontier in [true, false] {
            let x = prompt_index_for_tier(&ss, "x", false, frontier, true);
            for d in ["/hub/bundled/skills", "/home/u/.agents/skills"] { assert_eq!(x.matches(d).count(), 1, "{x}") }
            let at = |w: &str| x.find(w).unwrap_or_else(|| panic!("{w}: {x}"));
            assert!(at("theirs") < at("mine") && at("mine") < at("ours-a") && at("ours-a") < at("ours-b"), "{x}");
            assert!(x.contains("other-dir") && x.contains("/work/p/note.md") && !x.contains("more are not listed"), "{x}");
        }
        for i in 0..200 { ss.push(f(&format!("big-{i:03}"), &format!("/hub/bundled/skills/big-{i:03}/SKILL.md"), "Bundled")); ss.last_mut().unwrap().description = "x".repeat(300); }
        for frontier in [true, false] {
            let x = prompt_index_for_tier(&ss, "x", false, frontier, true);
            let shown = x.matches("big-").count(); assert!(shown > 10 && shown < 200, "{shown}");
            assert!(x.contains("mine") && x.contains(&format!("{} more are not listed here", 200 - shown)), "{x}");
            assert!(if frontier { x.contains("harness_guide(\"skills\")") } else { x.contains("They are in `/hub/bundled/skills`") }, "{x}");
        }
    }
    #[test] fn a_mail_run_loads_no_plugins() {
        assert_eq!((plugins_for("run1700-1", vec!["/k".into()]).len(), plugins_for("mailcoord-1", vec!["/k".into()]).len(), plugins_for("t1700-1", vec!["/k".into()]).len()), (0, 0, 1));
    }
    #[test] fn every_provider_place_is_read_with_its_source() {
        let t = tmp("places"); let (home, proj) = (t.join("h"), t.join("h/work/proj"));
        put(&home, ".claude/skills/unslop/SKILL.md", &sk("unslop", "cut the filler")); put(&proj, ".claude/skills/local/SKILL.md", &sk("local", "project one"));
        put(&home, ".codex/skills/cdx/SKILL.md", &sk("cdx", "codex one")); put(&home, ".agents/skills/shared/SKILL.md", &sk("shared", "agents one"));
        put(&t, "plug/skills/review/SKILL.md", &sk("review", "plugin one"));
        put(&home, ".claude/plugins/installed_plugins.json", &serde_json::json!({"plugins":{"pk@mk":[{"installPath": t.join("plug")}]}}).to_string());
        put(&home, ".claude/skills/hidden/SKILL.md", "---\nname: hidden\nuser-invocable: false\n---\n");
        let env = Env { home: home.to_string_lossy().into(), hub_home: t.join("hub"), kistack: None, codex_home: None };
        put(&t, "hub/skills/own/SKILL.md", &sk("own", "backplane one"));
        let ss = scan_all(&env, &proj.to_string_lossy()); let get = |n: &str| ss.iter().find(|f| f.name == n).unwrap_or_else(|| panic!("{n} in {ss:?}"));
        assert_eq!((get("unslop").group.as_str(), get("unslop").kind), ("Claude · yours", Kind::ClaudeUser)); assert_eq!(get("local").group, "Claude · project");
        assert_eq!(get("cdx").group, "Codex · yours"); assert_eq!(get("shared").group, "Agents · yours"); assert_eq!(get("pk:review").group, "Claude · plugin pk"); assert_eq!(get("pk:review").bare, "review");
        assert_eq!(get("own").group, "Backplane"); assert!(!get("hidden").user);
        assert!(lookup(&ss, "review").is_some(), "a plugin's skill by its bare name when it is the only one");
        std::fs::remove_dir_all(&t).ok();
    }
    #[test] fn a_plugin_settings_turn_off_is_left_out_and_a_new_skill_shows_at_once() {
        let t = tmp("fresh"); let home = t.join("h");
        put(&t, "plug/skills/review/SKILL.md", &sk("review", "x"));
        put(&home, ".claude/plugins/installed_plugins.json", &serde_json::json!({"plugins":{"pk@mk":[{"installPath": t.join("plug")}]}}).to_string());
        put(&home, ".claude/settings.json", "{\"enabledPlugins\":{\"pk@mk\":false}}");
        let env = Env { home: home.to_string_lossy().into(), hub_home: t.join("hub"), kistack: None, codex_home: None };
        assert!(index(&env, "").is_empty(), "disabled plugin");
        put(&home, ".claude/skills/new/SKILL.md", &sk("new", "d")); assert_eq!(index(&env, "").len(), 1, "the index follows the files");
        put(&home, ".claude/skills/new/SKILL.md", &sk("new", "changed text")); assert_eq!(index(&env, "")[0].description, "changed text");
        std::fs::remove_dir_all(&t).ok();
    }
}
