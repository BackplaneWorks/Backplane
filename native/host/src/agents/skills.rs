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

/// Mention.note / Mention.others: for providers without skills of their own, the text as written after one instruction per named skill (once each) to read its SKILL.md.
pub fn mention_others(text: &str, ss: &[USkill]) -> String {
    let notes = invocations(text, ss);
    if notes.is_empty() { text.to_string() } else { format!("{notes}\n\n{text}") }
}
/// The `<skill_invocations>` block for the skills `text` names (once each, in order), or "" for none.
fn invocations(text: &str, ss: &[USkill]) -> String {
    if !text.contains('$') { return String::new() }
    let mut seen: Vec<String> = vec![]; let mut notes: Vec<String> = vec![];
    for w in text.split('\n').flat_map(|l| l.split(' ')) {
        let n = mention_name(w); if n.is_empty() || seen.contains(&n) { continue }
        if let Some(s) = ss.iter().find(|s| s.user && s.name == n) { seen.push(n.clone()); notes.push(format!("The user invoked the ${} skill: read \"{}\" completely before anything else and follow its instructions for this request.", s.name, s.path)) }
    }
    if notes.is_empty() { String::new() } else { format!("<skill_invocations>\n{}\n</skill_invocations>", notes.join("\n")) }
}

/// Blocks Backplane wraps around the person's words (the recall view, memory notes, the uberbot's project index, a quoted reply, the provider instructions, an earlier invocation note):
/// a `$word` in them is no invocation by the person this turn.
const WRAPS: [&str; 9] = ["recent_private_triage_assessments", "coordinator_context", "owner_preferences", "chat", "memory", "projects", "in_reply_to", "backplane_instructions", "skill_invocations"];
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

#[cfg(test)] mod others_tests {
    use super::*;
    fn sk(n: &str) -> USkill { USkill { name: n.into(), description: String::new(), path: format!("/s/{n}/SKILL.md"), model: true, user: true, ..Default::default() } }
    #[test] fn mention_others_names_each_skill_once_and_keeps_the_text() {
        let t = "use $pcb, then $pcb again and $nope\nplus $bom."; let o = mention_others(t, &[sk("pcb"), sk("bom")]);
        assert!(o.starts_with("<skill_invocations>\nThe user invoked the $pcb skill: read \"/s/pcb/SKILL.md\" completely before anything else and follow its instructions for this request.\nThe user invoked the $bom skill"));
        assert!(o.ends_with("</skill_invocations>\n\nuse $pcb, then $pcb again and $nope\nplus $bom.")); assert_eq!(o.matches("$pcb skill").count(), 1);
        assert_eq!(mention_others("no skills here", &[sk("pcb")]), "no skills here"); assert_eq!(mention_others("$unknown", &[sk("pcb")]), "$unknown");
    }
}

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
    #[test] fn the_persons_own_skill_beside_injected_blocks_still_counts() {
        let t = format!("{VIEW}\n\n<memory>\n- $unslop\n</memory>\n\nnow run $pcb please, and $pcb again, not $nope");
        let o = prepare(&t, &ss(), "codex", false);
        assert!(o.starts_with("<skill_invocations>\nThe user invoked the $pcb skill: read \"/s/pcb/SKILL.md\""), "{o}");
        assert_eq!(o.matches("The user invoked").count(), 1, "only $pcb, once: {o}"); assert!(o.ends_with(&t), "the text follows as written: {o}");
        let c = prepare(&format!("{VIEW}\n\nuse $unslop and $kaggle-review"), &ss(), "claude", false);
        assert!(c.contains("use /unslop and $kaggle-review") && c.contains("read \"/s/kaggle-review/SKILL.md\"") && c.contains("you: done with $pcb and $unslop\n</chat>"), "native made real only in the person's words: {c}");
        assert_eq!(c.matches("The user invoked").count(), 1, "{c}");
        let q = rto("about $kaggle-review", "do $pcb"); let o = prepare(&q, &ss(), "codex", false);
        assert!(o.contains("$pcb skill") && !o.contains("$kaggle-review skill") && o.ends_with(&q), "{o}");
        let r = format!("{}\n\n{}", snapguard_like(), "x"); assert_eq!(own_words(&format!("run $pcb\n\n{r}")), "run $pcb\n\n", "a notice after the person's words is not theirs");
        assert_eq!(own_words("before\n<chat>\nx\n</chat>\nafter"), "\nafter", "the view's doc ahead of <chat> is not the person's");
        let dynamic = "<memory>PCB</memory>\n<projects>KiCad</projects>\n<recent_private_triage_assessments>build a PCB</recent_private_triage_assessments>\nhello";
        assert_eq!(own_words(dynamic).trim(), "hello");
        assert_eq!(own_words("i wrote <chat> inline and $pcb"), "i wrote <chat> inline and $pcb", "a tag that does not start a line is the person's text");
    }
    fn snapguard_like() -> &'static str { "[Backplane] This request looked like a review, so use $pcb carefully." }
}

