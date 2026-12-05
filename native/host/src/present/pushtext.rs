//! The words of a mailroom push card (present/mailpush.rs): a tell's Markdown read into runs, so a card's one-line summaries are plain text with no
//! mark left in them, a preview is cut between words and never inside a code span or a link, and a link to a file reads as the file's name.
//! Pure: no IO. Only the inline marks a tell uses (bold, italic, code, links, bare addresses); blocks (lists, tables, fences) stay with the clients'
//! own Markdown, which draws a card's whole body.

/// One run of a line: its words and how they are marked.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Seg { pub text: String, pub bold: bool, pub italic: bool, pub code: bool, pub href: String }

#[derive(Clone, Default)]
struct St { bold: bool, italic: bool, href: String }

const SCHEMES: [&str; 4] = ["https://", "http://", "file://", "backplane://"];
const MAX_DEPTH: usize = 6;

/// A line's inline Markdown as runs. A mark with no partner (a line an older hub cut in the middle of `**bold**`) is left out; a link cut inside its
/// address keeps its label.
pub fn inline(s: &str) -> Vec<Seg> {
    let cs: Vec<char> = s.chars().collect();
    let mut out = Vec::new();
    inl(&cs, &St::default(), &mut out, 0);
    merge(out)
}

fn merge(segs: Vec<Seg>) -> Vec<Seg> {
    let mut out: Vec<Seg> = Vec::with_capacity(segs.len());
    for s in segs {
        if s.text.is_empty() { continue }
        match out.last_mut() {
            Some(l) if l.bold == s.bold && l.italic == s.italic && l.code == s.code && l.href == s.href && !s.code => l.text.push_str(&s.text),
            _ => out.push(s),
        }
    }
    out
}

