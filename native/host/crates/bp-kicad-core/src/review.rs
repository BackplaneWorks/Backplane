//! core/review in Rust: comments pinned to a place in a design, as Acts of tone "review": the op's name in the Act's kind, the op as
//! JSON in its summary. The summary is stored in the log, so its text is to the byte: keys in that order, F32.show for x and y
//! (fl::show), Json.esc for strings. Folding the ops oldest first gives the comments. Pure. Laws `review_*`.
use super::bj::{self, J};
use super::fl;

/// Where in a file's text a comment of kind "code" sits (the Diff page's line comments): the side of the diff ("new", or "old" for a removed
/// line), the first and last line there, the hunk's header and the diff lines it was written on (each with its ' ', '+' or '-'). Empty for
/// every other kind, and then not written: a design comment's summary is to the byte what it was before code comments.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Code { pub side: String, pub l0: u64, pub l1: u64, pub hunk: String, pub snip: String }
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Anchor { pub file: String, pub commit: String, pub kind: String, pub layer: String, pub x: f32, pub y: f32, pub item: String, pub code: Code }
/// `held`: a code comment written into a review that is not sent yet (the person is still batching); `Op::Send` hands it to the agent.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Comment { pub id: String, pub anchor: Anchor, pub text: String, pub by: String, pub at: u64, pub parent: String, pub resolved: bool, pub held: bool }
#[derive(Clone, Debug, PartialEq)]
pub enum Op { Add(Comment), Resolve(String, String), Reopen(String, String), Edit(String, String), Drop(String), Send(Vec<String>) }
pub const CODE: &str = "code";
#[derive(Clone, Debug, PartialEq)]
pub struct Pin { pub id: String, pub x: f32, pub y: f32, pub layer: String, pub item: String, pub resolved: bool, pub count: usize }
pub const TONE: &str = "review";

/// Review.new_id
pub fn new_id(th: &str, n: u64) -> String { format!("rv:{th}:{n}") }

// Encoding
fn anchor_json(a: &Anchor) -> J {
    if a.kind == CODE {
        let c = &a.code;
        return J::obj(&[("file", J::str(&a.file)), ("commit", J::str(&a.commit)), ("kind", J::str(&a.kind)), ("layer", J::str(&a.layer)), ("x", J::Num(fl::show(a.x))), ("y", J::Num(fl::show(a.y))), ("item", J::str(&a.item)),
            ("side", J::str(&c.side)), ("l0", J::Num(c.l0.to_string())), ("l1", J::Num(c.l1.to_string())), ("hunk", J::str(&c.hunk)), ("snip", J::str(&c.snip))]);
    }
    J::obj(&[("file", J::str(&a.file)), ("commit", J::str(&a.commit)), ("kind", J::str(&a.kind)), ("layer", J::str(&a.layer)), ("x", J::Num(fl::show(a.x))), ("y", J::Num(fl::show(a.y))), ("item", J::str(&a.item))])
}
/// Review.op.add
pub fn op_add(id: &str, a: &Anchor, text: &str, by: &str, parent: &str) -> String { J::obj(&[("id", J::str(id)), ("a", anchor_json(a)), ("text", J::str(text)), ("by", J::str(by)), ("parent", J::str(parent))]).show() }
/// Review.op.add for a comment held in a review not sent yet: the same summary with `"held":true` after it (only then: every other add is to the byte as before)
pub fn op_add_held(id: &str, a: &Anchor, text: &str, by: &str, parent: &str) -> String { J::obj(&[("id", J::str(id)), ("a", anchor_json(a)), ("text", J::str(text)), ("by", J::str(by)), ("parent", J::str(parent)), ("held", J::Flag(true))]).show() }
/// Review.op.send: the held comments handed to the agent (kind "send")
pub fn op_send(ids: &[String], by: &str) -> String { J::obj(&[("ids", J::Arr(ids.iter().map(J::str).collect())), ("by", J::str(by))]).show() }
/// Review.op.resolve, Review.op.reopen
pub fn op_resolve(id: &str, by: &str) -> String { J::obj(&[("id", J::str(id)), ("by", J::str(by))]).show() }
pub fn op_reopen(id: &str, by: &str) -> String { op_resolve(id, by) }
pub fn op_edit(id: &str, text: &str) -> String { J::obj(&[("id", J::str(id)), ("text", J::str(text))]).show() }
pub fn op_drop(id: &str) -> String { J::obj(&[("id", J::str(id))]).show() }

