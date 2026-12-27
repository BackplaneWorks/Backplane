//! Where dictated words go in a draft the client keeps (pure). The hub holds a shadow of the draft from the moment dictation starts and answers each settled step
//! with one `Edit`, relative to a mark the client keeps, so a client needs no rule of its own: `apply` below is the whole of it, and typing before the mark only moves
//! the mark. Committed words never move; only the tail after them is rewritten (docs/voice.md, "Live words, calmly").
use super::words::{chars, len, put};

/// Replace the `back` characters before the mark and the `del` after it with `ins`; then the mark is `adv` past where the replaced text began (the
/// old mark less `back`) and the caret `to` past it. `back` is only ever non-zero for a voice command taking words back (`unsay`, `scratch`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Edit { pub del: usize, pub ins: String, pub adv: usize, pub to: usize, pub back: usize }

/// The shadow: the draft, where the committed words end, and how long the tail after them is.
#[derive(Clone, Debug, Default)]
pub struct Place { draft: String, pos: usize, tail: usize }

impl Place {
    pub fn new(draft: &str, caret: usize) -> Place { Place { draft: draft.to_string(), pos: caret.min(len(draft)), tail: 0 } }
    /// A settled step: `first` when nothing of this segment was committed before, `firm` when the committed words open with a dictionary term.
    pub fn words(&mut self, first: bool, firm: bool, commit: &str, tail: &str) -> Edit {
        let cs = chars(&self.draft); let p = self.pos.min(cs.len()); let end = (p + self.tail).min(cs.len());
        let (del, after) = (end - p, cs[end..].iter().collect::<String>());
        let d: String = cs[..p].iter().chain(cs[end..].iter()).collect();
        let c = put(firm || !first, &d, p, commit);
        let t = put(!(first && commit.is_empty()), &c.text, c.caret, tail);
        let to = if tail.trim().is_empty() { c.caret } else { t.caret };
        let ins: String = { let n = chars(&t.text); n[p..n.len() - len(&after)].iter().collect() };
        let e = Edit { del, adv: c.caret - p, to: to - p, ins, back: 0 };
        self.tail = len(&t.text) - len(&c.text); self.pos = c.caret; self.draft = t.text;
        e
    }
    /// Takes back the tail and everything written from character `from` to the committed end, with the spaces before it.
    fn take(&mut self, from: usize) -> Edit {
        let cs = chars(&self.draft); let p = self.pos.min(cs.len()); let end = (p + self.tail).min(cs.len());
        let mut s = from.min(p); while s > 0 && cs[s - 1].is_whitespace() && cs[s - 1] != '\n' { s -= 1 }
        let e = Edit { back: p - s, del: end - p, ins: String::new(), adv: 0, to: 0 };
        self.draft = cs[..s].iter().chain(cs[end..].iter()).collect(); self.pos = s; self.tail = 0; e
    }
    /// The tail and the last `n` words written before the end go (a voice command already written: "message complete" committed before its pause).
    pub fn unsay(&mut self, n: usize) -> Edit {
        let cs = chars(&self.draft); let mut s = self.pos.min(cs.len());
        for _ in 0..n { while s > 0 && cs[s - 1].is_whitespace() { s -= 1 } while s > 0 && !cs[s - 1].is_whitespace() { s -= 1 } }
        self.take(s)
    }
    /// "Scratch that": the last sentence before the end goes (after the last . ! ? or new line before it; the whole draft when there is none).
    pub fn scratch(&mut self) -> Edit {
        let cs = chars(&self.draft); let p = self.pos.min(cs.len());
        let mut q = p; while q > 0 && cs[q - 1].is_whitespace() { q -= 1 }
        let body = q.saturating_sub(1); // the sentence's own closing mark is the sentence's
        let s = (0..body).rev().find(|&i| matches!(cs[i], '.' | '!' | '?' | '\n') && (cs[i] == '\n' || cs.get(i + 1).map_or(true, |c| c.is_whitespace()))).map_or(0, |i| i + 1);
        self.take(s)
    }
    /// "New line": a line break at the end (the tail goes first).
    pub fn newline(&mut self) -> Edit {
        let mut e = self.take(self.pos); let cs = chars(&self.draft); let p = self.pos;
        self.draft = cs[..p].iter().chain(std::iter::once(&'\n')).chain(cs[p..].iter()).collect(); self.pos = p + 1;
        e.ins = "\n".into(); e.adv = 1; e.to = 1; e
    }
    pub fn is_empty(&self) -> bool { self.draft.trim().is_empty() }
    pub fn text(&self) -> &str { &self.draft }
}

