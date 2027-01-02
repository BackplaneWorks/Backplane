//! A thread's report as the person is told of it (done.rs): whole when it is short, else its first blocks. A tell never stops in the middle of a thought:
//! a heading or a line that ends in a colon goes with what follows it or not at all, a list that is too long says how many more there are, and what was
//! left out is named, with a link to the report.
//! Pure: no IO.
use super::route::ref_uri;
use crate::present::pushtext as pt;

/// What a card shows of a report besides its headline. The clients fold a long body behind "Show more".
pub const BODY: usize = 1400;
/// The same for a failure's words, and for a tell that says no more than the first of it
pub const SHORT: usize = 500;

#[derive(Clone, Debug, PartialEq)]
enum Block { Head(usize, String), Para(String), List(Vec<String>),
    /// a table or a fence
    Solid(String),
    /// a picture or a file alone on its line: an address, not words
    Picture }
impl Block {
    fn text(&self) -> String { match self { Block::Head(_, h) => format!("**{}**", h.replace("**", "")), Block::Picture => String::new(), Block::Para(s) | Block::Solid(s) => s.clone(), Block::List(v) => v.join("\n") } }
    /// It says that something follows
    fn leads(&self) -> bool { match self { Block::Head(..) => true, Block::Para(s) => ends_in_colon(s), _ => false } }
}
pub fn ends_in_colon(s: &str) -> bool { s.trim_end_matches(|c: char| c.is_whitespace() || matches!(c, '*' | '_' | '`')).ends_with([':', '\u{ff1a}']) }
fn n(s: &str) -> usize { s.chars().count() }
fn is_item(t: &str) -> bool {
    if ["- ", "* ", "+ ", "\u{2022} "].iter().any(|p| t.starts_with(p)) { return true }
    let d = t.bytes().take_while(u8::is_ascii_digit).count();
    (1..=3).contains(&d) && (t[d..].starts_with(". ") || t[d..].starts_with(") "))
}
fn is_picture(t: &str) -> bool { t.starts_with("![") || t.starts_with('/') && !t.contains(char::is_whitespace) && t.rsplit('/').next().is_some_and(|f| f.contains('.')) }

fn blocks(lines: &[&str]) -> Vec<Block> {
    let mut out: Vec<Block> = vec![];
    let (mut fence, mut shut) = (false, true); // shut: a blank line ended the last block
    for raw in lines {
        let (line, t) = (raw.trim_end(), raw.trim());
        if fence || pt::is_fence(t) {
            if !fence { out.push(Block::Solid(line.to_string())) } else if let Some(Block::Solid(s)) = out.last_mut() { s.push('\n'); s.push_str(line) }
            if pt::is_fence(t) { fence = !fence; } shut = true; continue
        }
        if t.is_empty() { shut = true; continue }
        if t.starts_with('|') { match out.last_mut() { Some(Block::Solid(s)) if !shut => { s.push('\n'); s.push_str(t) } _ => out.push(Block::Solid(t.to_string())) } shut = false; continue }
        if is_picture(t) { out.push(Block::Picture); shut = true; continue }
        if pt::is_rule(t) { shut = true; continue }
        if t.starts_with('#') { out.push(Block::Head(t.len() - t.trim_start_matches('#').len(), t.trim_start_matches('#').trim().trim_end_matches('#').trim().to_string())); shut = true; continue }
        let inner = raw.starts_with([' ', '\t']);
        match out.last_mut() {
            Some(Block::List(v)) if is_item(t) && !inner => v.push(line.trim_start().to_string()),
            // an item's own lines and the list inside it
            Some(Block::List(v)) if inner || !shut => { if let Some(l) = v.last_mut() { l.push('\n'); l.push_str(line) } }
            _ if is_item(t) => out.push(Block::List(vec![line.trim_start().to_string()])),
            Some(Block::Para(s)) if !shut => { s.push('\n'); s.push_str(t) }
            _ => out.push(Block::Para(t.to_string())),
        }
        shut = false;
    }
    if fence { out.pop(); out.push(Block::Picture); } // a fence that never closes would take the rest of the message with it
    out
}