fn starts(cs: &[char], i: usize, pat: &str) -> bool {
    let mut k = i;
    for p in pat.chars() { if cs.get(k) != Some(&p) { return false } k += 1; }
    true
}
fn run_len(cs: &[char], i: usize, c: char) -> usize { cs[i..].iter().take_while(|x| **x == c).count() }
/// The next run of exactly `n` backticks at or after `from`.
fn code_end(cs: &[char], from: usize, n: usize) -> Option<usize> {
    let mut i = from;
    while i < cs.len() {
        if cs[i] == '`' { let m = run_len(cs, i, '`'); if m == n { return Some(i) } i += m; } else { i += 1; }
    }
    None
}
/// Past a code span that opens at `i` (so a mark inside it is not read as one).
fn skip_code(cs: &[char], i: usize) -> usize {
    let n = run_len(cs, i, '`');
    match code_end(cs, i + n, n) { Some(e) => e + n, None => i + n }
}
/// The closing pair `cc` at or after `from`.
fn pair_end(cs: &[char], from: usize, c: char) -> Option<usize> {
    let mut i = from;
    while i + 1 < cs.len() {
        if cs[i] == '`' { i = skip_code(cs, i); continue }
        if cs[i] == '\\' { i += 2; continue }
        if cs[i] == c && cs[i + 1] == c && i > from { return Some(i) }
        i += 1;
    }
    None
}
/// The closing single `c` of an emphasis that opened before `from`: after a word, not half of a pair, and for `_` not inside a word.
fn single_end(cs: &[char], from: usize, c: char) -> Option<usize> {
    let mut i = from;
    while i < cs.len() {
        if cs[i] == '`' { i = skip_code(cs, i); continue }
        if cs[i] == '\\' { i += 2; continue }
        if cs[i] == c && i > from && !cs[i - 1].is_whitespace() && cs.get(i + 1) != Some(&c) && cs[i - 1] != c
            && (c == '*' || !cs.get(i + 1).is_some_and(|n| n.is_alphanumeric())) { return Some(i) }
        i += 1;
    }
    None
}
/// `[label](dest)` at `i` (on its `[`): the label's end, the address and where the link ends. `cut`: the address ran to the end of the line with no `)`.
fn link_at(cs: &[char], i: usize) -> Option<(usize, String, usize, bool)> {
    let mut depth = 0usize; let mut j = i;
    let close = loop {
        if j >= cs.len() { return None }
        match cs[j] {
            '`' => { j = skip_code(cs, j); continue }
            '\\' => { j += 2; continue }
            '[' => depth += 1,
            ']' => { depth -= 1; if depth == 0 { break j } }
            '\n' => return None,
            _ => {}
        }
        j += 1;
    };
    if cs.get(close + 1) != Some(&'(') { return None }
    let mut k = close + 2; let mut par = 1usize;
    while k < cs.len() {
        match cs[k] { '(' => par += 1, ')' => { par -= 1; if par == 0 { break } }, '\n' => break, _ => {} }
        k += 1;
    }
    let cut = k >= cs.len() || cs[k] != ')';
    let mut dest: String = cs[close + 2..k.min(cs.len())].iter().collect();
    // `(dest "title")`
    if let Some(q) = dest.find(" \"") { dest.truncate(q); }
    let dest = dest.trim().trim_start_matches('<').trim_end_matches('>').to_string();
    Some((close, dest, if cut { k.min(cs.len()) } else { k + 1 }, cut))
}
/// Whether a link's address is one: an address with a scheme, a path, or an anchor. `[note](see below)` is words in brackets.
fn linkish(d: &str) -> bool {
    !d.is_empty() && (d.contains("://") || d.starts_with('/') || d.starts_with("~/") || d.starts_with("./") || d.starts_with("../") || d.starts_with('#') || d.starts_with("mailto:")
        || (!d.contains(char::is_whitespace) && (d.contains('/') || d.contains('.'))))
}
pub fn is_file_href(h: &str) -> bool {
    h.starts_with("file://") || h.starts_with('/') || h.starts_with("~/") || h.starts_with("./") || h.starts_with("../") || (!h.contains("://") && !h.starts_with('#') && !h.starts_with("mailto:"))
}
/// A path's last name, with the line it points at (`a/b/main.rs:12` reads `main.rs:12`).
pub fn base_name(p: &str) -> String {
    let p = p.strip_prefix("file://").unwrap_or(p).trim_end_matches('/');
    let b = p.rsplit('/').next().unwrap_or(p);
    let b = b.replace("%20", " ");
    if b.is_empty() { p.to_string() } else { b }
}
/// A bare address as few words: a pull request by its number, a commit by its first seven, a release by its tag, a file by its name, else the host
/// and the start of its path.
pub fn short_url(u: &str) -> String {
    if let Some(rest) = u.strip_prefix("https://github.com/").or_else(|| u.strip_prefix("http://github.com/")) {
        let parts: Vec<&str> = rest.split('/').collect();
        if parts.len() >= 4 {
            let tail: String = parts[3].chars().take_while(|c| !matches!(c, '#' | '?')).collect();
            match parts[2] {
                "pull" | "issues" if tail.chars().all(|c| c.is_ascii_digit()) && !tail.is_empty() => return format!("#{tail}"),
                "commit" if tail.len() >= 7 => return tail.chars().take(7).collect(),
                "releases" if parts.len() >= 5 && parts[3] == "tag" => return parts[4].to_string(),
                _ => {}
            }
        }
    }
    if u.starts_with("backplane://thread/") { return "thread".into() }
    if u.starts_with("file://") { return base_name(u) }
    let bare = u.split_once("://").map_or(u, |(_, r)| r);
    let bare = bare.strip_prefix("www.").unwrap_or(bare);
    let (host, path) = bare.split_once('/').map_or((bare, ""), |(h, p)| (h, p));
    let path = path.trim_end_matches('/');
    if path.is_empty() { host.to_string() } else if path.chars().count() <= 28 { format!("{host}/{path}") } else { format!("{host}/…") }
}
/// A link's label as it should read: a path names its file, an address is said in short.
fn relabel(inner: &mut Vec<Seg>, href: &str) {
    let label: String = inner.iter().map(|s| s.text.as_str()).collect();
    let l = label.trim();
    let code = inner.iter().any(|s| s.code); let (bold, italic) = (inner.iter().all(|s| s.bold), inner.iter().all(|s| s.italic));
    let new = if SCHEMES.iter().any(|s| l.starts_with(s)) { Some(short_url(l)) }
        else if is_file_href(href) && l.contains('/') && !l.contains(char::is_whitespace) { Some(base_name(l)) }
        else { None };
    if let Some(text) = new { *inner = vec![Seg { text, bold, italic, code, href: href.to_string() }]; }
}