// Decoding
/// Rv.f32
fn f32_of(o: &J, key: &str) -> f32 { fl::read(o.raw(key, "")).unwrap_or(0.0) }
/// Rv.anchor.read
pub fn anchor_read(o: &J) -> Anchor {
    let kind = o.get_str("kind", "");
    let n = |k: &str| bj::nat(o.raw(k, "0")).unwrap_or(0);
    let code = if kind == CODE { let (a, b) = (n("l0"), n("l1")); let side = if o.get_str("side", "") == "old" { "old" } else { "new" };
        Code { side: side.into(), l0: if a.min(b) == 0 { a.max(b) } else { a.min(b) }, l1: a.max(b), hunk: o.get_str("hunk", "").into(), snip: o.get_str("snip", "").into() } } else { Code::default() };
    Anchor { file: o.get_str("file", "").into(), commit: o.get_str("commit", "").into(), kind: kind.into(), layer: o.get_str("layer", "").into(), x: f32_of(o, "x"), y: f32_of(o, "y"), item: o.get_str("item", "").into(), code }
}
/// Review.op.of: an op from its kind and JSON summary
pub fn op_of(kind: &str, summary: &str, at: u64) -> Option<Op> {
    let o = bj::parse(summary)?;
    let g = |k: &str| o.get_str(k, "").to_string();
    match kind {
        "add" => Some(Op::Add(Comment { id: g("id"), anchor: anchor_read(o.get_obj("a")), text: g("text"), by: g("by"), at, parent: g("parent"), resolved: false, held: o.get_bool("held", false) })),
        "resolve" => Some(Op::Resolve(g("id"), g("by"))), "reopen" => Some(Op::Reopen(g("id"), g("by"))), "edit" => Some(Op::Edit(g("id"), g("text"))), "drop" => Some(Op::Drop(g("id"))),
        "send" => Some(Op::Send(o.get_obj("ids").elems().iter().filter_map(|j| match j { J::Str(s) => Some(s.clone()), _ => None }).collect())),
        _ => None,
    }
}
/// Review.of: a review Act read back (None for any other tone)
pub fn of(tone: &str, kind: &str, summary: &str, at: u64) -> Option<Op> { if tone == TONE { op_of(kind, summary, at) } else { None } }

// Folding
impl Comment { fn root(&self) -> bool { self.parent.is_empty() } }
fn step(cs: &mut Vec<Comment>, o: &Op) {
    match o {
        Op::Add(c) => {
            let parent_ok = c.parent.is_empty() || cs.iter().any(|x| x.id == c.parent && x.root());
            if !c.id.is_empty() && !cs.iter().any(|x| x.id == c.id) && parent_ok { cs.push(c.clone()) }
        }
        Op::Resolve(id, _) => cs.iter_mut().filter(|c| c.id == *id).for_each(|c| c.resolved = true),
        Op::Reopen(id, _) => cs.iter_mut().filter(|c| c.id == *id).for_each(|c| c.resolved = false),
        Op::Edit(id, t) => cs.iter_mut().filter(|c| c.id == *id).for_each(|c| c.text = t.clone()),
        Op::Drop(id) => cs.retain(|c| c.id != *id && c.parent != *id),
        // no ids: every held comment goes
        Op::Send(ids) => cs.iter_mut().filter(|c| ids.is_empty() || ids.contains(&c.id)).for_each(|c| c.held = false),
    }
}
/// Review.fold: ops oldest first; the comments in the order they were made
pub fn fold(ops: &[Op]) -> Vec<Comment> { let mut cs = vec![]; for o in ops { step(&mut cs, o) } cs }

// Queries
pub fn roots(cs: &[Comment]) -> Vec<&Comment> { cs.iter().filter(|c| c.root()).collect() }
pub fn open(cs: &[Comment]) -> Vec<&Comment> { cs.iter().filter(|c| c.root() && !c.resolved).collect() }
/// The held roots (a review being written, not sent): the agent has not been given these
pub fn held(cs: &[Comment]) -> Vec<&Comment> { cs.iter().filter(|c| c.root() && c.held && !c.resolved).collect() }
pub fn is_code(c: &Comment) -> bool { c.anchor.kind == CODE }
/// "src/a.rs:12-14" ("src/a.rs:12" for one line, the file alone for a comment on the whole file; a removed line says "(old)")
pub fn code_place(a: &Anchor) -> String {
    let c = &a.code;
    let at = if c.l1 == 0 { String::new() } else if c.l0 == c.l1 { format!(":{}", c.l1) } else { format!(":{}-{}", c.l0, c.l1) };
    format!("{}{at}{}", a.file, if c.side == "old" { " (old)" } else { "" })
}
pub fn resolved(cs: &[Comment]) -> Vec<&Comment> { cs.iter().filter(|c| c.root() && c.resolved).collect() }
pub fn count_open(cs: &[Comment]) -> usize { open(cs).len() }
pub fn replies<'a>(cs: &'a [Comment], id: &str) -> Vec<&'a Comment> { cs.iter().filter(|c| c.parent == id).collect() }
/// Rv.pin
pub fn pin(all: &[Comment], c: &Comment) -> Pin { Pin { id: c.id.clone(), x: c.anchor.x, y: c.anchor.y, layer: c.anchor.layer.clone(), item: c.anchor.item.clone(), resolved: c.resolved, count: replies(all, &c.id).len() } }
/// Review.pins: the roots on `rel`, for one layer ("" for all; a pin with no layer shows on every layer)
pub fn pins(cs: &[Comment], rel: &str, layer: &str) -> Vec<Pin> {
    cs.iter().filter(|c| c.root() && c.anchor.file == rel && (layer.is_empty() || c.anchor.layer.is_empty() || c.anchor.layer == layer)).map(|c| pin(cs, c)).collect()
}
/// Review.moved: the item under the pin is among the keys Hist.mark marked
pub fn moved(c: &Comment, changed: &[&str]) -> bool { !c.anchor.item.is_empty() && changed.contains(&c.anchor.item.as_str()) }

