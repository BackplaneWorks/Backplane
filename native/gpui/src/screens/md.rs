//! The hub's Markdown nodes (`Md.render`, sent to the phones as {tag, kids|text, href, file, ref, value}) as a small
//! document the timeline draws: styled runs, lists, quotes, tables, code. Pure; no decision about content, only the
//! shape the nodes already have. Also the plain text of every block, for selection and copy.
use serde_json::Value;
use std::ops::Range;

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Style { pub bold: bool, pub italic: bool, pub code: bool, pub link: Option<Link>,
    /// a document's: struck through, a key (`<kbd>`), a small raised or lowered run (`<sup>`, `<sub>`: drawn dimmer, the line keeps one size)
    pub strike: bool, pub kbd: bool, pub small: bool,
    /// a code span's copy button (the hub's `copy`, md/copy.rs): a command also gets Run in terminal
    pub copy: Option<CopyAs> }
/// What a code span is to copy, as the hub says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CopyAs { Cmd, Path, Url, Hash, Id }
impl CopyAs {
    pub fn of(s: Option<&str>) -> Option<CopyAs> { Some(match s? { "cmd" => CopyAs::Cmd, "path" => CopyAs::Path, "url" => CopyAs::Url, "hash" => CopyAs::Hash, "id" => CopyAs::Id, _ => return None }) }
}
#[derive(Clone, Debug, PartialEq)]
pub struct Link { pub href: String, /// a path on the hub's machine, not a web address
    pub file: bool }
#[derive(Clone, Debug, PartialEq)]
pub struct Span { pub text: String, pub style: Style }

#[derive(Clone, Debug, PartialEq)]
pub enum Block {
    Para(Vec<Span>),
    Heading(u8, Vec<Span>),
    List { ordered: bool, start: u64, items: Vec<Item> },
    Quote(Vec<Span>),
    /// The code and its highlight tokens, computed once when the block is parsed, and whether it is a shell command (Run in terminal).
    Code(String, Vec<(Range<usize>, Tok)>, bool),
    Table { head: Vec<Vec<Span>>, rows: Vec<Vec<Vec<Span>>> },
    Rule,
    /// A document's (a README, a note): a paragraph or heading (level, 0 for a paragraph) with pictures among its text.
    Flow(Vec<Inline>, u8),
    /// Blocks aligned as `<p align>` / `<div align>` asks.
    Aligned(Align, Vec<Block>),
    /// A quote of several blocks, or one of GitHub's alerts (`> [!NOTE]`: note, tip, important, warning, caution).
    Callout(Option<String>, Vec<Block>),
    /// `<details>`: its summary, open at first or not, and what it hides.
    Details { summary: Vec<Span>, open: bool, blocks: Vec<Block> },
    /// Where a heading's anchor (`#usage`) leads; draws nothing.
    Anchor(String),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Align { Left, Center, Right }
/// A size an image asks for: pixels, or a share of the width it is in.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Dim { Px(f32), Pct(f32) }
/// A picture in a document: where it is (a web address, or a path on the hub's machine), its words, the size it asks for, the link around it,
/// and the other pictures a `<picture>` offers for a dark or a light window.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Img { pub src: String, pub alt: String, pub title: String, pub width: Option<Dim>, pub height: Option<Dim>, pub link: Option<Link>, pub dark: Option<String>, pub light: Option<String> }
impl Img {
    /// The picture to draw in a light or dark window.
    pub fn source(&self, light: bool) -> &str { (if light { self.light.as_deref() } else { self.dark.as_deref() }).unwrap_or(&self.src) }
}
#[derive(Clone, Debug, PartialEq)]
pub enum Inline { Text(Vec<Span>), Img(Img), Break }

/// A list item: its own text, what follows it (its nested lists, more paragraphs, code), and a task item's box.
#[derive(Clone, Debug, PartialEq)]
pub struct Item { pub spans: Vec<Span>, pub sub: Vec<Block>, pub checked: Option<bool> }

const MAX_DEPTH: usize = 16;

/// A person's own text (their message) cut into spans with web addresses and absolute file paths as links, as the other clients do
/// (`allow_relative` controls whether bare relative design filenames/paths like `mech/case_top.stl` or `main.kicad_sch` are linkified). Pure.
pub fn linkify(text: &str) -> Vec<Span> { linkify_scoped(text, true) }

pub fn linkify_scoped(text: &str, allow_relative: bool) -> Vec<Span> {
    let mut out: Vec<Span> = Vec::new(); let mut plain = String::new();
    let flush = |plain: &mut String, out: &mut Vec<Span>| if !plain.is_empty() { out.push(Span { text: std::mem::take(plain), style: Style::default() }); };
    let b = text.as_bytes(); let mut i = 0;
    while i < text.len() {
        let rest = &text[i..];
        let at_word = i == 0 || b[i - 1].is_ascii_whitespace() || matches!(b[i - 1], b'(' | b'[' | b'"' | b'\'' | b'`' | b'<');
        let kind = if !at_word { 0 } else if rest.starts_with("http://") || rest.starts_with("https://") || rest.starts_with("backplane://") { 1 } else if (rest.starts_with('/') && rest.len() > 1 && !rest[1..].starts_with(|c: char| c.is_whitespace() || c == '/')) || rest.starts_with("~/") || rest.get(..7).is_some_and(|p| p.eq_ignore_ascii_case("file://")) || (allow_relative && design_word(rest)) { 2 } else { 0 };
        if kind == 0 {
            if at_word {
                // An opening bracket starts a new candidate. Reject this one there
                // instead of rescanning the full suffix for every nested bracket.
                let end = rest.find(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | '"' | '`' | '\'' | '(' | '[')).unwrap_or(rest.len());
                let word = rest[..end].trim_end_matches(['.', ',', ';', ':', '!', '?', ')', ']']);
                if word.len() >= 13 && !rest[end..].starts_with(['(', '[']) && let Some(href) = backplane_id_href(word) {
                    flush(&mut plain, &mut out);
                    out.push(Span { text: word.to_string(), style: Style { link: Some(Link { href, file: false }), ..Style::default() } });
                    i += word.len();
                    continue;
                }
            }
            let ch = rest.chars().next().unwrap(); plain.push(ch); i += ch.len_utf8(); continue;
        }
        let end = rest.find(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | '"' | '`' | '\'')).unwrap_or(rest.len());
        let mut word = &rest[..end];
        while word.ends_with(|c: char| matches!(c, '.' | ',' | ';' | ':' | '!' | '?' | ')' | ']')) { word = &word[..word.len() - 1]; }
        let min = if kind == 1 { if rest.starts_with("backplane://") { 13 } else { 9 } } else { 3 };
        let tail = word.chars().next().map_or("", |c| &word[c.len_utf8()..]);
        if word.len() < min || (kind == 2 && !tail.contains(|c: char| c.is_alphanumeric())) { let ch = rest.chars().next().unwrap(); plain.push(ch); i += ch.len_utf8(); continue; }
        flush(&mut plain, &mut out);
        out.push(Span { text: word.to_string(), style: Style { link: Some(Link { href: word.to_string(), file: kind == 2 }), ..Style::default() } });
        i += word.len();
    }
    flush(&mut plain, &mut out);
    out
}