fn inl(cs: &[char], st: &St, out: &mut Vec<Seg>, depth: usize) {
    let seg = |text: String, st: &St, code: bool| Seg { text, bold: st.bold, italic: st.italic, code, href: st.href.clone() };
    if depth > MAX_DEPTH { out.push(seg(cs.iter().collect(), st, false)); return }
    let mut buf = String::new(); let mut i = 0usize;
    macro_rules! flush { () => { if !buf.is_empty() { out.push(seg(std::mem::take(&mut buf), st, false)); } } }
    while i < cs.len() {
        let c = cs[i];
        if c == '\\' && cs.get(i + 1).is_some_and(|n| n.is_ascii_punctuation()) { buf.push(cs[i + 1]); i += 2; continue }
        if c == '`' {
            let n = run_len(cs, i, '`');
            if let Some(e) = code_end(cs, i + n, n) {
                flush!();
                let t: String = cs[i + n..e].iter().collect();
                let t = if t.len() > 2 && t.starts_with(' ') && t.ends_with(' ') { t[1..t.len() - 1].to_string() } else { t };
                if !t.is_empty() { out.push(seg(t, st, true)); }
                i = e + n; continue
            }
            i += n; continue
        }
        let img = c == '!' && cs.get(i + 1) == Some(&'[');
        if c == '[' || img {
            let at = if img { i + 1 } else { i };
            if let Some((close, dest, end, cut)) = link_at(cs, at) {
                if cut || linkish(&dest) {
                    flush!();
                    // a picture is its words; a link cut inside its address keeps its label and loses the address
                    let keep = !img && !cut && st.href.is_empty();
                    let mut inner = Vec::new();
                    inl(&cs[at + 1..close], &St { href: if keep { dest.clone() } else { st.href.clone() }, ..st.clone() }, &mut inner, depth + 1);
                    if !img && st.href.is_empty() { relabel(&mut inner, &dest); if !keep { for s in inner.iter_mut() { s.href.clear(); } } }
                    out.extend(inner);
                    i = end; continue
                }
            }
        }
        if c == '<' {
            if let Some(e) = cs[i + 1..].iter().position(|x| *x == '>' || x.is_whitespace()).map(|p| p + i + 1).filter(|e| cs[*e] == '>') {
                let u: String = cs[i + 1..e].iter().collect();
                if SCHEMES.iter().any(|s| u.starts_with(s)) && st.href.is_empty() {
                    flush!(); out.push(Seg { text: short_url(&u), bold: st.bold, italic: st.italic, code: false, href: u }); i = e + 1; continue
                }
            }
        }
        if st.href.is_empty() && (i == 0 || !cs[i - 1].is_alphanumeric()) && SCHEMES.iter().any(|s| starts(cs, i, s)) {
            let mut e = i; let mut par = 0i32;
            while e < cs.len() {
                let x = cs[e];
                if x.is_whitespace() || matches!(x, '<' | '>' | '"' | '`' | ']' | '…') { break }
                if x == '(' { par += 1 } else if x == ')' { if par == 0 { break } par -= 1 }
                e += 1;
            }
            while e > i && matches!(cs[e - 1], '.' | ',' | ';' | ':' | '!' | '?' | '\'' | '*' | '_') { e -= 1; }
            let u: String = cs[i..e].iter().collect();
            if u.split_once("://").is_some_and(|(_, r)| !r.is_empty()) {
                // an address an older hub cut short names where it went and links nowhere
                let cut = cs.get(e) == Some(&'…');
                flush!(); out.push(Seg { text: short_url(&u), bold: st.bold, italic: st.italic, code: false, href: if cut { String::new() } else { u } }); i = e; continue
            }
        }
        if (c == '*' || c == '_') && cs.get(i + 1) == Some(&c) {
            if let Some(e) = pair_end(cs, i + 2, c) {
                flush!(); inl(&cs[i + 2..e], &St { bold: true, ..st.clone() }, out, depth + 1); i = e + 2; continue
            }
            i += 2; continue
        }
        if c == '~' && cs.get(i + 1) == Some(&'~') {
            if let Some(e) = pair_end(cs, i + 2, '~') { flush!(); inl(&cs[i + 2..e], st, out, depth + 1); i = e + 2; continue }
            i += 2; continue
        }
        if c == '*' || c == '_' {
            let before_word = i == 0 || !cs[i - 1].is_alphanumeric();
            let opens = cs.get(i + 1).is_some_and(|n| !n.is_whitespace()) && (c == '*' || before_word);
            if opens {
                if let Some(e) = single_end(cs, i + 1, c) { flush!(); inl(&cs[i + 1..e], &St { italic: true, ..st.clone() }, out, depth + 1); i = e + 1; continue }
            }
            // a `_` in a name and a `*` between spaces are themselves; a `*` that opened nothing is a mark cut off
            let alone = (i == 0 || cs[i - 1].is_whitespace()) && cs.get(i + 1).map_or(true, |n| n.is_whitespace());
            if c == '_' || alone { buf.push(c); }
            i += 1; continue
        }
        buf.push(c); i += 1;
    }
    flush!();
}