// Text
/// Rv.mm
fn mm(v: f32) -> String { fl::show(fl::round(v * 100.0) / 100.0) }
/// Rv.where
fn place(c: &Comment) -> String {
    let a = &c.anchor;
    if a.kind == CODE { return String::new() }
    format!("({}, {} mm{})", mm(a.x), mm(a.y), if a.layer.is_empty() { String::new() } else { format!(", {}", a.layer) })
}
fn by_note(c: &Comment) -> String { if c.by.is_empty() { String::new() } else { format!(" _({})_", c.by) } }
fn rep_lines(rs: &[&Comment], pre: &str) -> String { rs.iter().map(|r| format!("{pre}{}{}\n", r.text, by_note(r))).collect() }
/// Review.prompt: the open roots as a block for the agent's prompt, "" when none
pub fn prompt(cs: &[Comment]) -> String {
    let os: Vec<&Comment> = open(cs).into_iter().filter(|c| !c.held).collect();
    let (code, os): (Vec<&Comment>, Vec<&Comment>) = os.into_iter().partition(|c| is_code(c));
    let design = if os.is_empty() { String::new() } else {
        let body: String = os.iter().map(|c| format!("- {} {} {}: {}{}\n{}", c.id, c.anchor.file, place(c), c.text, by_note(c), rep_lines(&replies(cs, &c.id), "    reply: "))).collect();
        format!("<review_comments>\nOpen comments on the design (id, file, place, text). Answer or fix them, then reply or resolve with review_comment.\n{body}</review_comments>")
    };
    if code.is_empty() { return design }
    let block = code_prompt(cs, &code);
    if design.is_empty() { block } else { format!("{design}\n\n{block}") }
}
/// One code comment as the agent reads it: its id and place, the hunk and the diff lines it was written on (fenced, never past the lines kept), the text, the replies
fn code_item(all: &[Comment], c: &Comment) -> String {
    let k = &c.anchor.code;
    let fence = if k.snip.contains("```") { "~~~~" } else { "```" };
    let snip = if k.snip.is_empty() { String::new() } else { format!("  {fence}diff\n{}{}\n  {fence}\n", if k.hunk.is_empty() { String::new() } else { format!("  {}\n", k.hunk) }, k.snip.split('\n').map(|l| format!("  {l}")).collect::<Vec<_>>().join("\n")) };
    format!("- {} {}{}\n{snip}  comment: {}\n{}", c.id, code_place(&c.anchor), by_note(c), c.text.replace('\n', "\n  "), rep_lines(&replies(all, &c.id), "    reply: "))
}
/// Review.prompt's code part: the open line comments the agent was sent, with what each is anchored to
fn code_prompt(all: &[Comment], code: &[&Comment]) -> String {
    let body: String = code.iter().map(|c| code_item(all, c)).collect();
    format!("<code_review_comments>\nOpen review comments on lines of this thread's changes (id, file:lines, the diff lines, the comment). Fix or answer each, then resolve it with review_comment {{op:\"resolve\", id}} (or reply with {{op:\"add\", parent:id, text}}).\n{body}</code_review_comments>")
}
/// The review a person sends from the Diff page, as their message in the thread: Markdown a person reads too (a heading line, then each comment
/// under its `file:lines` with the diff lines it was written on). The ids ride in `prompt`'s block, which follows the message to the agent.
/// How a review packet begins: what the thread's presenter knows it by (present/thread.rs draws it as a card, its Markdown rendered).
pub const PACKET_HEAD: &str = "**Code review** · ";
pub fn packet(cs: &[Comment], ids: &[String]) -> String {
    let picked: Vec<&Comment> = cs.iter().filter(|c| c.root() && is_code(c) && ids.contains(&c.id)).collect();
    if picked.is_empty() { return String::new() }
    let mut files: Vec<&str> = vec![];
    for c in &picked { if !files.contains(&c.anchor.file.as_str()) { files.push(&c.anchor.file) } }
    let mut o = format!("{PACKET_HEAD}{} {} on {} {}\n", picked.len(), if picked.len() == 1 { "comment" } else { "comments" }, files.len(), if files.len() == 1 { "file" } else { "files" });
    for (i, c) in picked.iter().enumerate() {
        let k = &c.anchor.code;
        let fence = if k.snip.contains("```") { "~~~~" } else { "```" };
        o.push_str(&format!("\n{}. `{}`\n", i + 1, code_place(&c.anchor)));
        if !k.snip.is_empty() { o.push_str(&format!("{fence}diff\n{}{}\n{fence}\n", if k.hunk.is_empty() { String::new() } else { format!("{}\n", k.hunk) }, k.snip)) }
        o.push_str(&format!("{}\n", c.text));
    }
    o
}
/// Rv.md.part: grouped by file in order of first appearance
fn md_part(all: &[Comment], rs: &[&Comment]) -> String {
    let mut seen: Vec<&str> = vec![];
    for c in rs { if !seen.contains(&c.anchor.file.as_str()) { seen.push(&c.anchor.file) } }
    let mut o = String::new();
    for f in seen { for c in rs.iter().filter(|c| c.root() && c.anchor.file == f) { o.push_str(&format!("- **{}** {} — {}{}\n{}", if is_code(c) { code_place(&c.anchor) } else { c.anchor.file.clone() }, place(c), c.text, by_note(c), rep_lines(&replies(all, &c.id), "  - "))) } }
    o
}
/// Review.md: the open comments, then "Resolved" and the rest
pub fn md(cs: &[Comment]) -> String {
    let (os, rs) = (open(cs), resolved(cs));
    let tail = if rs.is_empty() { String::new() } else { format!("\nResolved\n\n{}", md_part(cs, &rs)) };
    md_part(cs, &os) + &tail
}
/// Review.issue: a comment's issue title (first line, cut at 72 characters) and body
pub fn issue(all: &[Comment], c: &Comment) -> (String, String) {
    let line = c.text.split('\n').next().unwrap_or("");
    let title = if bj::len(line) > 72 { format!("{}...", bj::take(line, 72)) } else { line.to_string() };
    let commit = if c.anchor.commit.is_empty() { String::new() } else { format!(" @ {}", c.anchor.commit) };
    (title, format!("{}\n\n{} {}{}\n{}", c.text, c.anchor.file, place(c), commit, rep_lines(&replies(all, &c.id), "- ")))
}

