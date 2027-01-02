//! Insertion points live until the upload is acknowledged. The hub's ordered
//! paths assign the numbers, even if simultaneous uploads finish out of order.
use super::edit::Editor;
use std::sync::{Arc, Mutex};
#[path = "../../../host/src/agents/image_refs.rs"]
mod image_refs;
pub use image_refs::references;

pub type Receipts = Arc<Mutex<Vec<String>>>;
/// A picture on its way to the hub: drawn above the composer until the hub lists it. `id`: its name in attach.rs `Previews` until it is
/// uploaded, `path` after.
pub struct Going { pub id: String, pub name: String, pub path: Option<String> }
pub struct Batch {
    pub thread: String,
    pub at: usize,
    pub draft: String,
    pub paths: Receipts,
    pub going: Arc<Mutex<Vec<Going>>>,
    /// One of its files did not get to the hub.
    pub lost: Arc<std::sync::atomic::AtomicBool>,
}

impl Batch {
    /// Ordinary sends keep their existing wait for the worker and picture tokens.
    pub fn active(&self) -> bool {
        Arc::strong_count(&self.paths) > 1 || self.paths.lock().unwrap().iter().any(|p| super::attach::is_image(p))
    }

    /// /spawn builds its own file list from the view, so every path must have arrived.
    pub fn pending(&self) -> bool {
        Arc::strong_count(&self.paths) > 1 || !self.paths.lock().unwrap().is_empty()
    }

    /// Its pictures the hub does not list yet: (the preview's name, the file's name). One removed again, once listed, does not come back.
    /// None once its uploads are over: a file that was gone or empty when its turn came leaves nothing on its way.
    pub fn going(&self) -> Vec<(String, String)> {
        if !self.active() { return vec![] }
        let paths = self.paths.lock().unwrap();
        self.going.lock().unwrap().iter().filter(|g| g.path.as_ref().is_none_or(|p| paths.contains(p)))
            .map(|g| (g.path.clone().unwrap_or_else(|| g.id.clone()), g.name.clone())).collect()
    }

    /// Keep an upload before text typed at its caret while waiting for the hub.
    pub fn edited(&mut self, new: &str) {
        if self.draft == new { return }
        let old = std::mem::replace(&mut self.draft, new.to_owned());
        let prefix = old.bytes().zip(new.bytes()).take_while(|(a,b)| a == b).count();
        if self.at <= prefix { return }
        let suffix = old.bytes().rev().zip(new.bytes().rev()).take(old.len().min(new.len()) - prefix)
            .take_while(|(a,b)| a == b).count();
        self.at = if self.at >= old.len() - suffix {
            new.len() - (old.len() - self.at)
        } else { prefix };
        while !new.is_char_boundary(self.at) { self.at -= 1; }
    }
}

/// Insert without swallowing surrounding prose. When the caret has since
/// moved, preserve the new selection, shifted by the inserted bytes.
pub fn received(batches: &mut Vec<Batch>, thread: &str, pictures: &[String], ed: &mut Editor) {
    for b in batches.iter_mut().filter(|b| b.thread == thread) { b.edited(ed.text()); }
    for (i, path) in pictures.iter().enumerate() {
        let at = batches.iter().filter(|b| b.thread == thread).find_map(|b| {
            let mut paths = b.paths.lock().unwrap();
            let pos = paths.iter().position(|p| p == path)?;
            paths.remove(pos);
            Some(b.at)
        });
        let Some(at) = at else { continue };
        let at = super::pills::snap_nearest(&references(ed.text(), pictures.len()).map(|(r,_)| r).collect::<Vec<_>>(), at.min(ed.text().len()));
        let mut at = at;
        while !ed.text().is_char_boundary(at) { at -= 1; }
        let front = if ed.text()[..at].ends_with(|c: char| !c.is_whitespace() && !"([{".contains(c)) { " " } else { "" };
        let back = if ed.text()[at..].starts_with(|c: char| c.is_whitespace() || ".,!?)]}".contains(c)) { "" } else { " " };
        let token = format!("{front}[Image {}]{back}", i + 1); // i18n-ok: provider token syntax
        let (sel, head) = (ed.selection(), ed.head());
        let shift = |p| if p >= at { p + token.len() } else { p };
        ed.set_selection(at..at);
        ed.insert(&token);
        let anchor = if head == sel.start { sel.end } else { sel.start };
        ed.set_selection(shift(anchor)..shift(head));
        for b in batches.iter_mut().filter(|b| b.thread == thread) { b.at = shift(b.at); b.draft = ed.text().to_owned(); }
    }
    batches.retain(Batch::pending);
}

