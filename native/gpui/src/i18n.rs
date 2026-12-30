//! The client's language: the catalogs `i18n/en.msg` (English, the source and the key list), `i18n/ja.msg` and `i18n/es.msg`, read once from
//! the copies compiled in, and a device-local choice (Automatic, English, 日本語, Español; Automatic follows the system language).
//!
//! Three ways in, all pure and cached:
//!   * `t(key)` / `tf(key, args)`: a message by its key, in the language in force (English when the catalog has no entry).
//!   * `tr(text)`: text written in English in the code, or sent by the hub for display, found in the catalog by its English words (an exact
//!     message, or a message with `{arguments}`, `plural` and `select` matched as a template and rendered in the language in force with what
//!     it captured). Text the catalog does not know (an agent's words, a file name, a title) comes back unchanged.
//!   * `Lang`: the choice itself, kept in `local::Local::lang` and applied with `set_choice`.
//! English is never touched: `tr` returns its argument. Only chrome goes through `tr`; content never does.
use std::{borrow::Cow, collections::HashMap, sync::{atomic::{AtomicU8, Ordering}, Mutex, OnceLock}};

pub const EN_MSG: &str = include_str!("../../../i18n/en.msg");
pub const JA_MSG: &str = include_str!("../../../i18n/ja.msg");
pub const ES_MSG: &str = include_str!("../../../i18n/es.msg");

/// The choices, as kept in the local settings file and shown in Settings: (value, catalog key of its label).
pub const CHOICES: [(&str, &str); 4] = [("auto", "settings.lang.auto"), ("en", "settings.lang.en"), ("ja", "settings.lang.ja"), ("es", "settings.lang.es")];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lang { En, Ja, Es }

// ---- the message grammar -----------------------------------------------------------------------------------------------------------------
#[derive(Clone, Debug, PartialEq)]
enum Node { Text(String), Arg(String, bool), Hash, Plural(String, Vec<(Sel, Vec<Node>)>), Select(String, Vec<(String, Vec<Node>)>) }
#[derive(Clone, Debug, PartialEq)]
enum Sel { Exact(u64), Cat(String) }

/// An argument of a message.
#[derive(Clone, Debug, PartialEq)]
pub enum Arg { Num(u64), Str(String) }
impl From<u64> for Arg { fn from(n: u64) -> Arg { Arg::Num(n) } }
impl From<usize> for Arg { fn from(n: usize) -> Arg { Arg::Num(n as u64) } }
impl From<u32> for Arg { fn from(n: u32) -> Arg { Arg::Num(n as u64) } }
impl From<i32> for Arg { fn from(n: i32) -> Arg { Arg::Num(n.max(0) as u64) } }
impl From<&str> for Arg { fn from(s: &str) -> Arg { Arg::Str(s.to_string()) } }
impl From<String> for Arg { fn from(s: String) -> Arg { Arg::Str(s) } }
impl From<&String> for Arg { fn from(s: &String) -> Arg { Arg::Str(s.clone()) } }

fn parse(src: &str) -> Vec<Node> { let c: Vec<char> = src.chars().collect(); let mut i = 0; seq(&c, &mut i, false) }
/// Nodes up to the `}` that closes the enclosing block (not consumed) or the end.
fn seq(c: &[char], i: &mut usize, nested: bool) -> Vec<Node> {
    let mut out = Vec::new(); let mut text = String::new();
    macro_rules! flush { () => { if !text.is_empty() { out.push(Node::Text(std::mem::take(&mut text))); } } }
    while *i < c.len() {
        match c[*i] {
            '}' if nested => break,
            '\\' if *i + 1 < c.len() => { *i += 1; text.push(match c[*i] { 's' => ' ', 'n' => '\n', o => o }); *i += 1; }
            '\'' => {
                if c.get(*i + 1) == Some(&'\'') { text.push('\''); *i += 2; }
                else if matches!(c.get(*i + 1), Some('{' | '}' | '#' | '|')) {
                    *i += 1; while *i < c.len() && c[*i] != '\'' { text.push(c[*i]); *i += 1; } *i += 1;
                } else { text.push('\''); *i += 1; }
            }
            '#' if nested => { flush!(); out.push(Node::Hash); *i += 1; }
            '{' => { flush!(); *i += 1; out.push(argument(c, i)); }
            ch => { text.push(ch); *i += 1; }
        }
    }
    flush!(); out
}
/// After the `{`: `name}`, `name, number}`, `name, plural, ...}` or `name, select, ...}`; leaves `i` past the closing `}`.
fn argument(c: &[char], i: &mut usize) -> Node {
    let word = |i: &mut usize| { let mut s = String::new(); while *i < c.len() && !matches!(c[*i], ',' | '}') { s.push(c[*i]); *i += 1; } s.trim().to_string() };
    let name = word(i);
    if c.get(*i) == Some(&'}') { *i += 1; return Node::Arg(name, false); }
    *i += 1; let kind = word(i);
    if kind == "number" { if c.get(*i) == Some(&',') { *i += 1; word(i); } *i += 1; return Node::Arg(name, true); }
    *i += 1; // the comma before the branches
    let (mut plural, mut select) = (Vec::new(), Vec::new());
    loop {
        while *i < c.len() && c[*i].is_whitespace() { *i += 1; }
        if *i >= c.len() || c[*i] == '}' { *i += 1; break }
        let mut sel = String::new(); while *i < c.len() && !c[*i].is_whitespace() && c[*i] != '{' { sel.push(c[*i]); *i += 1; }
        while *i < c.len() && c[*i].is_whitespace() { *i += 1; }
        if c.get(*i) != Some(&'{') { *i += 1; continue }
        *i += 1; let body = seq(c, i, true); *i += 1; // the branch's `}`
        if kind == "plural" { plural.push((match sel.strip_prefix('=').and_then(|n| n.parse().ok()) { Some(n) => Sel::Exact(n), None => Sel::Cat(sel) }, body)); } else { select.push((sel, body)); }
    }
    if kind == "plural" { Node::Plural(name, plural) } else { Node::Select(name, select) }
}