// Requests
/// Review.op.summary: what a request records
pub fn op_summary(op: &str, aid: &str, p: &J, by: &str) -> String {
    let (id, text) = (p.get_str("id", ""), p.get_str("text", ""));
    match op {
        "add" if p.get_bool("held", false) && p.get_str("parent", "").is_empty() && p.get_str("kind", "") == CODE => op_add_held(aid, &code_capped(anchor_read(p)), text, by, ""),
        "add" => op_add(aid, &code_capped(anchor_read(p)), text, by, p.get_str("parent", "")),
        "send" => op_send(&p.get_obj("ids").elems().iter().filter_map(|j| match j { J::Str(s) => Some(s.clone()), _ => None }).collect::<Vec<_>>(), by),
        "resolve" => op_resolve(id, by), "reopen" => op_reopen(id, by), "edit" => op_edit(id, text), _ => op_drop(id),
    }
}
/// What a code comment keeps of the diff it was written on: at most SNIP_LINES lines of SNIP_COLS characters (the log holds it for ever)
pub const SNIP_LINES: usize = 40;
pub const SNIP_COLS: usize = 400;
fn code_capped(mut a: Anchor) -> Anchor {
    if a.kind != CODE { return a }
    let ls: Vec<&str> = a.code.snip.split('\n').collect();
    let mut kept: Vec<String> = ls.iter().take(SNIP_LINES).map(|l| if bj::len(l) > SNIP_COLS { format!("{}…", bj::take(l, SNIP_COLS)) } else { l.to_string() }).collect();
    if ls.len() > SNIP_LINES { kept.push(format!("… {} more lines", ls.len() - SNIP_LINES)) }
    a.code.snip = kept.join("\n"); a.code.hunk = bj::take(&a.code.hunk, SNIP_COLS);
    a
}
/// Review.op.ok: a known op, a text for an add or an edit, an id for the rest
pub fn op_ok(op: &str, p: &J) -> bool {
    match op { "add" | "edit" => !bj::trim(p.get_str("text", "")).is_empty(), "resolve" | "reopen" | "drop" => !p.get_str("id", "").is_empty(), "send" => true, _ => false }
}
/// Review.label: a review Act's label in every timeline (any other Act's own kind)
pub fn label(tone: &str, kind: &str, summary: &str) -> String {
    if tone != TONE { return kind.into() }
    let o = bj::parse(summary).unwrap_or(J::Null);
    match kind { "add" => if !o.get_str("parent", "").is_empty() { "Reply" } else if o.get_bool("held", false) { "Review comment (pending)" } else { "Comment" }, "edit" => "Edited", "resolve" => "Resolved", "reopen" => "Reopened", "send" => "Review sent", _ => "Removed" }.into()
}
/// Whether a review Act is said by the review's own card in the thread (present/thread.rs draws the person's "Code review" message with each
/// comment's file:lines, diff and text), so no timeline shows it a second time as a line of its own: a comment on lines of code handed over
/// (at once, or kept for the review and sent with it), and the sending of what was kept. A comment still pending is on the Diff page, with
/// its count on "Send review"; in the thread it would read as something said, and be said again by the card once sent.
pub fn in_card(tone: &str, kind: &str, summary: &str) -> bool {
    if tone != TONE { return false }
    match (kind, bj::parse(summary)) {
        ("send", _) => true,
        ("add", Some(o)) => o.get_obj("a").get_str("kind", "") == CODE && o.get_str("parent", "").is_empty(),
        // cut short (a long snippet): the anchor's kind is written before the cut; what comes after it (a reply's parent) cannot be read
        ("add", None) => summary.contains(&format!("\"kind\":\"{CODE}\"")),
        _ => false,
    }
}
/// Review.say: a review Act's line (any other Act's own summary)
pub fn say(tone: &str, kind: &str, summary: &str) -> String {
    if tone != TONE { return summary.into() }
    // a row's text may be cut (the timeline keeps an act's first 513 characters): a code comment with a long snippet still says where it is
    // (the place is written as code: one piece in every client, never a file name with ":12-14" left beside it)
    let Some(o) = bj::parse(summary) else { return if kind == "add" { let p = cut_place(summary); if p.is_empty() { p } else { format!("`{p}`") } } else { String::new() } };
    match kind {
        // a comment on lines of code says where: "`src/a.rs:12-14` why unwrap?"
        "add" if o.get_obj("a").get_str("kind", "") == CODE => format!("`{}` {}", code_place(&anchor_read(o.get_obj("a"))), o.get_str("text", "")),
        "add" | "edit" => o.get_str("text", "").into(), "send" => match o.get_obj("ids").elems().len() { 0 => "the review's comments".into(), 1 => "1 comment".into(), n => format!("{n} comments") }, _ => "a comment".into() }
}

