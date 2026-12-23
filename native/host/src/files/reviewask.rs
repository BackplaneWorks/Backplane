//! Whether a request is a review, which runs with the design files read-only (agents/snapguard.rs). The rule (#1305):
//! a review is a SHORT request (one paragraph, at most `MAX` characters) that LEADS with a review ask ("review the board", "audit the
//! schematic", "check over the layout", "what's left?") and asks for no change or new work (`asks_change`). Anything else is not one: a
//! design prompt that also asks for "a summary with renders" or a stock check is work, and work may write.
//! The rule fails open on purpose: a request it cannot place is not a review, so the worst miss is a turn that may write (the snapshot
//! before every turn still holds the state before it), never a design turn that cannot.

/// The longest request that can be a review: a plain review ask is a sentence or two; a long prompt is a brief for work.
pub const MAX: usize = 280;

/// Lowercase words, apostrophes kept (typographic ones made plain), everything else a break.
fn words(text: &str) -> Vec<String> {
    text.to_lowercase().replace(['\u{2019}', '\u{2018}'], "'").split(|c: char| !c.is_alphanumeric() && c != '\'').map(|w| w.trim_matches('\'')).filter(|w| !w.is_empty()).map(str::to_string).collect()
}

/// Whether the request is plainly a review (see the module's rule).
pub fn is_review(text: &str) -> bool {
    let t = text.trim();
    t.chars().count() <= MAX && !t.contains("\n\n") && leads_with_review(&words(t)) && !asks_change(t)
}

/// Words a request may open with before its ask ("please", "can you", "ok so now", "give me a quick").
const OPENERS: &[&str] = &["status", "please", "pls", "plz", "hey", "hi", "ok", "okay", "so", "now", "then", "first", "also", "and", "can", "could", "would", "will", "you", "i", "i'd", "we", "like", "want", "need", "to",
    "let's", "lets", "let", "us", "me", "just", "do", "give", "run", "get", "a", "an", "the", "some", "quick", "quickly", "full", "thorough", "final", "proper", "short", "brief", "design", "dfm", "manufacturing", "fab", "careful", "second", "fresh"];
/// The asks a review opens with (one word), and the two-word ones.
/// A status question ("status?", "what's the status of the boards?") is none: asked in the middle of design work, it would leave the thread
/// read-only for the "carry on" after it.
const LEADS: &[&str] = &["review", "reviews", "audit", "assess", "assessment", "critique", "summarize", "summarise", "summary", "evaluate", "evaluation", "inspect", "feedback"];
const LEADS2: &[(&str, &str)] = &[("check", "over"), ("look", "over"), ("check", "through"), ("look", "through"), ("sanity", "check"), ("what's", "left"), ("what", "left"), ("what", "do")];

/// The first words, past the openers, are a review ask.
pub fn leads_with_review(w: &[String]) -> bool {
    let i = w.iter().position(|x| !OPENERS.contains(&x.as_str())).unwrap_or(w.len());
    let Some(a) = w.get(i) else { return false };
    if LEADS.contains(&a.as_str()) { return true }
    let b = w.get(i + 1).map_or("", String::as_str);
    // "what is left", "what do you think", "where are we at"; "what's the status"
    let b = if a == "what" && b == "is" { w.get(i + 2).map_or("", String::as_str) } else { b };
    LEADS2.iter().any(|(x, y)| a == x && b == *y) && !(a == "what" && b == "do" && w.get(i + 2..i + 4).map_or(true, |s| s.join(" ") != "you think"))
}

/// Verbs that ask for a change or for new work: any of them in a request means it is no review, and a follow-up of a review with one ends it.
const CHANGE: &[&str] = &["fix", "fixes", "fixing", "change", "changing", "apply", "applying", "update", "updating", "add", "adding", "remove", "removing", "delete", "deleting",
    "route", "reroute", "rerouting", "place", "placing", "move", "moving", "implement", "implementing", "modify", "modifying", "redo", "rework", "replace", "replacing",
    "rewrite", "refactor", "edit", "editing", "tidy", "continue", "finish", "resume", "yes", "yep", "build", "building", "create", "creating", "generate", "generating", "write", "writing", "draw", "make", "making",
    "put", "commit", "save", "swap", "rename", "rotate", "flip", "connect", "prepare", "proceed", "redesign", "relayout", "regenerate", "convert", "import", "export"];
/// Two-word asks for a change or for files.
const CHANGE2: &[(&str, &str)] = &[("clean", "up"), ("start", "over"), ("lay", "out"), ("wire", "up"), ("go", "ahead"), ("do", "it"), ("go", "for"), ("get", "ready"), ("set", "up"),
    ("keep", "going"), ("carry", "on"), ("fab", "file"), ("fab", "files"), ("fabrication", "files"), ("production", "files"), ("manufacturing", "files"), ("to", "order")];
/// What a "make", "write" or "create" may produce in a review: a list or a report is the review's answer, not a change.
const REPORT: &[&str] = &["list", "summary", "report", "overview", "note", "notes", "review", "writeup", "rundown", "recap", "table", "plan", "assessment", "sure"];
/// Words after which "design" is a verb ("please design", "and then design", "can you design").
const BEFORE_VERB: &[&str] = &["to", "and", "then", "please", "you", "let's", "lets", "also", "now", "can", "could", "would", "will", "i'd", "pls", "just"];

/// Whether a request asks for a change or for new work (files written, a design made). A review's follow-up with one is no review.
pub fn asks_change(text: &str) -> bool {
    let w = words(text);
    w.iter().enumerate().any(|(i, x)| {
        let x = x.as_str(); let next = w.get(i + 1).map_or("", String::as_str);
        if CHANGE2.iter().any(|(a, b)| x == *a && next == *b) { return true }
        if x == "design" || x == "designs" { return i == 0 || BEFORE_VERB.contains(&w[i - 1].as_str()) }
        if !CHANGE.contains(&x) { return false }
        // "make a task list", "write me a summary", "make sure": the answer itself, not a change
        !(matches!(x, "make" | "making" | "write" | "writing" | "create" | "creating" | "generate" | "put" | "prepare") && w[i + 1..w.len().min(i + 5)].iter().any(|y| REPORT.contains(&y.as_str())))
    })
}