fn group(n: u64) -> String { let s = n.to_string(); let mut out = String::new(); for (k, ch) in s.chars().enumerate() { if k > 0 && (s.len() - k) % 3 == 0 { out.push(','); } out.push(ch); } out }
/// English plural categories (Japanese has only `other`; its messages say so).
fn category(n: u64) -> &'static str { if n == 1 { "one" } else { "other" } }

fn render(nodes: &[Node], args: &[(&str, Arg)], hash: Option<u64>, out: &mut String) {
    for n in nodes { match n {
        Node::Text(t) => out.push_str(t),
        Node::Hash => if let Some(h) = hash { out.push_str(&group(h)) } else { out.push('#') },
        Node::Arg(name, number) => match args.iter().find(|(k, _)| k == name).map(|(_, v)| v) {
            Some(Arg::Num(v)) => out.push_str(&if *number { group(*v) } else { v.to_string() }),
            Some(Arg::Str(s)) => out.push_str(s), None => {} },
        Node::Plural(name, branches) => {
            let v = match args.iter().find(|(k, _)| k == name).map(|(_, v)| v) { Some(Arg::Num(v)) => *v, Some(Arg::Str(s)) => s.parse().unwrap_or(0), None => 0 };
            let pick = branches.iter().find(|(s, _)| *s == Sel::Exact(v)).or_else(|| branches.iter().find(|(s, _)| *s == Sel::Cat(category(v).into()))).or_else(|| branches.iter().find(|(s, _)| *s == Sel::Cat("other".into())));
            if let Some((_, body)) = pick { render(body, args, Some(v), out); }
        }
        Node::Select(name, branches) => {
            let v = match args.iter().find(|(k, _)| k == name).map(|(_, v)| v) { Some(Arg::Str(s)) => s.clone(), Some(Arg::Num(n)) => n.to_string(), None => String::new() };
            if let Some((_, body)) = branches.iter().find(|(s, _)| *s == v).or_else(|| branches.iter().find(|(s, _)| s == "other")) { render(body, args, hash, out); }
        }
    } }
}

