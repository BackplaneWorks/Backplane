//! The Diff page as every client draws it: the hub reads the diff once and says, for each line, its numbers, its colours (the words
//! of the language, and the part of the line that changed against the line it replaced), whether it is staged, which hunk it is in and
//! what may be done to that hunk, and which comments sit on it. A client lays the rows out (one column or two) and draws them; it does
//! not read a diff, compare words or know a language. Pure: the git calls are in files/hunks.rs.
use super::hunks::{self, FileDiff, Parsed, Scope};
use super::kicad::review as rv;
use serde_json::{json, Value};
use std::collections::{BTreeSet, HashMap};

// ---- the words of a language ----

#[derive(Clone, Copy, PartialEq, Debug)]
enum Lang { C, Hash, Dash, Css, Markup, Json, Md, Plain }
/// What a file's name says about its text: the family, whether `'...'` is a string of any length (not a character or a lifetime), whether `` `...` `` is one.
fn lang_of(path: &str) -> (Lang, bool, bool) {
    let name = path.rsplit('/').next().unwrap_or(path); let lower = name.to_ascii_lowercase();
    let ext = lower.rsplit_once('.').map_or("", |x| x.1);
    match ext {
        "rs" | "c" | "h" | "cc" | "cpp" | "cxx" | "hpp" | "hh" | "cs" | "java" | "kt" | "kts" | "swift" | "zig" | "scala" | "m" | "mm" | "ino" | "glsl" | "wgsl" | "proto" => (Lang::C, false, false),
        "go" => (Lang::C, false, true),
        "js" | "jsx" | "ts" | "tsx" | "mjs" | "cjs" | "mts" | "cts" => (Lang::C, true, true),
        "php" | "dart" | "groovy" | "gradle" => (Lang::C, true, false),
        "py" | "pyi" | "sh" | "bash" | "zsh" | "fish" | "rb" | "pl" | "r" | "toml" | "yaml" | "yml" | "ini" | "cfg" | "conf" | "mk" | "cmake" | "tf" | "nix" | "ps1" | "env" | "properties" | "gitignore" | "dockerfile" => (Lang::Hash, true, false),
        "sql" | "lua" | "hs" | "elm" | "vhd" | "vhdl" | "ada" => (Lang::Dash, true, false),
        "css" | "scss" | "less" => (Lang::Css, true, false),
        "html" | "htm" | "xml" | "svg" | "vue" | "svelte" | "plist" | "xib" | "storyboard" => (Lang::Markup, true, false),
        "json" | "jsonc" | "json5" | "ipynb" | "webmanifest" => (Lang::Json, false, false),
        "md" | "markdown" | "mdx" => (Lang::Md, false, false),
        _ => match lower.as_str() { "makefile" | "dockerfile" | "gemfile" | "rakefile" | "justfile" | ".gitignore" | ".env" => (Lang::Hash, true, false), _ => (Lang::Plain, false, false) },
    }
}
const KW_C: &[&str] = &["fn", "let", "mut", "pub", "use", "mod", "struct", "enum", "impl", "trait", "for", "while", "loop", "if", "else", "match", "return", "break", "continue", "const", "static", "async", "await", "move", "ref", "self", "Self", "super", "crate", "where", "type", "unsafe", "dyn", "as", "in", "true", "false", "null", "nil",
    "var", "val", "fun", "class", "interface", "object", "extends", "implements", "import", "export", "from", "default", "function", "new", "delete", "typeof", "instanceof", "void", "this", "throw", "throws", "try", "catch", "finally", "switch", "case", "do", "goto", "int", "long", "short", "char", "float", "double", "bool", "boolean", "unsigned", "signed",
    "package", "func", "defer", "go", "chan", "map", "range", "select", "typedef", "union", "sizeof", "namespace", "using", "template", "public", "private", "protected", "internal", "override", "virtual", "abstract", "final", "inline", "extern", "volatile", "guard", "lazy", "weak", "init", "deinit", "protocol", "extension", "when", "is", "sealed", "data", "companion", "suspend", "yield", "nullptr", "undefined", "of", "readonly", "declare", "keyof", "satisfies", "u8", "u16", "u32", "u64", "i8", "i16", "i32", "i64", "f32", "f64", "usize", "isize", "str", "string", "number", "any", "never", "unknown", "auto", "explicit", "operator", "friend", "constexpr", "noexcept", "include", "define", "ifdef", "ifndef", "endif", "pragma"];
