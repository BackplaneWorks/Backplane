//! Leaving Backplane while the built-in KiCad editor holds unsaved work. That editor lives in this process and has no copy of its edits
//! elsewhere (nor has the text editor of the Files page, screens/codeedit.rs), so every way out a person takes (the window's close, Cmd+W, Cmd+Q, a restart, another hub) comes through `free` first, and a
//! restart nobody asked for waits (`unsaved`).
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::time::Duration;

use gpui::{AnyWindowHandle, App, PromptButton, PromptLevel, WeakEntity, Window};

use crate::i18n::{tf, trs};
use crate::{screens::codeedit, Backplane};
use crate::viewers::{kicad_blood_all_saved as save_all, kicad_blood_unsaved as unsaved_files};

thread_local! {
    static WINDOW: Cell<Option<AnyWindowHandle>> = const { Cell::new(None) };
    static MAIN: RefCell<Option<WeakEntity<Backplane>>> = const { RefCell::new(None) };
    /// The text files with unsaved words, as the editor last said (`texts`): most ways out are taken inside the window's own update, where it cannot be asked.
    static TEXTS: RefCell<Vec<PathBuf>> = const { RefCell::new(vec![]) };
    static ASKING: Cell<bool> = const { Cell::new(false) };
    /// what the person let go of, while the way out they took runs
    static LET_GO: RefCell<Option<Vec<PathBuf>>> = const { RefCell::new(None) };
    static STAYED: RefCell<Option<Box<dyn FnOnce()>>> = const { RefCell::new(None) };
}