/// A bare Backplane thread (`t<10+ digits>-<digits>`) or room (`r<10+ digits>-<digits>`) id
/// (optionally `<link>~<id>`) as its `backplane://` URI.
fn backplane_id_href(word: &str) -> Option<String> {
    let local = match word.split_once('~') {
        Some((link, tail)) if !link.is_empty() && link.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '.' | '_')) => tail,
        Some(_) => return None,
        None => word,
    };
    let kind = match local.as_bytes().first()? { b't' => "thread", b'r' => "room", _ => return None };
    let (ts, seq) = local[1..].split_once('-')?;
    if ts.len() >= 10 && !seq.is_empty() && ts.bytes().all(|b| b.is_ascii_digit()) && seq.bytes().all(|b| b.is_ascii_digit()) {
        Some(format!("backplane://{kind}/{word}"))
    } else { None }
}

/// A design file named by a word (`main.kicad_sch`, `boards/a.kicad_pcb:3`), the word at the start of `rest`: a link (it opens in the viewer).
fn design_word(rest: &str) -> bool {
    let end = rest.find(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | '"' | '`' | '\'' | '(' | ')' | ',' | ';' | '[')).unwrap_or(rest.len());
    if rest[end..].starts_with('[') { return false }
    let w = rest[..end].trim_end_matches(|c: char| matches!(c, '.' | ',' | ';' | '!' | '?' | ']')); let w = w.trim_end_matches(|c: char| c.is_ascii_digit() || c == ':');
    w.contains('.') && !w.contains("://") && w.chars().all(|c| c.is_alphanumeric() || matches!(c, '.' | '_' | '-' | '/' | '~' | '+')) && super::linkroute::design_file(w)
}
/// Where the whole words of `words` sit in `s`, as byte ranges in order: a word starts after a space or an opening bracket or quote, and ends at the end, a space or punctuation.
pub fn word_ranges(s: &str, words: &[String]) -> Vec<(usize, usize)> {
    let opens = |c: char| c.is_whitespace() || matches!(c, '(' | '[' | '"' | '\'' | '`');
    let mut out: Vec<(usize, usize)> = vec![]; let mut at = 0;
    while at < s.len() {
        let hit = words.iter().filter(|w| !w.is_empty()).filter_map(|w| { let mut from = at;
            while let Some(i) = s[from..].find(w.as_str()) { let i = from + i; let end = i + w.len();
                let before = i == 0 || s[..i].ends_with(opens);
                let after = s[end..].chars().next().map_or(true, |c| {
                    !(c.is_alphanumeric() || matches!(c, '-' | '_' | '/' | '+' | '['))
                        && !(c == '.' && s[end + c.len_utf8()..].chars().next().map_or(false, |d| d.is_alphanumeric()))
                        && !(c == ':' && s[end + c.len_utf8()..].chars().next().map_or(false, |d| d.is_alphanumeric() || matches!(d, '-' | '_' | '/')))
                });
                if before && after { return Some((i, end)) } from = i + s[i..].chars().next().map_or(1, char::len_utf8); }
            None }).min_by_key(|(i, e)| (*i, std::cmp::Reverse(*e)));
        match hit { Some((i, e)) => { out.push((i, e)); at = e; } None => break }
    }
    out
}