pub fn lost(before: &str, after: &str, count: usize) -> Vec<usize> {
    let mut removed = vec![false; count];
    for (_, n) in references(before, count) { removed[n - 1] = true; }
    for (_, n) in references(after, count) { removed[n - 1] = false; }
    (1..=count).filter(|n| removed[n - 1]).collect()
}

/// Remove all mentions of the discarded pictures in one pass, renumbering
/// survivors and mapping the caret. Undo must never restore an old binding.
pub fn discard(ed: &mut Editor, count: usize, removed: &[usize]) {
    let mut text = ed.text().to_string();
    let mut caret = ed.head();
    for (mut r, n) in references(ed.text(), count).collect::<Vec<_>>().into_iter().rev() {
        let replacement = if removed.contains(&n) {
            if text[r.end..].starts_with(' ') && (r.start == 0 || text[..r.start].ends_with(' ')) { r.end += 1; }
            String::new()
        } else {
            format!("[Image {}]", n - removed.iter().filter(|&&k| k < n).count()) // i18n-ok: provider token syntax
        };
        if caret >= r.end { caret = caret - r.len() + replacement.len(); }
        else if caret > r.start { caret = r.start; }
        text.replace_range(r, &replacement);
    }
    // Keyboard deletion already removed the token, leaving its separator.
    if text[caret..].starts_with(' ') && (caret == 0 || text[..caret].ends_with(' ')) {
        text.remove(caret);
    }
    ed.set(&text);
    ed.place(caret, false);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mixed_files_and_out_of_order_receipts_keep_the_captured_positions() {
        let draft = "See and compare";
        let mut ed = Editor::new(draft);
        let mut batches = vec![];
        for (at, path) in [(4, "first"), (draft.len(), "second")] {
            batches.push(Batch { thread: "t".into(), at, draft: draft.into(),
                going: Default::default(), lost: Default::default(), paths: Arc::new(Mutex::new(vec![path.to_owned()])) });
        }
        let thread = serde_json::json!({"attaching":[{"path":"note.pdf","image":false},
            {"path":"second","image":true},{"path":"first","image":true}]});
        let pictures = super::super::attach::pictures(&thread);
        received(&mut batches, "other", &pictures, &mut ed);
        assert_eq!(ed.text(), draft);
        received(&mut batches, "t", &pictures, &mut ed);
        assert_eq!(ed.text(), "See [Image 2] and compare [Image 1] ");
        assert_eq!(ed.head(), ed.text().len());
        received(&mut batches, "t", &pictures, &mut ed);
        assert_eq!(ed.text(), "See [Image 2] and compare [Image 1] ");
    }
    #[test]
    fn image_pills_delete_atomically_and_renumber_all_mentions() {
        let mut e = Editor::new("[Image 1] [Image 2] [Image 1] [Image 2]");
        let before = e.text().to_owned();
        let pills = super::super::pills::Draft { images: 2, ..Default::default() };
        e.place(9, false);
        assert!(pills.remove(&mut e, -1));
        assert!(lost(&before, e.text(), 2).is_empty());
        e.place(e.text().len(), false);
        discard(&mut e, 2, &[1]);
        assert_eq!(e.text(), " [Image 1] [Image 1]");
        assert_eq!(e.head(), e.text().len());
        assert_eq!(lost(&before, "[Image 2]", 2), vec![1]);
        assert!(!e.undo());
    }
}