const KW_HASH: &[&str] = &["def", "class", "import", "from", "as", "if", "elif", "else", "for", "while", "return", "yield", "try", "except", "finally", "raise", "with", "lambda", "pass", "break", "continue", "in", "is", "not", "and", "or", "None", "True", "False", "self", "async", "await", "global", "nonlocal", "assert", "del", "then", "fi", "do", "done", "case", "esac", "function", "local", "export", "echo", "exit", "set", "unset", "source", "alias", "end", "begin", "require", "module", "elsif", "unless", "until", "true", "false", "null", "yes", "no", "on", "off"];
const KW_DASH: &[&str] = &["select", "from", "where", "insert", "into", "values", "update", "set", "delete", "create", "table", "index", "drop", "alter", "join", "left", "right", "inner", "outer", "on", "group", "by", "order", "limit", "and", "or", "not", "null", "as", "local", "function", "end", "then", "if", "else", "elseif", "return", "for", "while", "do", "in", "nil", "true", "false", "primary", "key", "unique", "default", "begin", "commit", "module", "import", "data", "type", "let", "case", "of"];
const KW_JSON: &[&str] = &["true", "false", "null"];

/// The colour classes: 0 plain, 1 keyword, 2 string, 3 comment, 4 number, 5 type (or a key), 6 a function's name. A changed word adds CHANGED.
pub const CHANGED: u8 = 8;
fn word(c: char) -> bool { c.is_alphanumeric() || c == '_' }
/// One line's class for each character; `block`: whether a block comment is open before it (and, on return, after it).
fn lex(lang: (Lang, bool, bool), l: &[char], block: &mut bool) -> Vec<u8> {
    let (lang, long_single, backtick) = lang;
    let mut out = vec![0u8; l.len()];
    if lang == Lang::Plain { return out }
    if lang == Lang::Md {
        let first = l.iter().position(|c| !c.is_whitespace()).unwrap_or(l.len());
        let fence = l[first..].starts_with(&['`', '`', '`']) || l[first..].starts_with(&['~', '~', '~']);
        if fence { *block = !*block; out.fill(3); } else if *block { out.fill(2) } else if l.get(first) == Some(&'#') { out.fill(1) }
        return out
    }
    let (open, close): (&[char], &[char]) = match lang { Lang::Markup => (&['<', '!', '-', '-'], &['-', '-', '>']), Lang::C | Lang::Css => (&['/', '*'], &['*', '/']), _ => (&[], &[]) };
    let kws: &[&str] = match lang { Lang::C => KW_C, Lang::Hash => KW_HASH, Lang::Dash => KW_DASH, Lang::Json => KW_JSON, _ => &[] };
    let mut i = 0;
    while i < l.len() {
        if *block {
            let end = (i..l.len()).find(|&j| l[j..].starts_with(close)).map(|j| j + close.len());
            let to = end.unwrap_or(l.len()); out[i..to].fill(3); *block = end.is_none(); i = to; continue
        }
        let c = l[i];
        if !open.is_empty() && l[i..].starts_with(open) { *block = true; out[i..i + open.len()].fill(3); i += open.len(); continue }
        let line_comment = match lang {
            Lang::C => l[i..].starts_with(&['/', '/']),
            Lang::Hash => c == '#' && (i == 0 || l[i - 1].is_whitespace()),
            Lang::Dash => l[i..].starts_with(&['-', '-']),
            _ => false,
        };
        if line_comment { out[i..].fill(3); break }
        if c == '"' || (c == '\'' && (long_single || lang != Lang::C)) || (c == '`' && backtick) {
            let mut j = i + 1;
            while j < l.len() && l[j] != c { if l[j] == '\\' { j += 1 } j += 1 }
            let to = (j + 1).min(l.len());
            // a JSON string before a colon is a key
            let key = lang == Lang::Json && l[to..].iter().find(|x| !x.is_whitespace()) == Some(&':');
            out[i..to].fill(if key { 5 } else { 2 }); i = to; continue
        }
        if c == '\'' {
            // a character ('a', '\n', '\u{1F600}'), never a lifetime ('a in <'a>)
            let end = if l.get(i + 1) == Some(&'\\') { (i + 2..l.len().min(i + 12)).find(|&j| l[j] == '\'') } else if l.get(i + 2) == Some(&'\'') { Some(i + 2) } else { None };
            if let Some(e) = end { out[i..=e].fill(2); i = e + 1; continue }
            i += 1; continue
        }
        if c.is_ascii_digit() && (i == 0 || !word(l[i - 1])) {
            let mut j = i + 1;
            while j < l.len() && (word(l[j]) || (l[j] == '.' && l.get(j + 1).map_or(false, |x| x.is_ascii_digit()))) { j += 1 }
            out[i..j].fill(4); i = j; continue
        }
        if word(c) {
            let mut j = i + 1; while j < l.len() && word(l[j]) { j += 1 }
            let w: String = l[i..j].iter().collect();
            let next = l[j..].iter().find(|x| !x.is_whitespace()).copied();
            let cls = if kws.contains(&w.as_str()) || (lang == Lang::Dash && kws.contains(&w.to_ascii_lowercase().as_str())) { 1 }
                // a key of a TOML, YAML or ini line; a CSS property
                else if matches!(lang, Lang::Hash | Lang::Css) && l[..i].iter().all(|x| x.is_whitespace() || *x == '-') && matches!(next, Some(':' | '=')) { 5 }
                else if lang == Lang::Markup && i > 0 && (l[i - 1] == '<' || l[i - 1] == '/') { 1 }
                else if next == Some('(') && l.get(j) == Some(&'(') { 6 }
                else if lang == Lang::C && c.is_uppercase() { 5 }
                else { 0 };
            out[i..j].fill(cls); i = j; continue
        }
        i += 1;
    }
    out
}