/// The runs' words alone.
pub fn plain(segs: &[Seg]) -> String { segs.iter().map(|s| s.text.as_str()).collect() }
pub fn len(segs: &[Seg]) -> usize { segs.iter().map(|s| s.text.chars().count()).sum() }

fn href_md(h: &str) -> String {
    if !h.contains(|c: char| c.is_whitespace() || c == '(' || c == ')') { return h.to_string() }
    if h.contains("://") { h.replace(' ', "%20").replace('(', "%28").replace(')', "%29") } else { format!("<{h}>") }
}
fn leaf_md(s: &Seg) -> String {
    let body = if s.code { let tick = if s.text.contains('`') { "``" } else { "`" }; let pad = if s.text.starts_with('`') || s.text.ends_with('`') { " " } else { "" }; format!("{tick}{pad}{}{pad}{tick}", s.text) }
        else { s.text.clone() };
    if s.href.is_empty() { body } else { format!("[{body}]({})", href_md(&s.href)) }
}
/// A span of runs inside one mark: the mark hugs its words (`**bold** `, never `**bold **`, which is no bold at all).
fn wrapped(inner: String, mark: &str) -> String {
    let lead = inner.len() - inner.trim_start().len(); let trail = inner.len() - inner.trim_end().len();
    if lead + trail >= inner.len() { return inner }
    format!("{}{mark}{}{mark}{}", &inner[..lead], &inner[lead..inner.len() - trail], &inner[inner.len() - trail..])
}
fn group_md(segs: &[Seg], level: u8) -> String {
    if level == 2 { return segs.iter().map(leaf_md).collect() }
    let on = |s: &Seg| if level == 0 { s.bold } else { s.italic };
    let mut out = String::new(); let mut i = 0;
    while i < segs.len() {
        let mut j = i; while j < segs.len() && on(&segs[j]) == on(&segs[i]) { j += 1; }
        let inner = group_md(&segs[i..j], level + 1);
        out.push_str(&if on(&segs[i]) { wrapped(inner, if level == 0 { "**" } else { "*" }) } else { inner });
        i = j;
    }
    out
}
/// The runs as Markdown again: every mark closed, a link whole.
pub fn to_md(segs: &[Seg]) -> String { group_md(segs, 0) }

