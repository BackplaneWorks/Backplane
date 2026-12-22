//! The composer's reference popup, natively: a word typed with a sigil names something, `@bot` a bot, `>thread` a thread,
//! `%project` a project, `#room` a group chat, `~machine` one of the owner's paired machines (after one, `%project` and `>thread` pick from that machine). The rows are computed from the hub's own state (no helper), ranked by how well the query matches, then the
//! same project, then recent work; at most 6. Choosing a row (action `skill`) replaces the word being typed with the row's word and a space.
use crate::state::State;
use serde_json::{json, Value};

pub const MAX: usize = 6;

/// Slug.of: lower case, every other run of characters one '-', no edge dashes, at most 40 long.
pub fn slug(s: &str) -> String {
    let mut out = String::new(); let mut dash = true;
    for c in s.chars() {
        if c.is_ascii_alphanumeric() { out.push(c.to_ascii_lowercase()); dash = false } else if !dash { out.push('-'); dash = true }
    }
    let mut out: String = out.chars().take(40).collect();
    while out.ends_with('-') { out.pop(); }
    out
}

/// The hub's `models.all` rows as a JSON text (`{provider: [{value, label, ok, why}]}`), set once at start: the screen-audit bin has no settings, so it offers none.
static MODELS: std::sync::OnceLock<fn() -> String> = std::sync::OnceLock::new();
static MODELS_VAL: std::sync::OnceLock<fn() -> std::sync::Arc<Value>> = std::sync::OnceLock::new();
pub fn set_models(f: fn() -> String) { let _ = MODELS.set(f); }
pub fn set_models_value(f: fn() -> std::sync::Arc<Value>) { let _ = MODELS_VAL.set(f); }

/// A paired machine as the composer offers it: its name, whether it answered last, and what its mirror holds (ids are `<link>~<id>`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MachineRow { pub name: String, pub link: String, pub away: bool, pub projects: Vec<(String, String)>, pub threads: Vec<(String, String)> }
static MACHINES: std::sync::LazyLock<std::sync::RwLock<std::sync::Arc<Vec<MachineRow>>>> =
    std::sync::LazyLock::new(|| std::sync::RwLock::new(std::sync::Arc::new(Vec::new())));
/// The paired machines, kept by the net lane (`bots::mesh::Bots::mesh_watch`): the popup and the chips read it, nothing else does.
pub fn set_machines(v: Vec<MachineRow>) { *MACHINES.write().unwrap() = std::sync::Arc::new(v); }
pub fn machines() -> Vec<MachineRow> { (**MACHINES.read().unwrap()).clone() }
pub(crate) fn machines_arc() -> std::sync::Arc<Vec<MachineRow>> { std::sync::Arc::clone(&MACHINES.read().unwrap()) }
/// The machine a sigil word `~name` names (a machine's name as a word)
fn machine_of<'a>(ms: &'a [MachineRow], w: &str) -> Option<&'a MachineRow> {
    let rest = w.strip_prefix('~')?; let r = slug(rest);
    if r.is_empty() { return None }
    ms.iter().find(|m| slug(&m.name) == r)
}
/// The machine named by a `~machine` word earlier in `head` (before the word being typed), the nearest one: what `%` and `>` then pick from.
fn machine_before<'a>(ms: &'a [MachineRow], head: &str) -> Option<&'a MachineRow> {
    head.split(|c: char| c.is_whitespace()).rev().find_map(|w| {
        let w = w.trim_start_matches(|c| matches!(c, '(' | '[' | '{' | '"' | '\'' | '`' | ',' | ';'));
        machine_of(ms, w.trim_end_matches(|c| matches!(c, ',' | '.' | ':' | ';' | '!' | '?' | ')' | ']' | '}' | '"' | '\'' | '`')))
    })
}

/// The active token byte range `(start, end)` ending at `caret`.
pub fn token_range_at(draft: &str, caret: usize) -> (usize, usize) { super::super::slash::token_range_at(draft, caret) }
/// The active token ending at `caret`.
pub fn token_at(draft: &str, caret: usize) -> &str { super::super::slash::token_at(draft, caret) }
/// The word being typed (the draft's last: after its last space, line feed, tab or carriage return, or after leading punctuation before a sigil).
pub fn token(draft: &str) -> &str { token_at(draft, draft.len()) }

/// Refs.typing: a sigil and then only slug characters.
fn typing(w: &str) -> Option<(char, String)> {
    let mut cs = w.chars(); let sig = cs.next()?;
    if !matches!(sig, '@' | '>' | '%' | '#' | '&' | '~') { return None }
    let q: String = cs.collect();
    // a model id (`provider/model`) holds more than a slug does (settings/mentions.rs), including `[1m]`
    let ok = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_' || (sig == '&' && matches!(c, '/' | '.' | ':' | '+' | '[' | ']'));
    q.chars().all(ok).then(|| (sig, q.to_ascii_lowercase()))
}

/// 0: no match; a prefix beats a word start beats a substring beats letters in order. An empty query matches everything a little.
pub(crate) fn score(slug: &str, name: &str, q: &str) -> u32 {
    if q.is_empty() { return 1 }
    let (n, name) = (slug, name.to_ascii_lowercase());
    if n.starts_with(q) { return 100 }
    if n.split('-').any(|p| p.starts_with(q)) || name.split(|c: char| !c.is_alphanumeric()).any(|p| p.starts_with(q)) { return 60 }
    if n.contains(q) || name.contains(q) { return 40 }
    let mut it = n.chars(); if q.chars().all(|c| it.any(|x| x == c)) { 15 } else { 0 }
}

struct Cand { word: String, about: String, score: u32, same: bool, at: u64 }