// ---- matching English text against a message (the reverse of render) ------------------------------------------------------------------------
type Caps = Vec<(String, Arg)>;
/// The plural a `#` belongs to: its argument's name and what its number must be for the branch it is in.
type Hash<'a> = Option<(&'a str, &'a dyn Fn(u64) -> bool)>;
/// Whether `text` is exactly what `nodes` render in English for some arguments, pushing those arguments on `caps`. Backtracking, longest number
/// and shortest capture first; `k` is what must hold of the rest (the continuation).
fn matches(nodes: &[Node], text: &str, hash: Hash, caps: &mut Caps, k: &mut dyn FnMut(&str, &mut Caps) -> bool) -> bool {
    let Some((first, rest)) = nodes.split_first() else { return k(text, caps) };
    match first {
        Node::Text(t) => text.strip_prefix(t.as_str()).map_or(false, |r| matches(rest, r, hash, caps, k)),
        Node::Hash => {
            let Some((name, want)) = hash else { return text.strip_prefix('#').map_or(false, |r| matches(rest, r, hash, caps, k)) };
            for (n, r) in number_prefix(text) { if want(n) { caps.push((name.to_string(), Arg::Num(n))); if matches(rest, r, hash, caps, k) { return true } caps.pop(); } }
            false
        }
        Node::Arg(name, true) => {
            for (n, r) in number_prefix(text) { caps.push((name.clone(), Arg::Num(n))); if matches(rest, r, hash, caps, k) { return true } caps.pop(); }
            false
        }
        Node::Arg(name, false) => {
            for end in text.char_indices().map(|(i, c)| i + c.len_utf8()) {
                caps.push((name.clone(), Arg::Str(text[..end].to_string())));
                if matches(rest, &text[end..], hash, caps, k) { return true } caps.pop();
            }
            false
        }
        Node::Plural(name, branches) => branches.iter().any(|(sel, body)| {
            let want = |n: u64| match sel { Sel::Exact(e) => n == *e, Sel::Cat(c) => c == category(n) && (c != "other" || !branches.iter().any(|(s, _)| *s == Sel::Exact(n))) };
            let mut kk = |r: &str, c: &mut Caps| matches(rest, r, hash, c, k);
            if has_hash(body) { matches(body, text, Some((name.as_str(), &want)), caps, &mut kk) }
            else {
                // a branch with no `#` (`=0 {None}`, `one {One}`) stands for its own number
                let n = match sel { Sel::Exact(e) => Some(*e), Sel::Cat(c) if c == "one" => Some(1), _ => None };
                caps.push((name.clone(), Arg::Num(n.unwrap_or(0))));
                if matches(body, text, None, caps, &mut kk) { true } else { caps.pop(); false }
            }
        }),
        Node::Select(name, branches) => branches.iter().any(|(key, body)| {
            caps.push((name.clone(), Arg::Str(key.clone())));
            let mut kk = |r: &str, c: &mut Caps| matches(rest, r, hash, c, k);
            if matches(body, text, hash, caps, &mut kk) { true } else { caps.pop(); false }
        }),
    }
}
fn has_hash(nodes: &[Node]) -> bool { nodes.iter().any(|n| match n { Node::Hash => true, Node::Plural(_, bs) => bs.iter().any(|(_, b)| has_hash(b)), Node::Select(_, bs) => bs.iter().any(|(_, b)| has_hash(b)), _ => false }) }
/// Whether `text` has the fixed parts of `nodes`, in their order: `matches` holds for no text that has not, and takes far longer to say so.
fn has_fixed(nodes: &[Node], text: &str) -> bool {
    let mut rest = text;
    if let Some(Node::Text(t)) = nodes.first() { if !text.starts_with(t.as_str()) { return false } }
    if let Some(Node::Text(t)) = nodes.last() { if !text.ends_with(t.as_str()) { return false } }
    nodes.iter().all(|n| match n { Node::Text(t) => rest.split_once(t.as_str()).map(|(_, r)| rest = r).is_some(), _ => true })
}
/// The digit run (commas allowed) at the start of `text`, with every shorter prefix too: (value, rest).
fn number_prefix(text: &str) -> impl Iterator<Item = (u64, &str)> {
    let len = text.char_indices().take_while(|(_, c)| c.is_ascii_digit() || *c == ',').last().map_or(0, |(i, _)| i + 1);
    let digits = &text[..len];
    (1..=len).rev().filter(move |n| digits.as_bytes()[n - 1].is_ascii_digit()).filter_map(move |n| digits[..n].replace(',', "").parse::<u64>().ok().map(|v| (v, &text[n..])))
}

// ---- the catalogs -------------------------------------------------------------------------------------------------------------------------
/// Keys the reverse lookup never offers: their English is a frame with a free slot that would swallow other sentences, or a word another key
/// says too and means otherwise (a Settings group's "Connect" is not the verb on a button: the nav draws its groups by key).
const NO_REVERSE: &[&str] = &["proj.addcand", "native.hub.connection", "native.task.parameter", "secret.asks", "voice.model.ready", "android.quiet.range", "gpui.settings.group.connect", "gpui.settings.group.system"];
pub struct Catalog {
    en: HashMap<String, Vec<Node>>, ja: HashMap<String, Vec<Node>>, es: HashMap<String, Vec<Node>>,
    /// English text of a message with no argument → its key.
    exact: HashMap<String, String>,
    /// Messages with arguments, the longest fixed text first (the most specific wins): key and the fixed text's length.
    templates: Vec<(String, usize)>,
}
fn entries(src: &str) -> Vec<(String, String)> {
    src.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')).filter_map(|l| l.split_once(" = ").map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))).collect()
}
fn fixed_len(nodes: &[Node]) -> usize { nodes.iter().map(|n| match n { Node::Text(t) => t.chars().count(), Node::Plural(_, bs) => bs.iter().map(|(_, b)| fixed_len(b)).min().unwrap_or(0), Node::Select(_, bs) => bs.iter().map(|(_, b)| fixed_len(b)).min().unwrap_or(0), _ => 0 }).sum() }
fn plain(nodes: &[Node]) -> Option<String> { let mut s = String::new(); for n in nodes { match n { Node::Text(t) => s.push_str(t), _ => return None } } Some(s) }