// ---- the words that changed ----

fn tokens(l: &[char]) -> Vec<(usize, usize)> {
    let (mut v, mut i) = (vec![], 0);
    while i < l.len() {
        let mut j = i + 1;
        if word(l[i]) { while j < l.len() && word(l[j]) { j += 1 } } else if l[i].is_whitespace() { while j < l.len() && l[j].is_whitespace() { j += 1 } }
        v.push((i, j)); i = j;
    }
    v
}
/// A removed line and the added line that replaced it: which characters of each are not in the other (by words). None when the two share
/// too little for the marks to help (the whole line is coloured as removed or added anyway), or are too long to compare.
fn word_marks(a: &[char], b: &[char]) -> Option<(Vec<bool>, Vec<bool>)> {
    let (ta, tb) = (tokens(a), tokens(b));
    let same = |x: (usize, usize), y: (usize, usize)| a[x.0..x.1] == b[y.0..y.1];
    let mut pre = 0; while pre < ta.len() && pre < tb.len() && same(ta[pre], tb[pre]) { pre += 1 }
    let mut suf = 0; while suf < ta.len() - pre && suf < tb.len() - pre && same(ta[ta.len() - 1 - suf], tb[tb.len() - 1 - suf]) { suf += 1 }
    let (ma, mb) = (&ta[pre..ta.len() - suf], &tb[pre..tb.len() - suf]);
    if ma.len() * mb.len() > 60_000 { return None }
    // the longest common run of words in the middle
    let (n, m) = (ma.len(), mb.len());
    let mut t = vec![0u16; (n + 1) * (m + 1)];
    for i in (0..n).rev() { for j in (0..m).rev() { t[i * (m + 1) + j] = if same(ma[i], mb[j]) { t[(i + 1) * (m + 1) + j + 1] + 1 } else { t[(i + 1) * (m + 1) + j].max(t[i * (m + 1) + j + 1]) } } }
    let (mut ka, mut kb) = (vec![true; a.len()], vec![true; b.len()]);
    for x in ta[..pre].iter().chain(&ta[ta.len() - suf..]) { ka[x.0..x.1].fill(false) }
    for x in tb[..pre].iter().chain(&tb[tb.len() - suf..]) { kb[x.0..x.1].fill(false) }
    let (mut i, mut j) = (0, 0);
    while i < n && j < m {
        if same(ma[i], mb[j]) { ka[ma[i].0..ma[i].1].fill(false); kb[mb[j].0..mb[j].1].fill(false); i += 1; j += 1 }
        else if t[(i + 1) * (m + 1) + j] >= t[i * (m + 1) + j + 1] { i += 1 } else { j += 1 }
    }
    // what the two lines share, blanks aside: under a third of the shorter line, they are two different lines
    let kept = |l: &[char], k: &[bool]| l.iter().zip(k).filter(|(c, k)| !**k && !c.is_whitespace()).count();
    let solid = |l: &[char]| l.iter().filter(|c| !c.is_whitespace()).count();
    let (shared, least) = (kept(a, &ka).min(kept(b, &kb)), solid(a).min(solid(b)));
    if least == 0 || shared * 3 < least { return None }
    if !ka.contains(&true) && !kb.contains(&true) { return None }
    Some((ka, kb))
}
/// A line's runs of one class, as `[[class, text], ...]`; None for a line that is all plain (the client draws its text).
fn runs(l: &[char], cls: &[u8], changed: Option<&[bool]>) -> Option<Value> {
    let at = |i: usize| cls[i] | if changed.map_or(false, |c| c[i]) { CHANGED } else { 0 };
    if l.is_empty() || (0..l.len()).all(|i| at(i) == 0) { return None }
    let (mut v, mut s) = (vec![], 0);
    for i in 1..=l.len() { if i == l.len() || at(i) != at(s) { v.push(json!([at(s), l[s..i].iter().collect::<String>()])); s = i } }
    Some(Value::Array(v))
}

// ---- the page ----

/// The rows one page carries (session/pages.rs DIFF_ROWS: what a client takes in one frame) and the text they may hold.
pub const ROWS: usize = 2500;
pub const BYTES: usize = 300_000;
/// A line longer than this is shown cut (a minified bundle on one line), and not coloured.
pub const COLS: usize = 2000;

