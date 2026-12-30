//! The composer's reference popup, natively: a word typed with a sigil names something, `@bot` a bot, `>thread` a thread,
//! `%project` a project, `#room` a group chat, `~machine` this hub or one of the owner's paired machines (after one, `%project` and `>thread` pick from that machine). The rows are computed from the hub's own state (no helper), ranked by how well the query matches, then the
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

#[path = "machine_mention.rs"]
mod machine;
pub use machine::{MachineRow, set_machines, machine_choices, scoped_choices, MachineMatch, machine_match, initial_scope, assigned, bind_forward, received_targets};
pub(crate) use machine::{machines_arc, machines_ptr};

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
    let ok = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_' || (sig == '~' && c == '.') || (sig == '&' && matches!(c, '/' | '.' | ':' | '+' | '[' | ']'));
    q.chars().all(ok).then(|| (sig, q.to_ascii_lowercase()))
}

/// Normalize short hyphenated version numbers (`5-6`, `4-5-1`) to dotted form (`5.6`, `4.5.1`)
/// without touching date suffixes (`-20251001`, `2025-08-07`) or non-numeric hyphens.
pub fn normalize_versions(s: &str) -> String {
    let low = s.to_lowercase();
    let b = low.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'-' && i > 0 && i + 1 < b.len() && b[i - 1].is_ascii_digit() && b[i + 1].is_ascii_digit() {
            let mut l = i;
            while l > 0 && b[l - 1].is_ascii_digit() { l -= 1; }
            let mut r = i + 1;
            while r < b.len() && b[r].is_ascii_digit() { r += 1; }
            let (llen, rlen) = (i - l, r - (i + 1));
            let after_year = l >= 2 && b[l - 1] == b'-' && {
                let mut y = l - 1;
                while y > 0 && b[y - 1].is_ascii_digit() { y -= 1; }
                (l - 1 - y) >= 4
            };
            if (1..=3).contains(&llen) && (1..=3).contains(&rlen) && !after_year {
                out.push(b'.');
                i += 1;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap_or(low)
}

/// Substring match on normalized text, enforcing non-digit boundaries around dotted version tokens
/// so `5.6` matches `5.6`, `5.6.1`, `claude-opus-5.6`, `5.6[1m]` without matching `15.6` or `5.60`.
pub fn contains_model_word(hay: &str, w: &str) -> bool {
    if !w.contains('.') { return hay.contains(w); }
    let lb = w.as_bytes().first().is_some_and(u8::is_ascii_digit);
    let rb = w.as_bytes().last().is_some_and(u8::is_ascii_digit);
    let hb = hay.as_bytes();
    let mut from = 0;
    while let Some(rel) = hay[from..].find(w) {
        let start = from + rel;
        let end = start + w.len();
        let ok_l = !lb || start == 0 || !hb[start - 1].is_ascii_digit();
        let ok_r = !rb || end == hb.len() || !hb[end].is_ascii_digit();
        if ok_l && ok_r { return true; }
        from = start + w.chars().next().map_or(1, char::len_utf8);
    }
    false
}

/// Score a `&` model mention candidate against normalized version query `q`.
fn model_score(slug_id: &str, hay: &str, q: &str) -> u32 {
    if q.is_empty() { return 1 }
    let qn = normalize_versions(&q.replace('/', "-"));
    let nslug = normalize_versions(slug_id);
    let nhay = normalize_versions(hay);
    if nslug.starts_with(&qn) && contains_model_word(&nslug, &qn) { return 100 }
    if nslug.split('-').any(|p| p.starts_with(&qn) && contains_model_word(p, &qn))
        || nhay.split(|c: char| !c.is_alphanumeric() && c != '.').any(|p| p.starts_with(&qn) && contains_model_word(p, &qn))
    {
        return 60;
    }
    if contains_model_word(&nslug, &qn) || contains_model_word(&nhay, &qn) { return 40 }
    if !qn.contains('.') {
        let mut it = nslug.chars();
        if qn.chars().all(|c| it.any(|x| x == c)) { return 15 }
    }
    0
}

/// Whether `mentions.list` (`&` kind) matches a model row `(id = "provider/value", detail = label)` against query `q`.
pub fn matches_model_mention(id: &str, detail: &str, q: &str) -> bool {
    let q = q.trim();
    if q.is_empty() { return true }
    let words: Vec<String> = normalize_versions(q).split_whitespace().map(str::to_string).collect();
    if words.is_empty() { return true }
    let hay = normalize_versions(&format!("{id} &{id} {} {detail}", id.replace('/', "-")));
    words.iter().all(|w| {
        let ws = w.replace('/', "-");
        contains_model_word(&hay, w) || (ws != *w && contains_model_word(&hay, &ws))
    })
}

fn model_candidates(all: &Value, q: &str) -> Vec<Cand> {
    let mut c = vec![];
    for (provider, rows) in all.as_object().into_iter().flatten() {
        // equal matches keep the hub's own order of a provider's models (the picker's: the current ones first), and the model named exactly comes first:
        // `&sonnet` offers claude/sonnet before claude/claude-sonnet-4-6, where the alphabet put the oldest on top, under Enter
        for (i, r) in rows.as_array().into_iter().flatten().enumerate() {
            let Some(v) = r["value"].as_str() else { continue };
            let id = format!("{provider}/{v}"); let label = r["label"].as_str().unwrap_or(v);
            let slug_id = id.to_ascii_lowercase().replace('/', "-");
            let hay = format!("{id} {label}");
            let sc = model_score(&slug_id, &hay, q);
            let exact = !q.is_empty() && (v.eq_ignore_ascii_case(q) || id.eq_ignore_ascii_case(q));
            if sc > 0 {
                c.push(Cand {
                    word: format!("&{id}"),
                    about: if r["ok"].as_bool().unwrap_or(false) { label.to_string() } else { format!("{label} (not usable now)") },
                    score: sc + if r["ok"].as_bool().unwrap_or(false) { 5 } else { 0 } + if exact { 30 } else { 0 },
                    same: false,
                    at: 10_000u64.saturating_sub(i as u64),
                });
            }
        }
    }
    c
}

fn model_rows_for(all: &Value, q: &str) -> Vec<Value> {
    let mut c = model_candidates(all, q);
    c.sort_by(|a, b| b.score.cmp(&a.score).then(b.same.cmp(&a.same)).then(b.at.cmp(&a.at)).then(a.word.cmp(&b.word)));
    c.truncate(MAX);
    c.into_iter().map(|x| json!({"word": x.word, "label": x.word, "desc": x.about})).collect()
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

// Reference pills and suggestions are optional. Catch inside the presenter, before a panic
// can unwind through the timeline lock or turn the entire view into PRESENTER_UNAVAILABLE.
// Keep this boundary narrow. It must never wrap action dispatch or a state change.
pub(crate) fn try_refs<T>(build: impl FnOnce() -> T) -> Option<T> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(build)).ok()
}

/// Returns the active `$...` skill token at `caret` (pure `&str` slice, no lock), if the token at `caret` starts with `$`.
pub fn skill_token_at(draft: &str, caret: usize) -> Option<&str> {
    let (tok_start, tok_end) = token_range_at(draft, caret);
    let tok = &draft[tok_start..tok_end];
    tok.starts_with('$').then_some(tok)
}

/// Compute `$` skill popup rows off-lock from a pre-loaded `popup_index(&cwd)` and `skill_facts`.
pub fn skill_rows_from_index(
    index: &[crate::agents::skills::Found],
    facts: &(String, String, String, String, bool, String),
    tok: &str,
) -> Vec<Value> {
    try_refs(|| {
        prof!("sigil.rows");
        let (_cwd, provider, project, bot, isolated, model) = facts;
        let skills = crate::agents::skills::for_thread(index, provider, model, project, bot);
        crate::agents::skills::rows(&skills, tok, provider, *isolated)
    })
    .unwrap_or_default()
}

/// The popup rows for the draft in thread `here` at `caret`: `{word, label, desc}` each; empty unless the token at `caret` is a sigil word with something to offer.
pub fn rows_at(st: &State, here: &str, draft: &str, caret: usize) -> Vec<Value> {
    try_refs(|| popup_rows(st, here, draft, caret)).unwrap_or_default()
}

fn popup_rows(st: &State, here: &str, draft: &str, caret: usize) -> Vec<Value> {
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
    if sig == '~' { return machine_choices(&machines_arc(), &q, MAX) }
    if matches!(sig, '%' | '>') && draft[..tok_start].contains('~') {
        if let Some(rows) = scoped_choices(&machines_arc(), &draft[..tok_start], sig, &q, MAX) { return rows }
    }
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
            c.extend(model_candidates(&all, &q));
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

pub(crate) fn trim_word(raw: &str) -> &str {
    trim_end_word(skip_openers(raw))
}

fn skip_openers(raw: &str) -> &str {
    raw.trim_start_matches(|c| matches!(c, '(' | '{' | '[' | '"' | '\'' | '`'))
}

fn trim_end_word(mut w: &str) -> &str {
    let mut extra = w.matches(']').count().saturating_sub(w.matches('[').count());
    w = w.trim_end_matches(|c| match c {
        '.' | ',' | ':' | ';' | '!' | '?' | '}' | ')' | '"' | '\'' | '`' => true,
        ']' if extra > 0 => { extra -= 1; true }
        _ => false,
    });
    w
}

/// Match the composer's list separators as well as whitespace.
pub(crate) fn ref_sep(c: char) -> bool { c.is_whitespace() || matches!(c, ',' | ';') }

/// The words of a text that start with a sigil, its punctuation off, each once, in order.
fn sigil_words(text: &str) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for raw in text.split(ref_sep) {
        let w = trim_word(raw);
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

/// O(1) identity pointer of the current `MODELS_VAL` catalog snapshot, or `0` if only the
/// uncached `MODELS` fallback is registered.
pub(crate) fn models_catalog_ptr() -> usize {
    MODELS_VAL.get().map_or(0, |f| std::sync::Arc::as_ptr(&f()) as usize)
}

/// Parses the hub's current models catalog (`MODELS`) once as a JSON `Value`.
pub fn models_catalog() -> Value {
    (*models_catalog_arc()).clone()
}

/// Resolved `&provider/model` references in `text`, in order, each once, against a pre-parsed `models` catalog.
pub fn model_refs_in_catalog(text: &str, all: &Value) -> Vec<Value> {
    let words = sigil_words(text);
    if !words.iter().any(|w| w.starts_with('&')) { return vec![] }
    words.into_iter().filter_map(|w| {
        resolve_model(all, w.strip_prefix('&')?).map(|label| json!({"word": w, "kind": "model", "id": "", "label": label}))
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
        let mut chars = w.chars();
        let Some(sig) = chars.next() else { continue };
        let rest = chars.as_str().to_ascii_lowercase();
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

#[cfg(test)]
thread_local! {
    pub(crate) static FAIL_REF_LOOKUP: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

impl<'a> RefIndex<'a> {
    pub fn new(st: &'a State) -> Self {
        #[cfg(test)]
        assert!(!FAIL_REF_LOOKUP.get(), "injected reference lookup failure");
        Self { st, all: models_catalog_arc(), machines: machines_arc() }
    }

    /// What a text's reference words point at, with hub-qualified ids (`<hub>|<id>`): the desktop's.
    pub fn refs_in(&self, hub: &str, text: &str) -> Vec<Value> { self.refs_with(text, &|id| format!("{hub}|{id}")) }
    /// The same with the ids as the phones and the web client know them (a thread's, a project's, a bot's own id).
    pub fn refs_plain(&self, text: &str) -> Vec<Value> { self.refs_with(text, &|id| id.to_string()) }
    fn refs_with(&self, text: &str, q: &dyn Fn(&str) -> String) -> Vec<Value> {
        let words = text.split(ref_sep).map(trim_word)
            .filter(|w| w.len() > 1 && w.starts_with(['@', '>', '%', '#', '&', '~']));
        let mut seen = std::collections::HashSet::new();
        let st = self.st;
        // what the popup says of it: the summary the writing model made, else a thread's project, a project's folder, a bot's line
        let said = |id: &str, plain: &str| crate::agents::skills::pill_desc(&about(st, id, plain.to_string()));
        let mut out = vec![];
        let mut on = initial_scope(text, |w| machine_match(&self.machines, w));
        for w in words {
            let mut chars = w.chars();
            let Some(sig) = chars.next() else { continue };
            let rest = chars.as_str();
            if sig == '~' {
                let tag = machine_match(&self.machines, w);
                if !matches!(tag, MachineMatch::NotTag) { on = tag }
                if !seen.insert(w) { continue }
                if let MachineMatch::One(m) = tag {
                    let mut r = m.metadata();
                    r["word"] = json!(w);
                    r["kind"] = json!("machine");
                    r["id"] = json!("");
                    r["label"] = json!(m.name);
                    r["desc"] = json!(m.detail());
                    out.push(r);
                }
                continue
            }
            if !seen.insert(w) { continue }
            let there = match (sig, on) {
                ('%' | '>', MachineMatch::One(m)) if !m.local() => Some(m),
                ('%' | '>', MachineMatch::Ambiguous | MachineMatch::Unknown) => continue,
                _ => None,
            };
            let hit: Option<(&str, String, String, String)> = if let Some(m) = there {
                let l = if sig == '%' { &m.projects } else { &m.threads };
                let lower = rest.to_ascii_lowercase();
                l.iter().find(|(_, t)| slug(t) == lower).map(|(id, t)| (if sig == '%' { "project" } else { "thread" }, q(id), t.clone(), m.name.clone()))
            } else { match sig {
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
                let rest = cs.as_str();
                if rest.bytes().next().is_some_and(|b| b.is_ascii_alphabetic())
                    && rest.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b'.')
                {
                    return true;
                }
            }
            Some('&') => {
                let rest = cs.as_str();
                if let Some((pr, m)) = rest.split_once('/') {
                    if !pr.is_empty()
                        && !m.is_empty()
                        && pr.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b'.')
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
/// Whether a trimmed word `w` can ever resolve in `RefIndex::refs_with`.
/// Rejects code/prose tokens like `&&`, `&str`, `&mut`, `~/path`, `##`, `>>`, `50%`, `a > b`, `foo@bar`.
#[inline]
fn is_ref_candidate(w: &str) -> bool {
    let mut chars = w.chars();
    let Some(sig) = chars.next() else { return false };
    let rest = chars.as_str();
    if !rest.starts_with(|c: char| c.is_ascii_alphanumeric()) { return false }
    match sig {
        '@' | '>' | '%' | '#' => true,
        '&' => rest.contains('/'),
        '~' => rest.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')),
        _ => false,
    }
}

/// Whether `text` has a word `refs_in` reads at all (`@bot`, `>thread`, `%project`, `#room`, `&provider/model`, `~machine`):
/// matches only sigil-prefixed candidate words, ignoring mid-word or standalone/code sigils like
/// `50%`, `a > b`, `foo@bar`, `&&`, `&str`, `~/path`, or `##`.
pub fn has_ref_word(text: &str) -> bool {
    has_ref_sigil(text) && text.split(ref_sep).map(trim_word).any(is_ref_candidate)
}

/// Compact space-separated sequence of all sigil-prefixed candidate words in `text`, in order.
/// Resolving `RefIndex::refs_in(hub, &sigil_text(text))` produces the exact same output as
/// `RefIndex::refs_in(hub, text)` (including `~machine` `initial_scope` semantics) while retaining
/// only the candidate tokens instead of the full message body.
pub(crate) fn sigil_text(text: &str) -> String {
    if !has_ref_sigil(text) { return String::new() }
    let mut out = String::new();
    for raw in text.split(ref_sep) {
        let word = skip_openers(raw);
        // Trailing punctuation cannot turn an ordinary word into a reference.
        if !matches!(word.as_bytes().first(), Some(b'@' | b'>' | b'%' | b'#' | b'&' | b'~')) { continue }
        let w = trim_end_word(word);
        if is_ref_candidate(w) {
            if !out.is_empty() {
                out.push(' ');
            }
            out.push_str(w);
        }
    }
    out
}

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
    #[test] fn a_ref_word_starts_at_a_char_boundary() {
        assert!(!has_ref_word("Привет, main"));
        assert!(!is_ref_candidate("почему?"));
        assert!(!has_ref_word("цена 50% и всё"));
        assert!(has_ref_word("Привет @bub"));
        assert!(is_ref_candidate("@bub"));
        assert!(!has_ref_word("Привет, main почему не открывается? @"));
    }

    #[test] fn compact_refs_match_the_full_word_filter() {
        for text in ["plain.", "50% a>b", "[(#room)] ~one >a @b @b", "é;&a/b,[%p] ~a. ~b",
                     "(&provider/model) #a[i] [#a[i]]", "@中文 &x && [@b]"] {
            let expected = text.split(ref_sep).map(trim_word).filter(|w| is_ref_candidate(w)).collect::<Vec<_>>().join(" ");
            assert_eq!(sigil_text(text), expected);
            assert_eq!(has_ref_word(text), !expected.is_empty());
        }
    }
    #[test] fn unicode_around_every_sigil_preserves_reference_order() {
        for word in ["Привет", "Ελλάδα", "中文", "日本語", "école", "“quotes”", "’tis", "—", "🚀"] {
            assert_eq!(sigil_text(word), "");
            for token in ["@bub", ">thread", "%project", "#room", "&provider/model", "~host-1"] {
                let text = format!("{word} {token} {word} @end");
                assert!(has_ref_word(&text));
                assert_eq!(sigil_text(&text), format!("{token} @end"));
                let bare = format!("{word} {}", token.chars().next().unwrap());
                assert!(!has_ref_word(&bare));
                assert!(sigil_text(&bare).is_empty());
            }
        }
        assert_eq!(sigil_text("é @中文 >🚀 #δ %é &α/m ~ой && 50% ~/dir"), "");
    }

    #[test] fn a_give_finds_what_it_names() {
        let l = |v: &[(&str, &str)]| v.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect::<Vec<_>>();
        let (t, p, b) = (l(&[("t1", "Fix the lamp"), ("t2-7", "Same"), ("t3-9", "Same")]), l(&[("p1", "Boards")]), l(&[("b1", "Bub")]));
        assert_eq!(give_hits("/give >fix-the-lamp, %boards and @Bub! see this", &t, &p, &b), vec![('>', "t1".into(), "Fix the lamp".into()), ('%', "p1".into(), "Boards".into()), ('@', "b1".into(), "Bub".into())]);
        assert_eq!(give_hits("/give >same-9 >same-9", &t, &p, &b), vec![('>', "t3-9".into(), "Same".into())], "a shared slug takes the tail; once");
        assert!(give_hits("/give >nothing here", &t, &p, &b).is_empty());
    }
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
    #[test] fn model_mentions_surface_versioned_claude_label_and_match_dot_or_hyphen() {
        let all = json!({
            "claude": [
                {"value": "opus", "label": "Opus 5.6 \u{b7} claude-opus-5-6", "ok": true, "why": ""},
                {"value": "sonnet", "label": "Sonnet 5 \u{b7} claude-sonnet-5", "ok": true, "why": ""},
                {"value": "haiku", "label": "Haiku 4.5 \u{b7} claude-haiku-4-5-20251001", "ok": true, "why": ""},
                {"value": "claude-sonnet-4-6", "label": "Sonnet 4.6 \u{b7} claude-sonnet-4-6", "ok": true, "why": ""},
                {"value": "claude-opus-5-5", "label": "Opus 5.5 \u{b7} From gateway", "ok": true, "why": ""},
                {"value": "claude-opus-15-6", "label": "Opus 15.6 \u{b7} claude-opus-15-6", "ok": true, "why": ""},
                {"value": "claude-opus-5-60", "label": "Opus 5.60 \u{b7} claude-opus-5-60", "ok": true, "why": ""},
                {"value": "claude-haiku-4-5-20251001", "label": "Haiku 4.5 \u{b7} Dated", "ok": true, "why": ""},
            ],
            "codex": [
                {"value": "gpt-6.1-sol", "label": "GPT-6.1-Sol \u{b7} Latest", "ok": true, "why": ""},
                {"value": "gpt-5-2025-08-07", "label": "GPT-5", "ok": true, "why": ""},
            ]
        });
        let refs = model_refs_in_catalog("compare &claude/opus and &claude/haiku", &all);
        assert_eq!(refs.len(), 2);
        assert_eq!(refs[0]["label"], "Opus 5.6");
        assert_eq!(refs[1]["label"], "Haiku 4.5");

        let words = |q: &str| model_rows_for(&all, &q.to_ascii_lowercase()).into_iter().map(|r| r["word"].as_str().unwrap().to_string()).collect::<Vec<_>>();
        // Exact alias beats prefixed historical id
        assert_eq!(words("sonnet")[0], "&claude/sonnet");
        // Version queries match across dot and hyphen, including provider-qualified & mixed case
        assert_eq!(words("5.6"), vec!["&claude/opus"]);
        assert_eq!(words("5-6"), vec!["&claude/opus"]);
        assert_eq!(words("Opus-5.6"), vec!["&claude/opus"]);
        assert_eq!(words("claude/opus-5.6"), vec!["&claude/opus"]);
        assert_eq!(words("6-1"), vec!["&codex/gpt-6.1-sol"]);
        // Date suffixes and non-matching version boundaries never trigger false positives
        assert!(words("haiku-5.2").is_empty(), "5.2 must not match 4-5-20251001");
        assert!(words("haiku-4.2").is_empty(), "4.2 must not fuzzily match 4-5-20251001");
        assert!(words("8.07").is_empty(), "ISO date 2025-08-07 is not version 8.07");
        // 6-result cap & ordering preserved
        assert_eq!(words("claude").len(), MAX);

        // Mobile/Web mentions.list parity helper
        assert!(matches_model_mention("claude/opus", "Opus 5.6 \u{b7} claude-opus-5-6", "claude/opus-5.6"));
        assert!(matches_model_mention("claude/opus", "Opus 5.6 \u{b7} claude-opus-5-6", "opus 5.6"));
        assert!(matches_model_mention("claude/opus", "Opus 5.6 \u{b7} claude-opus-5-6", "5-6"));
        assert!(!matches_model_mention("claude/haiku", "Haiku 4.5 \u{b7} claude-haiku-4-5-20251001", "haiku 5.2"));
        assert!(!matches_model_mention("claude/opus", "Opus 15.6 \u{b7} claude-opus-15-6", "opus 5.6"));
    }

    #[test]
    fn skill_token_and_offlock_rows_parity() {
        assert_eq!(skill_token_at("$", 1), Some("$"));
        assert_eq!(skill_token_at("$foo", 4), Some("$foo"));
        assert_eq!(skill_token_at("run $bar now", 8), Some("$bar"));
        assert_eq!(skill_token_at("run $bar now", 12), None);
        assert_eq!(skill_token_at("@bub", 4), None);
        assert_eq!(skill_token_at(">thread", 7), None);
        assert_eq!(skill_token_at("/help", 5), None);

        let mut st = State::new();
        assert!(st.apply(&json!({"$":"ProjectCreated","id":"p1","title":"Demo","root":"/w/nonexistent-bp-skill-parity","at":1})));
        assert!(st.apply(&json!({"$":"ThreadCreated","id":"t1","project":"p1","title":"T","env":"local","branch":"","worktree":"","provider":"claude","model":"opus","at":2})));

        let draft = "use $de";
        let caret = draft.len();
        let tok = skill_token_at(draft, caret).unwrap();
        let facts = skill_facts(&st, "t1");
        let idx = crate::agents::skills::popup_index(&facts.0);
        let offlock = skill_rows_from_index(&idx, &facts, tok);
        let sync = rows_at(&st, "t1", draft, caret);
        assert_eq!(offlock, sync, "off-lock skill_rows_from_index must match sync rows_at byte-for-byte");
    }

    #[test]
    #[ignore]
    fn bench_composer_popup_cold_cwd_state_read() {
        let base = crate::plat::tmp::dir("bp-skill-bench");
        let skills_dir = base.join(".claude").join("skills");
        let _ = std::fs::create_dir_all(&skills_dir);
        for i in 0..40usize {
            let sd = skills_dir.join(format!("skill-{i:02}"));
            let _ = std::fs::create_dir_all(&sd);
            let _ = std::fs::write(sd.join("SKILL.md"), format!("---\nname: skill-{i:02}\ndescription: Skill number {i}\n---\nBody {i}\n"));
        }
        let cwd = base.to_string_lossy().to_string();
        let mut st = State::new();
        assert!(st.apply(&json!({"$":"ProjectCreated","id":"p1","title":"Demo","root":cwd,"at":1})));
        assert!(st.apply(&json!({"$":"ThreadCreated","id":"t1","project":"p1","title":"T","env":"local","branch":"","worktree":"","provider":"claude","model":"opus","at":2})));

        let env = crate::agents::skills::Env {
            home: cwd.clone(),
            hub_home: base.join("hub"),
            kistack: None,
            codex_home: None,
        };
        let draft = "$skill-";
        let caret = draft.len();
        let iters = 20usize;

        // BEFORE: cold filesystem walk (`skills::index`) + `for_thread` + `rows` all ran inside `state.read`
        let mut before_ns = 0u128;
        for _ in 0..iters {
            let t0 = std::time::Instant::now();
            let tok = skill_token_at(draft, caret).unwrap();
            let facts = skill_facts(&st, "t1");
            let idx = crate::agents::skills::index(&env, &facts.0);
            std::hint::black_box(skill_rows_from_index(&idx, &facts, tok));
            before_ns += t0.elapsed().as_nanos();
        }

        // AFTER: only `skill_facts` runs inside `state.read`; `skills::index` + `skill_rows_from_index` run off-lock
        let mut after_lock_ns = 0u128;
        let mut after_total_ns = 0u128;
        for _ in 0..iters {
            let tok = skill_token_at(draft, caret).unwrap();
            let t0 = std::time::Instant::now();
            let facts = skill_facts(&st, "t1");
            after_lock_ns += t0.elapsed().as_nanos();
            let idx = crate::agents::skills::index(&env, &facts.0);
            std::hint::black_box(skill_rows_from_index(&idx, &facts, tok));
            after_total_ns += t0.elapsed().as_nanos();
        }

        let b_ms = before_ns as f64 / 1e6 / iters as f64;
        let al_ms = after_lock_ns as f64 / 1e6 / iters as f64;
        let at_ms = after_total_ns as f64 / 1e6 / iters as f64;
        assert!(al_ms < 0.05, "state.read hold must be < 0.05 ms, got {al_ms:.4} ms");
        eprintln!(
            "BENCH Target2 (ComposerPopup $ cold-cwd state.read hold): before={b_ms:.3}ms after_state_read={al_ms:.4}ms ({:.1}x) total_offlock={at_ms:.3}ms",
            b_ms / al_ms.max(0.00001),
        );
    }
}