/// What the `$` popup and the chips need of a thread: the folder it works in, its provider, and whether its Claude runs under an account profile.
pub fn thread_skill_facts(st: &State, thread: &str) -> (String, String, bool) {
    let (cwd, provider, _, _, bound) = thread_skill_scope(st, thread);
    (cwd, provider, bound)
}

/// Full skill scoping facts for a thread: `(cwd, provider, project, bot, isolated)`.
pub fn thread_skill_scope(st: &State, thread: &str) -> (String, String, String, String, bool) {
    let Some(t) = st.threads.get(thread) else { return (String::new(), String::new(), String::new(), String::new(), false) };
    let cwd = if !t.worktree.is_empty() && st.settings.get(&format!("kicad.main.{thread}")).is_none_or(|s| s != "on") { t.worktree.clone() } else { st.projects.get(&t.project).map(|p| p.root.clone()).unwrap_or_default() };
    let bound = st.settings.get(&format!("account.thread.{thread}.{}", t.provider)).map_or(false, |r| serde_json::from_str::<Value>(r).ok().map_or(true, |j| !j["id"].as_str().unwrap_or("").is_empty()));
    let bot = st.bots_nav.iter().find(|(_, b)| b.thread == thread).map(|(id, _)| id.clone()).unwrap_or_default();
    (cwd, t.provider.clone(), t.project.clone(), bot, bound)
}

/// A thread's skills as its agent has them, for the `$skill` words of its messages and its draft: looked up once and kept for the messages of one answer.
pub struct SkillScope { pub skills: Vec<crate::agents::skills::Found>, pub provider: String, pub isolated: bool }
pub fn skill_scope(st: &State, thread: &str) -> SkillScope { skill_scope_of(skill_facts(st, thread)) }
/// What `skill_scope_of` needs of the state: `(cwd, provider, project, bot, isolated, model)`. The folders are read after, outside the state's lock.
pub fn skill_facts(st: &State, thread: &str) -> (String, String, String, String, bool, String) {
    let (cwd, provider, project, bot, isolated) = thread_skill_scope(st, thread);
    (cwd, provider, project, bot, isolated, st.threads.get(thread).map(|t| t.model.clone()).unwrap_or_default())
}
pub fn skill_scope_of((cwd, provider, project, bot, isolated, model): (String, String, String, String, bool, String)) -> SkillScope {
    SkillScope { skills: crate::agents::skills::for_thread(&crate::agents::skills::popup_index(&cwd), &provider, &model, &project, &bot), provider, isolated }
}
/// The `$skill` words of `text` (a sent message, the draft) as references: agents/skills.rs `chips`.
pub fn skill_refs(scope: &SkillScope, text: &str) -> Vec<Value> { crate::agents::skills::chips(&scope.skills, text, &scope.provider, scope.isolated) }
/// Whether `text` has a `$name` word at all: the skills are looked up (folders are read) only then.
pub fn has_skill_word(text: &str) -> bool { text.contains('$') && !crate::agents::skills::mention_tokens(text).is_empty() }

/// What a popup row says about a thread, project or bot's thread: the one-sentence summary the writing model made of it (`summary.<id>`; 0.14's Sum.of), else `plain`.
pub fn about(st: &State, id: &str, plain: String) -> String {
    st.pebble.summary(id).map_or(plain, str::to_string)
}