impl Catalog {
    pub fn from_all(en: &str, ja: &str, es: &str) -> Catalog {
        let en: HashMap<String, Vec<Node>> = entries(en).into_iter().map(|(k, v)| (k, parse(&v))).collect();
        let ja: HashMap<String, Vec<Node>> = entries(ja).into_iter().map(|(k, v)| (k, parse(&v))).collect();
        let es: HashMap<String, Vec<Node>> = entries(es).into_iter().map(|(k, v)| (k, parse(&v))).collect();
        let mut exact: HashMap<String, String> = HashMap::new(); let mut templates = Vec::new();
        let mut keys: Vec<&String> = en.keys().collect(); keys.sort();
        for k in keys {
            // messages too short to be anyone's sentence (`{from} to {to}`, `Add {name}`) are for `t()` by key, never for a stranger's text
            if NO_REVERSE.contains(&k.as_str()) { continue }
            match plain(&en[k]) {
                // two keys with one English text (`common.delete` and a thread's Delete): the first key in order whose Japanese is not English wins
                Some(t) => { if !t.is_empty() { exact.entry(t).or_insert_with(|| k.clone()); } }
                None => { let n = fixed_len(&en[k]); if n >= 3 { templates.push((k.clone(), n)); } }
            }
        }
        templates.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        Catalog { en, ja, es, exact, templates }
    }
    #[cfg(test)]
    pub fn keys(&self) -> Vec<&String> { let mut k: Vec<&String> = self.en.keys().collect(); k.sort(); k }
    #[cfg(test)]
    pub fn has(&self, key: &str, lang_ja: bool) -> bool { self.has_lang(key, if lang_ja { Lang::Ja } else { Lang::En }) }
    pub fn has_lang(&self, key: &str, lang: Lang) -> bool {
        match lang { Lang::Ja => self.ja.contains_key(key), Lang::Es => self.es.contains_key(key), Lang::En => self.en.contains_key(key) }
    }
    #[cfg(test)]
    pub fn message(&self, key: &str, ja: bool, args: &[(&str, Arg)]) -> Option<String> {
        self.message_in(key, if ja { Lang::Ja } else { Lang::En }, args)
    }
    pub fn message_in(&self, key: &str, lang: Lang, args: &[(&str, Arg)]) -> Option<String> {
        let nodes = match lang {
            Lang::Ja => self.ja.get(key).or_else(|| self.en.get(key))?,
            Lang::Es => self.es.get(key).or_else(|| self.en.get(key))?,
            Lang::En => self.en.get(key)?,
        };
        let mut s = String::new(); render(nodes, args, None, &mut s); Some(s)
    }
    /// The templates `text` may be a rendering of, in their order.
    fn likely<'a>(&'a self, text: &'a str) -> impl Iterator<Item = &'a String> { self.templates.iter().map(|(k, _)| k).filter(move |k| has_fixed(&self.en[*k], text)) }
    /// The key of the message that says exactly this in English, with the arguments it captured.
    pub fn find(&self, text: &str) -> Option<(String, Caps)> {
        if let Some(k) = self.exact.get(text) { return Some((k.clone(), Vec::new())) }
        for k in self.likely(text) {
            let mut caps = Caps::new();
            if matches(&self.en[k], text, None, &mut caps, &mut |rest, _| rest.is_empty()) { return Some((k.clone(), caps)) }
        }
        None
    }
    /// `find`, but a message whose key starts with `prefix` wins when several say the same English (a screen knows which of them it means).
    pub fn find_pref(&self, text: &str, prefix: &str) -> Option<(String, Caps)> {
        if let Some(k) = self.exact.get(text) { return Some((k.clone(), Vec::new())) }
        for (k, _) in self.templates.iter().filter(|(k, _)| k.starts_with(prefix) && has_fixed(&self.en[k], text)) {
            let mut caps = Caps::new();
            if matches(&self.en[k], text, None, &mut caps, &mut |rest, _| rest.is_empty()) { return Some((k.clone(), caps)) }
        }
        self.find(text)
    }
    /// `tr` for a screen that means the messages under `prefix` (`history.`, `gpui.imp.`).
    pub fn trp(text: &str, prefix: &str) -> String {
        let lang = active_lang();
        if lang == Lang::En { return text.to_string() }
        let c = catalog();
        match c.find_pref(text, prefix) { Some((k, caps)) => { let args: Vec<(&str, Arg)> = caps.iter().map(|(n, v)| (n.as_str(), v.clone())).collect(); c.message_in(&k, lang, &args).unwrap_or_else(|| text.to_string()) } None => trs(text) }
    }
    #[cfg(test)]
    pub fn japanese(&self, text: &str) -> Option<String> { self.translate_to(text, Lang::Ja) }
    pub fn translate_to(&self, text: &str, lang: Lang) -> Option<String> {
        let (k, caps) = self.find(text)?;
        let args: Vec<(&str, Arg)> = caps.iter().map(|(n, v)| (n.as_str(), v.clone())).collect();
        self.message_in(&k, lang, &args)
    }
}
pub fn catalog() -> &'static Catalog { static C: OnceLock<Catalog> = OnceLock::new(); C.get_or_init(|| Catalog::from_all(EN_MSG, JA_MSG, ES_MSG)) }