/// The sentences of `s` that fit in `max`, else its words that do. `true` when that is not all of it.
pub fn sentences(s: &str, max: usize) -> (String, bool) {
    if n(s) <= max { return (s.to_string(), false) }
    let head: String = s.chars().take(max).collect();
    let whole = |p: &str| p.matches('`').count() % 2 == 0 && p.matches("**").count() % 2 == 0 && p.matches('[').count() == p.matches(']').count() && p.matches('(').count() == p.matches(')').count();
    let end = head.char_indices().filter(|(_, c)| matches!(c, '.' | '!' | '?')).map(|(i, c)| i + c.len_utf8())
        .filter(|i| s[*i..].starts_with(char::is_whitespace) && whole(&head[..*i]) && !ends_short(&head[..*i])).last();
    match end {
        Some(i) => (head[..i].to_string(), true),
        None => (pt::to_md(&pt::clip(&pt::inline(s), max).0), true),
    }
}
/// The point of an abbreviation or a list's number ends no sentence
fn ends_short(s: &str) -> bool { let w = s.rsplit(char::is_whitespace).next().unwrap_or("").to_lowercase(); matches!(w.as_str(), "e.g." | "i.e." | "etc." | "vs." | "no." | "approx.") || w.trim_end_matches('.').bytes().all(|b| b.is_ascii_digit()) }

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Brief { pub text: String,
    /// something was left out, and the headings of it
    pub cut: bool, pub left: Vec<String> }

/// The blocks of `lines` that fit in `max` characters, in order and each whole
pub fn brief(lines: &[&str], max: usize) -> Brief {
    // what belongs together: headings and lines that lead to something, with the block they lead to. A heading or a colon with no words after it goes
    let mut units: Vec<Vec<Block>> = vec![]; let mut lead: Vec<Block> = vec![];
    for b in blocks(lines) {
        match &b {
            Block::Picture => { while matches!(lead.last(), Some(Block::Para(_))) { lead.pop(); } units.push(vec![Block::Picture]); continue }
            Block::Head(level, _) => while lead.last().is_some_and(|l| !matches!(l, Block::Head(k, _) if k < level)) { let gone = lead.pop().unwrap(); if matches!(gone, Block::Head(..)) { units.push(vec![gone, Block::Picture]) } },
            _ => {}
        }
        let more = b.leads(); lead.push(b); if !more { units.push(std::mem::take(&mut lead)) }
    }
    if !lead.is_empty() { lead.push(Block::Picture); units.push(lead) }
    let mut out: Vec<String> = vec![]; let mut used = 0; let mut b = Brief::default();
    let mut rest = units.into_iter();
    for u in rest.by_ref() {
        if u.last() == Some(&Block::Picture) { b.cut = true; b.left.extend(heads(&u)); continue } // it is seen in the thread
        let room = max.saturating_sub(used);
        let t: Vec<String> = u.iter().map(Block::text).collect();
        let size: usize = t.iter().map(|s| n(s) + 2).sum();
        if size <= room { used += size; out.extend(t); continue }
        b.cut = true;
        // the start of a list, or of a long paragraph when there is nothing else yet
        let (last, before) = u.split_last().unwrap(); let over: usize = t[..before.len()].iter().map(|s| n(s) + 2).sum();
        let part = match last {
            Block::List(v) => {
                let mut kept: Vec<&str> = vec![]; let mut at = over + 20;
                for i in v { at += n(i) + 1; if at > room { break } kept.push(i) }
                (!kept.is_empty() && (kept.len() >= 2 || out.is_empty())).then(|| format!("{}\n- \u{2026} and {} more", kept.join("\n"), v.len() - kept.len()))
            }
            Block::Para(s) if out.is_empty() && over + 80 < room => Some(sentences(s, room - over).0),
            _ => None,
        };
        match part { Some(p) => { out.extend_from_slice(&t[..before.len()]); out.push(p) } None => b.left.extend(heads(&u)) }
        break
    }
    for u in rest { b.left.extend(heads(&u)) }
    b.text = out.join("\n\n"); b
}
fn heads(u: &[Block]) -> Vec<String> { u.iter().filter_map(|b| match b { Block::Head(_, h) => Some(pt::plain(&pt::inline(h)).trim_end_matches(':').to_string()), _ => None }).filter(|h| !h.is_empty()).collect() }