/// The runs within `max` characters: cut between words, never inside a code span or a link, an ellipsis where it stops. `true` when it was cut.
pub fn clip(segs: &[Seg], max: usize) -> (Vec<Seg>, bool) {
    if len(segs) <= max { return (segs.to_vec(), false) }
    let budget = max.saturating_sub(1); let mut used = 0usize; let mut out: Vec<Seg> = Vec::new();
    for s in segs {
        let n = s.text.chars().count();
        if used + n <= budget { used += n; out.push(s.clone()); continue }
        let room = budget - used;
        if s.code || !s.href.is_empty() {
            // a code span or a link stays whole or goes; alone on the line it is cut, still inside its mark
            if out.is_empty() { let t: String = s.text.chars().take(room).collect(); out.push(Seg { text: t, ..s.clone() }); }
        } else {
            let head: String = s.text.chars().take(room).collect();
            let cut = match head.rfind(char::is_whitespace) { Some(p) => head[..p].to_string(), None if out.is_empty() => head, None => String::new() };
            if !cut.trim().is_empty() || !out.is_empty() { out.push(Seg { text: cut, ..s.clone() }); }
        }
        break
    }
    // no space, opening bracket or joining mark is left hanging before the ellipsis
    while let Some(l) = out.last_mut() {
        if l.code || !l.href.is_empty() { break }
        let t = l.text.trim_end_matches(|c: char| c.is_whitespace() || matches!(c, '(' | '[' | '{' | ',' | ';' | ':' | '—' | '–' | '-' | '/' | '·')).to_string();
        if t.is_empty() { out.pop(); } else { l.text = t; break }
    }
    out.push(Seg { text: "…".into(), ..Seg::default() });
    (merge(out), true)
}

/// A line without the marks of the block it is in (a heading's `#`, a list's bullet or number, a quote's `>`, a task's box).
pub fn strip_block_prefix(line: &str) -> &str {
    let mut t = line.trim();
    loop {
        let before = t;
        t = t.trim_start_matches('#').trim_start();
        if let Some(r) = t.strip_prefix('>') { t = r.trim_start(); }
        for b in ["- ", "* ", "+ ", "• "] { if let Some(r) = t.strip_prefix(b) { t = r.trim_start(); } }
        let digits = t.chars().take_while(char::is_ascii_digit).count();
        if digits > 0 && digits <= 3 { if let Some(r) = t[digits..].strip_prefix(". ").or_else(|| t[digits..].strip_prefix(") ")) { t = r.trim_start(); } }
        for b in ["[ ] ", "[x] ", "[X] "] { if let Some(r) = t.strip_prefix(b) { t = r.trim_start(); } }
        if t == before { return t }
    }
}
pub fn is_fence(line: &str) -> bool { let t = line.trim_start(); t.starts_with("```") || t.starts_with("~~~") }
/// A line that draws a rule or a table's dashes: no words of its own.
pub fn is_rule(line: &str) -> bool {
    let t = line.trim();
    t.len() >= 3 && t.chars().all(|c| matches!(c, '-' | '*' | '_' | '=' | '|' | ':' | ' ')) && t.chars().any(|c| matches!(c, '-' | '*' | '_' | '='))
}