pub struct Opts<'a> { pub scope: Scope, pub context: u64, pub none: &'a str, pub counts: (usize, usize), pub undo: &'a str }

fn acts_of(scope: Scope, staged: &str) -> Vec<&'static str> {
    match scope {
        Scope::Unstaged => vec!["stage", "discard"],
        Scope::Staged => vec!["unstage"],
        Scope::Thread => match staged { "all" => vec!["unstage", "discard"], "some" => vec!["stage", "unstage", "discard"], _ => vec!["stage", "discard"] },
    }
}
fn state_of(c: &rv::Comment) -> &'static str { if c.resolved { "resolved" } else if c.held { "held" } else { "open" } }
fn comment_json(all: &[rv::Comment], c: &rv::Comment, placed: bool) -> Value {
    let k = &c.anchor.code;
    json!({"id": c.id, "file": c.anchor.file, "side": k.side, "l0": k.l0, "l1": k.l1, "place": rv::code_place(&c.anchor), "text": c.text, "by": c.by, "at": c.at, "state": state_of(c), "placed": placed,
        "hunk": k.hunk, "snip": k.snip, "replies": rv::replies(all, &c.id).iter().map(|r| json!({"id": r.id, "text": r.text, "by": r.by, "at": r.at})).collect::<Vec<_>>()})
}