// ---- the language in force ----------------------------------------------------------------------------------------------------------------
const AUTO: u8 = 0; const EN: u8 = 1; const JA: u8 = 2; const ES: u8 = 3;
/// A test reads English unless it says otherwise (`with_lang`), whatever language the machine it runs on speaks.
static CHOICE: AtomicU8 = AtomicU8::new(if cfg!(test) { EN } else { AUTO });
#[cfg(test)]
thread_local! { static ONLY_HERE: std::cell::Cell<Option<u8>> = const { std::cell::Cell::new(None) }; }
/// Run `f` with this thread's language "en", "ja" or "es" (other test threads keep theirs).
#[cfg(test)]
pub fn with_lang<R>(lang: &str, f: impl FnOnce() -> R) -> R {
    let prev = ONLY_HERE.with(|c| c.replace(Some(match lang { "ja" => JA, "es" => ES, _ => EN })));
    if let Ok(mut c) = cache().lock() { c.clear(); }
    let r = f();
    ONLY_HERE.with(|c| c.set(prev)); if let Ok(mut c) = cache().lock() { c.clear(); }
    r
}
fn current() -> u8 {
    #[cfg(test)] if let Some(v) = ONLY_HERE.with(|c| c.get()) { return v }
    CHOICE.load(Ordering::Relaxed)
}
fn cache() -> &'static Mutex<HashMap<String, String>> { static C: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new(); C.get_or_init(Default::default) }

/// The device's choice: "auto", "en", "ja" or "es" (anything else is "auto"). Clears what was translated.
pub fn set_choice(v: &str) { CHOICE.store(match v { "en" => EN, "ja" => JA, "es" => ES, _ => AUTO }, Ordering::Relaxed); if let Ok(mut c) = cache().lock() { c.clear(); } }
/// The language currently in force: the choice, and for Automatic the system's language.
pub fn active_lang() -> Lang { match current() { JA => Lang::Ja, ES => Lang::Es, EN => Lang::En, _ => system_lang() } }
/// Whether the interface is in Japanese now.
pub fn is_ja() -> bool { active_lang() == Lang::Ja }
pub fn tag() -> &'static str { match active_lang() { Lang::Ja => "ja", Lang::Es => "es", Lang::En => "en" } }

/// Whether the system's language is Japanese or Spanish. The environment first (LC_ALL, LC_MESSAGES, LANGUAGE, LANG: Linux and a terminal start), else the
/// platform's own setting: macOS's AppleLanguages (an app started from the Dock has no LANG), Windows' user locale name.
pub fn system_lang() -> Lang {
    static S: OnceLock<Lang> = OnceLock::new();
    *S.get_or_init(|| { let s = system_language(); if language_is_ja(&s) { Lang::Ja } else if language_is_es(&s) { Lang::Es } else { Lang::En } })
}
pub fn language_is_ja(tag: &str) -> bool { let t = tag.trim().to_ascii_lowercase(); t == "ja" || t.starts_with("ja_") || t.starts_with("ja-") || t.starts_with("ja.") || t.starts_with("ja@") }
pub fn language_is_es(tag: &str) -> bool { let t = tag.trim().to_ascii_lowercase(); t == "es" || t.starts_with("es_") || t.starts_with("es-") || t.starts_with("es.") || t.starts_with("es@") }
fn system_language() -> String {
    for k in ["LC_ALL", "LC_MESSAGES", "LANGUAGE", "LANG"] {
        if let Some(v) = std::env::var_os(k).map(|v| v.to_string_lossy().to_string()).filter(|v| !v.is_empty() && v != "C" && v != "POSIX") {
            // LANGUAGE is a list ("ja:en"): its first entry
            return v.split(':').next().unwrap_or("").to_string()
        }
    }
    platform_language()
}
#[cfg(target_os = "macos")]
fn platform_language() -> String {
    // `defaults read -g AppleLanguages` prints a plist array: ( "ja-JP", "en-US" )
    std::process::Command::new("defaults").args(["read", "-g", "AppleLanguages"]).output().ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).to_string()).and_then(|s| s.split('"').nth(1).map(str::to_string)).unwrap_or_default()
}
#[cfg(target_os = "windows")]
fn platform_language() -> String {
    let mut buf = [0u16; 85];
    let n = unsafe { windows_sys::Win32::Globalization::GetUserDefaultLocaleName(buf.as_mut_ptr(), buf.len() as i32) };
    if n > 1 { String::from_utf16_lossy(&buf[..n as usize - 1]) } else { String::new() }
}
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn platform_language() -> String { String::new() }

/// A message by its key in the language in force; the key itself when the catalog has none (a test refuses that).
pub fn t(key: &str) -> String { tf(key, &[]) }
pub fn tf(key: &str, args: &[(&str, Arg)]) -> String { catalog().message_in(key, active_lang(), args).unwrap_or_else(|| key.to_string()) }