/// The popup rows for the draft in thread `here` at `caret`: `{word, label, desc}` each; empty unless the token at `caret` is a sigil word with something to offer.
pub fn rows_at(st: &State, here: &str, draft: &str, caret: usize) -> Vec<Value> {
    prof!("sigil.rows");
    let (tok_start, tok_end) = token_range_at(draft, caret);
    let tok = &draft[tok_start..tok_end];
    if tok.starts_with('$') {
        let (cwd, provider, project, bot, isolated) = thread_skill_scope(st, here);
        let model = st.threads.get(here).map(|t| t.model.as_str()).unwrap_or("");
        let skills = crate::agents::skills::for_thread(&crate::agents::skills::popup_index(&cwd), &provider, model, &project, &bot);
        return crate::agents::skills::rows(&skills, tok, &provider, isolated);
    }
    let Some((sig, q)) = typing(tok) else { return vec![] };
    let ms = machines();
    let on = if matches!(sig, '%' | '>') { machine_before(&ms, &draft[..tok_start]) } else { None };
    let here_project = st.threads.get(here).map(|t| t.project.clone()).unwrap_or_default();
    let mut c: Vec<Cand> = vec![];
    match sig {
        '@' => {
            let uber = st.settings.get("uber.bot").map(String::as_str).unwrap_or("");
            for b in st.pebble.bots_iter() {
                let sc = crate::state::pebble::sigil_score(&b.slug, &b.name_lower, &q);
                if sc > 0 && !b.slug.is_empty() {
                    let plain = if !uber.is_empty() && b.id == uber { "uberbot" } else { "bot" };
                    c.push(Cand { word: format!("@{}", b.slug), about: about(st, &b.thread, plain.into()), score: sc, same: false, at: b.talked.max(b.created) });
                }
            }
        }
        '~' => for m in &ms {
            let s = slug(&m.name); let sc = score(&s, &m.name, &q);
            if sc > 0 && !s.is_empty() { c.push(Cand { word: format!("~{s}"), about: format!("machine · {}", if m.away { "away" } else { "here" }), score: sc + if m.away { 0 } else { 5 }, same: false, at: 0 }) }
        },
        '>' if on.is_some() => for (id, t) in &on.unwrap().threads {
            if crate::state::is_mail_run_id(id) { continue }
            let s = slug(t); let sc = score(&s, t, &q);
            if sc > 0 && !s.is_empty() { c.push(Cand { word: format!(">{s}"), about: format!("thread · {}", on.unwrap().name), score: sc, same: false, at: id.len() as u64 }) }
        },
        '%' if on.is_some() => for (_, t) in &on.unwrap().projects {
            let s = slug(t); let sc = score(&s, t, &q);
            if sc > 0 && !s.is_empty() { c.push(Cand { word: format!("%{s}"), about: format!("project · {}", on.unwrap().name), score: sc, same: false, at: 0 }) }
        },
        '>' => {
            // Sub-millisecond lookup via incremental PebbleIndex (trigram + prefix + activity order; summary lookup only for the <= MAX winners).
            let hits = st.pebble.query_thread_sigil(&q, here, &here_project, true, MAX);
            for h in hits {
                let s = if h.duplicate_slug {
                    format!("{}-{}", h.slot.slug, h.slot.id.rsplit('-').next().unwrap_or(""))
                } else {
                    h.slot.slug.clone()
                };
                let proj = st.projects.get(&h.slot.project).map(|p| p.title.as_str()).unwrap_or("");
                let plain = if proj.is_empty() { "thread".into() } else { format!("thread · {proj}") };
                c.push(Cand { word: format!(">{s}"), about: about(st, &h.slot.id, plain), score: h.score, same: h.same_project, at: h.slot.activity });
            }
        }
        '&' => {
            let all = models_catalog_arc();
            for (provider, rows) in all.as_object().into_iter().flatten() {
                // equal matches keep the hub's own order of a provider's models (the picker's: the current ones first), and the model named exactly comes first:
                // `&sonnet` offers claude/sonnet before claude/claude-sonnet-4-6, where the alphabet put the oldest on top, under Enter
                for (i, r) in rows.as_array().into_iter().flatten().enumerate() {
                    let Some(v) = r["value"].as_str() else { continue };
                    let id = format!("{provider}/{v}"); let label = r["label"].as_str().unwrap_or(v);
                    let sc = score(&id.to_ascii_lowercase().replace('/', "-"), &format!("{id} {label}"), &q.replace('/', "-"));
                    let exact = !q.is_empty() && (v.eq_ignore_ascii_case(&q) || id.eq_ignore_ascii_case(&q));
                    if sc > 0 { c.push(Cand { word: format!("&{id}"), about: if r["ok"].as_bool().unwrap_or(false) { label.to_string() } else { format!("{label} (not usable now)") }, score: sc + if r["ok"].as_bool().unwrap_or(false) { 5 } else { 0 } + if exact { 30 } else { 0 }, same: false, at: 10_000u64.saturating_sub(i as u64) }) }
                }
            }
        }
        '%' => for p in st.pebble.projects_iter() {
            let sc = crate::state::pebble::sigil_score(&p.slug, &p.title_lower, &q);
            if sc > 0 && !p.slug.is_empty() { c.push(Cand { word: format!("%{}", p.slug), about: about(st, &p.id, "project".into()), score: sc, same: false, at: p.created }) }
        },
        _ => for r in st.pebble.rooms_iter() {
            let sc = crate::state::pebble::sigil_score(&r.slug, &r.name_lower, &q);
            if sc > 0 && !r.slug.is_empty() { c.push(Cand { word: format!("#{}", r.slug), about: if r.members == 1 { "1 member".into() } else { format!("{} members", r.members) }, score: sc, same: false, at: r.members as u64 }) }
        },
    }
    c.sort_by(|a, b| b.score.cmp(&a.score).then(b.same.cmp(&a.same)).then(b.at.cmp(&a.at)).then(a.word.cmp(&b.word)));
    c.truncate(MAX);
    c.into_iter().map(|x| json!({"word": x.word, "label": x.word, "desc": x.about})).collect()
}

/// The popup rows for the draft in thread `here` (caret at end).
pub fn rows(st: &State, here: &str, draft: &str) -> Vec<Value> { rows_at(st, here, draft, draft.len()) }

/// The words of a text that start with a sigil, its punctuation off, each once, in order.
fn sigil_words(text: &str) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for raw in text.split(|c: char| c.is_whitespace()) {
        let mut w = raw.trim_start_matches(|c| matches!(c, '(' | '[' | '"' | '\'' | '`'));
        loop {
            let trimmed = w.trim_end_matches(|c| matches!(c, '.' | ',' | ':' | ';' | '!' | '?' | ')' | '"' | '\'' | '`'));
            if trimmed.len() < w.len() { w = trimmed; continue }
            if w.ends_with(']') && w.bytes().filter(|&b| b == b']').count() > w.bytes().filter(|&b| b == b'[').count() {
                w = &w[..w.len() - 1];
                continue;
            }
            break;
        }
        if w.len() > 1 && matches!(w.chars().next(), Some('@' | '>' | '%' | '#' | '&' | '~')) && !out.iter().any(|x| x == w) { out.push(w.to_string()) }
    }
    out
}

fn resolve_model(all: &Value, rest: &str) -> Option<String> {
    let (pr, m) = rest.split_once('/')?;
    let rows = all[pr].as_array()?;
    let r = rows.iter().find(|r| r["value"].as_str() == Some(m))?;
    let raw = r["label"].as_str().unwrap_or(m);
    let short = raw.split(" · ").next().map(str::trim).filter(|s| !s.is_empty()).unwrap_or(raw);
    Some(short.to_string())
}

/// Returns the hub's current models catalog (`MODELS_VAL` cached `Arc<Value>`, falling back to parsing `MODELS`).
pub fn models_catalog_arc() -> std::sync::Arc<Value> {
    if let Some(f) = MODELS_VAL.get() { return f() }
    let raw = MODELS.get().map(|f| f()).unwrap_or_default();
    std::sync::Arc::new(serde_json::from_str(&raw).unwrap_or(Value::Null))
}