/// A reference word of a message, drawn as a pill in the word's place: the word as written with its sigil (`@bot`, `>thread`, `%project`, `#room`,
/// `&model`, `~machine`, `$skill`), what it is (`kind`), the hub's id of what it points at (a bot, thread, project or room opens from its pill), its name,
/// its description, and for a skill how it stands in the thread (`ok`: the agent loads it, `file`: the agent reads its SKILL.md, `missing`: no such skill)
/// and its SKILL.md (the hub's `refs`: session/mention.rs `refs_in`, agents/skills.rs `chips`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RefChip { pub word: String, pub kind: String, pub id: String, pub name: String, pub state: String, pub desc: String, pub path: String }
impl RefChip {
    pub fn of(r: &serde_json::Value) -> Option<RefChip> {
        let g = |k: &str| r[k].as_str().unwrap_or("").to_string();
        let (word, kind) = (g("word"), g("kind"));
        if word.len() < 2 || !word.starts_with(['$', '@', '>', '%', '#', '&', '~']) || !matches!(kind.as_str(), "skill" | "bot" | "thread" | "project" | "room" | "model" | "machine") { return None }
        if kind != "skill" { return Some(RefChip { name: if g("label").is_empty() { word[1..].to_string() } else { g("label") }, word, kind, id: g("id"), state: "ok".into(), desc: g("desc"), path: String::new() }) }
        // a hub from before `state` (a thread on another machine) says it in its note only
        /* i18n-ok: the hub's notes, compared */ let state = match (g("state"), g("note").as_str()) { (s, _) if !s.is_empty() => s, (_, "no such skill here") => "missing".into(), (_, "read from file") => "file".into(), _ => "ok".into() };
        Some(RefChip { name: if g("name").is_empty() { word[1..].to_string() } else { g("name") }, word, kind, id: String::new(), state, desc: g("desc"), path: g("path") })
    }
    pub fn missing(&self) -> bool { self.state == "missing" }
    /// What a click on the pill opens: a bot, a thread, a project or a room by its id (a skill opens its SKILL.md as a link does; a model and a machine open nothing).
    pub fn opens(&self) -> Option<(String, String)> { (!self.id.is_empty() && matches!(self.kind.as_str(), "bot" | "thread" | "project" | "room")).then(|| (self.kind.clone(), self.id.clone())) }
    /// What pointing at the pill says: its name over its description and what it is; a skill says how the agent gets it, or that there is no such skill.
    pub fn tip(&self) -> (String, String) {
        /* i18n-ok: drawn through trs */ let what = match (self.kind.as_str(), self.state.as_str()) { ("skill", "missing") => "No such skill here", ("skill", "file") => "The agent reads this skill from its file", ("skill", _) => "", (k, _) => k };
        let body = [self.desc.as_str(), what].into_iter().filter(|x| !x.is_empty()).map(|x| if x == what { crate::i18n::trs(x) } else { x.to_string() }).collect::<Vec<_>>().join("\n");
        (if self.kind == "skill" { format!("${}", self.name) } else { self.name.clone() }, body)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum UserSeg { Span(Span), Pill(RefChip) }
impl UserSeg { pub fn is_chip(&self) -> bool { !matches!(self, UserSeg::Span(_)) } }

/// A person's message cut into styled text runs (`linkify`) and a pill for each of its reference words: every occurrence of a word the hub gave a ref
/// for, of any sigil (`screens::pills::all_tokens` cuts them, as the hub does). Preserves every character of `text` in order (`Span.text` and
/// `RefChip.word` concatenate to `text`).
pub fn user_segments(text: &str, pills: &[RefChip], allow_relative: bool) -> Vec<UserSeg> {
    let linked = linkify_scoped(text, allow_relative);
    if pills.is_empty() { return linked.into_iter().map(UserSeg::Span).collect() }
    let mut out = Vec::new();
    for s in linked {
        if s.style != Style::default() { out.push(UserSeg::Span(s)); continue }
        let mut at = 0;
        for r in super::pills::all_tokens(&s.text) {
            let Some(k) = pills.iter().find(|k| k.word == s.text[r.clone()]) else { continue };
            if r.start > at { out.push(UserSeg::Span(Span { text: s.text[at..r.start].to_string(), style: Style::default() })); }
            out.push(UserSeg::Pill(k.clone()));
            at = r.end;
        }
        if at < s.text.len() { out.push(UserSeg::Span(Span { text: s.text[at..].to_string(), style: Style::default() })); }
    }
    out
}

/// The reference words of a message (`&claude/opus`, `@bot`...) set apart as chips: each whole word of `words` in a plain span becomes a code-styled span of its own.
pub fn chips(spans: Vec<Span>, words: &[String]) -> Vec<Span> {
    if words.is_empty() { return spans }
    let mut out = Vec::new();
    for s in spans {
        if s.style != Style::default() { out.push(s); continue }
        let mut at = 0;
        for (i, e) in word_ranges(&s.text, words) {
            if i > at { out.push(Span { text: s.text[at..i].to_string(), style: Style::default() }); }
            out.push(Span { text: s.text[i..e].to_string(), style: Style { code: true, ..Style::default() } }); at = e;
        }
        if at < s.text.len() { out.push(Span { text: s.text[at..].to_string(), style: Style::default() }); }
    }
    out
}

fn inline(node: &Value, style: &Style, out: &mut Vec<Span>, depth: usize) {
    if depth > MAX_DEPTH { return; }
    if let Some(t) = node["text"].as_str() { push(out, t, style); return; }
    let mut s = style.clone();
    match node["tag"].as_str().unwrap_or("") {
        "strong" | "b" => s.bold = true,
        "em" | "i" => s.italic = true,
        "code" => { s.code = true; if let Some(k) = CopyAs::of(node["copy"].as_str()) { s.copy = Some(k) } }
        "del" | "s" => s.strike = true,
        "kbd" => { s.kbd = true; s.code = true }
        "sup" | "sub" => s.small = true,
        // where only text can go (a table's cell, a list item's line), a picture is its words
        "img" => { push(out, node["alt"].as_str().unwrap_or(""), style); return; }
        "picture" => { if let Some(i) = kids(node).iter().find(|k| k["tag"] == "img") { inline(i, style, out, depth + 1) } return; }
        "source" => return,
        "a" => if let Some(h) = node["href"].as_str().or_else(|| node["ref"].as_str()) { s.link = Some(Link { href: h.to_string(), file: node["file"].as_bool().unwrap_or(false) }); },
        "br" => { push(out, "\n", style); return; }
        _ => {}
    }
    for k in node["kids"].as_array().into_iter().flatten() { inline(k, &s, out, depth + 1); }
}
fn push(out: &mut Vec<Span>, text: &str, style: &Style) {
    if text.is_empty() { return; }
    match out.last_mut() { Some(l) if l.style == *style => l.text.push_str(text), _ => out.push(Span { text: text.to_string(), style: style.clone() }) }
}
pub fn spans(nodes: &[Value]) -> Vec<Span> { let mut o = Vec::new(); for n in nodes { inline(n, &Style::default(), &mut o, 0); } o }
fn kids(n: &Value) -> &[Value] { n["kids"].as_array().map_or(&[], |v| v.as_slice()) }
fn text_of(n: &Value, out: &mut String, depth: usize) {
    if depth > MAX_DEPTH { return; }
    if let Some(t) = n["text"].as_str() { out.push_str(t); }
    for k in kids(n) { text_of(k, out, depth + 1); }
}

const BLOCK_TAGS: &[&str] = &["p", "h1", "h2", "h3", "h4", "h5", "h6", "ul", "ol", "blockquote", "pre", "hr", "table", "div", "details", "summary", "dt", "dd", "button"];
fn is_block(n: &Value) -> bool { n["tag"].as_str().map_or(false, |t| BLOCK_TAGS.contains(&t)) }
fn has_img(n: &Value, depth: usize) -> bool { depth <= MAX_DEPTH && (matches!(n["tag"].as_str(), Some("img" | "picture")) || kids(n).iter().any(|k| has_img(k, depth + 1))) }
fn align(n: &Value) -> Option<Align> { match n["align"].as_str()? { "center" | "middle" => Some(Align::Center), "right" => Some(Align::Right), "left" => Some(Align::Left), _ => None } }
fn dim(v: &Value) -> Option<Dim> {
    let s = v.as_str()?.trim();
    if let Some(p) = s.strip_suffix('%') { return p.trim().parse::<f32>().ok().filter(|x| *x > 0.).map(|x| Dim::Pct(x.min(100.))) }
    s.trim_end_matches("px").trim().parse::<f32>().ok().filter(|x| *x > 0.).map(|x| Dim::Px(x.min(4000.)))
}
fn img_of(n: &Value, link: Option<Link>) -> Option<Img> {
    let (img, sources): (&Value, Vec<&Value>) = if n["tag"] == "picture" { (kids(n).iter().find(|k| k["tag"] == "img")?, kids(n).iter().filter(|k| k["tag"] == "source").collect()) } else { (n, vec![]) };
    let s = |k: &str| img[k].as_str().unwrap_or("").to_string();
    let media = |want: &str| sources.iter().find(|x| x["media"].as_str().map_or(false, |m| m.contains(want))).and_then(|x| x["src"].as_str()).map(String::from);
    let src = s("src"); let (dark, light) = (media("dark"), media("light"));
    if src.is_empty() && dark.is_none() && light.is_none() { return None }
    let src = if src.is_empty() { light.clone().or(dark.clone()).unwrap_or_default() } else { src };
    Some(Img { src, alt: s("alt"), title: s("title"), width: dim(&img["width"]), height: dim(&img["height"]), link, dark, light })
}
/// Inline nodes with pictures among them, as text runs, pictures and line breaks.
fn flow_parts(n: &Value, style: &Style, out: &mut Vec<Inline>, depth: usize) {
    if depth > MAX_DEPTH { return; }
    let tag = n["tag"].as_str().unwrap_or("");
    let picture = matches!(tag, "img" | "picture");
    if picture && let Some(i) = img_of(n, style.link.clone()) { out.push(Inline::Img(i)); return; }
    if tag == "br" { out.push(Inline::Break); return; }
    if picture || n["text"].is_string() || !has_img(n, 0) {
        let mut spans = match out.last_mut() { Some(Inline::Text(s)) => std::mem::take(s), _ => vec![] };
        inline(n, style, &mut spans, depth);
        match out.last_mut() { Some(Inline::Text(s)) => *s = spans, _ => if !spans.is_empty() { out.push(Inline::Text(spans)) } }
        return;
    }
    let mut s = style.clone();
    match tag {
        "strong" | "b" => s.bold = true, "em" | "i" => s.italic = true, "del" | "s" => s.strike = true,
        "a" => if let Some(h) = n["href"].as_str().or_else(|| n["ref"].as_str()) { s.link = Some(Link { href: h.to_string(), file: n["file"].as_bool().unwrap_or(false) }); },
        _ => {}
    }
    for k in kids(n) { flow_parts(k, &s, out, depth + 1); }
}
/// A paragraph (or heading, `level` > 0) from its inline nodes: plain styled text, or a flow when it holds pictures.
fn para(nodes: &[Value], level: u8) -> Option<Block> {
    if nodes.iter().any(|n| has_img(n, 0)) {
        let mut parts = Vec::new(); for n in nodes { flow_parts(n, &Style::default(), &mut parts, 0); }
        // a lone space between pictures is a gap, not a line of text
        parts.retain(|p| !matches!(p, Inline::Text(s) if plain(s).trim().is_empty()));
        return (!parts.is_empty()).then_some(Block::Flow(parts, level));
    }
    let s = spans(nodes);
    if level > 0 { return Some(Block::Heading(level, s)) }
    (!s.is_empty()).then_some(Block::Para(s))
}
/// Nodes in order: runs of inline nodes become paragraphs, block nodes their blocks.
fn flow(nodes: &[Value], out: &mut Vec<Block>, depth: usize) {
    // Keep inline runs as slices. Cloning their JSON here copies entire subtrees
    // before the parser can apply its nesting limit.
    let mut start = 0;
    for (i, n) in nodes.iter().enumerate() {
        let block = is_block(n);
        let anchor = !block && n["tag"] == "a" && n["kids"].as_array().is_some_and(Vec::is_empty) && n["id"].is_string();
        if !block && !anchor { continue }
        if start < i && let Some(b) = para(&nodes[start..i], 0) { out.push(b); }
        if block { blocks_into(n, out, depth + 1); }
        else { out.push(Block::Anchor(n["id"].as_str().unwrap_or("").to_string())); }
        start = i + 1;
    }
    if start < nodes.len() && let Some(b) = para(&nodes[start..], 0) { out.push(b); }
}
fn aligned(n: &Value, b: Vec<Block>, out: &mut Vec<Block>) { match align(n) { Some(a) if a != Align::Left => out.push(Block::Aligned(a, b)), _ => out.extend(b) } }

fn blocks_into(n: &Value, out: &mut Vec<Block>, depth: usize) {
    if depth > MAX_DEPTH { return; }
    let tag = n["tag"].as_str().unwrap_or("");
    if let Some(id) = n["id"].as_str().filter(|_| tag != "li" && tag != "a") { out.push(Block::Anchor(id.to_string())); }
    match tag {
        "" => { let s = spans(std::slice::from_ref(n)); if !s.is_empty() { out.push(Block::Para(s)); } }
        "p" | "dt" | "dd" | "summary" => { if let Some(b) = para(kids(n), 0) { aligned(n, vec![b], out) } else if tag == "p" && align(n).is_none() && !has_img(n, 0) { out.push(Block::Para(Vec::new())) } }
        t if t.len() == 2 && t.starts_with('h') && t.as_bytes()[1].is_ascii_digit() => { if let Some(b) = para(kids(n), t.as_bytes()[1] - b'0') { aligned(n, vec![b], out) } }
        "ul" | "ol" => {
            // the hub writes an ordered item's number as `n` (a string); `value` is read too
            let start = kids(n).first().and_then(|li| li["n"].as_str().and_then(|x| x.parse().ok()).or_else(|| li["value"].as_u64())).unwrap_or(1);
            let items = kids(n).iter().map(|li| {
                if let Some(id) = li["id"].as_str() { out.push(Block::Anchor(id.to_string())); }
                let mut bs = Vec::new(); flow(kids(li), &mut bs, depth + 1);
                let spans = match bs.first() { Some(Block::Para(s)) => { let s = s.clone(); bs.remove(0); s } _ => Vec::new() };
                let checked = match li["checked"].as_str() { Some("true") => Some(true), Some("false") => Some(false), _ => None };
                Item { spans, sub: bs, checked }
            }).collect();
            out.push(Block::List { ordered: tag == "ol", start, items });
        }
        "blockquote" => {
            let mut bs = Vec::new(); flow(kids(n), &mut bs, depth + 1);
            let alert = n["alert"].as_str().map(String::from);
            match (alert, bs.as_slice()) {
                (None, [Block::Para(s)]) => out.push(Block::Quote(s.clone())),
                (None, []) => out.push(Block::Quote(Vec::new())),
                (a, _) => out.push(Block::Callout(a, bs)),
            }
        }
        "pre" => { let mut t = String::new(); text_of(n, &mut t, 0); let t = t.trim_end_matches('\n').to_string(); let tokens = if matches!(n["lang"].as_str(), Some("text" | "txt" | "plain" | "console" | "output")) { vec![(0..t.len(), Tok::Plain)] } else { highlight(&t) }; out.push(Block::Code(t, tokens, n["copy"] == "cmd")); }
        "hr" => out.push(Block::Rule),
        "table" => {
            let rows: Vec<Vec<Vec<Span>>> = kids(n).iter().map(|tr| kids(tr).iter().map(|c| spans(kids(c))).collect()).collect();
            let headed = kids(n).first().map_or(false, |tr| kids(tr).iter().any(|c| c["tag"] == "th"));
            let mut it = rows.into_iter();
            let head = if headed { it.next().unwrap_or_default() } else { Vec::new() };
            out.push(Block::Table { head, rows: it.collect() });
        }
        "details" => {
            let summary = kids(n).iter().find(|k| k["tag"] == "summary").map(|s| spans(kids(s))).unwrap_or_default();
            let rest: Vec<Value> = kids(n).iter().filter(|k| k["tag"] != "summary").cloned().collect();
            let mut bs = Vec::new(); flow(&rest, &mut bs, depth + 1);
            out.push(Block::Details { summary, open: n.get("open").is_some(), blocks: bs });
        }
        "div" => { let mut bs = Vec::new(); flow(kids(n), &mut bs, depth + 1); aligned(n, bs, out) }
        // the copy button of a fenced block carries no text of its own; its sibling `pre` is the code
        "button" => {}
        _ => { if kids(n).iter().any(is_block) { flow(kids(n), out, depth + 1) } else if let Some(b) = para(std::slice::from_ref(n), 0) { out.push(b) } }
    }
}
pub const MAX_BLOCKS: usize = 400;
/// At most MAX_BLOCKS blocks; the rest are said, not hidden.
pub fn parse(nodes: &[Value]) -> Vec<Block> {
    let mut o = Vec::new();
    flow(&nodes[..nodes.len().min(MAX_BLOCKS)], &mut o, 0);
    if nodes.len() > MAX_BLOCKS { o.push(Block::Para(vec![Span { text: crate::i18n::tf("gpui.c.md.more", &[("n", (nodes.len() - MAX_BLOCKS).into())]), style: Style { italic: true, ..Default::default() } }])); }
    o
}

pub fn plain(spans: &[Span]) -> String { spans.iter().map(|s| s.text.as_str()).collect() }

/// Fallback Markdown blocks when an older hub sends raw `text` without rendered `blocks` (a room post or notice):
/// extracts fenced ```` ``` ```` blocks into `Block::Code` and inline `` `...` `` spans into code-styled `Span`s (with `linkify` on plain runs).
pub fn plain_fallback(text: &str) -> Vec<Block> { plain_fallback_scoped(text, true) }

pub fn plain_fallback_scoped(text: &str, allow_relative: bool) -> Vec<Block> {
    let mut blocks = Vec::new();
    let mut para = Vec::<String>::new();
    let flush_para = |para: &mut Vec<String>, blocks: &mut Vec<Block>| {
        if para.is_empty() { return }
        let joined = std::mem::take(para).join("\n");
        let spans = fallback_inline(&joined, allow_relative);
        if !spans.is_empty() { blocks.push(Block::Para(spans)); }
    };
    let mut lines = text.replace("\r\n", "\n").split('\n').map(str::to_string).collect::<Vec<_>>().into_iter();
    while let Some(line) = lines.next() {
        let t = line.trim_start();
        if let Some(info) = t.strip_prefix("```") {
            flush_para(&mut para, &mut blocks);
            let lang = info.split(|c: char| c.is_whitespace() || c == ',' || c == '{').next().unwrap_or("").to_ascii_lowercase();
            let mut code_lines = Vec::new();
            for next in lines.by_ref() {
                if next.trim_start().starts_with("```") { break }
                code_lines.push(next);
            }
            let code = code_lines.join("\n");
            let tokens = if matches!(lang.as_str(), "text" | "txt" | "plain" | "console" | "output") { vec![(0..code.len(), Tok::Plain)] } else { highlight(&code) };
            let is_cmd = matches!(lang.as_str(), "sh" | "bash" | "shell" | "zsh" | "fish" | "ksh" | "shellscript" | "powershell" | "pwsh" | "ps1" | "ps" | "cmd" | "bat" | "batch" | "nu" | "nushell");
            blocks.push(Block::Code(code, tokens, is_cmd));
        } else if t.trim().is_empty() {
            flush_para(&mut para, &mut blocks);
        } else {
            para.push(line);
        }
    }
    flush_para(&mut para, &mut blocks);
    blocks
}

fn fallback_inline(s: &str, allow_relative: bool) -> Vec<Span> {
    let mut out = Vec::new();
    let mut rest = s;
    while !rest.is_empty() {
        let Some(i) = rest.find('`') else { out.extend(linkify_scoped(rest, allow_relative)); break };
        if i > 0 { out.extend(linkify_scoped(&rest[..i], allow_relative)); }
        let inner = &rest[i + 1..];
        if let Some(end) = inner.find('`') {
            let code = &inner[..end];
            if !code.is_empty() {
                let mut st = Style { code: true, ..Default::default() };
                if let Some(linked) = linkify_scoped(code, allow_relative).into_iter().find(|sp| sp.style.link.is_some()) {
                    if linked.text == code { st.link = linked.style.link; }
                }
                out.push(Span { text: code.to_string(), style: st });
            }
            rest = &inner[end + 1..];
        } else {
            out.extend(linkify_scoped(&rest[i..], allow_relative));
            break;
        }
    }
    out
}

/// The text of a block as copied: one line per item or row, tabs between cells.
pub fn block_text(b: &Block) -> String {
    match b {
        Block::Para(s) | Block::Heading(_, s) | Block::Quote(s) => plain(s),
        Block::List { ordered, start, items } => items.iter().enumerate().map(|(i, it)| {
            let mark = match it.checked { Some(true) => "[x] ", Some(false) => "[ ] ", None => "" };
            /* i18n-ok: copied text, a list's marks */ let mut t = if *ordered { format!("{}. {mark}{}", u128::from(*start) + i as u128, plain(&it.spans)) } else { format!("- {mark}{}", plain(&it.spans)) };
            for b in &it.sub { for l in block_text(b).lines() { t.push_str("\n  "); t.push_str(l); } }
            t
        }).collect::<Vec<_>>().join("\n"),
        Block::Code(t, _, _) => t.clone(),
        Block::Table { head, rows } => {
            let line = |r: &Vec<Vec<Span>>| r.iter().map(|c| plain(c)).collect::<Vec<_>>().join("\t");
            let mut lines: Vec<String> = Vec::new();
            if !head.is_empty() { lines.push(line(head)); }
            lines.extend(rows.iter().map(line));
            lines.join("\n")
        }
        Block::Rule | Block::Anchor(_) => String::new(),
        Block::Flow(parts, _) => parts.iter().map(|p| match p { Inline::Text(s) => plain(s), Inline::Img(i) => i.alt.clone(), Inline::Break => "\n".into() }).collect(),
        Block::Aligned(_, bs) | Block::Callout(_, bs) => bs.iter().map(block_text).filter(|t| !t.is_empty()).collect::<Vec<_>>().join("\n\n"),
        Block::Details { summary, blocks, .. } => std::iter::once(plain(summary)).chain(blocks.iter().map(block_text)).filter(|t| !t.is_empty()).collect::<Vec<_>>().join("\n\n"),
    }
}

// ---- code highlighting (the chat has no language tag; a plain scan of what any language has)
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Tok { Plain, Keyword, Str, Comment, Number }
/* i18n-ok: language keywords */ const KEYWORDS: &[&str] = &["fn", "let", "mut", "pub", "use", "mod", "struct", "enum", "impl", "trait", "match", "if", "else", "for", "while", "loop", "return", "const", "static", "async", "await", "def", "class", "import", "from", "as", "in", "not", "and", "or", "None", "True", "False", "function", "var", "export", "new", "this", "self", "true", "false", "null", "nil", "int", "void", "type", "interface", "try", "catch", "throw", "except", "with", "yield", "lambda", "case", "switch", "break", "continue", "package", "func", "go", "defer", "select", "range", "char", "bool", "string"];

/// Token ranges (byte offsets) covering the text in order; consecutive same-kind runs are merged.
pub fn highlight(text: &str) -> Vec<(Range<usize>, Tok)> {
    let b = text.as_bytes(); let mut out: Vec<(Range<usize>, Tok)> = Vec::new(); let mut i = 0;
    let mut add = |r: Range<usize>, t: Tok| { if r.is_empty() { return; } match out.last_mut() { Some((lr, lt)) if *lt == t && lr.end == r.start => lr.end = r.end, _ => out.push((r, t)) } };
    while i < b.len() {
        let c = b[i];
        let rest = &text[i..];
        if rest.starts_with("//") || (c == b'#' && b.get(i + 1) != Some(&b'[') && (i == 0 || b[i - 1] == b'\n' || b[i - 1] == b' ')) || rest.starts_with("--") && (i == 0 || b[i - 1] == b'\n') {
            let e = rest.find('\n').map_or(text.len(), |k| i + k); add(i..e, Tok::Comment); i = e;
        } else if rest.starts_with("/*") {
            let e = rest.find("*/").map_or(text.len(), |k| i + k + 2); add(i..e, Tok::Comment); i = e;
        } else if c == b'"' || c == b'\'' || c == b'`' {
            let mut j = i + 1;
            while j < b.len() && b[j] != c && !(b[j] == b'\n' && c != b'`') { if b[j] == b'\\' { j += 1; } j += 1; }
            let e = (j + 1).min(text.len()); let e = (e..=text.len()).find(|k| text.is_char_boundary(*k)).unwrap_or(text.len());
            // a lone apostrophe in prose is not a string: only close on the same line
            add(i..e, Tok::Str); i = e;
        } else if c.is_ascii_digit() && (i == 0 || !(b[i - 1].is_ascii_alphanumeric() || b[i - 1] == b'_')) {
            let mut j = i; while j < b.len() && (b[j].is_ascii_alphanumeric() || b[j] == b'.' || b[j] == b'_') { j += 1; } add(i..j, Tok::Number); i = j;
        } else if c.is_ascii_alphabetic() || c == b'_' {
            let mut j = i; while j < b.len() && (b[j].is_ascii_alphanumeric() || b[j] == b'_') { j += 1; }
            add(i..j, if KEYWORDS.contains(&&text[i..j]) { Tok::Keyword } else { Tok::Plain }); i = j;
        } else { let n = text[i..].chars().next().map_or(1, char::len_utf8); add(i..i + n, Tok::Plain); i += n; }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    fn j(s: &str) -> Vec<Value> { serde_json::from_str(s).unwrap() }
    #[test] fn inline_styles_nest_and_adjacent_equal_runs_merge() {
        let n = j(r#"[{"tag":"p","kids":[{"text":"a "},{"tag":"strong","kids":[{"text":"b"},{"tag":"em","kids":[{"text":"c"}]}]},{"text":" "},{"tag":"code","kids":[{"text":"d"}]}]}]"#);
        let b = parse(&n);
        let Block::Para(s) = &b[0] else { panic!() };
        assert_eq!(plain(s), "a bc d"); assert_eq!(s.len(), 5);
        assert!(s[1].style.bold && !s[1].style.italic && s[2].style.bold && s[2].style.italic && s[4].style.code);
    }
    #[test] fn links_keep_href_and_file_flag() {
        let b = parse(&j(r#"[{"tag":"p","kids":[{"tag":"a","href":"https://x.io","file":false,"kids":[{"text":"x"}]},{"tag":"a","href":"/tmp/a.rs","file":true,"kids":[{"text":"a.rs"}]}]}]"#));
        let Block::Para(s) = &b[0] else { panic!() };
        assert_eq!(s[0].style.link, Some(Link { href: "https://x.io".into(), file: false })); assert!(s[1].style.link.as_ref().unwrap().file);
    }
    #[test] fn lists_keep_their_numbers_and_quotes_and_rules() {
        let b = parse(&j(r#"[{"tag":"ol","kids":[{"tag":"li","value":3,"kids":[{"text":"three"}]},{"tag":"li","kids":[{"text":"four"}]}]},{"tag":"ul","kids":[{"tag":"li","kids":[{"text":"x"}]}]},{"tag":"blockquote","kids":[{"text":"q"}]},{"tag":"hr","kids":[]}]"#));
        assert_eq!(block_text(&b[0]), "3. three\n4. four"); assert_eq!(block_text(&b[1]), "- x"); assert_eq!(block_text(&b[2]), "q"); assert_eq!(b[3], Block::Rule);
    }
    #[test] fn nested_lists_keep_their_level_and_copy_indented() {
        let b = parse(&j(r#"[{"tag":"ul","kids":[{"tag":"li","kids":[{"text":"a"},{"tag":"ol","kids":[{"tag":"li","n":"2","kids":[{"text":"b"},{"tag":"ul","kids":[{"tag":"li","kids":[{"text":"c"}]}]}]}]}]},{"tag":"li","kids":[{"text":"d"}]}]}]"#));
        let Block::List { items, .. } = &b[0] else { panic!() };
        assert_eq!(items.len(), 2); assert_eq!(plain(&items[0].spans), "a");
        let Block::List { ordered, start, items: inner } = &items[0].sub[0] else { panic!() }; assert!(*ordered); assert_eq!(*start, 2); assert_eq!(inner[0].sub.len(), 1);
        assert_eq!(block_text(&b[0]), "- a\n  2. b\n    - c\n- d");
    }
    #[test] fn the_hubs_copy_kinds_reach_the_spans_and_blocks() {
        let b = parse(&j(r#"[{"tag":"p","kids":[{"text":"run "},{"tag":"code","kids":[{"text":"git status"}],"copy":"cmd"},{"text":" or "},{"tag":"code","kids":[{"text":"foo()"}]}]},
            {"tag":"div","kids":[{"tag":"button","kids":[{"text":"Copy"}]},{"tag":"pre","kids":[{"tag":"code","kids":[{"text":"make\n"}]}],"copy":"cmd"}]}]"#));
        let Block::Para(s) = &b[0] else { panic!("{b:?}") };
        assert_eq!(s.iter().map(|x| (x.text.as_str(), x.style.copy)).collect::<Vec<_>>(), [("run ", None), ("git status", Some(CopyAs::Cmd)), (" or ", None), ("foo()", None)]);
        assert!(matches!(&b[1], Block::Code(t, _, true) if t == "make"));
    }
    #[test] fn a_fenced_block_is_its_code_without_the_copy_button_text() {
        let b = parse(&j(r#"[{"tag":"div","kids":[{"tag":"button","kids":[{"text":"Copy"}]},{"tag":"pre","kids":[{"tag":"code","kids":[{"text":"fn main() {}\n"}]}]}]}]"#));
        assert!(matches!(&b[..], [Block::Code(t, toks, false)] if t == "fn main() {}" && !toks.is_empty()));
    }
    #[test] fn tables_have_a_head_only_when_th_cells_exist() {
        let t = |cell: &str| format!(r#"[{{"tag":"table","kids":[{{"tag":"tr","kids":[{{"tag":"{cell}","kids":[{{"text":"A"}}]}},{{"tag":"{cell}","kids":[{{"text":"B"}}]}}]}},{{"tag":"tr","kids":[{{"tag":"td","kids":[{{"text":"1"}}]}},{{"tag":"td","kids":[{{"text":"2"}}]}}]}}]}}]"#);
        let Block::Table { head, rows } = &parse(&j(&t("th")))[0] else { panic!() }; assert_eq!((head.len(), rows.len()), (2, 1));
        let Block::Table { head, rows } = &parse(&j(&t("td")))[0] else { panic!() }; assert_eq!((head.len(), rows.len()), (0, 2));
        assert_eq!(block_text(&parse(&j(&t("th")))[0]), "A\tB\n1\t2");
    }
    #[test] fn too_many_blocks_say_how_many_were_left_out() {
        let nodes: Vec<Value> = (0..MAX_BLOCKS + 7).map(|i| serde_json::from_str(&format!(r#"{{"tag":"p","kids":[{{"text":"{i}"}}]}}"#)).unwrap()).collect();
        let b = parse(&nodes); assert_eq!(b.len(), MAX_BLOCKS + 1); assert_eq!(block_text(b.last().unwrap()), "… 7 more blocks");
    }
    #[test] fn headings_and_rtl_text_survive() {
        let b = parse(&j(r#"[{"tag":"h2","kids":[{"text":"שלום 世界"}]}]"#));
        assert_eq!(b, vec![Block::Heading(2, vec![Span { text: "שלום 世界".into(), style: Style::default() }])]);
    }
    #[test] fn highlight_covers_the_text_exactly_and_finds_the_kinds() {
        let code = "fn main() { let s = \"hi\"; // note\n  let n = 42; }\n";
        let h = highlight(code);
        assert_eq!(h.first().unwrap().0.start, 0); assert_eq!(h.last().unwrap().0.end, code.len());
        assert!(h.windows(2).all(|w| w[0].0.end == w[1].0.start));
        let kind = |needle: &str| { let at = code.find(needle).unwrap(); h.iter().find(|(r, _)| r.contains(&at)).unwrap().1 };
        assert_eq!(kind("fn"), Tok::Keyword); assert_eq!(kind("\"hi\""), Tok::Str); assert_eq!(kind("// note"), Tok::Comment); assert_eq!(kind("42"), Tok::Number); assert_eq!(kind("main"), Tok::Plain);
    }
    #[test] fn highlight_survives_unicode_and_unclosed_strings() {
        for code in ["let s = \"unterminated 世界", "# 見出し\nx = 'é'", "/* open", "日本語 ok 12abc"] { let h = highlight(code); assert_eq!(h.last().unwrap().0.end, code.len(), "{code}"); }
    }
}

#[cfg(test)]
mod doc_tests {
    use super::*; use core::prelude::v1::test;
    fn j(s: &str) -> Vec<Value> { serde_json::from_str(s).unwrap() }
    #[test] fn a_centred_html_picture_is_an_aligned_flow_with_its_picture() {
        let b = parse(&j(r#"[{"tag":"h2","kids":[{"text":"Day 1"}],"id":"day-1"},{"tag":"p","kids":[{"tag":"img","kids":[],"src":"/p/img/a.png","alt":"A","width":"50%"}],"align":"center"}]"#));
        assert_eq!(b[0], Block::Anchor("day-1".into())); assert!(matches!(&b[1], Block::Heading(2, _)));
        let Block::Aligned(Align::Center, inner) = &b[2] else { panic!("{b:?}") };
        let Block::Flow(parts, 0) = &inner[0] else { panic!() };
        let [Inline::Img(i)] = parts.as_slice() else { panic!("{parts:?}") };
        assert_eq!((i.src.as_str(), i.alt.as_str(), i.width), ("/p/img/a.png", "A", Some(Dim::Pct(50.))));
    }
    #[test] fn a_missing_image_source_keeps_the_alt_text_in_order() {
        let b = parse(&j(r#"[{"tag":"p","kids":[{"text":"Before "},{"tag":"img","alt":"diagram"},{"text":" after"}]}]"#));
        let [Block::Flow(parts, 0)] = b.as_slice() else { panic!("{b:?}") };
        let [Inline::Text(spans)] = parts.as_slice() else { panic!("{parts:?}") };
        assert_eq!(plain(spans), "Before diagram after");
    }
    #[test] fn badges_in_links_keep_their_link_and_text_runs_between() {
        let b = parse(&j(r#"[{"tag":"p","kids":[{"text":"Built "},{"tag":"a","href":"https://ci.io","file":false,"kids":[{"tag":"img","kids":[],"src":"https://x/b.svg","alt":"CI"}]},{"text":" "},{"tag":"img","kids":[],"src":"https://x/c.svg"}]}]"#));
        let Block::Flow(p, 0) = &b[0] else { panic!("{b:?}") };
        assert_eq!(p.len(), 3, "the lone space between pictures is no text: {p:?}");
        let Inline::Img(i) = &p[1] else { panic!() }; assert_eq!(i.link.as_ref().map(|l| l.href.as_str()), Some("https://ci.io"));
    }
    #[test] fn alerts_details_tasks_and_pictures_for_dark_windows() {
        let b = parse(&j(r#"[{"tag":"blockquote","alert":"warning","kids":[{"tag":"p","kids":[{"text":"Hot"}]}]},
            {"tag":"details","kids":[{"tag":"summary","kids":[{"text":"More"}]},{"tag":"p","kids":[{"text":"x"}]}]},
            {"tag":"ul","kids":[{"tag":"li","checked":"true","kids":[{"text":"done"}]},{"tag":"li","checked":"false","kids":[{"text":"todo"}]}]},
            {"tag":"picture","kids":[{"tag":"source","media":"(prefers-color-scheme: dark)","src":"/d.png","kids":[]},{"tag":"img","src":"/l.png","kids":[]}]}]"#));
        assert!(matches!(&b[0], Block::Callout(Some(k), bs) if k == "warning" && bs.len() == 1));
        assert!(matches!(&b[1], Block::Details { open: false, blocks, .. } if blocks.len() == 1));
        assert_eq!(block_text(&b[2]), "- [x] done\n- [ ] todo");
        let Block::Flow(p, _) = &b[3] else { panic!() }; let Inline::Img(i) = &p[0] else { panic!() };
        assert_eq!((i.source(false), i.source(true)), ("/d.png", "/l.png"));
    }
    #[test] fn strike_kbd_and_sup_are_styles() {
        let Block::Para(s) = &parse(&j(r#"[{"tag":"p","kids":[{"tag":"del","kids":[{"text":"a"}]},{"tag":"kbd","kids":[{"text":"b"}]},{"tag":"sup","kids":[{"text":"c"}]}]}]"#))[0] else { panic!() };
        assert!(s[0].style.strike && s[1].style.kbd && s[2].style.small);
    }
    #[test] fn a_chat_quote_is_still_one_quote() {
        assert_eq!(parse(&j(r#"[{"tag":"blockquote","kids":[{"text":"q "},{"tag":"strong","kids":[{"text":"b"}]}]}]"#)).len(), 1);
        assert!(matches!(&parse(&j(r#"[{"tag":"blockquote","kids":[{"text":"q"}]}]"#))[0], Block::Quote(_)));
    }
}

#[cfg(test)]
mod link_tests {
    use super::*; use core::prelude::v1::test;
    fn links(t: &str) -> Vec<(String, bool)> { linkify(t).into_iter().filter_map(|s| s.style.link.map(|l| (l.href, l.file))).collect() }
    #[test] fn web_addresses_and_paths_become_links_without_trailing_punctuation() {
        assert_eq!(links("see https://example.com/a?b=1, then /home/h/x.rs:12. ok"), vec![("https://example.com/a?b=1".to_string(), false), ("/home/h/x.rs:12".to_string(), true)]);
        assert_eq!(links("(~/notes/a.md)"), vec![("~/notes/a.md".to_string(), true)]);
    }
    #[test] fn inline_runs_surround_anchors_and_large_ordered_lists() {
        let nodes = serde_json::json!([
            {"text":"α"}, {"text":"β"}, {"tag":"a","kids":[],"id":"mark"}, {"text":"γ"},
            {"tag":"ol","kids":[{"tag":"li","n":u64::MAX.to_string(),"kids":[{"text":"a"}]},
                                {"tag":"li","kids":[{"text":"b"}]}]}, {"text":"δ"}
        ]);
        let blocks = parse(nodes.as_array().unwrap());
        assert!(matches!(&blocks[1], Block::Anchor(id) if id == "mark"));
        assert_eq!(blocks.iter().map(block_text).collect::<Vec<_>>(),
            ["αβ", "", "γ", "18446744073709551615. a\n18446744073709551616. b", "δ"]);
    }
    #[test] fn nested_brackets_preserve_word_boundaries_and_unicode() {
        let id = "t1234567890-1";
        let t = format!("{}板.step] ({id}) {id}[x] {id}(x) other.step[x]", "[(".repeat(4096));
        assert_eq!(plain(&linkify(&t)), t);
        assert_eq!(links(&t), vec![("板.step".into(), true), (format!("backplane://thread/{id}"), false)]);
        assert!(links("🧰🧰 fi🧰🧰 file:/板").is_empty());
    }
    #[test] fn a_typed_backplane_link_is_a_link() {
        assert_eq!(links("see backplane://thread/t1794241204-133."), vec![("backplane://thread/t1794241204-133".to_string(), false)]);
    }
    #[test] fn plain_words_slashes_and_mid_word_urls_are_not_links() {
        assert!(links("and/or a / b // c http://").is_empty()); assert!(links("xhttps://example.com").is_empty());
    }
    #[test] fn design_files_named_alone_and_file_addresses_are_file_links() {
        assert_eq!(links("open main.kicad_sch, then boards/a.kicad_pcb:3 and file:///w/x%20y.step."), vec![("main.kicad_sch".to_string(), true), ("boards/a.kicad_pcb:3".to_string(), true), ("file:///w/x%20y.step".to_string(), true)]);
        assert!(links("x.rs main.c version 1.2 .kicad_pcb").is_empty(), "{:?}", links("x.rs main.c version 1.2 .kicad_pcb"));
    }
    #[test] fn the_spans_keep_every_character() { let t = "a https://x.io/p, b /tmp/q é"; assert_eq!(linkify(t).iter().map(|s| s.text.as_str()).collect::<String>(), t); }
    #[test] fn user_segments_put_a_pill_in_the_place_of_each_reference_word() {
        let j = |v: serde_json::Value| RefChip::of(&v).unwrap();
        let ok = j(serde_json::json!({"word": "$review", "kind": "skill", "name": "pk:review", "state": "ok", "desc": "Reviews a board.", "path": "/s/review/SKILL.md"}));
        let gone = j(serde_json::json!({"word": "$skill-creator", "kind": "skill", "name": "skill-creator", "state": "missing", "note": "no such skill here"}));
        let older = j(serde_json::json!({"word": "$nope-x", "kind": "skill", "label": "nope-x · no such skill here", "note": "no such skill here"}));
        assert!(older.missing() && older.name == "nope-x", "an older hub's chip says it in its note");
        let model = j(serde_json::json!({"word": "&claude/opus[1m]", "kind": "model", "id": "", "label": "Opus (1M)"}));
        let bot = j(serde_json::json!({"word": "@bible-bot", "kind": "bot", "id": "h|b1", "label": "Bible Bot", "desc": "Reads the good book."}));
        let thread = j(serde_json::json!({"word": ">fix-perf-lag", "kind": "thread", "id": "h|t1", "label": "Fix perf lag", "desc": "Rocket Lab"}));
        let project = j(serde_json::json!({"word": "%rocket-lab", "kind": "project", "id": "h|p1", "label": "Rocket Lab"}));
        let room = j(serde_json::json!({"word": "#lab", "kind": "room", "id": "h|r1", "label": "Lab"}));
        assert!(RefChip::of(&serde_json::json!({"word": "@x", "kind": "odd"})).is_none() && RefChip::of(&serde_json::json!({"word": "", "kind": "bot"})).is_none());
        let txt = "Ask @bible-bot about >fix-perf-lag in (%rocket-lab), post to #lab with [&claude/opus[1m]]. Do we have a $skill-creator skill? Run $review; not $review/x, a@bible-bot, @ghost or https://x.io/?a=1&claude/opus[1m]";
        let all = [ok.clone(), gone.clone(), model, bot.clone(), thread.clone(), project, room];
        let segs = user_segments(txt, &all, true);
        let back: String = segs.iter().map(|s| match s { UserSeg::Span(sp) => sp.text.as_str(), UserSeg::Pill(k) => k.word.as_str() }).collect();
        assert_eq!(back, txt, "every character is kept, in order");
        let pills: Vec<(&str, &str)> = segs.iter().filter_map(|s| match s { UserSeg::Pill(k) => Some((k.word.as_str(), k.kind.as_str())), _ => None }).collect();
        assert_eq!(pills, [("@bible-bot", "bot"), (">fix-perf-lag", "thread"), ("%rocket-lab", "project"), ("#lab", "room"), ("&claude/opus[1m]", "model"), ("$skill-creator", "skill"), ("$review", "skill")], "each kind, whole words only, and not inside a link");
        assert!(segs.iter().any(|s| matches!(s, UserSeg::Span(sp) if sp.style.link.is_some() && sp.text.contains("&claude/opus"))));
        assert_eq!(ok.tip(), ("$pk:review".to_string(), "Reviews a board.".to_string())); assert_eq!(gone.tip().1, "No such skill here");
        assert_eq!(bot.tip(), ("Bible Bot".to_string(), "Reads the good book.\nbot".to_string())); assert_eq!(thread.tip().1, "Rocket Lab\nthread");
        assert_eq!((bot.opens(), thread.opens(), ok.opens()), (Some(("bot".into(), "h|b1".into())), Some(("thread".into(), "h|t1".into())), None), "a bot and a thread open from their pill");
        assert!(user_segments("plain $review and @bible-bot", &[], true).iter().all(|s| !s.is_chip()), "no ref, no pill");
    }
    #[test] fn plain_fallback_parses_inline_code_file_links_and_fenced_blocks() {
        let bs = plain_fallback("See `EPC2306` and `/etc/hosts`:\n```bash\necho ok\n```\nDone.");
        assert_eq!(bs.len(), 3);
        let Block::Para(s) = &bs[0] else { panic!("{bs:?}") };
        assert!(s.iter().any(|sp| sp.text == "EPC2306" && sp.style.code));
        assert!(s.iter().any(|sp| sp.text == "/etc/hosts" && sp.style.code && sp.style.link.as_ref().is_some_and(|l| l.file)));
        assert!(matches!(&bs[1], Block::Code(c, _, true) if c == "echo ok"));
        assert!(matches!(&bs[2], Block::Para(sp) if plain(sp) == "Done."));
    }
    #[test] fn scoped_linkify_and_fallback_keep_relative_design_paths_unlinked() {
        let spans = linkify_scoped("Check mech/case_top.stl and main.kicad_sch vs /w/amp/mech/case_top.stl and file:///w/amp/docs/GUIDE.md", false);
        let links: Vec<&str> = spans.iter().filter_map(|sp| sp.style.link.as_ref().map(|l| l.href.as_str())).collect();
        assert_eq!(links, vec!["/w/amp/mech/case_top.stl", "file:///w/amp/docs/GUIDE.md"]);

        let bs = plain_fallback_scoped("Print `mech/case_top.stl` or main.kicad_sch and `/w/amp/mech/case_top.stl`", false);
        let Block::Para(s) = &bs[0] else { panic!("{bs:?}") };
        assert!(s.iter().any(|sp| sp.text == "mech/case_top.stl" && sp.style.code && sp.style.link.is_none()));
        assert!(!s.iter().any(|sp| sp.text == "main.kicad_sch" && sp.style.link.is_some()));
        assert!(s.iter().any(|sp| sp.text == "/w/amp/mech/case_top.stl" && sp.style.code && sp.style.link.as_ref().is_some_and(|l| l.file)));
    }
    #[test] fn bare_and_inline_code_thread_and_room_ids_are_clickable_in_gpui() {
        let spans = linkify_scoped("Check t1796871676-94 and (r1796852300-4217245), not git-123, t123-4, or foo-t1796871676-94.", false);
        let got: Vec<(&str, &str, bool)> = spans.iter().filter_map(|sp| sp.style.link.as_ref().map(|l| (sp.text.as_str(), l.href.as_str(), l.file))).collect();
        assert_eq!(got, vec![
            ("t1796871676-94", "backplane://thread/t1796871676-94", false),
            ("r1796852300-4217245", "backplane://room/r1796852300-4217245", false),
        ]);
        assert_eq!(plain(&spans), "Check t1796871676-94 and (r1796852300-4217245), not git-123, t123-4, or foo-t1796871676-94.");

        let bs = plain_fallback_scoped("See t1796871676-94, `t1796871676-94`, `r1796852300-4217245`, `git-123`:\n```\nt1796871676-94\nr1796852300-4217245\n```", false);
        assert_eq!(bs.len(), 2);
        let Block::Para(s) = &bs[0] else { panic!("{bs:?}") };
        assert!(s.iter().any(|sp| sp.text == "t1796871676-94" && !sp.style.code && sp.style.link == Some(Link { href: "backplane://thread/t1796871676-94".into(), file: false })));
        assert!(s.iter().any(|sp| sp.text == "t1796871676-94" && sp.style.code && sp.style.link == Some(Link { href: "backplane://thread/t1796871676-94".into(), file: false })));
        assert!(s.iter().any(|sp| sp.text == "r1796852300-4217245" && sp.style.code && sp.style.link == Some(Link { href: "backplane://room/r1796852300-4217245".into(), file: false })));
        assert!(s.iter().any(|sp| sp.text == "git-123" && sp.style.code && sp.style.link.is_none()));
        assert!(matches!(&bs[1], Block::Code(c, _, false) if c == "t1796871676-94\nr1796852300-4217245"));
    }
    #[test] fn a_design_word_that_starts_with_a_non_ascii_letter_does_not_panic() {
        let kr = "보드: C:/Users/user/Documents/설계 자료/board/main.kicad_pcb";
        let spans = linkify_scoped(kr, true);
        assert_eq!(plain(&spans), kr, "every character is kept");
        assert_eq!(links(kr), vec![("자료/board/main.kicad_pcb".to_string(), true)]);
        for sample in ["設計.kicad_sch", "é/x.step", "자.kicad_pcb", "😀/a.stl"] {
            assert_eq!(plain(&linkify_scoped(sample, true)), sample, "no panic and every char kept for {sample}");
        }
    }
}