/// "src/a.rs:12-14" from the start of a code comment's summary whose end is missing (the file and lines are written before the snippet).
fn cut_place(summary: &str) -> String {
    let field = |k: &str| summary.find(k).map(|i| &summary[i + k.len()..]);
    let Some(file) = field("\"a\":{\"file\":\"").and_then(|r| r.split('"').next()).filter(|f| !f.is_empty() && !f.ends_with('\\')) else { return String::new() };
    let num = |k: &str| field(k).map(|r| r.chars().take_while(char::is_ascii_digit).collect::<String>()).and_then(|d| d.parse::<u64>().ok()).unwrap_or(0);
    let side = if summary.contains("\"side\":\"old\"") { "old" } else { "new" };
    code_place(&Anchor { file: file.to_string(), kind: CODE.into(), code: Code { side: side.into(), l0: num("\"l0\":"), l1: num("\"l1\":"), ..Code::default() }, ..Anchor::default() })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn an(f: &str, l: &str, x: f32, y: f32, i: &str) -> Anchor { Anchor { file: f.into(), commit: String::new(), kind: "board".into(), layer: l.into(), x, y, item: i.into(), code: Code::default() } }
    /// Review.mk
    fn mk(id: &str, parent: &str) -> Comment { Comment { id: id.into(), anchor: an("f", "F.Cu", 1.0, 2.0, "i"), text: "t".into(), by: "p".into(), at: 0, parent: parent.into(), resolved: false, held: false } }
    fn add(id: &str, parent: &str) -> Op { Op::Add(mk(id, parent)) }
    fn r(id: &str) -> Op { Op::Resolve(id.into(), "p".into()) }
    #[test] fn a_code_comments_line_in_the_thread_says_where() {
        let a = Anchor { file: "src/a.rs".into(), kind: CODE.into(), code: Code { side: "new".into(), l0: 12, l1: 14, hunk: "@@ -1 +1 @@".into(), snip: "+x".into() }, ..an("", "", 0.0, 0.0, "") };
        assert_eq!(say(TONE, "add", &op_add_held("c1", &a, "why `unwrap`?", "person", "")), "`src/a.rs:12-14` why `unwrap`?");
        assert_eq!(label(TONE, "add", &op_add_held("c1", &a, "x", "person", "")), "Review comment (pending)");
        let whole = op_add_held("c1", &a, "why?", "person", "");
        assert_eq!(say(TONE, "add", &whole[..whole.find("\"hunk\"").unwrap() + 12]), "`src/a.rs:12-14`", "a cut summary still says where");
        assert_eq!(label(TONE, "add", &op_add("c1", &a, "x", "person", "")), "Comment");
        // the card in the thread says a sent comment and a sent review; a pending one, a reply and a design comment keep their lines
        assert!(in_card(TONE, "add", &op_add("c1", &a, "x", "person", "")) && in_card(TONE, "add", &op_add_held("c1", &a, "x", "person", "")) && in_card(TONE, "send", &op_send(&["c1".into()], "person")) && in_card(TONE, "add", &whole[..whole.find("\"hunk\"").unwrap() + 12]));
        assert!(!in_card(TONE, "add", &op_add("c3", &a, "x", "person", "c1")) && !in_card(TONE, "resolve", &op_resolve("c1", "person")));
        assert!(!in_card(TONE, "add", &op_add("c2", &an("f", "F.Cu", 1.0, 2.0, "i"), "too close", "person", "")) && !in_card("info", "send", "{}"));
        assert_eq!(say(TONE, "add", &op_add("c2", &an("f", "F.Cu", 1.0, 2.0, "i"), "too close", "person", "")), "too close", "a design comment's line is its text, as before");
        assert_eq!((label(TONE, "send", &op_send(&["c1".into()], "person")), say(TONE, "send", &op_send(&["c1".into()], "person"))), ("Review sent".to_string(), "1 comment".to_string()));
    }
    #[test] fn review_fold_empty() { assert!(fold(&[]).is_empty()) }
    #[test] fn review_prompt_none() { assert_eq!(prompt(&[]), "") }
    #[test] fn review_unknown_ignored() { assert!(fold(&[r("zz"), Op::Edit("zz".into(), "x".into()), Op::Drop("zz".into())]).is_empty()) }
    #[test] fn review_resolve() { assert_eq!(count_open(&fold(&[add("a", ""), r("a")])), 0) }
    #[test] fn review_reopen() { assert_eq!(count_open(&fold(&[add("a", ""), r("a"), Op::Reopen("a".into(), "p".into())])), 1) }
    #[test] fn review_prompt_resolved() { assert_eq!(prompt(&fold(&[add("a", ""), r("a")])), "") }
    #[test] fn review_drop() { assert!(fold(&[add("a", ""), add("b", "a"), Op::Drop("a".into())]).is_empty()) }
    #[test] fn review_reply_no_pin() { assert_eq!(pins(&fold(&[add("a", ""), add("b", "a")]), "f", "").len(), 1) }
    #[test] fn review_reply_counted() { assert_eq!(pin(&fold(&[add("a", ""), add("b", "a")]), &mk("a", "")).count, 1) }
    #[test] fn review_orphan_ignored() { assert!(fold(&[add("b", "a")]).is_empty()) }
    #[test] fn review_roundtrip_resolve() { assert_eq!(op_of("resolve", &op_resolve("c1", "claude"), 3), Some(Op::Resolve("c1".into(), "claude".into()))) }
    #[test] fn review_roundtrip_edit() { assert_eq!(op_of("edit", &op_edit("c1", "a b"), 3), Some(Op::Edit("c1".into(), "a b".into()))) }
    #[test] fn review_roundtrip_drop() { assert_eq!(op_of("drop", &op_drop("c1"), 3), Some(Op::Drop("c1".into()))) }
    #[test] fn review_other_tone() { assert_eq!(of("tool", "add", "{}", 1), None) }
    #[test] fn review_moved() { assert!(moved(&mk("a", ""), &["i"])) }
    #[test] fn review_not_moved() { assert!(!moved(&mk("a", ""), &["j"])) }

    /// test/review_test's log: replies, an edit, an unknown id, an orphan, a duplicate id, a bad summary, another tone, a drop
    fn log() -> Vec<Op> {
        let pcb = |x, y, l, i| an("hw/main.kicad_pcb", l, x, y, i);
        let sch = Anchor { file: "hw/power.kicad_sch".into(), commit: "abc123".into(), kind: "schematic".into(), layer: String::new(), x: 50.0, y: 25.5, item: String::new(), code: Code::default() };
        let acts: Vec<(&str, &str, String)> = vec![
            ("review", "add", op_add("c1", &pcb(10.5, 20.25, "F.Cu", "pad:U1.3"), "Trace too thin", "person", "")), ("review", "add", op_add("c2", &sch, "Add a pull-up", "claude", "")),
            ("review", "add", op_add("c1r", &pcb(0.0, 0.0, "", ""), "Widened to 0.4", "claude", "c1")), ("review", "resolve", op_resolve("c2", "person")),
            ("review", "add", op_add("c3", &pcb(1.0, 2.0, "B.Cu", ""), "Silk overlaps", "person", "")), ("review", "add", op_add("c3r", &pcb(0.0, 0.0, "", ""), "Will move", "claude", "c3")),
            ("review", "edit", op_edit("c1", "Trace too thin for 2A")), ("review", "resolve", op_resolve("nope", "person")), ("review", "add", op_add("c9", &sch, "orphan reply", "claude", "ghost")),
            ("review", "add", op_add("c1", &sch, "duplicate id", "claude", "")), ("review", "add", "{not json".into()), ("tool", "add", op_add("cx", &sch, "wrong tone", "claude", "")), ("review", "drop", op_drop("c3"))];
        acts.iter().enumerate().filter_map(|(i, (t, k, s))| of(t, k, s, i as u64 + 1)).collect()
    }
    // the expected text is test/review_test's
    #[test] fn comments_fold_as_review_test_says() {
        let cs = fold(&log());
        let show: Vec<String> = cs.iter().map(|c| format!("{}:{}:{}", c.id, c.text, if c.resolved { "r" } else { "o" })).collect();
        assert_eq!(show, ["c1:Trace too thin for 2A:o", "c2:Add a pull-up:r", "c1r:Widened to 0.4:o"]);
        assert_eq!(prompt(&cs), "<review_comments>\nOpen comments on the design (id, file, place, text). Answer or fix them, then reply or resolve with review_comment.\n- c1 hw/main.kicad_pcb (10.5, 20.25 mm, F.Cu): Trace too thin for 2A _(person)_\n    reply: Widened to 0.4 _(claude)_\n</review_comments>");
        assert_eq!(md(&cs), "- **hw/main.kicad_pcb** (10.5, 20.25 mm, F.Cu) — Trace too thin for 2A _(person)_\n  - Widened to 0.4 _(claude)_\n\nResolved\n\n- **hw/power.kicad_sch** (50, 25.5 mm) — Add a pull-up _(claude)_\n");
    }
    #[test] fn summaries_are_text_to_the_byte() {
        assert_eq!(op_add("c1", &Anchor { file: "a\"b".into(), commit: "c".into(), kind: "board".into(), layer: "F.Cu".into(), x: 10.5, y: 0.1, item: "é\n".into(), code: Code::default() }, "t", "person", ""),
            "{\"id\":\"c1\",\"a\":{\"file\":\"a\\\"b\",\"commit\":\"c\",\"kind\":\"board\",\"layer\":\"F.Cu\",\"x\":10.5,\"y\":0.1,\"item\":\"é\\n\"},\"text\":\"t\",\"by\":\"person\",\"parent\":\"\"}");
        assert_eq!(op_resolve("c", "p"), r#"{"id":"c","by":"p"}"#); assert_eq!(op_edit("c", "t"), r#"{"id":"c","text":"t"}"#); assert_eq!(op_drop("c"), r#"{"id":"c"}"#);
    }
    #[test] fn a_request_becomes_its_summary() {
        let p = bj::parse(r#"{"op":"add","file":"f","commit":"","kind":"board","layer":"F.Cu","x":1.5,"y":"2.25","item":"i","text":"t","parent":"c0"}"#).unwrap();
        assert_eq!(op_summary("add", "r1", &p, "person"), r#"{"id":"r1","a":{"file":"f","commit":"","kind":"board","layer":"F.Cu","x":1.5,"y":2.25,"item":"i"},"text":"t","by":"person","parent":"c0"}"#);
        let q = bj::parse(r#"{"id":"a","text":"new"}"#).unwrap();
        assert_eq!(op_summary("resolve", "x", &q, "b"), r#"{"id":"a","by":"b"}"#); assert_eq!(op_summary("edit", "x", &q, "b"), r#"{"id":"a","text":"new"}"#); assert_eq!(op_summary("anything", "x", &q, "b"), r#"{"id":"a"}"#);
        for (op, s, ok) in [("add", r#"{"text":"t"}"#, true), ("add", r#"{"text":" \n"}"#, false), ("edit", r#"{}"#, false), ("resolve", r#"{"id":"a"}"#, true), ("resolve", "{}", false), ("drop", r#"{"id":"a"}"#, true), ("nope", r#"{"id":"a","text":"t"}"#, false)] { assert_eq!(op_ok(op, &bj::parse(s).unwrap()), ok, "{op} {s}") }
    }
    #[test] fn a_number_that_does_not_read_is_zero_and_nan_stays_text() {
        let p = bj::parse(r#"{"text":"t","x":"abc","y":"nan"}"#).unwrap(); let s = op_summary("add", "i", &p, "b");
        assert!(s.contains("\"x\":0,\"y\":nan,"), "{s}"); // writes nan bare; reading it back, the word is null and 0
        match op_of("add", &s, 1).unwrap() { Op::Add(c) => assert_eq!((c.anchor.x, c.anchor.y), (0.0, 0.0)), o => panic!("{o:?}") }
    }
    #[test] fn labels_and_lines_in_the_thread() {
        assert_eq!(label("review", "add", r#"{"parent":""}"#), "Comment"); assert_eq!(label("review", "add", r#"{"parent":"a"}"#), "Reply"); assert_eq!(label("review", "edit", "{}"), "Edited"); assert_eq!(label("review", "resolve", "{}"), "Resolved"); assert_eq!(label("review", "reopen", "{}"), "Reopened"); assert_eq!(label("review", "drop", "{}"), "Removed"); assert_eq!(label("tool", "k", "s"), "k");
        assert_eq!(say("review", "add", r#"{"text":"t"}"#), "t"); assert_eq!(say("review", "resolve", "{}"), "a comment"); assert_eq!(say("tool", "k", "s"), "s");
    }
    #[test] fn an_issue_from_a_comment() {
        let long = "x".repeat(80); let mut c = mk("a", ""); c.text = format!("{long}\nmore"); c.anchor.commit = "abc".into();
        let all = vec![c.clone(), { let mut b = mk("b", "a"); b.text = "reply".into(); b }];
        let (t, b) = issue(&all, &c); assert_eq!(t, format!("{}...", "x".repeat(72))); assert_eq!(b, format!("{long}\nmore\n\nf (1, 2 mm, F.Cu) @ abc\n- reply _(p)_\n"));
    }
    #[test] fn a_pin_on_no_layer_shows_on_every_layer() {
        let mut a = mk("a", ""); a.anchor.layer = String::new(); let b = mk("b", "");
        let cs = fold(&[Op::Add(a), Op::Add(b)]); assert_eq!(pins(&cs, "f", "B.Cu").iter().map(|p| p.id.as_str()).collect::<Vec<_>>(), ["a"]); assert_eq!(pins(&cs, "f", "F.Cu").len(), 2); assert_eq!(pins(&cs, "g", "").len(), 0);
    }
    fn code(id: &str, file: &str, side: &str, l0: u64, l1: u64, text: &str, held: bool) -> Op {
        let p = bj::parse(&format!(r#"{{"kind":"code","file":"{file}","side":"{side}","l0":{l0},"l1":{l1},"hunk":"@@ -1,3 +1,4 @@ fn main()","snip":" a\n-b\n+c","text":"{text}","held":{held}}}"#)).unwrap();
        op_of("add", &op_summary("add", id, &p, "person"), 7).unwrap()
    }
    #[test] fn a_code_comment_keeps_its_lines_and_a_design_comment_is_written_as_before() {
        let Op::Add(c) = code("k1", "src/a.rs", "new", 12, 14, "rename this", true) else { panic!() };
        assert_eq!((c.anchor.kind.as_str(), c.anchor.code.side.as_str(), c.anchor.code.l0, c.anchor.code.l1, c.held), ("code", "new", 12, 14, true));
        assert_eq!(code_place(&c.anchor), "src/a.rs:12-14"); assert_eq!(c.anchor.code.snip, " a\n-b\n+c");
        let Op::Add(o) = code("k2", "src/a.rs", "old", 9, 9, "why removed", false) else { panic!() }; assert_eq!(code_place(&o.anchor), "src/a.rs:9 (old)"); assert!(!o.held);
        // a range given backwards is read in order, and an unknown side is the new one
        let p = bj::parse(r#"{"kind":"code","file":"f","side":"x","l0":9,"l1":4,"text":"t"}"#).unwrap();
        let Op::Add(b) = op_of("add", &op_summary("add", "k3", &p, "person"), 1).unwrap() else { panic!() }; assert_eq!((b.anchor.code.side.as_str(), b.anchor.code.l0, b.anchor.code.l1), ("new", 4, 9));
        // a board comment's summary has no code keys and no `held`
        let d = bj::parse(r#"{"file":"b.kicad_pcb","kind":"board","layer":"F.Cu","x":1,"y":2,"text":"t","held":true,"l0":3}"#).unwrap();
        assert_eq!(op_summary("add", "r1", &d, "person"), r#"{"id":"r1","a":{"file":"b.kicad_pcb","commit":"","kind":"board","layer":"F.Cu","x":1,"y":2,"item":""},"text":"t","by":"person","parent":""}"#);
    }
    #[test] fn a_held_comment_waits_for_send_and_then_follows_every_message_until_resolved() {
        let mut ops = vec![code("k1", "src/a.rs", "new", 12, 14, "rename this", true), code("k2", "src/b.rs", "old", 3, 3, "keep it", true)];
        let cs = fold(&ops); assert_eq!(held(&cs).len(), 2); assert_eq!(prompt(&cs), "", "nothing of a review still being written reaches the agent");
        ops.push(op_of("send", &op_send(&["k1".into()], "person"), 9).unwrap());
        let cs = fold(&ops); assert_eq!(held(&cs).iter().map(|c| c.id.as_str()).collect::<Vec<_>>(), ["k2"]);
        let p = prompt(&cs); assert!(p.starts_with("<code_review_comments>") && p.contains("- k1 src/a.rs:12-14 _(person)_") && p.contains("  @@ -1,3 +1,4 @@ fn main()\n   a\n  -b\n  +c") && p.contains("comment: rename this") && !p.contains("k2"), "{p}");
        ops.push(op_of("send", &op_send(&[], "person"), 10).unwrap()); ops.push(Op::Add(Comment { id: "k1r".into(), text: "done".into(), by: "claude".into(), parent: "k1".into(), ..Default::default() }));
        let cs = fold(&ops); assert!(held(&cs).is_empty()); assert!(prompt(&cs).contains("- k2 src/b.rs:3 (old)") && prompt(&cs).contains("    reply: done _(claude)_"));
        ops.push(Op::Resolve("k1".into(), "claude".into())); ops.push(Op::Resolve("k2".into(), "claude".into()));
        assert_eq!(prompt(&fold(&ops)), "");
    }
    #[test] fn the_review_packet_is_the_persons_message_and_design_comments_keep_their_block() {
        let ops = vec![code("k1", "src/a.rs", "new", 12, 14, "rename this", true), code("k2", "src/a.rs", "new", 30, 30, "and this", true), add("a", "")];
        let cs = fold(&ops);
        assert_eq!(packet(&cs, &["k1".into(), "k2".into(), "a".into()]), "**Code review** · 2 comments on 1 file\n\n1. `src/a.rs:12-14`\n```diff\n@@ -1,3 +1,4 @@ fn main()\n a\n-b\n+c\n```\nrename this\n\n2. `src/a.rs:30`\n```diff\n@@ -1,3 +1,4 @@ fn main()\n a\n-b\n+c\n```\nand this\n");
        assert_eq!(packet(&cs, &["a".into()]), "", "a design comment is no part of a code review");
        let sent = fold(&[ops, vec![Op::Send(vec![])]].concat());
        let p = prompt(&sent); assert!(p.starts_with("<review_comments>\nOpen comments on the design") && p.contains("</review_comments>\n\n<code_review_comments>"), "{p}");
        assert_eq!(label("review", "send", r#"{"ids":["a","b"]}"#), "Review sent"); assert_eq!(say("review", "send", r#"{"ids":["a","b"]}"#), "2 comments");
    }
    #[test] fn a_long_snippet_is_cut_before_it_is_kept() {
        let snip = (0..60).map(|i| format!("+{}", "x".repeat(if i == 0 { 500 } else { 3 }))).collect::<Vec<_>>().join("\\n");
        let p = bj::parse(&format!(r#"{{"kind":"code","file":"f","side":"new","l0":1,"l1":60,"snip":"{snip}","text":"t"}}"#)).unwrap();
        let Op::Add(c) = op_of("add", &op_summary("add", "k", &p, "person"), 1).unwrap() else { panic!() };
        let ls: Vec<&str> = c.anchor.code.snip.split('\n').collect(); assert_eq!(ls.len(), SNIP_LINES + 1); assert_eq!(bj::len(ls[0]), SNIP_COLS + 1); assert_eq!(*ls.last().unwrap(), "… 20 more lines");
    }
    #[test] fn a_reply_to_a_reply_is_ignored_and_resolving_a_reply_stays_on_it() {
        let cs = fold(&[add("a", ""), add("b", "a"), add("c", "b"), r("b")]); assert_eq!(cs.len(), 2); assert!(cs[1].resolved); assert_eq!(count_open(&cs), 1);
    }
}