/// The page: `shown` is the scope's diff, `staged` (since the thread began) the staged lines of each hunk by file, `comments` the
/// thread's folded review comments (the code ones are placed; the rest are not this page's).
pub fn page(shown: &Parsed, staged: Option<&HashMap<String, Vec<BTreeSet<usize>>>>, comments: &[rv::Comment], o: &Opts) -> Value {
    let code: Vec<&rv::Comment> = comments.iter().filter(|c| c.parent.is_empty() && rv::is_code(c)).collect();
    let held = code.iter().filter(|c| c.held && !c.resolved).count();
    let open = code.iter().filter(|c| !c.held && !c.resolved).count();
    let scopes = json!([{"id": "thread", "label": "Thread", "n": Value::Null}, {"id": "unstaged", "label": "Unstaged", "n": o.counts.0}, {"id": "staged", "label": "Staged", "n": o.counts.1}]);
    let base = |summary: String, files: Vec<Value>, cs: Vec<Value>| json!({"summary": summary, "files": files, "scope": o.scope.name(), "scopes": scopes, "context": hunks::context_of(o.context), "comments": cs, "held": held, "open": open, "undo": o.undo, "rev": 2});
    if !o.none.is_empty() { return base(format!("{} is not a git repository, so there is nothing to compare this thread's files with.", o.none), vec![], vec![]) }
    let (mut rows_left, mut bytes_left) = (ROWS, BYTES);
    let (mut total_add, mut total_del) = (0usize, 0usize);
    let mut placed: Vec<String> = vec![];
    let mut files = Vec::with_capacity(shown.files.len());
    for f in &shown.files {
        let ids = hunks::hunk_ids(f);
        let marks = staged.and_then(|m| m.get(&f.new));
        let count = |c: u8| f.hunks.iter().flat_map(|h| &h.body).filter(|l| l.first() == Some(&c)).count();
        let (mut add, mut del) = (count(b'+'), count(b'-'));
        let big = hunks::too_big(f);
        if let Some((a, d)) = big { add = a; del = d }
        total_add += add; total_del += del;
        let n_rows: usize = f.hunks.iter().map(|h| h.body.len() + 1).sum();
        let n_bytes: usize = f.hunks.iter().flat_map(|h| &h.body).map(|l| l.len() + 24).sum();
        let moved = matches!(f.status, "renamed" | "copied");
        let mut file = json!({"name": f.new, "from": if moved { f.old.as_str() } else { "" }, "status": f.status, "add": add, "del": del, "binary": f.binary});
        // a whole file may be staged or unstaged whatever it holds; its lines discarded only when it has lines
        let whole: Vec<&str> = if moved { vec![] } else { acts_of(o.scope, "some").into_iter().filter(|a| *a != "discard" || (!f.binary && big.is_none() && !f.hunks.is_empty())).filter(|a| o.scope != Scope::Thread || *a == "discard").collect() };
        file["acts"] = json!(whole);
        if big.is_some() || (n_rows > rows_left && n_rows > 2) || n_bytes > bytes_left {
            file["big"] = json!(true);
            file["lines"] = json!([{"k": 3, "t": format!("\\ Too big to show here: +{add} -{del} lines"), "o": "", "n": ""}]);
            files.push(file); continue
        }
        rows_left = rows_left.saturating_sub(n_rows); bytes_left = bytes_left.saturating_sub(n_bytes);
        let lang = lang_of(&f.new);
        let mine: Vec<&&rv::Comment> = code.iter().filter(|c| c.anchor.file == f.new || (!f.old.is_empty() && c.anchor.file == f.old && c.anchor.code.side == "old")).collect();
        let mut lines: Vec<Value> = Vec::with_capacity(n_rows);
        let (mut all_staged, mut any_staged, mut any_change) = (true, false, false);
        let (mut block_old, mut block_new) = (false, false);
        for (hi, h) in f.hunks.iter().enumerate() {
            let hm = marks.and_then(|m| m.get(hi));
            let changes = hunks::change_lines(h);
            let n_staged = hm.map_or(0, |s| changes.iter().filter(|i| s.contains(i)).count());
            let st = if changes.is_empty() || n_staged == 0 { "none" } else if n_staged == changes.len() { "all" } else { "some" };
            if !changes.is_empty() { any_change = true; all_staged &= st == "all"; any_staged |= st != "none" }
            let header = String::from_utf8_lossy(&h.header).into_owned();
            let mut head = json!({"k": 4, "t": header, "o": "", "n": "", "h": ids[hi], "a": if moved || f.binary { vec![] } else { acts_of(o.scope, st) }});
            if o.scope == Scope::Thread { head["st"] = json!(st) }
            lines.push(head);
            // the line each removed line was replaced by, and the other way: the i-th of a run of removals with the i-th of the additions after it
            let text: Vec<Vec<char>> = h.body.iter().map(|l| String::from_utf8_lossy(&l[1.min(l.len())..]).chars().collect()).collect();
            let mut marks_of: HashMap<usize, Vec<bool>> = HashMap::new();
            let mut i = 0;
            while i < h.body.len() {
                if h.body[i].first() != Some(&b'-') { i += 1; continue }
                let d0 = i; while i < h.body.len() && matches!(h.body[i].first(), Some(b'-' | b'\\')) { i += 1 }
                let a0 = i; while i < h.body.len() && matches!(h.body[i].first(), Some(b'+' | b'\\')) { i += 1 }
                let dels: Vec<usize> = (d0..a0).filter(|x| h.body[*x].first() == Some(&b'-')).collect();
                let adds: Vec<usize> = (a0..i).filter(|x| h.body[*x].first() == Some(&b'+')).collect();
                for (d, a) in dels.iter().zip(&adds) {
                    if text[*d].len() > COLS || text[*a].len() > COLS { continue }
                    if let Some((ka, kb)) = word_marks(&text[*d], &text[*a]) { marks_of.insert(*d, ka); marks_of.insert(*a, kb); }
                }
            }
            let (mut ol, mut nl) = (h.o, h.n);
            for (i, l) in h.body.iter().enumerate() {
                let c = l.first().copied().unwrap_or(b' ');
                if c == b'\\' { lines.push(json!({"k": 3, "t": String::from_utf8_lossy(l), "o": "", "n": "", "i": i})); continue }
                let k = match c { b'+' => 1, b'-' => 2, _ => 0 };
                let long = text[i].len() > COLS;
                let chars: &[char] = if long { &text[i][..COLS] } else { &text[i] };
                let cls = if long { vec![0; chars.len()] } else { match k { 2 => lex(lang, chars, &mut block_old), 1 => lex(lang, chars, &mut block_new), _ => { let v = lex(lang, chars, &mut block_new); block_old = block_new; v } } };
                let mut t: String = chars.iter().collect(); if long { t.push('…') }
                let (os, ns) = (if k == 1 { String::new() } else { ol.to_string() }, if k == 2 { String::new() } else { nl.to_string() });
                let mut row = json!({"k": k, "t": t, "o": os, "n": ns, "i": i});
                if let Some(g) = runs(chars, &cls, marks_of.get(&i).map(Vec::as_slice)) { row["g"] = g }
                if k != 0 && hm.map_or(false, |s| s.contains(&i)) { row["s"] = json!(true) }
                // the comments whose last line this is: a removed line by the old side's number, the rest by the new side's
                let here: Vec<&str> = mine.iter().filter(|m| { let a = &m.anchor.code; a.l1 > 0 && if a.side == "old" { k != 1 && a.l1 as usize == ol } else { k != 2 && a.l1 as usize == nl } }).map(|m| m.id.as_str()).collect();
                if !here.is_empty() { placed.extend(here.iter().map(|s| s.to_string())); row["c"] = json!(here) }
                if k != 1 { ol += 1 } if k != 2 { nl += 1 }
                lines.push(row);
            }
        }
        if o.scope == Scope::Thread { file["st"] = json!(if !any_change || !any_staged { "none" } else if all_staged { "all" } else { "some" }) }
        file["lines"] = Value::Array(lines);
        files.push(file);
    }
    let n = shown.files.len() + shown.more;
    let summary = if shown.files.is_empty() {
        match o.scope { Scope::Thread => "No changes since this thread began.", Scope::Unstaged => "Nothing unstaged: the files are as the index has them.", Scope::Staged => "Nothing is staged." }.to_string()
    } else { format!("{n} {}, +{total_add} −{total_del}", if n == 1 { "file" } else { "files" }) };
    // Unstaged and Staged are parts of the thread's diff: a comment whose lines are in the other part is not "outdated" here, it is not this part's
    let cs: Vec<Value> = code.iter().filter(|c| o.scope == Scope::Thread || placed.contains(&c.id)).map(|c| comment_json(comments, c, placed.contains(&c.id))).collect();
    let mut page = base(summary, files, cs);
    if shown.more > 0 { page["more"] = json!(shown.more) }
    page
}