/// Where the rest is
pub fn more(thread: &str, left: &[String]) -> String {
    let link = format!("[full report]({})", ref_uri("thread", thread));
    if left.is_empty() { return format!("The rest is in the {link}.") }
    let names = left.iter().take(6).cloned().collect::<Vec<_>>().join(", ");
    format!("Also in the {link}: {names}{}.", if left.len() > 6 { ", and more" } else { "" })
}
/// `text` as the person is told it: what fits of it, and where the rest is
pub fn told(thread: &str, text: &str, max: usize) -> String {
    let b = brief(&text.lines().collect::<Vec<_>>(), max);
    if !b.cut { return b.text }
    [b.text, more(thread, &b.left)].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("\n\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    /// A heading, a line that ends in a colon, and the list it leads to: a tell of one once stopped at the colon.
    pub const REPORT: &str = "The viewer modes are on the test channel: **build 7**. The code is on main in [PR #12](https://github.com/o/r/pull/12).\n\n## What you get\nEvery viewer now has buttons that set what one finger does, and the active one is highlighted:\n- **Move:** the finger moves the view.\n- **Select:** tap a part, or drag a box\n  around several.\n- **Text box:** tap to place a mark.\n\nTwo fingers pan and zoom in every mode.\n\n## Before you try it\n- **Hub:** it needs an update to draw text boxes.\n- **Android:** not released.\n\n## Screenshots\nBefore and after:\n\n/data/shots/one.png\n\n## Testing\nNo real phone was used.";
    fn b(s: &str, max: usize) -> Brief { brief(&s.lines().collect::<Vec<_>>(), max) }

    #[test] fn a_short_report_is_whole() {
        let x = b(REPORT, BODY); assert_eq!(x.left, ["Screenshots"], "all but the pictures");
        for w in ["highlighted:\n\n- **Move:**", "drag a box\n  around several.\n- **Text box:** tap to place a mark.", "**Before you try it**\n\n- **Hub:** it needs an update", "No real phone was used."] { assert!(x.text.contains(w), "{w}\n{}", x.text) }
        assert!(!x.text.contains("one.png") && !x.text.contains("Before and after:") && !x.text.contains("Screenshots"), "a line that leads to a picture goes with it: {}", x.text);
        let x = b("It works.\n\n- one\n- two", BODY); assert_eq!((x.text.as_str(), x.cut), ("It works.\n\n- one\n- two", false));
        let x = b("## A\n### B\nwords\n## C\n## D\nmore", BODY); assert_eq!((x.text.as_str(), x.left.len()), ("**A**\n\n**B**\n\nwords\n\n**D**\n\nmore", 1));
    }
    #[test] fn at_any_length_it_ends_with_a_thought() {
        for max in 1..n(REPORT) + 50 {
            let x = b(REPORT, max); let last = x.text.lines().last().unwrap_or("");
            assert!(!ends_in_colon(last) && !(last.starts_with("**") && last.ends_with("**")), "{max}: {}", x.text);
            assert!(n(&x.text) <= max.max(1) + 2, "{max}: {}", n(&x.text));
            assert!(x.cut || x.text.contains("No real phone"), "{max}");
            if x.cut && x.text.contains("Two fingers") && !x.text.contains("it needs an update") { assert_eq!(x.left[0], "Before you try it") }
        }
    }
    #[test] fn a_long_list_says_how_many_more() {
        let s = format!("Fixed:\n{}", (0..40).map(|i| format!("- number {i} of the many")).collect::<Vec<_>>().join("\n")); let x = b(&s, 300);
        let kept = x.text.matches("- number").count(); assert!(x.cut && kept >= 2 && x.text.starts_with("Fixed:\n\n- number 0") && x.text.ends_with(&format!("- \u{2026} and {} more", 40 - kept)), "{}", x.text);
    }
    #[test] fn a_long_paragraph_stops_after_a_sentence() {
        let s = format!("The parser, e.g. `a. b`, is fixed. It took **two. tries**. {}", "And then some words follow ".repeat(20)); 
        assert_eq!(sentences(&s, 90), ("The parser, e.g. `a. b`, is fixed. It took **two. tries**.".into(), true));
        let (t, cut) = sentences(&"word ".repeat(100), 52); assert!(cut && t.ends_with("word\u{2026}"), "{t}");
    }
    #[test] fn a_table_and_a_fence_go_whole_or_not_at_all() {
        let s = "All done.\n\nResults:\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\n```\nlong output here\n```"; assert!(b(s, 200).text.ends_with("long output here\n```"));
        let x = b(s, 30); assert_eq!((x.text.as_str(), x.cut), ("All done.", true)); let x = b("All done.\n\n```\nnever closed", 200); assert_eq!(x.text, "All done.");
    }
    #[test] fn the_rest_is_named_and_linked() {
        assert_eq!(more("t1", &[]), "The rest is in the [full report](backplane://thread/t1).");
        assert_eq!(more("t1", &["Testing".into(), "Your list".into()]), "Also in the [full report](backplane://thread/t1): Testing, Your list.");
        assert_eq!(told("t1", "Out of memory.", SHORT), "Out of memory.");
    }
}