/// The main window: where the question is asked.
pub fn asks_in(window: &Window, main: WeakEntity<Backplane>) { WINDOW.set(Some(window.window_handle())); MAIN.set(Some(main)); }
pub fn texts(files: Vec<PathBuf>) { TEXTS.set(files); }
/// Outside the window's own update only.
fn main<R>(cx: &mut App, f: impl FnOnce(&mut Backplane, &mut gpui::Context<Backplane>) -> R) -> Option<R> { let me = MAIN.with_borrow(|m| m.clone())?; me.update(cx, f).ok() }
pub fn asking() -> bool { ASKING.get() }
/// Runs `f` if the question that is up now ends with the Desktop still here. One at a time: the tray's Quit.
pub fn if_they_stay(f: impl FnOnce() + 'static) { STAYED.set(Some(Box::new(f))); }
/// Files with changes that end with this process.
pub fn unsaved(cx: &mut App) -> Vec<PathBuf> { let mut all = unsaved_files(cx); TEXTS.with_borrow(|t| all.extend_from_slice(t)); all }

/// Whether nothing would be lost by leaving now. Otherwise the person is asked, and `again` runs once they saved everything or let it go:
/// it takes the same way out, where `free` then says yes.
pub fn free(cx: &mut App, again: impl FnOnce(&mut App) + 'static) -> bool {
    if ASKING.get() { return LET_GO.with_borrow(|l| l.is_some()) }
    let files = unsaved(cx);
    if files.is_empty() { return true }
    ASKING.set(true);
    // from the next turn on: the window may be in the middle of its own close
    cx.spawn(async move |cx| {
        if let Some(gone) = ask(files, cx).await {
            LET_GO.set(Some(gone));
            let _ = cx.update(again);
            LET_GO.set(None); // still here: the way out failed, and the next one asks again
        }
        ASKING.set(false);
        if let Some(f) = STAYED.take() { f() }
    }).detach();
    false
}

/// What the answer leaves to do.
#[derive(Debug, PartialEq)]
enum Next { Leave, Stay, Again }
/// `named`: the files the question named. `now`: what is unsaved after the answer.
fn next(choice: usize, saved: &Result<(), String>, named: &[PathBuf], now: &[PathBuf]) -> Next {
    match choice {
        0 if saved.is_ok() && now.is_empty() => Next::Leave,
        // changed by an agent while the question was up: not what they agreed to lose
        1 if now.iter().all(|f| named.contains(f)) => Next::Leave,
        0 | 1 => Next::Again,
        _ => Next::Stay,
    }
}

/// Every one is tried; the first that failed is told. The hub writes the text files and answers later: they go out on the `first` look, the next ones
/// say what became of them. True: an answer is still to come.
fn save(first: bool, cx: &mut App) -> (Result<(), String>, bool) {
    // (with nothing of theirs unsaved the editors are not asked: an engine that cannot be reached would keep the text files from being saved)
    let editors = if unsaved_files(cx).is_empty() { Ok(()) } else { save_all(cx) };
    let (texts, waits) = main(cx, |a, cx| codeedit::save_all(a, first, cx)).unwrap_or((Ok(()), false));
    (editors.and(texts), waits)
}
/// So many files are named, the others counted.
const NAMED: usize = 8;
fn names(files: &[PathBuf]) -> String {
    let mut v: Vec<String> = files.iter().take(NAMED).map(|f| name(f)).collect();
    if files.len() > NAMED { v.push(tf("gpui.settings.more", &[("n", (files.len() - NAMED).into())])); }
    v.join("\n")
}
/// The file with its folder: two projects may be open, each with a sheet of that name. A text file is named by its thread and path (`codeedit::told`).
fn name(f: &std::path::Path) -> String {
    if f.is_relative() { return f.display().to_string() }
    let of = |p: Option<&std::ffi::OsStr>| p.unwrap_or_default().to_string_lossy().into_owned();
    format!("{}/{}", of(f.parent().and_then(|d| d.file_name())), of(f.file_name()))
}

/// The files let go of (none when all was saved); None: the person stays.
async fn ask(mut files: Vec<PathBuf>, cx: &mut gpui::AsyncApp) -> Option<Vec<PathBuf>> {
    let mut why = String::new();
    loop {
        let names = names(&files);
        let (title, detail) = if why.is_empty() { (trs("Save changes before closing?"), names) } else { (trs("Not everything was saved"), format!("{why}\n\n{names}")) };
        let buttons = [PromptButton::ok(trs("Save all")), PromptButton::new(trs("Discard")), PromptButton::cancel(trs("Cancel"))];
        // no window to ask in: stay
        let answer = WINDOW.get()?.update(cx, |_, window, cx| {
            window.activate_window();
            window.prompt(PromptLevel::Warning, &title, Some(&detail), &buttons, cx)
        }).ok()?;
        let choice = answer.await.unwrap_or(2);
        let (mut saved, mut now) = (Ok(()), vec![]);
        // The editor also calls a sheet changed while its engine is busy or a step ahead of it. So look again, before they are asked again.
        for look in 0.. {
            if look > 0 { cx.background_executor().timer(Duration::from_millis(300)).await; }
            let waits;
            ((saved, waits), now) = cx.update(|cx| { let saved = if choice == 0 { save(look == 0, cx) } else { (Ok(()), false) }; (saved, unsaved(cx)) }).ok()?;
            // the hub has 15 s to answer
            if waits && look < 50 { continue }
            if waits && saved.is_ok() { saved = Err(trs("The hub is not reachable. Try again.")) }
            if look >= 4 || saved.is_err() || next(choice, &saved, &files, &now) != Next::Again { break }
        }
        if saved.is_err() { let _ = cx.update(|cx| main(cx, codeedit::show_failed)); }
        eprintln!("GPUI_LOG {}", serde_json::json!({"close_asked": files.len(), "choice": choice, "named": files.iter().map(|f| name(f)).collect::<Vec<_>>(), "unsaved": now.iter().map(|f| name(f)).collect::<Vec<_>>(), "error": saved.as_ref().err()}));
        match next(choice, &saved, &files, &now) {
            Next::Leave => return Some(now),
            Next::Stay => return None,
            // a full path pushes the reason out of the question
            Next::Again => { why = files.iter().fold(saved.err().unwrap_or_default(), |why, f| why.replace(&*f.to_string_lossy(), &name(f))); files = now; if files.is_empty() && why.is_empty() { return Some(files) } }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn only_a_full_save_or_a_known_loss_leaves() {
        let f = |n: &[&str]| n.iter().map(PathBuf::from).collect::<Vec<_>>();
        let (ok, bad) = (Ok(()), Err("read-only".to_string()));
        assert_eq!(next(0, &ok, &f(&["a"]), &[]), Next::Leave);
        assert_eq!(next(0, &bad, &f(&["a"]), &f(&["a"])), Next::Again, "a failed save stays and says why");
        assert_eq!(next(0, &bad, &f(&["a"]), &[]), Next::Again, "an uncertain save is no save");
        assert_eq!(next(0, &ok, &f(&["a"]), &f(&["b"])), Next::Again, "changed meanwhile");
        assert_eq!(next(1, &ok, &f(&["a", "b"]), &f(&["b"])), Next::Leave);
        assert_eq!(next(1, &ok, &f(&["a"]), &f(&["a", "b"])), Next::Again, "a file the question did not name");
        assert_eq!(next(2, &ok, &f(&["a"]), &f(&["a"])), Next::Stay);
    }
}