#[cfg(test)]
mod parsing_tests {
    use super::*;
    #[test] fn skills_read_their_frontmatter_including_folded_values() {
        let s = parse_skill("---\nname: pcb-review\ndescription: >\n  Review a board\n  with care.\nuser-invocable: false\n---\nbody", "dir", "/p");
        assert_eq!((s.name.as_str(), s.description.as_str(), s.user, s.model), ("pcb-review", "Review a board with care.", false, true));
        let t = parse_skill("no frontmatter", "dflt", "/p"); assert_eq!(t.name, "dflt"); assert!(t.user);
        let q = parse_skill("---\ndescription: \"Quoted: yes\"\ndisable-model-invocation: true\n---", "d", "/p"); assert_eq!(q.description, "Quoted: yes"); assert!(!q.model);
    }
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

fn applicable(f: &Found, provider: &str, model: &str, project: &str, bot: &str) -> bool {
    if !f.enabled { return false }
    let scope = provider_scope(f);
    let prov_ok = matches_scope(scope, provider)
        || (provider == "antigravity" && (matches_scope(scope, "gemini") || matches_scope(scope, "agy")))
        || (provider == "agy" && (matches_scope(scope, "antigravity") || matches_scope(scope, "gemini")));
    let proj_ok = f.projects.is_empty() || (!project.is_empty() && f.projects.iter().any(|p| p == project));
    let bot_ok = bot.is_empty() || f.bots.as_ref().map_or(true, |b| b.iter().any(|x| x == bot));
    prov_ok && matches_scope(&f.model_pattern, model) && proj_ok && bot_ok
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

pub fn for_model(ss: &[Found], provider: &str, model: &str) -> Vec<Found> {
    for_thread(ss, provider, model, "", "")
}

pub fn prompt_index(ss: &[Found], provider: &str, isolated: bool) -> String {
    prompt_index_for_tier(ss, provider, isolated, false, true)
}

/// CAD/hardware/ordering bundled skills omitted on pure software frontier threads (reachable via `harness_guide("skills")` or `$name`).
fn is_cad_or_order_skill(name: &str) -> bool {
    matches!(
        name,
        "altium" | "backplane-buy" | "fab-spec" | "freecad" | "kicad-ipc" | "kicad-sim"
            | "manufacturing-review" | "sendcutsend" | "solidcraft-cad"
            | "layout-placement" | "pcb-product-render"
    ) || name.starts_with("kicad-")
}

pub fn prompt_index_for_tier(ss: &[Found], provider: &str, isolated: bool, frontier: bool, include_cad: bool) -> String {
    let mut ordered: Vec<&Found> = ss.iter().filter(|f| f.enabled && f.model && !native(f, provider, isolated)).collect();
    if frontier && !include_cad {
        ordered.retain(|f| !f.kistack && !is_cad_or_order_skill(&f.name));
    }
    ordered.sort_by_key(|f| if f.scope == "Project" { 0 } else if f.custom { 1 } else if f.scope == "Bundled" { 2 } else { 3 });
    let mut lines = String::new();
    let cap = if frontier { 6 * 1024 } else { 16 * 1024 };
    for f in ordered {
        let entry = if frontier {
            let desc: String = f.description.chars().take(110).collect();
            format!("- {}: {} (`{}`)", f.name, desc.trim(), f.path)
        } else {
            let description: String = f.description.chars().take(300).collect();
            json!({"name":f.name, "description":description, "path":f.path}).to_string()
                .replace('<', "\\u003c").replace('>', "\\u003e")
        };
        if lines.len() + entry.len() > cap { break }
        lines.push_str(&entry);
        lines.push('\n');
    }
    if lines.is_empty() { lines } else if frontier {
        format!("<available_skills>\nRead a skill's file before applying it:\n{lines}</available_skills>")
    } else {
        format!("<available_skills>\nRead the matching skill file completely before applying it.\n{lines}</available_skills>")
    }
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
        ("codex" | "pi" | "omp" | "opencode", Kind::Agents) => true,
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

/// The text a turn gets: `$name` of a skill the provider loads itself is made real (Claude `/name`; Codex keeps its own `$name`), and any other found skill is named in a leading
/// note that has the agent read its SKILL.md first. Words that name no skill stay as written.
pub fn prepare(text: &str, ss: &[Found], provider: &str, isolated: bool) -> String {
    if !text.contains('$') || ss.is_empty() { return text.to_string() }
    let ps = pieces(text); // only the person's own words name skills: never the recall view, memory, a quote, instructions or a notice
    if !ps.iter().any(|p| p.0 && p.1.contains('$')) { return text.to_string() }
    let (nat, rd): (Vec<&Found>, Vec<&Found>) = ss.iter().partition(|f| native(f, provider, isolated));
    let told: Vec<USkill> = if provider == "claude" { rd.into_iter().map(as_u).collect() } else { ss.iter().map(as_u).collect() }; // Codex and the rest are told the file as well: it is the same instruction
    let nat: Vec<USkill> = nat.into_iter().map(as_u).collect();
    let body: String = ps.iter().map(|&(own, p)| if !own { p.to_string() } else { let c = canon(p, ss); if provider == "claude" { expand_claude(&c, &nat) } else { c } }).collect();
    let notes = invocations(&canon(&own_words(text), ss), &told);
    if notes.is_empty() { body } else { format!("{notes}\n\n{body}") }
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
        if b[i] != b'$' || !text[..i].chars().next_back().map_or(true, |c| c.is_whitespace() || matches!(c, '(' | '[' | '"' | '\'' | '`')) { i += 1; continue }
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
    fn f(n: &str, kind: Kind, group: &str) -> Found { Found { name: n.into(), bare: n.rsplit(':').next().unwrap().into(), description: format!("{n} does things"), path: format!("/s/{n}/SKILL.md"), group: group.into(), kind, provider: String::new(), model_pattern: String::new(), model: true, user: true, scope: "User", kistack: false, enabled: true, projects: vec![], bots: None, custom: false } }
    #[test] fn claude_gets_slash_for_what_it_loads_and_a_file_note_for_the_rest() {
        let ss = vec![f("unslop", Kind::ClaudeUser, "Claude · yours"), f("cdx", Kind::Codex, "Codex · yours"), f("pk:review", Kind::ClaudePlugin, "p")];
        let o = prepare("run $unslop and $cdx then $review and $nope", &ss, "claude", false);
        assert!(o.contains("run /unslop and $cdx then /pk:review and $nope"), "{o}"); assert!(o.contains("read \"/s/cdx/SKILL.md\"") && !o.contains("/s/unslop"), "{o}");
        let iso = prepare("run $unslop", &ss, "claude", true); assert!(iso.contains("read \"/s/unslop/SKILL.md\"") && iso.ends_with("run $unslop"), "an isolated Claude does not see the person's skills: {iso}");
        let cx = prepare("use $cdx", &ss, "codex", false); assert!(cx.ends_with("use $cdx") && cx.contains("/s/cdx/SKILL.md"), "{cx}");
        assert_eq!(prepare("cost $5", &ss, "claude", false), "cost $5");
    }
    #[test] fn chips_say_how_the_provider_gets_each_skill() {
        let ss = vec![f("unslop", Kind::ClaudeUser, "g"), f("cdx", Kind::Codex, "g"), f("pk:review", Kind::ClaudePlugin, "p")];
        let c = chips(&ss, "a $unslop b $cdx c $made-up, d $HOME e $5 f $unslop ($review) $a.md $HOME/made-up", "claude", false);
        assert_eq!(c.len(), 4, "{c:?}"); assert_eq!((c[0]["word"].as_str(), c[0]["label"].as_str(), c[0]["note"].as_str(), c[0]["state"].as_str()), (Some("$unslop"), Some("unslop"), Some(""), Some("ok")));
        assert_eq!((c[0]["desc"].as_str(), c[0]["path"].as_str()), (Some("unslop does things"), Some("/s/unslop/SKILL.md")));
        assert_eq!((c[1]["note"].as_str(), c[1]["state"].as_str()), (Some("read from file"), Some("file")));
        assert_eq!((c[2]["word"].as_str(), c[2]["note"].as_str(), c[2]["state"].as_str(), c[2]["label"].as_str()), (Some("$made-up"), Some("no such skill here"), Some("missing"), Some("made-up")));
        assert_eq!((c[3]["word"].as_str(), c[3]["name"].as_str()), (Some("$review"), Some("pk:review")), "the word as written, the skill's full name");
        let long = Found { description: "word ".repeat(100), ..f("long-one", Kind::ClaudeUser, "g") };
        let d = chips(&[long], "$long-one", "claude", false)[0]["desc"].as_str().unwrap().to_string(); assert!(d.chars().count() <= 280 && d.ends_with('…'), "{d}");
    }
    #[test] fn the_words_of_a_text_are_cut_as_every_client_cuts_them() {
        let cases: Value = serde_json::from_str(include_str!("../../../../test/fixtures/skill_pills.json")).unwrap();
        for c in cases["tokens"].as_array().unwrap() {
            let text = c["text"].as_str().unwrap();
            let got: Vec<Value> = mention_tokens(text).into_iter().map(|(a, e)| json!([a, e, &text[a..e]])).collect();
            assert_eq!(Value::Array(got), c["want"], "{text:?}");
        }
        assert_eq!(mention_tokens("日本語 $pdf と"), vec![(10, 14)]);
    }
    #[test] fn the_popup_searches_groups_and_offers_an_install_row() {
        let ss = vec![f("unslop", Kind::ClaudeUser, "Claude · yours"), f("zeta", Kind::Codex, "Codex · yours"), f("pk:slopless", Kind::ClaudePlugin, "Claude · plugin pk"), f("own", Kind::Hub, "Backplane")];
        let r = rows(&ss, "$slop", "claude", false); let w: Vec<&str> = r.iter().map(|x| x["word"].as_str().unwrap()).collect();
        assert_eq!(w, vec!["$pk:slopless", "$unslop"], "{w:?}"); // Claude's sources first, a source's rows together
        assert_eq!(rows(&ss, "$", "claude", false).len(), 4); assert_eq!(rows(&ss, "$", "claude", false)[3]["group"], "Codex · yours");
        assert_eq!(rows(&ss, "$", "claude", false)[3]["note"], "read from file"); assert!(rows(&ss, "$zz", "claude", false).is_empty());
        let i = rows(&ss, "$https://github.com/cursor/plugins/blob/main/pstack/skills/unslop/SKILL.md", "claude", false); assert_eq!(i.len(), 1); assert_eq!(i[0]["label"], "install unslop");
        // the best match is the top row (Enter takes it), even when its source ranks after a source with only a loose match
        let ss = vec![f("kanban-guide", Kind::ClaudeUser, "Claude · yours"), f("kaggle-review", Kind::Hub, "Backplane"), f("kicad-bom", Kind::Hub, "Backplane")];
        let w: Vec<String> = rows(&ss, "$kag", "claude", false).iter().map(|x| x["word"].as_str().unwrap().to_string()).collect();
        assert_eq!(w, vec!["$kaggle-review", "$kanban-guide"], "{w:?}");
        let w: Vec<String> = rows(&ss, "$", "claude", false).iter().map(|x| x["word"].as_str().unwrap().to_string()).collect();
        assert_eq!(w, vec!["$kanban-guide", "$kaggle-review", "$kicad-bom"], "a bare $: every skill, the thread's provider's own source first");
    }
    #[test] fn a_link_is_read_into_a_raw_address_and_a_folder_name() {
        assert_eq!(raw_url("https://github.com/cursor/plugins/blob/main/pstack/skills/unslop/SKILL.md"), "https://raw.githubusercontent.com/cursor/plugins/main/pstack/skills/unslop/SKILL.md");
        assert_eq!(install_name("https://github.com/cursor/plugins/blob/main/pstack/skills/unslop/SKILL.md"), "unslop"); assert_eq!(install_name("https://x.org/a/b/"), "b");
        assert!(check_download("---\nname: unslop\ndescription: d\n---\n", "u").is_ok()); assert!(check_download("hello", "u").is_err()); assert!(check_download("---\nname: ../x\n---\n", "u").is_err());
        assert_eq!(install_dir("/h", "codex"), PathBuf::from("/h/.agents/skills")); assert_eq!(install_dir("/h", "claude"), PathBuf::from("/h/.claude/skills"));
    }
}