/// The diff lines a comment on lines `l0..=l1` of a side is written on, from the page's own diff: the rows of that file whose number on
/// that side is in the range, each with its sign, and the header of the hunk they are in. ("", "") when the lines are not in the diff.
pub fn snippet(shown: &Parsed, file: &str, side: &str, l0: u64, l1: u64) -> (String, String) {
    let Some(f) = shown.files.iter().find(|f| f.new == file || (side == "old" && f.old == file)) else { return (String::new(), String::new()) };
    for h in &f.hunks {
        let (mut ol, mut nl) = (h.o as u64, h.n as u64);
        let mut out: Vec<String> = vec![];
        for l in &h.body {
            let c = l.first().copied().unwrap_or(b' ');
            if c == b'\\' { continue }
            let at = if side == "old" { if c == b'+' { 0 } else { ol } } else if c == b'-' { 0 } else { nl };
            // the other side's lines between the picked ones ride along: a replaced line is read with what replaced it
            let inside = at >= l0 && at <= l1 && at > 0;
            let between = at == 0 && !out.is_empty() && if side == "old" { ol <= l1 } else { nl <= l1 };
            let before = at == 0 && out.is_empty() && c == b'-' && side != "old" && nl >= l0 && nl <= l1;
            if inside || between || before { out.push(String::from_utf8_lossy(l).into_owned()) }
            if c != b'+' { ol += 1 } if c != b'-' { nl += 1 }
        }
        if !out.is_empty() { return (String::from_utf8_lossy(&h.header).into_owned(), out.join("\n")) }
    }
    (String::new(), String::new())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn cls(path: &str, line: &str) -> String { let l: Vec<char> = line.chars().collect(); lex(lang_of(path), &l, &mut false).iter().map(|c| char::from(b'0' + c)).collect() }
    /// The classes of the first `sub` in `line`.
    fn part(path: &str, line: &str, sub: &str) -> String { let at = line.find(sub).map(|b| line[..b].chars().count()).unwrap(); cls(path, line).chars().skip(at).take(sub.chars().count()).collect() }
    #[test] fn a_line_is_coloured_by_the_words_of_its_language() {
        assert_eq!(cls("a.rs", "let x: Foo = bar(1, \"s\"); // c"), "111000055500066604002220003333");
        // a lifetime is no string, a character is
        let l = "fn f<'a>(x: &'a str) -> char { 'x' }";
        assert_eq!(part("a.rs", l, "fn"), "11"); assert_eq!(part("a.rs", l, "'x'"), "222"); assert!(!part("a.rs", l, "f<'a>(x: &'a").contains('2'));
        let l = "def f(x):  # note";
        assert_eq!(part("a.py", l, "def"), "111"); assert_eq!(part("a.py", l, "# note"), "333333"); assert_eq!(part("a.py", l, "f("), "60");
        let l = "const s = `a ${b}` + 'it';";
        assert_eq!(part("a.ts", l, "const"), "11111"); assert_eq!(part("a.ts", l, "`a ${b}`"), "22222222"); assert_eq!(part("a.ts", l, "'it'"), "2222");
        let l = "name = \"x\" # y";
        assert_eq!(part("c.toml", l, "name"), "5555"); assert_eq!(part("c.toml", l, "\"x\""), "222"); assert_eq!(part("c.toml", l, "# y"), "333");
        let l = "  \"k\": [1, true, \"v\"]";
        assert_eq!(part("d.json", l, "\"k\""), "555"); assert_eq!(part("d.json", l, "true"), "1111"); assert_eq!(part("d.json", l, "\"v\""), "222"); assert_eq!(part("d.json", l, "1,"), "40");
        let l = "SELECT a -- why";
        assert_eq!(part("q.sql", l, "SELECT"), "111111"); assert_eq!(part("q.sql", l, "-- why"), "333333");
        assert_eq!(cls("notes.txt", "let x = 1"), "000000000");
        // a block comment stays open across lines, and a Markdown fence holds its lines
        let mut open = false; let l: Vec<char> = "x /* a".chars().collect();
        assert_eq!(lex(lang_of("a.c"), &l, &mut open), [0, 0, 3, 3, 3, 3]); assert!(open);
        let l: Vec<char> = "b */ int".chars().collect(); assert_eq!(lex(lang_of("a.c"), &l, &mut open), [3, 3, 3, 3, 0, 1, 1, 1]); assert!(!open);
    }
    fn marks(a: &str, b: &str) -> Option<(String, String)> {
        let (x, y): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
        word_marks(&x, &y).map(|(ka, kb)| (ka.iter().map(|k| if *k { '^' } else { '.' }).collect(), kb.iter().map(|k| if *k { '^' } else { '.' }).collect()))
    }
    #[test] fn the_changed_words_of_a_replaced_line_are_marked_and_two_different_lines_are_not() {
        assert_eq!(marks("let total = a + b;", "let total = a - b;"), Some(("..............^...".into(), "..............^...".into())));
        assert_eq!(marks("foo(bar)", "foo(bar, baz)"), Some(("........".into(), ".......^^^^^.".into())));
        assert_eq!(marks("return 1;", "println!(\"something else entirely\")"), None);
        assert_eq!(marks("same", "same"), None);
        assert_eq!(marks("héllo wörld", "héllo wurld"), Some(("......^^^^^".into(), "......^^^^^".into())), "counted in characters, not bytes");
    }
    const D: &str = "diff --git a/src/a.rs b/src/a.rs\n--- a/src/a.rs\n+++ b/src/a.rs\n@@ -1,4 +1,5 @@ fn main() {\n one\n-let two = 2;\n+let two = 3;\n+let extra = 0;\n three\n four\n@@ -20,3 +21,2 @@\n a\n-b\n c\n";
    fn code(id: &str, file: &str, side: &str, l0: u64, l1: u64, held: bool) -> rv::Comment {
        rv::Comment { id: id.into(), anchor: rv::Anchor { file: file.into(), kind: "code".into(), code: rv::Code { side: side.into(), l0, l1, hunk: String::new(), snip: String::new() }, ..Default::default() }, text: format!("about {id}"), by: "person".into(), at: 5, held, ..Default::default() }
    }
    fn opts(scope: Scope) -> Opts<'static> { Opts { scope, context: 3, none: "", counts: (2, 1), undo: "" } }
    #[test] fn the_page_numbers_marks_and_offers_what_its_scope_can_do() {
        let shown = hunks::parse(D.as_bytes());
        let p = page(&shown, None, &[], &opts(Scope::Unstaged));
        assert_eq!(p["summary"], "1 file, +2 −2"); assert_eq!(p["scope"], "unstaged"); assert_eq!(p["scopes"][1]["n"], 2); assert_eq!(p["context"], 3);
        let f = &p["files"][0]; assert_eq!((f["name"].as_str(), f["add"].as_u64(), f["del"].as_u64()), (Some("src/a.rs"), Some(2), Some(2))); assert_eq!(f["acts"], json!(["stage", "discard"]));
        let ls = f["lines"].as_array().unwrap(); assert_eq!(ls.len(), 11);
        assert_eq!(ls[0]["k"], 4); assert_eq!(ls[0]["a"], json!(["stage", "discard"])); assert_eq!(ls[0]["h"], hunks::hunk_ids(&shown.files[0])[0]);
        // numbers on both sides, the index in the hunk, the changed word
        assert_eq!((ls[2]["k"].as_u64(), ls[2]["o"].as_str(), ls[2]["n"].as_str(), ls[2]["i"].as_u64()), (Some(2), Some("2"), Some(""), Some(1)));
        assert_eq!((ls[3]["k"].as_u64(), ls[3]["o"].as_str(), ls[3]["n"].as_str()), (Some(1), Some(""), Some("2")));
        assert_eq!(ls[2]["g"], json!([[1, "let"], [0, " two = "], [12, "2"], [0, ";"]])); assert_eq!(ls[3]["g"], json!([[1, "let"], [0, " two = "], [12, "3"], [0, ";"]]));
        assert!(ls[1].get("g").is_none(), "a plain line carries its text only");
        assert_eq!(page(&shown, None, &[], &opts(Scope::Staged))["files"][0]["lines"][0]["a"], json!(["unstage"]));
        // since the thread began: what is staged is marked, and the hunk offers the other way
        let mut m = HashMap::new(); m.insert("src/a.rs".to_string(), vec![BTreeSet::new(), [1usize].into_iter().collect()]);
        let t = page(&shown, Some(&m), &[], &opts(Scope::Thread)); let ls = t["files"][0]["lines"].as_array().unwrap();
        assert_eq!((ls[0]["st"].as_str(), ls[7]["st"].as_str()), (Some("none"), Some("all"))); assert_eq!(ls[7]["a"], json!(["unstage", "discard"])); assert_eq!(ls[9]["s"], true); assert_eq!(t["files"][0]["st"], "some");
        assert_eq!(t["files"][0]["acts"], json!(["discard"]));
    }
    #[test] fn comments_sit_on_their_last_line_and_say_when_their_lines_are_gone() {
        let shown = hunks::parse(D.as_bytes());
        let cs = vec![code("k1", "src/a.rs", "new", 2, 3, true), code("k2", "src/a.rs", "old", 21, 21, false), code("k3", "src/a.rs", "new", 400, 400, false), { let mut r = code("k4", "other.rs", "new", 1, 1, false); r.resolved = true; r },
            rv::Comment { id: "r1".into(), text: "done".into(), by: "claude".into(), parent: "k2".into(), ..Default::default() }];
        let p = page(&shown, None, &cs, &opts(Scope::Thread));
        let ls = p["files"][0]["lines"].as_array().unwrap();
        assert_eq!(ls[4]["c"], json!(["k1"]), "on new line 3, the range's last"); assert_eq!(ls[9]["c"], json!(["k2"]), "on the removed line, by its old number");
        assert_eq!((p["held"].as_u64(), p["open"].as_u64()), (Some(1), Some(2)));
        let by: HashMap<&str, &Value> = p["comments"].as_array().unwrap().iter().map(|c| (c["id"].as_str().unwrap(), c)).collect();
        assert_eq!((by["k1"]["state"].as_str(), by["k1"]["placed"].as_bool(), by["k1"]["place"].as_str()), (Some("held"), Some(true), Some("src/a.rs:2-3")));
        assert_eq!((by["k2"]["state"].as_str(), by["k2"]["replies"][0]["text"].as_str()), (Some("open"), Some("done")));
        assert_eq!(by["k3"]["placed"], false); assert_eq!((by["k4"]["state"].as_str(), by["k4"]["placed"].as_bool()), (Some("resolved"), Some(false)));
    }
    #[test] fn a_comments_snippet_is_the_lines_it_was_written_on() {
        let shown = hunks::parse(D.as_bytes());
        assert_eq!(snippet(&shown, "src/a.rs", "new", 2, 3), ("@@ -1,4 +1,5 @@ fn main() {".into(), "-let two = 2;\n+let two = 3;\n+let extra = 0;".into()));
        assert_eq!(snippet(&shown, "src/a.rs", "new", 4, 4), ("@@ -1,4 +1,5 @@ fn main() {".into(), " three".into()));
        assert_eq!(snippet(&shown, "src/a.rs", "old", 21, 21), ("@@ -20,3 +21,2 @@".into(), "-b".into()));
        assert_eq!(snippet(&shown, "src/a.rs", "new", 900, 901), (String::new(), String::new())); assert_eq!(snippet(&shown, "nope.rs", "new", 1, 1).1, "");
    }
    #[test] fn a_page_stays_one_a_client_can_take_and_says_what_it_left_out() {
        let mut d = String::from("diff --git a/gen.txt b/gen.txt\n--- a/gen.txt\n+++ b/gen.txt\n@@ -1,0 +1,3000 @@\n"); for i in 0..3000 { d.push_str(&format!("+l{i}\n")) }
        d.push_str("diff --git a/min.js b/min.js\n--- a/min.js\n+++ b/min.js\n@@ -1 +1 @@\n-a\n+"); d.push_str(&"x".repeat(5000)); d.push_str("\ndiff --git a/i.png b/i.png\nBinary files a/i.png and b/i.png differ\ndiff --git a/o b/n\nsimilarity index 90%\nrename from o\nrename to n\n--- a/o\n+++ b/n\n@@ -1 +1 @@\n-a\n+b\n\\ 3 more changed files not shown here\n");
        let p = page(&hunks::parse(d.as_bytes()), None, &[], &opts(Scope::Thread));
        assert_eq!(p["summary"], "7 files, +3002 −2"); assert_eq!(p["more"], 3);
        let f = p["files"].as_array().unwrap();
        assert_eq!(f[0]["big"], true); assert_eq!(f[0]["lines"][0]["t"], "\\ Too big to show here: +3000 -0 lines"); assert_eq!(f[0]["acts"], json!(["discard"]));
        let long = f[1]["lines"][2]["t"].as_str().unwrap(); assert_eq!(long.chars().count(), COLS + 1); assert!(long.ends_with('…'));
        assert_eq!((f[2]["binary"].as_bool(), f[2]["lines"].as_array().map(Vec::len), f[2]["acts"].as_array().map(Vec::len)), (Some(true), Some(0), Some(0)));
        assert_eq!((f[3]["status"].as_str(), f[3]["from"].as_str()), (Some("renamed"), Some("o"))); assert_eq!(f[3]["lines"][0]["a"], json!([]), "a moved file's hunks are applied from a terminal");
        let none = page(&Parsed::default(), None, &[], &Opts { none: "/home/user/x", ..opts(Scope::Thread) }); assert!(none["summary"].as_str().unwrap().contains("not a git repository"));
        assert_eq!(page(&Parsed::default(), None, &[], &opts(Scope::Staged))["summary"], "Nothing is staged.");
    }
}