/// What a client does with an `Edit`: the new draft, mark and caret. A mark past the end is the end.
#[cfg(test)]
pub fn apply(draft: &str, mark: usize, e: &Edit) -> (String, usize, usize) {
    let cs = chars(draft); let m = mark.min(cs.len()); let end = (m + e.del).min(cs.len()); let s = m.saturating_sub(e.back);
    let text: String = cs[..s].iter().copied().chain(e.ins.chars()).chain(cs[end..].iter().copied()).collect();
    (text, s + e.adv, s + e.to)
}

#[cfg(test)]
mod tests {
    use super::*;
    /// Steps through a dictation the way a client sees it: the shadow and the client's own draft must never differ.
    fn run(draft: &str, caret: usize, steps: &[(bool, bool, &str, &str)]) -> (String, usize) {
        let (mut p, mut text, mut mark, mut at) = (Place::new(draft, caret), draft.to_string(), caret, caret);
        for (first, firm, commit, tail) in steps { let e = p.words(*first, *firm, commit, tail); (text, mark, at) = apply(&text, mark, &e); assert_eq!(text, p.draft, "the client follows the shadow"); }
        let _ = mark; (text, at)
    }
    #[test] fn a_segment_reads_on_from_the_draft_and_its_tail_is_rewritten_in_place() {
        assert_eq!(run("", 0, &[(true, false, "", "Open the"), (true, false, "Open", "the board"), (false, false, "the board", "in Kai"), (false, false, "in KiCad.", "")]), ("Open the board in KiCad.".into(), 24));
        assert_eq!(run("fix the regulator", 17, &[(true, false, "", "Hello from"), (true, false, "Hello from voice.", "")]), ("fix the regulator hello from voice.".into(), 35));
    }
    /// test/fixtures/voice-edits.json is what every client checks itself against: its `want`s are the hub's own (VOICE_BLESS=1 writes them).
    #[test] fn the_clients_fixture_is_the_hubs_own_edits() {
        use serde_json::{json, Value};
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../test/fixtures/voice-edits.json");
        let mut f: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let bless = std::env::var_os("VOICE_BLESS").is_some();
        for c in f["edits"].as_array_mut().unwrap() {
            let (draft, caret) = (c["draft"].as_str().unwrap().to_string(), c["caret"].as_u64().unwrap() as usize);
            let (mut p, mut text, mut mark, mut at, mut out) = (Place::new(&draft, caret), draft.clone(), caret, caret, vec![]);
            for s in c["steps"].as_array().unwrap() {
                let e = p.words(s["first"] == true, s["firm"] == true, s["commit"].as_str().unwrap(), s["tail"].as_str().unwrap());
                out.push(json!({"del": e.del, "ins": e.ins, "adv": e.adv, "to": e.to}));
                (text, mark, at) = apply(&text, mark, &e);
                assert_eq!(text, p.draft, "{}", c["name"]);
            }
            let want = json!({"edits": out, "text": text, "mark": mark, "caret": at});
            if bless { c["want"] = want } else { assert_eq!(c["want"], want, "{} (VOICE_BLESS=1 rewrites the fixture)", c["name"]) }
        }
        for c in f["apply"].as_array().unwrap() {
            let e = &c["edit"]; let n = |k: &str| e[k].as_u64().unwrap() as usize;
            let (text, mark, at) = apply(c["text"].as_str().unwrap(), c["mark"].as_u64().unwrap() as usize, &Edit { del: n("del"), ins: e["ins"].as_str().unwrap().into(), adv: n("adv"), to: n("to"), back: e["back"].as_u64().unwrap_or(0) as usize });
            assert_eq!(c["want"], json!({"text": text, "mark": mark, "caret": at}), "{}", c["name"]);
        }
        if bless { std::fs::write(path, serde_json::to_string_pretty(&f).unwrap() + "\n").unwrap() }
    }
}