/// Parses the hub's current models catalog (`MODELS`) once as a JSON `Value`.
pub fn models_catalog() -> Value {
    (*models_catalog_arc()).clone()
}

/// Resolved `&provider/model` references in `text`, in order, each once, against a pre-parsed `models` catalog.
pub fn model_refs_in_catalog(text: &str, all: &Value) -> Vec<Value> {
    let words = sigil_words(text);
    if !words.iter().any(|w| w.starts_with('&')) { return vec![] }
    words.into_iter().filter(|w| w.starts_with('&')).filter_map(|w| {
        resolve_model(all, &w[1..]).map(|label| json!({"word": w, "kind": "model", "id": "", "label": label}))
    }).collect()
}

/// Resolved `&provider/model` references in `text`, in order, each once, against `models_json` (`{provider: [{value, label, ..}]}`).
pub fn model_refs_in_with(text: &str, models_json: &str) -> Vec<Value> {
    if !text.contains('&') { return vec![] }
    let all: Value = serde_json::from_str(models_json).unwrap_or(Value::Null);
    model_refs_in_catalog(text, &all)
}

/// Resolved `&provider/model` references in `text`, in order, each once: `{word, kind: "model", id: "", label}`.
pub fn model_refs_in(text: &str) -> Vec<Value> {
    if !text.contains('&') { return vec![] }
    model_refs_in_catalog(text, &models_catalog_arc())
}

/// What a `/give` names: `(sigil, id, name)` for each `>thread`, `%project` and `@bot` the text points at, each once, in order. Lists are `(id, title)`; a slug two threads share takes the id's tail, as the popup writes it.
pub fn give_hits(text: &str, threads: &[(String, String)], projects: &[(String, String)], bots: &[(String, String)]) -> Vec<(char, String, String)> {
    let words = sigil_words(text);
    if words.is_empty() { return vec![] }
    // Pre-index slugs in O(N) once instead of O(N²) per word.
    let mut th_by_slug: std::collections::HashMap<String, Vec<(&str, &str)>> = std::collections::HashMap::new();
    if words.iter().any(|w| w.starts_with('>')) {
        for (id, t) in threads {
            let s = slug(t);
            if !s.is_empty() { th_by_slug.entry(s).or_default().push((id.as_str(), t.as_str())); }
        }
    }
    let mut pr_by_slug: std::collections::HashMap<String, (&str, &str)> = std::collections::HashMap::new();
    if words.iter().any(|w| w.starts_with('%')) {
        for (id, n) in projects { pr_by_slug.entry(slug(n)).or_insert((id.as_str(), n.as_str())); }
    }
    let mut bt_by_slug: std::collections::HashMap<String, (&str, &str)> = std::collections::HashMap::new();
    if words.iter().any(|w| w.starts_with('@')) {
        for (id, n) in bots { bt_by_slug.entry(slug(n)).or_insert((id.as_str(), n.as_str())); }
    }
    let mut out: Vec<(char, String, String)> = vec![];
    for w in words {
        let (sig, rest) = (w.chars().next().unwrap(), w[1..].to_ascii_lowercase());
        let hit = match sig {
            '>' => th_by_slug.get(&rest).and_then(|v| v.first()).copied().or_else(|| {
                let (base, tail) = rest.rsplit_once('-')?;
                let v = th_by_slug.get(base)?;
                if v.len() <= 1 { return None }
                v.iter().find(|(id, _)| id.rsplit('-').next().unwrap_or("") == tail).copied()
            }),
            '%' => pr_by_slug.get(&rest).copied(),
            '@' => bt_by_slug.get(&rest).copied(),
            _ => None,
        };
        if let Some((id, name)) = hit {
            if !out.iter().any(|h| h.0 == sig && h.1 == id) { out.push((sig, id.to_string(), name.to_string())) }
        }
    }
    out
}

/// Zero-copy handle for resolving `@bot >thread %project #room &model ~machine` references in O(W) via `State::pebble`.
pub struct RefIndex<'a> {
    st: &'a State,
    all: std::sync::Arc<Value>,
    machines: std::sync::Arc<Vec<MachineRow>>,
}

impl<'a> RefIndex<'a> {
    pub fn new(st: &'a State) -> Self {
        Self { st, all: models_catalog_arc(), machines: machines_arc() }
    }