/// What a text is kept under in the cache: the text. In tests each thread may read its own language (`with_lang`) while they share the
/// cache, so there the language is part of it: one test's Spanish was another's Japanese now and then.
#[cfg(not(test))] fn cache_key(text: &str) -> Cow<'_, str> { Cow::Borrowed(text) }
#[cfg(test)] fn cache_key(text: &str) -> Cow<'_, str> { Cow::Owned(format!("{}\u{1}{text}", current())) }
/// English text, drawn in the language in force. Unknown text comes back unchanged.
pub fn tr(text: &str) -> Cow<'_, str> {
    if text.is_empty() || active_lang() == Lang::En { return Cow::Borrowed(text) }
    let key = cache_key(text);
    if let Some(hit) = cache().lock().ok().and_then(|c| c.get(&*key).cloned()) { return if hit.is_empty() { Cow::Borrowed(text) } else { Cow::Owned(hit) } }
    let out = translate(text);
    if out.is_none() { miss(text); }
    if let Ok(mut c) = cache().lock() { if c.len() > 8000 { c.clear(); } c.insert(key.into_owned(), out.clone().unwrap_or_default()); }
    match out { Some(s) => Cow::Owned(s), None => Cow::Borrowed(text) }
}
/// `tr` for places that want an owned String.
pub fn trs(text: &str) -> String { tr(text).into_owned() }
/// `BACKPLANE_GPUI_I18N_MISSES=<file>`: every English text that came to `tr` in Japanese and was not in the catalog is appended there once (a rig walks the screens
/// and reads the list; nothing is written otherwise). Words with no letter (numbers, paths) are not asked about.
fn miss(text: &str) {
    static FILE: OnceLock<Option<std::path::PathBuf>> = OnceLock::new();
    static SEEN: OnceLock<Mutex<std::collections::HashSet<String>>> = OnceLock::new();
    let Some(p) = FILE.get_or_init(|| std::env::var_os("BACKPLANE_GPUI_I18N_MISSES").filter(|v| !v.is_empty()).map(Into::into)) else { return };
    if !text.chars().any(|c| c.is_ascii_alphabetic()) || text.chars().any(|c| c as u32 >= 0x3000) { return } // (already in Japanese)
    let seen = SEEN.get_or_init(Default::default);
    if seen.lock().map_or(true, |mut s| !s.insert(text.to_string())) { return }
    use std::io::Write;
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(p) { let _ = writeln!(f, "{}", text.replace('\n', "\\n")); }
}
fn translate(text: &str) -> Option<String> {
    let lang = active_lang();
    let c = catalog();
    if let Some(s) = c.translate_to(text, lang) { return Some(s) }
    // a trailing ellipsis, colon or period the catalog's message may not carry, and the label of a count
    let t = text.trim_end_matches(['…', ':', '.', '。']);
    if t.len() != text.len() && !t.is_empty() { if let Some(s) = c.translate_to(t, lang) { return Some(format!("{s}{}", &text[t.len()..])) } }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    fn cat() -> Catalog { Catalog::from_all(EN_MSG, JA_MSG, ES_MSG) }
    #[test] fn the_real_catalogs_parse_and_the_known_words_translate() {
        let c = cat();
        assert!(c.keys().len() > 1000);
        assert_eq!(c.message("common.cancel", true, &[]).as_deref(), Some("キャンセル")); assert_eq!(c.message("common.cancel", false, &[]).as_deref(), Some("Cancel"));
        assert_eq!(c.japanese("New thread").as_deref(), Some("新しいスレッド")); assert!(c.japanese("Delete my plan?").unwrap().contains("my plan"));
        assert_eq!(c.japanese("2 threads").as_deref(), Some("スレッド2件"));
    }
    #[test] fn a_thread_that_did_not_wait_for_the_fetch_says_so_in_each_language() {
        let c = cat(); let (dated, undated) = ("Fetching origin/main took more than 2 s, so this thread starts from the copy fetched 3 h ago.", "Fetching origin/main took more than 2 s, so this thread starts from the last fetched copy.");
        for (l, a, b) in [(Lang::Ja, "origin/main の取得に2秒以上かかったため、このスレッドは3 h前に取得した内容から始めます。", "origin/main の取得に2秒以上かかったため、このスレッドは最後に取得した内容から始めます。"),
            (Lang::Es, "Obtener origin/main tardó más de 2 s, así que este hilo empieza con la copia obtenida hace 3 h.", "Obtener origin/main tardó más de 2 s, así que este hilo empieza con la última copia obtenida.")] {
            assert_eq!((c.translate_to(dated, l).as_deref(), c.translate_to(undated, l).as_deref()), (Some(a), Some(b)));
        }
    }
    #[test] fn parts_a_review_could_not_check_are_said_in_each_language() {
        let c = cat();
        for (why, ja, es) in [("the service did not answer", "部品サービスが応答しませんでした", "el servicio no respondió"), ("the service is busy", "部品サービスが混み合っています", "el servicio está ocupado"),
            ("the service refused", "部品サービスに拒否されました", "el servicio rechazó la consulta"), ("the service did not answer in time", "部品サービスの応答が間に合いませんでした", "el servicio no respondió a tiempo")] {
            let line = format!("Parts not checked: {why}, 11 of 12 lines. This matters only if the fab places the parts.");
            assert_eq!(c.translate_to(&line, Lang::Ja).as_deref(), Some(format!("部品は未確認です：{ja}（12行中11行）。製造元が部品を実装する場合にだけ関係します。").as_str()));
            assert_eq!(c.translate_to(&line, Lang::Es).as_deref(), Some(format!("Piezas sin comprobar: {es}, 11 de 12 líneas. Solo importa si el fabricante monta las piezas.").as_str()));
        }
    }
    /// What became of a Send, the hub's line in the buy thread (settings/order.rs, order_files.rs): as it writes them.
    #[test] fn what_became_of_an_orders_files_is_said_in_each_language() {
        let c = cat();
        for (key, en) in [("sent", "Sent for a quote: 1 file from mfg/1"), ("sent", "Sent for a quote: 12 files from mfg/20261229-0101"),
            ("changed", "Not sent: in mfg/1 these files are no longer as you approved them: b/bom.csv, b/a.drl."), ("changed.more", "Not sent: in mfg/1 these files are no longer as you approved them: 1.drl, 2.drl, 3.drl, 4.drl, 5.drl and 2 more."),
            ("space", "Not sent: there is not enough space on the disk for a private copy of the files (65 MB needed, 3 MB free)."), ("copy", "Not sent: a file could not be copied for sending: a.drl could not be read (Permission denied (os error 13))."),
            ("old", "Not sent: an earlier Backplane asked you, and it did not note what is in the files. A new question is needed."), ("check", "Not sent: the last check of the files found a problem: b: ungrouped BOM."),
            ("stopped", "Not sent: Backplane was stopped after you pressed Send and before the files went out."), ("lost", "Not sent: Backplane no longer has the list of files you approved."), ("unreached", "Not sent: the order server could not be reached."),
            ("refused", "Not sent for a quote: the order server did not take the files: unknown file type."),
            ("chosen", "Chosen: Assemble 3 of 5, 2 come bare · $1,047.42 · about 8 days"), ("nochoice", "This quote can no longer be chosen from. A new quote is needed."),
            ("unchosen", "Your choice was not sent: the order server could not be reached. Choose again below."),
            ("unclear", "It is not known whether the order server took the files: no clear answer came back. Nothing was ordered or charged. If it did, Backplane cannot look that quote up; ask for a new quote here when you want one.")] {
            assert_eq!(c.find(en).map(|f| f.0), Some(format!("order.note.{key}")), "{en}");
            for l in [Lang::Ja, Lang::Es] { let t = c.translate_to(en, l).unwrap(); assert_ne!(t, en); assert!(!t.contains('{'), "{t}"); }
        }
        assert_eq!(c.translate_to("Sent for a quote: 2 files from mfg/1", Lang::Es).as_deref(), Some("Enviado para presupuesto: 2 archivos de mfg/1"));
        assert_eq!(c.translate_to("Not sent: in mfg/1 these files are no longer as you approved them: b/bom.csv.", Lang::Ja).as_deref(), Some("送信していません：mfg/1 の次のファイルは、承認したときの内容と異なります：b/bom.csv。"));
    }
    /// The Accounts page's words made by the hub: a limit's bar in its three forms with more than a share, and the Google card's paragraph and button.
    #[test] fn the_accounts_page_words_from_the_hub_have_a_message_in_each_language() {
        let c = cat();
        for (en, ja, es) in [
            ("34% used · resets Dec 30 06:07", "34%使用 · Dec 30 06:07にリセット", "34% usado · reinicio Dec 30 06:07"),
            ("34% used (last reading)", "34%使用（前回の値）", "34% usado (última lectura)"),
            ("34% used · resets 21:24 (last reading)", "34%使用 · 21:24にリセット（前回の値）", "34% usado · reinicio 21:24 (última lectura)"),
            ("Add Google account", "Googleアカウントを追加", "Añadir cuenta de Google"),
            ("Bots use only the accounts allowed them here. Sending mail and changing the calendar always ask you first.", "ボットが使うのは、ここで許可されたアカウントだけです。メールの送信とカレンダーの変更は、必ず先に確認を求めます。",
                "Los bots solo usan las cuentas que se les permiten aquí. Antes de enviar correo o cambiar el calendario, siempre te piden permiso."),
        ] { assert_eq!((c.translate_to(en, Lang::Ja).as_deref(), c.translate_to(en, Lang::Es).as_deref()), (Some(ja), Some(es)), "{en}"); }
    }
    /// The hub's words for a project's folder that does not answer, as Diff, the history's bar and Files show them.
    #[test] fn a_folder_that_does_not_answer_is_said_in_each_language() {
        let c = cat(); let said = "This project's folder does not answer: /mnt/usb/a. b. Is its drive connected?";
        assert_eq!(c.translate_to(said, Lang::Ja).as_deref(), Some("このプロジェクトのフォルダーが応答しません: /mnt/usb/a. b。ドライブは接続されていますか？"));
        assert_eq!(c.translate_to(said, Lang::Es).as_deref(), Some("La carpeta de este proyecto no responde: /mnt/usb/a. b. ¿Está conectada su unidad?"));
    }
    /// The release check: every English message has a Japanese and Spanish one with the same arguments, and no translation is left over.
    #[test] fn every_key_has_a_japanese_and_spanish_entry_and_the_same_arguments() {
        let en = entries(EN_MSG);
        let enm: HashMap<&String, &String> = en.iter().map(|(k, v)| (k, v)).collect();
        let mut bad = Vec::new();
        for (lang, src) in [("Japanese", JA_MSG), ("Spanish", ES_MSG)] {
            let cat = entries(src);
            let cm: HashMap<&String, &String> = cat.iter().map(|(k, v)| (k, v)).collect();
            for (k, v) in &en {
                match cm.get(k) {
                    None => bad.push(format!("{k}: no {lang}")),
                    Some(t) => { let (a, b) = (names(&parse(v)), names(&parse(t))); if a != b { bad.push(format!("{k}: arguments {a:?} in English, {b:?} in {lang}")); } }
                }
            }
            for (k, _) in &cat { if !enm.contains_key(k) { bad.push(format!("{k}: {lang} without English")); } }
        }
        assert!(bad.is_empty(), "{}", bad.join("\n"));
    }
    /// `find` without the quick look at the fixed parts.
    fn find_all(c: &Catalog, text: &str, prefix: &str) -> Option<(String, Caps)> {
        if let Some(k) = c.exact.get(text) { return Some((k.clone(), Vec::new())) }
        c.templates.iter().filter(|(k, _)| k.starts_with(prefix)).find_map(|(k, _)| { let mut caps = Caps::new(); matches(&c.en[k], text, None, &mut caps, &mut |rest, _| rest.is_empty()).then(|| (k.clone(), caps)) })
    }
    /// The arguments of a message, every one with a value made of `n`; a select takes its `n`th branch.
    fn values<'a>(nodes: &'a [Node], n: usize, out: &mut Vec<(&'a str, Arg)>) {
        for x in nodes { match x {
            Node::Arg(a, true) => out.push((a, Arg::Num([0, 1, 2, 1234567][n % 4]))),
            Node::Arg(a, false) => out.push((a, Arg::Str(["main.rs", "the reset pin, 3", "日本 é", "1,234 of 5: a…"][n % 4].into()))),
            Node::Plural(a, bs) => { out.push((a, Arg::Num([0, 1, 2, 37][n % 4]))); for (_, b) in bs { values(b, n, out) } }
            Node::Select(a, bs) => { out.push((a, Arg::Str(bs[n % bs.len()].0.clone()))); for (_, b) in bs { values(b, n, out) } }
            _ => {}
        } }
    }
    #[test] fn a_quick_look_at_the_fixed_parts_changes_no_answer() {
        let c = cat(); let next = std::sync::atomic::AtomicUsize::new(0);
        let count = std::sync::atomic::AtomicUsize::new(0); let found = std::sync::atomic::AtomicUsize::new(0);
        std::thread::scope(|s| for _ in 0..8 { s.spawn(|| loop {
            let i = next.fetch_add(1, Ordering::Relaxed);
            let Some((k, _)) = c.templates.get(i) else { break };
            let mut texts = Vec::new();
            for n in 0..4 { let mut args = Vec::new(); values(&c.en[k], n, &mut args); let mut t = String::new(); render(&c.en[k], &args, None, &mut t); texts.push(t); }
            // and near misses: a letter less at each end, one changed in the middle, the halves the other way round, words before and after
            let t: Vec<char> = texts[i % 4].chars().collect();
            if t.len() > 2 {
                let str = |c: &[char]| c.iter().collect::<String>(); let half = t.len() / 2;
                let mut changed = t.clone(); changed[half] = '~';
                texts.extend([str(&t[1..]), str(&t[..t.len() - 1]), str(&changed), str(&t[half..]) + &str(&t[..half]), format!("So {}", str(&t)), format!("{} so.", str(&t))]);
            }
            for t in &texts {
                let want = find_all(&c, t, "");
                assert_eq!(c.find(t), want, "{t:?}");
                assert_eq!(c.find_pref(t, "gpui."), find_all(&c, t, "gpui.").or_else(|| want.clone()), "{t:?}");
                count.fetch_add(1, Ordering::Relaxed); if want.is_some() { found.fetch_add(1, Ordering::Relaxed); }
            }
        }); });
        let (count, found) = (count.into_inner(), found.into_inner());
        println!("{count} texts, {found} found");
        assert!(count > 9 * c.templates.len() && found >= 4 * c.templates.len() && found < count);
    }
    #[test] fn few_templates_are_tried_on_a_text() {
        let c = cat();
        let long: String = "Error: could not read the file src/main.rs, line 12 (it is not there); tried again in 3 s. ".chars().cycle().take(1600).collect();
        for t in ["Fix the reset pin on the board", "Reading src/screens/timeline.rs", &long] {
            let n = c.likely(t).count();
            println!("{n} of {} templates for {} bytes", c.templates.len(), t.len());
            assert!(n * 5 <= c.templates.len(), "{n} templates tried on {:?}", &t[..30]);
        }
    }
    fn names(nodes: &[Node]) -> std::collections::BTreeSet<String> {
        let mut s = std::collections::BTreeSet::new();
        for n in nodes { match n { Node::Arg(a, _) => { s.insert(a.clone()); } Node::Plural(a, bs) => { s.insert(a.clone()); for (_, b) in bs { s.extend(names(b)); } } Node::Select(a, bs) => { s.insert(a.clone()); for (_, b) in bs { s.extend(names(b)); } } _ => {} } }
        s
    }
}
