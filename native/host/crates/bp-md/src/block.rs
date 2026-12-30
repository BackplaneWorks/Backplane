//! Md.render's block layer: lines classified, then folded into paragraphs, lists, quotes, tables and code.
use super::{el, inline::inline, Loc, Node};

enum Line { Fence(String), Head(usize, String), Item(usize, String), Num(usize, String, String), Quote(String), Row(Vec<String>), Sep(String), Hr, Blank, Text(String) }

fn trim_start(s: &str) -> &str { s.trim_start_matches(|c: char| c == ' ' || ('\t'..='\r').contains(&c)) }
fn trim(s: &str) -> &str { trim_start(s).trim_end_matches(|c: char| c == ' ' || ('\t'..='\r').contains(&c)) }

/// Md.is_sep: a table's separator row, | --- | :-: |
fn is_sep(t: &str) -> bool { t.contains('-') && trim(t).chars().all(|c| matches!(c, '|' | '-' | ':' | ' ')) }
/// Md.is_hr: three or more of - * or _
fn is_hr(t: &str) -> bool { t.len() >= 3 && ['-', '*', '_'].iter().any(|&u| t.chars().all(|c| c == u)) }

/// Md.cells: | a | b | gives a and b
fn cells(t: &str) -> Vec<String> {
    let mut v: Vec<&str> = trim(t).split('|').collect();
    v.remove(0);
    if v.last().map_or(false, |l| trim(l).is_empty()) && !v.is_empty() { v.pop(); }
    v.into_iter().map(|c| trim(c).to_string()).collect()
}

/// How far a line is indented: a space is 1, a tab 4 (what sets a list item's level).
fn indent(l: &str) -> usize { l.chars().take_while(|c| *c == ' ' || *c == '\t').map(|c| if c == '\t' { 4 } else { 1 }).sum() }

/// One item of a list block: its indent, its number when ordered, its text.
struct It { ind: usize, num: Option<String>, text: String }

/// The list that starts at `its[*i]`: items at its indent, a deeper item opening a list inside the item before it. A change of kind at the same
/// indent ends the list (the caller starts the next one); an item less indented than the first ends it too.
fn tree(its: &[It], i: &mut usize) -> Node {
    let (ind, ordered) = (its[*i].ind, its[*i].num.is_some());
    let mut lis: Vec<Node> = vec![];
    while *i < its.len() && its[*i].ind >= ind {
        let it = &its[*i];
        if it.ind > ind {
            let sub = tree(its, i);
            match lis.last_mut() { Some(Node::El { kids, .. }) => kids.push(sub), _ => lis.push(el("li", vec![sub])) }
            continue;
        }
        if it.num.is_some() != ordered { break }
        *i += 1;
        lis.push(match &it.num { Some(n) => Node::El { tag: "li", attrs: vec![("value", n.clone())], kids: inline(&it.text) }, None => el("li", inline(&it.text)) });
    }
    el(if ordered { "ol" } else { "ul" }, lis)
}

/// Md.line
fn classify(l: &str) -> Line {
    let t = trim_start(l);
    let ind = indent(l);
    if let Some(info) = t.strip_prefix("```") { return Line::Fence(info.split(|c: char| c.is_whitespace() || c == ',' || c == '{').next().unwrap_or("").to_string()) }
    let n = t.chars().take_while(|&c| c == '#').count();
    let r = &t[n..]; // the prefix contains only ASCII hashes
    if n > 0 && n < 7 && r.starts_with(' ') { return Line::Head(n, trim_start(r).to_string()) }
    if t.starts_with("- ") || t.starts_with("* ") || t.starts_with("+ ") { return Line::Item(ind, t.chars().skip(2).collect()) }
    if is_hr(trim(t)) { return Line::Hr }
    if t.starts_with('|') { return if is_sep(t) { Line::Sep(l.to_string()) } else { Line::Row(cells(t)) } }
    if t.starts_with('>') { return Line::Quote(trim_start(&t.chars().skip(1).collect::<String>()).to_string()) }
    let d = t.chars().take_while(|c| c.is_ascii_digit()).count();
    let r = &t[d..]; // ASCII digits only
    if d > 0 && d < 10 && (r.starts_with(". ") || r.starts_with(") ")) { return Line::Num(ind, t[..d].to_string(), r[2..].to_string()) }
    if trim(t).is_empty() { Line::Blank } else { Line::Text(l.to_string()) }
}

#[test]
fn ascii_markers_keep_the_whole_unicode_suffix() {
    assert!(matches!(classify("## 🚀"), Line::Head(2, s) if s == "🚀"));
    assert!(matches!(classify("12) é"), Line::Num(0, n, s) if n == "12" && s == "é"));
    for s in ["é", "123é", "#é", "###", "１２. x", "1234567890. y", "--"] {
        assert!(matches!(classify(s), Line::Text(t) if t == s), "{s}");
    }
    assert!(matches!(classify("---"), Line::Hr));
}