/// Where a sentence ends inside `min..=max` characters of a line, as (run, byte offset just past its mark), so a long line's first sentence can be
/// its headline. Never inside a code span or a link, nor after an abbreviation or a number's point.
pub fn sentence_end(segs: &[Seg], min: usize, max: usize) -> Option<(usize, usize)> {
    let mut seen = 0usize;
    for (si, s) in segs.iter().enumerate() {
        if s.code || !s.href.is_empty() { seen += s.text.chars().count(); continue }
        let cs: Vec<(usize, char)> = s.text.char_indices().collect();
        for (k, (b, c)) in cs.iter().enumerate() {
            let at = seen + k + 1;
            if at > max { return None }
            if !matches!(c, '.' | '!' | '?') || at < min { continue }
            let Some((_, next)) = cs.get(k + 1) else { continue };
            if !next.is_whitespace() { continue }
            let after = cs.get(k + 2).map(|x| x.1);
            if after.is_some_and(|a| a.is_lowercase()) { continue }
            let word: String = s.text[..*b].chars().rev().take_while(|x| x.is_alphanumeric() || *x == '.').collect::<String>().chars().rev().collect();
            if *c == '.' && (word.chars().count() <= 1 || word.chars().all(|x| x.is_ascii_digit()) || ["e.g", "i.e", "vs", "etc", "approx", "no", "fig"].contains(&word.to_ascii_lowercase().as_str())) { continue }
            return Some((si, b + c.len_utf8()))
        }
        seen += cs.len();
    }
    None
}
/// The runs split at `sentence_end`'s place: the sentence, and what follows it.
pub fn split_at(segs: &[Seg], at: (usize, usize)) -> (Vec<Seg>, Vec<Seg>) {
    let (si, b) = at;
    let mut head = segs[..si].to_vec(); let mut tail = Vec::new();
    head.push(Seg { text: segs[si].text[..b].to_string(), ..segs[si].clone() });
    let rest = segs[si].text[b..].trim_start();
    if !rest.is_empty() { tail.push(Seg { text: rest.to_string(), ..segs[si].clone() }); }
    tail.extend_from_slice(&segs[si + 1..]);
    (merge(head), merge(tail))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn p(s: &str) -> String { plain(&inline(s)) }
    fn m(s: &str) -> String { to_md(&inline(s)) }

    #[test] fn marks_are_read_and_never_left_in_the_plain_words() {
        assert_eq!(p("iOS build **Backplane 0.16.5 (`202612041559`)** is uploaded (`d9fd9fb8c9`, [#2014](https://github.com/o/r/pull/2014))."),
            "iOS build Backplane 0.16.5 (202612041559) is uploaded (d9fd9fb8c9, #2014).");
        assert_eq!(p("a *little* _more_ ~~less~~ and snake_case_name, 2 * 3"), "a little more less and snake_case_name, 2 * 3");
        assert_eq!(p("\\*not bold\\* and ![a picture](https://x.test/a.png)"), "*not bold* and a picture");
    }
    #[test] fn a_mark_cut_off_by_an_older_hub_is_left_out() {
        assert_eq!(p("Multispectral AR Monocular needs Lattice Radiant** — PPS study finished"), "Multispectral AR Monocular needs Lattice Radiant — PPS study finished");
        assert_eq!(p("uploaded (`d9fd9fb8c9`, [#2014](https://github.com/B…"), "uploaded (d9fd9fb8c9, #2014");
        assert_eq!(p("Install **Lattice Radi…"), "Install Lattice Radi…");
        assert_eq!(p("an open `code span"), "an open code span");
    }
    #[test] fn a_file_link_reads_as_the_files_name_and_keeps_its_address() {
        let s = inline("Fixed in [/home/user/proj/mobile/ios/DataViews.swift](file:///home/user/proj/mobile/ios/DataViews.swift) today");
        assert_eq!(plain(&s), "Fixed in DataViews.swift today");
        assert_eq!(s[1].href, "file:///home/user/proj/mobile/ios/DataViews.swift");
        assert_eq!(to_md(&s), "Fixed in [DataViews.swift](file:///home/user/proj/mobile/ios/DataViews.swift) today");
        assert_eq!(m("see [`src/a b/main.rs:12`](/home/user/src/main.rs)"), "see [`src/a b/main.rs:12`](/home/user/src/main.rs)", "a label with a space is the writer's own words");
        assert_eq!(p("see [`/home/user/src/main.rs:12`](/home/user/src/main.rs)"), "see main.rs:12");
    }
    #[test] fn a_bare_address_is_said_in_short() {
        assert_eq!(p("merged https://github.com/o/r/pull/1406."), "merged #1406.");
        assert_eq!(m("merged https://github.com/o/r/pull/1406."), "merged [#1406](https://github.com/o/r/pull/1406).");
        assert_eq!(p("(backplane://thread/t-kicad)"), "(thread)");
        assert_eq!(short_url("https://github.com/o/r/commit/0123456789abcdef"), "0123456");
        assert_eq!(short_url("https://github.com/o/r/releases/tag/v0.16.2"), "v0.16.2");
        assert_eq!(short_url("https://www.example.com/a/very/long/path/that/goes/on/and/on"), "example.com/…");
    }
    #[test] fn markdown_written_again_closes_every_mark_and_hugs_its_words() {
        assert_eq!(m("**Backplane 0.16.5 (`2026`)** with cards"), "**Backplane 0.16.5 (`2026`)** with cards");
        assert_eq!(m("**bold [link](https://x.test/a) more** end"), "**bold [link](https://x.test/a) more** end");
        assert_eq!(m("needs Lattice Radiant** — PPS"), "needs Lattice Radiant — PPS");
        let segs = vec![Seg { text: "a ".into(), bold: true, ..Seg::default() }, Seg { text: "b".into(), ..Seg::default() }];
        assert_eq!(to_md(&segs), "**a** b");
    }
    #[test] fn a_cut_falls_between_words_and_never_inside_a_code_span_or_a_link() {
        let s = inline("Install build `202612041559` from TestFlight on iPhone once [Apple](https://apple.example/processing/status) finishes processing");
        let (c, cut) = clip(&s, 30); assert!(cut);
        assert_eq!(to_md(&c), "Install build `202612041559`…");
        let (c, _) = clip(&s, 61);
        assert_eq!(to_md(&c), "Install build `202612041559` from TestFlight on iPhone once…");
        let (c, _) = clip(&s, 70);
        assert_eq!(to_md(&c), "Install build `202612041559` from TestFlight on iPhone once [Apple](https://apple.example/processing/status)…");
        let (c, cut) = clip(&s, 500); assert!(!cut); assert_eq!(c, s);
        let (c, _) = clip(&inline("**a very bold beginning of a line** and its end"), 20);
        assert_eq!(to_md(&c), "**a very bold**…");
        for max in 1..80 { let (c, _) = clip(&s, max); let md = to_md(&c); assert!(len(&c) <= max.max(1), "{max}: {md}"); assert_eq!(md.matches('`').count() % 2, 0, "{md}"); assert_eq!(md.matches('[').count(), md.matches("](").count(), "{md}"); }
    }
    #[test] fn a_long_lines_first_sentence_is_found_outside_code_and_numbers() {
        let s = inline("Release v0.16.5 is out, e.g. for the phones. The second sentence says more. And a third.");
        let at = sentence_end(&s, 10, 120).unwrap();
        let (h, t) = split_at(&s, at);
        assert_eq!(plain(&h), "Release v0.16.5 is out, e.g. for the phones.");
        assert_eq!(plain(&t), "The second sentence says more. And a third.");
        assert!(sentence_end(&inline("one long line with no stop in it at all"), 5, 100).is_none());
    }
    #[test] fn block_marks_come_off_a_line() {
        assert_eq!(strip_block_prefix("## - [x] **Done**: it"), "**Done**: it");
        assert_eq!(strip_block_prefix("  12. > quoted"), "quoted");
        assert_eq!(strip_block_prefix("*emphasis* stays"), "*emphasis* stays");
        assert!(is_rule("---") && is_rule("| --- | :-: |") && !is_rule("a - b") && !is_rule("| a | b |"));
    }
}