    /// What a text's reference words point at, with hub-qualified ids (`<hub>|<id>`): the desktop's.
    pub fn refs_in(&self, hub: &str, text: &str) -> Vec<Value> { self.refs_with(text, &|id| format!("{hub}|{id}")) }
    /// The same with the ids as the phones and the web client know them (a thread's, a project's, a bot's own id).
    pub fn refs_plain(&self, text: &str) -> Vec<Value> { self.refs_with(text, &|id| id.to_string()) }
    fn refs_with(&self, text: &str, q: &dyn Fn(&str) -> String) -> Vec<Value> {
        let words = sigil_words(text);
        if words.is_empty() { return vec![] }
        let st = self.st;
        // what the popup says of it: the summary the writing model made, else a thread's project, a project's folder, a bot's line
        let said = |id: &str, plain: &str| crate::agents::skills::pill_desc(&about(st, id, plain.to_string()));
        let mut out = vec![];
        let mut on: Option<&MachineRow> = None; // the machine a `~name` before this word names: %project and >thread then mean that machine's
        for w in words {
            let (sig, rest) = (w.chars().next().unwrap(), &w[1..]);
            if sig == '~' { on = machine_of(&self.machines, &w).or(on) }
            let there = if matches!(sig, '%' | '>') { on } else { None };
            let hit: Option<(&str, String, String, String)> = if let Some(m) = there {
                let l = if sig == '%' { &m.projects } else { &m.threads };
                let lower = rest.to_ascii_lowercase();
                l.iter().find(|(_, t)| slug(t) == lower).map(|(id, t)| (if sig == '%' { "project" } else { "thread" }, q(id), t.clone(), m.name.clone()))
            } else { match sig {
                '~' => machine_of(&self.machines, &w).map(|m| ("machine", String::new(), m.name.clone(), String::new())),
                '@' => st.pebble.resolve_bot_ref(&rest.to_ascii_lowercase()).map(|b| ("bot", q(&b.id), b.name.clone(), said(&b.thread, &b.about))),
                '>' => st.pebble.resolve_thread_ref(rest).map(|t| {
                    let proj = st.projects.get(&t.project).map_or("", |p| p.title.as_str());
                    ("thread", q(&t.id), t.title.clone(), said(&t.id, proj))
                }),
                '%' => st.pebble.resolve_project_ref(&rest.to_ascii_lowercase()).map(|p| ("project", q(&p.id), p.title.clone(), said(&p.id, &p.root))),
                '#' => st.pebble.resolve_room_ref(&rest.to_ascii_lowercase()).map(|r| ("room", q(&r.id), r.name.clone(), String::new())),
                _ => resolve_model(&self.all, rest).map(|label| ("model", String::new(), label, String::new())),
            } };
            if let Some((kind, id, label, desc)) = hit { out.push(json!({"word": w, "kind": kind, "id": id, "label": label, "desc": desc})) }
        }
        out
    }
}

/// Whether `text` contains any sigil character that `refs_in` can resolve.
pub fn has_ref_sigil(text: &str) -> bool {
    text.bytes().any(|b| matches!(b, b'@' | b'>' | b'%' | b'#' | b'&' | b'~'))
}

/// Whether `text` contains a candidate external reference (`~machine` or `&provider/model`) whose
/// resolution depends on runtime state outside `State::ref_rev` (`MACHINES` / `MODELS`).
/// Plain code/prose like `&str`, `&&`, `~/path`, or `~10ms` returns `false` so steady-state
/// timelines are not evicted every 30 s.
pub fn has_external_ref_candidate(text: &str) -> bool {
    if !text.bytes().any(|b| b == b'~' || b == b'&') {
        return false;
    }
    for w in sigil_words(text) {
        let mut cs = w.chars();
        match cs.next() {
            Some('~') => {
                let rest = &w[1..];
                if rest.bytes().next().is_some_and(|b| b.is_ascii_alphabetic())
                    && rest.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
                {
                    return true;
                }
            }
            Some('&') => {
                let rest = &w[1..];
                if let Some((pr, m)) = rest.split_once('/') {
                    if !pr.is_empty()
                        && !m.is_empty()
                        && pr.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
                        && m.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'/' | b'.' | b':' | b'+' | b'[' | b']'))
                    {
                        return true;
                    }
                }
            }
            _ => {}
        }
    }
    false
}

/// What a sent message's (or a draft's) reference words point at: `{word, kind, id, label, desc}` with `kind` bot, thread, project, room, model or machine, `id` the
/// hub-qualified id (`<hub>|<id>`; a model and a machine have none) and `desc` what the popup says of it (the summary the writing model made, else a thread's project
/// or a project's folder). The clients draw a pill in each word's place (docs/PHONE-DATA.md, Pills). A word that names nothing here is left out (it stays
/// plain text); each word once, in order.
pub fn refs_in(st: &State, hub: &str, text: &str) -> Vec<Value> {
    if !has_ref_sigil(text) { return vec![] }
    RefIndex::new(st).refs_in(hub, text)
}
/// `refs_in` with the ids as the phones and the web client know them (a thread's, a project's, a bot's own id).
pub fn refs_plain(st: &State, text: &str) -> Vec<Value> {
    if !has_ref_word(text) { return vec![] }
    RefIndex::new(st).refs_plain(text)
}
/// Whether `text` has a word `refs_in` reads at all (`@bot`, `>thread`, `%project`, `#room`, `&model`, `~machine`): the state is only looked through then.
pub fn has_ref_word(text: &str) -> bool { has_ref_sigil(text) && !sigil_words(text).is_empty() }

fn sep_end(c: char) -> bool {
    c.is_whitespace() || matches!(c, ',' | ';' | ')' | ']' | '}' | '"' | '\'' | '`')
}

/// The draft with the token at `caret` replaced by `word` (extending to the end of the word if `caret` is mid-word, adding a trailing space unless one already follows), returning `(new_draft, new_caret)`.
pub fn complete_at(draft: &str, caret: usize, word: &str) -> (String, usize) {
    let (start, head_end) = token_range_at(draft, caret);
    let rest_len = draft[head_end..].find(sep_end).unwrap_or(draft.len() - head_end);
    let end = head_end + rest_len;
    let prefix = &draft[..start];
    let suffix = &draft[end..];
    if suffix.starts_with(' ') {
        let out = format!("{prefix}{word}{suffix}");
        (out, start + word.len() + 1)
    } else if suffix.starts_with(|c: char| matches!(c, '\n' | '\t' | '\r')) {
        let out = format!("{prefix}{word}{suffix}");
        (out, start + word.len())
    } else {
        let out = format!("{prefix}{word} {suffix}");
        (out, start + word.len() + 1)
    }
}