enum Blk { None, Para(Vec<String>), Code(String, Vec<String>), Items(Vec<It>), Quote(Vec<String>), Table(Vec<(bool, Vec<String>)>) }

fn codeblock(lc: Loc, lang: &str, ls: &[String]) -> Node {
    let text = ls.join("\n");
    // a command (copy.rs) says so: the clients draw Run in terminal beside its copy button
    let pre = if super::copy::block_is_command(&text, lang) { vec![("copy", "cmd".to_string())] } else { vec![] };
    let copy = Node::El { tag: "button", attrs: vec![("class", "copy".into()), ("title", copy_word(lc).into()), ("data-value", text.clone())], kids: vec![Node::Txt(copy_word(lc).into())] };
    Node::El { tag: "div", attrs: vec![("class", "codeblock".into())], kids: vec![copy, Node::El { tag: "pre", attrs: pre, kids: vec![el("code", vec![Node::Txt(text)])] }] }
}
fn copy_word(lc: Loc) -> &'static str { match lc { Loc::En => "Copy", Loc::Ja => "コピー" } }

fn close(lc: Loc, b: Blk, out: &mut Vec<Node>) {
    match b {
        Blk::None => {}
        Blk::Para(ls) => out.push(el("p", inline(&ls.join("\n")))),
        Blk::Code(lang, ls) => out.push(codeblock(lc, &lang, &ls)),
        Blk::Items(xs) => { let mut i = 0; while i < xs.len() { out.push(tree(&xs, &mut i)); } }
        Blk::Quote(ls) => out.push(el("blockquote", inline(&ls.join("\n")))),
        Blk::Table(rs) => out.push(el("table", rs.iter().map(|(head, cs)| el("tr", cs.iter().map(|c| el(if *head { "th" } else { "td" }, inline(c))).collect())).collect())),
    }
}

fn head(n: usize, t: &str) -> Node { el(match n { 1 => "h3", 2 => "h4", _ => "h5" }, inline(t)) }

/// Md.render: Diff.lines splits on \n (a final empty line included)
pub fn render(lc: Loc, s: &str) -> Vec<Node> {
    let (mut b, mut out) = (Blk::None, Vec::<Node>::new());
    for raw in s.split('\n') {
        let ln = classify(raw);
        b = match (b, ln) {
            (Blk::Code(lang, ls), Line::Fence(_)) => { out.push(codeblock(lc, &lang, &ls)); Blk::None }
            (Blk::Code(lang, mut ls), _) => { ls.push(raw.to_string()); Blk::Code(lang, ls) }
            (b, Line::Fence(lang)) => { close(lc, b, &mut out); Blk::Code(lang, vec![]) }
            (b, Line::Head(n, t)) => { close(lc, b, &mut out); out.push(head(n, &t)); Blk::None }
            (Blk::Items(mut xs), Line::Item(ind, t)) => { xs.push(It { ind, num: None, text: t }); Blk::Items(xs) }
            (b, Line::Item(ind, t)) => { close(lc, b, &mut out); Blk::Items(vec![It { ind, num: None, text: t }]) }
            (Blk::Items(mut xs), Line::Num(ind, n, t)) => { xs.push(It { ind, num: Some(n), text: t }); Blk::Items(xs) }
            (b, Line::Num(ind, n, t)) => { close(lc, b, &mut out); Blk::Items(vec![It { ind, num: Some(n), text: t }]) }
            (Blk::Quote(mut ls), Line::Quote(t)) => { ls.push(t); Blk::Quote(ls) }
            (b, Line::Quote(t)) => { close(lc, b, &mut out); Blk::Quote(vec![t]) }
            (Blk::Table(mut rs), Line::Row(cs)) => { rs.push((false, cs)); Blk::Table(rs) }
            (b, Line::Row(cs)) => { close(lc, b, &mut out); Blk::Table(vec![(false, cs)]) }
            // a separator after the first row makes it the head (Md.headed); after more rows it changes nothing
            (Blk::Table(mut rs), Line::Sep(_)) => { if rs.len() == 1 && !rs[0].0 { rs[0].0 = true } Blk::Table(rs) }
            (Blk::Para(mut ls), Line::Sep(t)) => { ls.push(t); Blk::Para(ls) }
            (b, Line::Sep(t)) => { close(lc, b, &mut out); Blk::Para(vec![t]) }
            (b, Line::Hr) => { close(lc, b, &mut out); out.push(el("hr", vec![])); Blk::None }
            (b, Line::Blank) => { close(lc, b, &mut out); Blk::None }
            (Blk::Para(mut ls), Line::Text(t)) => { ls.push(t); Blk::Para(ls) }
            (b, Line::Text(t)) => { close(lc, b, &mut out); Blk::Para(vec![t]) }
        };
    }
    close(lc, b, &mut out);
    out
}