/// The draft with its last word replaced by `word` and a space (the popup row chosen; also a `/command` or `$skill`).
pub fn complete(draft: &str, word: &str) -> String { complete_at(draft, draft.len(), word).0 }

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn a_give_finds_what_it_names() {
        let l = |v: &[(&str, &str)]| v.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect::<Vec<_>>();
        let (t, p, b) = (l(&[("t1", "Fix the lamp"), ("t2-7", "Same"), ("t3-9", "Same")]), l(&[("p1", "Boards")]), l(&[("b1", "Bub")]));
        assert_eq!(give_hits("/give >fix-the-lamp, %boards and @Bub! see this", &t, &p, &b), vec![('>', "t1".into(), "Fix the lamp".into()), ('%', "p1".into(), "Boards".into()), ('@', "b1".into(), "Bub".into())]);
        assert_eq!(give_hits("/give >same-9 >same-9", &t, &p, &b), vec![('>', "t3-9".into(), "Same".into())], "a shared slug takes the tail; once");
        assert!(give_hits("/give >nothing here", &t, &p, &b).is_empty());
    }
    #[test] fn midword_completion_keeps_following_delimiters() {
        assert_eq!(complete_at("@bob.x later", 3, "@bot"), ("@bot later".into(), 5));
        assert_eq!(complete_at("$kag,", 2, "$skill"), ("$skill ,".into(), 7));
        for text in ["user@example.com", "100%off", "$a.b"] {
            assert!(rows(&State::default(), "", text).is_empty());
        }
        let (picked, _) = complete_at("$", 1, "$first");
        let next = format!("{picked}%");
        assert_eq!(token(&next), "%");
        assert_eq!(token(&format!("{next} ~")), "~");
    }
    #[test] fn a_title_is_a_slug() { assert_eq!(slug("Fix the perf lag!"), "fix-the-perf-lag"); assert_eq!(slug("--A  b--"), "a-b"); assert_eq!(slug(&"x".repeat(50)).len(), 40); }
    #[test] fn only_a_sigil_word_is_offered() { assert!(typing("hello").is_none() && typing("@").is_some() && typing(">fo").is_some() && typing("@a.b").is_none()); }
    #[test] fn the_chosen_row_replaces_the_word_being_typed() {
        assert_eq!(complete("see @bo", "@bob"), "see @bob "); assert_eq!(complete("@b", "@bob"), "@bob "); assert_eq!(complete("hi\n>th", ">thread-a"), "hi\n>thread-a ");
    }
    #[test] fn a_prefix_outranks_a_substring() { assert!(score("bob", "Bob", "bo") > score("sbob", "sbob", "bo")); assert_eq!(score("bob", "Bob", "zz"), 0); }
    #[test] fn references_in_a_message_point_at_what_they_name() {
        let mut st = State::new();
        for l in [r#"{"$":"ProjectCreated","id":"p1","title":"Rocket Lab","root":"/r","at":10}"#,
                  r#"{"$":"ThreadCreated","id":"t1-1","project":"p1","title":"Fix perf lag","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":11}"#] { st.apply_line(l); }
        let r = refs_in(&st, "h", "see >fix-perf-lag, and %rocket-lab. also >nothing @ghost");
        let got: Vec<(String, String, String)> = r.iter().map(|x| (x["word"].as_str().unwrap().into(), x["kind"].as_str().unwrap().into(), x["id"].as_str().unwrap().into())).collect();
        assert_eq!(got, [(">fix-perf-lag".into(), "thread".into(), "h|t1-1".into()), ("%rocket-lab".into(), "project".into(), "h|p1".into())]);
        assert!(refs_in(&st, "h", "no references here").is_empty());
        assert_eq!((r[0]["desc"].as_str(), r[1]["desc"].as_str()), (Some("Rocket Lab"), Some("/r")), "what the popup says of each: a thread's project, a project's folder");
        st.apply_line(r#"{"$":"SettingSet","key":"summary.t1-1","value":"Profiling the render loop","at":13}"#);
        let plain = refs_plain(&st, "(>fix-perf-lag)");
        assert_eq!((plain[0]["id"].as_str(), plain[0]["desc"].as_str(), plain[0]["word"].as_str()), (Some("t1-1"), Some("Profiling the render loop"), Some(">fix-perf-lag")), "the phones' own ids, and the summary when there is one");
        assert!(has_ref_word("see >x") && !has_ref_word("a > b") && !has_ref_word("cost $5"));
    }
    #[test] fn the_sigil_words_of_a_text_are_cut_as_every_client_cuts_them() {
        let cases: Value = serde_json::from_str(include_str!("../../../../test/fixtures/skill_pills.json")).unwrap();
        for c in cases["words"].as_array().unwrap() {
            let text = c["text"].as_str().unwrap();
            let mut want: Vec<String> = vec![]; for w in c["want"].as_array().unwrap() { let w = w[2].as_str().unwrap().to_string(); if !want.contains(&w) { want.push(w) } }
            assert_eq!(sigil_words(text), want, "{text:?}");
        }
    }
    #[test] fn a_row_says_what_the_writing_model_made_of_it_else_where_it_is() {
        let mut st = State::new();
        for l in [r#"{"$":"ProjectCreated","id":"p1","title":"Rocket Lab","root":"/r","at":10}"#, r#"{"$":"ThreadCreated","id":"t1-1","project":"p1","title":"Fix perf lag","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":11}"#,
                  r#"{"$":"ThreadCreated","id":"t2-2","project":"p1","title":"Other","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":12}"#] { st.apply_line(l); }
        let d = |st: &State, q: &str| rows(st, "t2-2", q)[0]["desc"].as_str().unwrap().to_string();
        assert_eq!((d(&st, ">fix").as_str(), d(&st, "%roc").as_str()), ("thread · Rocket Lab", "project"));
        st.apply_line(r#"{"$":"SettingSet","key":"summary.t1-1","value":"Profiling the render loop","at":13}"#); st.apply_line(r#"{"$":"SettingSet","key":"summary.p1","value":"Rockets and their boards","at":14}"#);
        assert_eq!((d(&st, ">fix").as_str(), d(&st, "%roc").as_str()), ("Profiling the render loop", "Rockets and their boards"));
    }
    #[test] fn models_are_offered_from_the_hubs_rows() {
        fn rows_json() -> String { r#"{"claude":[{"value":"opus","label":"Opus 5.5","ok":true,"why":""},{"value":"claude-fable-5-2","label":"Fable 5.2","ok":true,"why":""},{"value":"sonnet","label":"Sonnet 5.5","ok":true,"why":""},{"value":"claude-sonnet-5","label":"Sonnet 5","ok":true,"why":""},{"value":"claude-sonnet-4-6","label":"Sonnet 4.6","ok":true,"why":""}],"codex":[{"value":"gpt","label":"GPT","ok":false,"why":"x"}]}"#.into() }
        set_models(rows_json);
        let st = State::new();
        let w: Vec<String> = rows(&st, "t", "use &claude/op").iter().map(|x| x["word"].as_str().unwrap().to_string()).collect();
        assert_eq!(w, ["&claude/opus"]);
        assert_eq!(rows(&st, "t", "&").len(), 6, "a bare & lists every model, usable ones first");
        // the model named exactly is first, then the hub's order (newest first), not the alphabet's (oldest first)
        let words = |d: &str| rows(&st, "t", d).iter().map(|x| x["word"].as_str().unwrap().to_string()).collect::<Vec<_>>();
        assert_eq!(words("&sonnet"), ["&claude/sonnet", "&claude/claude-sonnet-5", "&claude/claude-sonnet-4-6"]);
        assert_eq!(words("&son"), ["&claude/sonnet", "&claude/claude-sonnet-5", "&claude/claude-sonnet-4-6"]);
        assert_eq!(words("&")[..3], ["&claude/opus", "&claude/claude-fable-5-2", "&claude/sonnet"]);
        assert!(rows(&st, "t", "&").last().unwrap()["desc"].as_str().unwrap().contains("not usable"));
        let r = refs_in(&st, "h", "use [&claude/opus] and &provider/model.");
        let got: Vec<(&str, &str, &str)> = r.iter().map(|x| (x["word"].as_str().unwrap(), x["kind"].as_str().unwrap(), x["label"].as_str().unwrap())).collect();
        assert_eq!(got, [("&claude/opus", "model", "Opus 5.5")]);
        let cat = r#"{"claude":[{"value":"claude-fable-5-2[1m]","label":"Fable 5.2 · claude-fable-5-2","ok":true},{"value":"sonnet","label":"Sonnet 5.5 · claude-sonnet-5-5","ok":true}]}"#;
        assert_eq!(model_refs_in_with("see &claude/claude-fable-5-2[1m], [&claude/sonnet] and &provider/model", cat), vec![
            json!({"word": "&claude/claude-fable-5-2[1m]", "kind": "model", "id": "", "label": "Fable 5.2"}),
            json!({"word": "&claude/sonnet", "kind": "model", "id": "", "label": "Sonnet 5.5"}),
        ]);
        assert!(model_refs_in_with("see &provider/model", cat).is_empty());
    }
    #[test] fn threads_and_projects_are_offered_best_match_first() {
        let mut st = State::new();
        for l in [r#"{"$":"ProjectCreated","id":"p1","title":"Rocket Lab","root":"/r","at":10}"#,
                  r#"{"$":"ThreadCreated","id":"t1-1","project":"p1","title":"Fix perf lag","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":11}"#,
                  r#"{"$":"ThreadCreated","id":"t2-2","project":"p1","title":"Write docs","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":12}"#,
                  r#"{"$":"ThreadCreated","id":"t3-3","project":"p1","title":"Perf budget","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":13}"#] { st.apply_line(l); }
        let r = rows(&st, "t2-2", "look at >pe");
        let words: Vec<&str> = r.iter().map(|x| x["word"].as_str().unwrap()).collect();
        assert_eq!(words, [">perf-budget", ">fix-perf-lag"], "prefix first, then a word inside; the thread itself is never offered");
        assert_eq!(rows(&st, "t2-2", "%ro")[0]["word"], "%rocket-lab");
        assert!(rows(&st, "t2-2", "plain words").is_empty());
        assert_eq!(rows(&st, "t2-2", ">").len(), 2, "a bare sigil lists what there is");
    }
    #[test] fn a_machine_word_is_offered_and_picks_what_follows_from_that_machine() {
        set_machines(vec![MachineRow { name: "Desk Top".into(), link: "L1".into(), away: false, projects: vec![("L1~p1".into(), "Boards".into())], threads: vec![("L1~t1-4".into(), "Fix lamp".into())] },
                          MachineRow { name: "laptop".into(), link: "L2".into(), away: true, projects: vec![], threads: vec![] }]);
        let st = State::new();
        let w = |d: &str| rows(&st, "t", d).iter().map(|x| (x["word"].as_str().unwrap().to_string(), x["desc"].as_str().unwrap().to_string())).collect::<Vec<_>>();
        assert_eq!(w("on ~"), [("~desk-top".into(), "machine · here".into()), ("~laptop".into(), "machine · away".into())]);
        assert_eq!(w("~la").len(), 1);
        assert_eq!(w("~desk-top %b"), [("%boards".into(), "project · Desk Top".into())], "after a machine, % is that machine's");
        assert_eq!(w("~desk-top >f")[0].0, ">fix-lamp");
        assert!(w("%b").is_empty(), "without a machine, % is this machine's (none here)");
        let r = refs_in(&st, "h", "run on ~desk-top %boards and >fix-lamp, not ~nowhere");
        let got: Vec<(String, String, String)> = r.iter().map(|x| (x["word"].as_str().unwrap().into(), x["kind"].as_str().unwrap().into(), x["id"].as_str().unwrap().into())).collect();
        assert_eq!(got, [("~desk-top".into(), "machine".into(), "".into()), ("%boards".into(), "project".into(), "h|L1~p1".into()), (">fix-lamp".into(), "thread".into(), "h|L1~t1-4".into())]);
        set_machines(vec![]);
    }
    #[test] fn multiple_triggers_mid_draft_and_after_punctuation_open_and_complete() {
        let mut st = State::new();
        for l in [
            r#"{"$":"ProjectCreated","id":"p1","title":"Rocket Lab","root":"/r","at":10}"#,
            r#"{"$":"ThreadCreated","id":"t1-1","project":"p1","title":"Fix perf lag","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":11}"#,
            r#"{"$":"ThreadCreated","id":"t2-2","project":"p1","title":"Other","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":12}"#,
            r#"{"$":"BotSet","id":"b1","name":"Bub","thread":"t3","color":"blue","at":13}"#,
            r#"{"$":"RoomSet","id":"r1","name":"Lab","members":"","at":14}"#,
        ] { st.apply_line(l); }
        // Second and third triggers at end of draft
        assert_eq!(rows_at(&st, "t2-2", "@bub %roc", 9)[0]["word"], "%rocket-lab");
        assert_eq!(rows_at(&st, "t2-2", "@bub %rocket-lab >fix", 22)[0]["word"], ">fix-perf-lag");
        assert_eq!(rows_at(&st, "t2-2", "@bub %rocket-lab >fix-perf-lag #la", 35)[0]["word"], "#lab");
        // Punctuation-prefixed triggers (no space after previous token or opening bracket)
        assert_eq!(rows(&st, "t2-2", "(@bu")[0]["word"], "@bub");
        assert_eq!(rows(&st, "t2-2", "@bub,%roc")[0]["word"], "%rocket-lab");
        assert_eq!(rows(&st, "t2-2", ">fix-perf-lag;#l")[0]["word"], "#lab");
        // Non-triggers mid-word
        assert!(rows(&st, "t2-2", "user@bub.com").is_empty());
        assert!(rows(&st, "t2-2", "100%rocket").is_empty());
        // Mid-draft caret triggers & completion preserving suffix
        let draft = "ask @bu and %ro about >fi";
        assert_eq!(rows_at(&st, "t2-2", draft, 7)[0]["word"], "@bub");
        assert_eq!(rows_at(&st, "t2-2", draft, 15)[0]["word"], "%rocket-lab");
        let (d1, c1) = complete_at(draft, 7, "@bub");
        assert_eq!(d1, "ask @bub and %ro about >fi");
        assert_eq!(c1, 9);
        // Mid-word caret extends replacement to end of token rather than leaving a trailing fragment
        assert_eq!(complete_at("@bo|b and", 3, "@bob"), ("@bob and".into(), 5));
        assert_eq!(complete_at("see @bo extra", 7, "@bob"), ("see @bob extra".into(), 9));
        // Sequential 3-trigger completion in one draft
        let (s1, p1) = complete_at("@b", 2, "@bub");
        assert_eq!((s1.as_str(), p1), ("@bub ", 5));
        let s2_in = format!("{s1}%r");
        assert_eq!(rows_at(&st, "t2-2", &s2_in, s2_in.len())[0]["word"], "%rocket-lab");
        let (s2, p2) = complete_at(&s2_in, s2_in.len(), "%rocket-lab");
        assert_eq!((s2.as_str(), p2), ("@bub %rocket-lab ", 17));
        let s3_in = format!("{s2}>fix");
        assert_eq!(rows_at(&st, "t2-2", &s3_in, s3_in.len())[0]["word"], ">fix-perf-lag");
        let (s3, p3) = complete_at(&s3_in, s3_in.len(), ">fix-perf-lag");
        assert_eq!((s3.as_str(), p3), ("@bub %rocket-lab >fix-perf-lag ", 31));
    }
    #[test] fn ref_index_matches_refs_in_and_stays_fast_on_many_threads() {
        let mut st = State::new();
        st.apply_line(r#"{"$":"ProjectCreated","id":"p1","title":"Radio Lab","root":"/r/rl","at":10}"#);
        st.apply_line(r#"{"$":"BotSet","id":"b1","name":"HelperBot","thread":"tb1","at":11}"#);
        st.apply_line(r#"{"$":"RoomSet","id":"r1","name":"Fast Chat Room","members":"b1","at":12}"#);
        st.apply_line(r#"{"$":"ThreadCreated","id":"t1-7","project":"p1","title":"Dup Thread","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":13}"#);
        st.apply_line(r#"{"$":"ThreadCreated","id":"t2-9","project":"p1","title":"Dup Thread","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":14}"#);
        for i in 0..500 {
            st.apply_line(&format!(r#"{{"$":"ThreadCreated","id":"tbulk-{i}","project":"p1","title":"Background Thread {i}","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":{}}}"#, 100 + i));
        }
        let sample = "@helperbot >dup-thread-9 %radio-lab #fast-chat-room";
        let idx = RefIndex::new(&st);
        let fast = idx.refs_in("h", sample);
        let direct = refs_in(&st, "h", sample);
        assert_eq!(fast, direct);
        assert_eq!(fast.len(), 4);
        assert_eq!(fast[1]["id"], "h|t2-9", "duplicate slug disambiguates by id tail");
        let t0 = std::time::Instant::now();
        for _ in 0..40 { let _ = idx.refs_in("h", sample); }
        let dt = t0.elapsed();
        assert!(dt < std::time::Duration::from_millis(50), "40 indexed user-message ref resolutions took {dt:?}");
    }
}
