//! The few places where the window hands control to the screens: all of Backplane's screen-specific
//! methods live here so main.rs keeps one call at each seam.
use super::{attach::{self, DEFAULT_CAP}, composer::ComposerEvent, history, place, timeline};
use crate::{hub::Command, Backplane};
use gpui::*;
use serde_json::Value;

#[path = "../../../host/src/session/composer_token.rs"]
mod composer_token;

pub fn popup_matches_pair(shown: &str, shown_caret: usize, text: &str, caret: usize) -> bool {
    if shown == text && shown_caret == caret { return true; }
    if text.trim_start().starts_with('/') { return false; }
    composer_token::anchor(shown, shown_caret).is_some_and(|anchor|
        composer_token::anchor(text, caret) == Some(anchor) && shown[..anchor.0] == text[..anchor.0])
}

pub fn popup_matches_editor(thread: &Value, text: &str, caret: usize) -> bool {
    let Some(shown) = thread["draft"].as_str() else { return false };
    let shown_caret = thread["draftCaret"].as_u64().map_or(shown.len(), |n| n as usize);
    popup_matches_pair(shown, shown_caret, text, caret)
}

/// Active popup rows for the current editor `(text, caret)`: prefers the sub-ms `composer.popup` reply when it matches the open thread and active token,
/// falling back to the hub's `thread["skills"]` when `popup_fast` is absent or for older hubs.
pub fn effective_popup_skills<'a>(
    thread: &'a Value,
    fast: Option<&'a super::PopupFast>,
    box_th: &str,
    text: &str,
    caret: usize,
) -> Option<&'a [Value]> {
    if let Some(f) = fast {
        if f.thread == box_th && popup_matches_pair(&f.draft, f.caret, text, caret) {
            return Some(f.rows.as_slice());
        }
    }
    if popup_matches_editor(thread, text, caret) {
        return thread["skills"].as_array().map(Vec::as_slice);
    }
    None
}

/// The last `composer.popup` answer, kept on screen while the one for the text now in the box is on its way (`asked`: the newest request): a command's
/// rows and its parameter hint change in place instead of going away and coming back at each key. It is drawn only: nothing is picked from it.
pub fn held_popup<'a>(fast: Option<&'a super::PopupFast>, box_th: &str, text: &str, caret: usize, asked: u64) -> Option<&'a super::PopupFast> {
    let slash = |t: &str| t.trim_start().starts_with('/');
    fast.filter(|f| f.seq < asked && f.thread == box_th && slash(text) && slash(&f.draft) && !(f.draft == text && f.caret == caret))
}

/// Apply a hub edit only to the draft it was computed for. The replacement
/// already includes quoting, separators and the full extent of a partial token.
fn positional_edit(text: &str, pos: &Value, item: &Value) -> Option<(String, usize)> {
    let start = pos["start"].as_u64()? as usize;
    let end = pos["end"].as_u64()? as usize;
    let insert = item["insert"].as_str()?;
    text.get(start..end)?;
    Some((format!("{}{insert}{}", &text[..start], &text[end..]), start + insert.len()))
}

/// The popup's highlighted row after Up (-1) or Down (1): it goes round.
pub fn popup_step(ix: usize, d: i32, n: usize) -> usize { (ix as i32 + d).rem_euclid(n.max(1) as i32) as usize }

/// Whether the highlighted popup row is what Enter completes: not when it is a slash command already typed out in full (`/settle` then Enter runs it;
/// completing it to `/settle ` would take a second Enter). Tab always completes.
pub fn enter_completes(word: &str, draft: &str) -> bool { !(word.starts_with('/') && draft.trim_end_matches(' ') == word && !draft.contains('\n')) }

/// The thread the composer's box belongs to: the open one, none over a project's page (its Send starts a new thread). The page's text is
/// no draft of the thread under it, and a picture attached there is not staged on that thread (it went with that thread's next message).
pub fn box_thread(selected: &str, page_open: bool) -> &str { if page_open { "" } else { selected } }

impl Backplane {
    /// A composer event (paste, drop, picked files): start the uploads off the UI thread; say why when nothing starts.
    pub(crate) fn attach_event(&mut self, event: &ComposerEvent, cx: &mut Context<Self>) {
        if matches!(event, ComposerEvent::CopyTimeline) { return self.timeline_copy(cx); }
        if let ComposerEvent::PopupMove(d) = event { let n = self.popup_rows(cx).len(); if n > 0 { self.screens.popup_ix = popup_step(self.screens.popup_ix, *d, n); self.screens.popup_scroll.scroll_to_item(self.screens.popup_ix); self.m("popup", serde_json::json!({"ix": self.screens.popup_ix, "rows": n})); cx.notify(); } return; }
        if matches!(event, ComposerEvent::PopupPick) { self.popup_pick(cx); return; }
        if matches!(event, ComposerEvent::SelectAllTimeline) { self.select_all_key(None, cx); return; }
        if let ComposerEvent::Recall(d) = event { self.recall_sent(*d, cx); return; }
        if let ComposerEvent::RemoveImages(numbers) = event { return self.remove_images(numbers, cx); }
        if let Some(room) = attach::room_target(&self.data["bot"]) {
            self.screens.attacher.show(&room);
            let slots = attach::MAX_FILES.saturating_sub(attach::pictures(&self.data["bot"]).len());
            let (limited, skipped) = match event {
                ComposerEvent::Files(paths) if paths.len() > slots =>
                    (Some(ComposerEvent::Files(paths[..slots].to_vec())), paths.len() - slots),
                _ => (None, usize::from(slots == 0)),
            };
            if skipped > 0 {
                self.error = crate::i18n::tf("gpui.attach.first", &[("max", attach::MAX_FILES.into()), ("skipped", skipped.into())]);
            }
            if slots > 0 {
                if let Err(e) = self.screens.attacher.event(&self.tx, &self.screens.images, &room, 8 << 20, limited.as_ref().unwrap_or(event), "", 0) { self.error = e; }
            }
            cx.notify();
            return
        }
        if self.hold_file(event) { return }
        let to = box_thread(&self.selected, self.project_page.is_some()).to_string();
        self.attach_to(&to, event, cx);
    }
    pub(super) fn attach_to(&mut self, to: &str, event: &ComposerEvent, cx: &mut Context<Self>) {
        let cap = self.data["thread"]["cap"].as_u64().unwrap_or(DEFAULT_CAP);
        // on a page, its own line by the box says why (it goes with the page), not the window's error line, which stayed after it
        let editor = self.input.read(cx).editor();
        if let Err(e) = self.screens.attacher.event(&self.tx, &self.screens.images, to, cap, event, editor.text(), editor.head()) { if self.project_page.is_some() { self.screens.projects.refused = e; } else { self.error = e; } }
        cx.notify();
    }
    /// Which files did not get to the thread or room on show, and why, on the error line. False: there is nothing to say.
    pub(crate) fn say_lost(&mut self) -> bool {
        let on = match attach::room_target(&self.data["bot"]) {
            Some(room) => room,
            None if self.project_page.is_some() || self.selected.is_empty() => return false,
            None => attach::raw_id(&self.selected).to_string(),
        };
        let a = &mut self.screens.attacher;
        let Some(line) = a.take_lost(&on) else { return false };
        self.error = if !a.said.is_empty() && self.error == a.said { format!("{} \u{b7} {line}", self.error) } else { line }; // i18n-ok: a join
        a.said = self.error.clone();
        self.ui_epoch += 1;
        true
    }
    pub(super) fn remove_images(&mut self, numbers: &[usize], cx: &mut Context<Self>) {
        if attach::room_target(&self.data["bot"]).is_some() {
            let paths = attach::pictures(&self.data["bot"]);
            for n in numbers {
                if let Some(path) = paths.get(n.saturating_sub(1)) {
                    let _ = self.tx.try_send(Command::Action("detach".into(), path.clone()));
                }
            }
            return
        }
        let paths = attach::pictures(&self.data["thread"]);
        let mut removed = vec![];
        for &n in numbers {
            let Some(path) = paths.get(n - 1) else { continue };
            if self.tx.try_send(Command::Action("detach".into(), path.clone())).is_ok() {
                self.screens.attacher.previews.detach(path);
                self.screens.attacher.removing.push(path.clone());
                removed.push(n);
            }
        }
        self.sync_removed();
        self.input.update(cx, |i,cx| i.discard_images(paths.len(), &removed, cx));
        cx.notify();
    }
    /// The message in the box goes: `text`, the files above it and the message it answers are on this window's own list on the disk (unsent.rs) before the
    /// hub is asked for anything, and leave it with the hub's yes. False: it is more than one request can carry, and stays where it is.
    pub(crate) fn post_message(&mut self, text: &str, cx: &mut Context<Self>) -> bool {
        let thread = &self.data["thread"]; let to = crate::string(thread, "id");
        let files: Vec<String> = thread["attaching"].as_array().into_iter().flatten().map(|a| crate::string(a, "path")).filter(|p| !p.is_empty()).collect();
        let replying = thread["replying"].clone(); let part = |k: &str| replying[k].as_str().filter(|s| !s.is_empty());
        let answers = part("id").zip(part("full").or(part("text")));
        let whole = if files.is_empty() && answers.is_none() { text.to_string() } else { super::unsent::compose(text, &files, answers) };
        if whole.len() > crate::wire::TEXT_MAX { self.error = crate::i18n::t("gpui.hub.text.long"); cx.notify(); return false }
        let bot = &self.data["bot"]; let bot = (bot["kind"] == "bot").then(|| crate::string(bot, "id"));
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64);
        self.screens.unsent.push_bot(&to, bot.as_deref(), &whole, now); self.suggest_sent(super::attach::raw_id(&to));
        if !files.is_empty() {
            let _ = self.tx.try_send(Command::Went(files.clone()));
            self.screens.attacher.went(&files);
            self.screens.attacher.removing.extend(files);
            self.input.update(cx, |i, cx| i.set_images(0, cx));
        }
        if let Some(id) = part("id") {
            if self.status == "Connected" { let _ = self.tx.try_send(Command::Action("reply-drop".into(), String::new())); }
            self.screens.attacher.replied = id.to_string();
        }
        self.sync_removed();
        self.drafts.remove(&self.selected); self.screens.drafts.set(&self.selected, "");
        self.screens.pending_draft = None; self.screens.popup_fast = None; self.screens.last_caret = 0;
        true
    }
    /// The thread on show is still "Loading…": the files above its box are drawn from the window's own list, and a message sent from there takes them.
    pub(crate) fn files_while_loading(&mut self, cx: &mut Context<Self>) {
        if self.data["thread"]["loading"] != true { return }
        let id = crate::string(&self.data["thread"], "id");
        self.data["thread"]["attaching"] = self.screens.attacher.listed(&id);
        self.sync_removed();
        let count = attach::pictures(&self.data["thread"]).len();
        self.input.update(cx, |i, cx| i.set_images(count, cx));
        cx.notify();
    }
    /// Files the window told a hub again (a restart, a line or a hub that came back) may be gone from its disk. The hub lists them all the same, and the
    /// message would go without them: it is asked once for each, when its thread is on show and lists it. `open`: not yet taken by the hub.
    pub(crate) fn look_for_files(&mut self, open: &[String], cx: &mut Context<Self>) {
        let a = &mut self.screens.attacher;
        for p in open { if !a.again.contains(p) { a.again.push(p.clone()); } }
        if a.again.is_empty() || self.data["thread"]["loading"] == true { return }
        let Some(target) = a.target.clone() else { return };
        let here: Vec<String> = attach::pictures(&self.data["thread"]).into_iter().filter(|p| a.again.contains(p) && !open.contains(p)).collect();
        if here.is_empty() { return }
        a.again.retain(|p| !here.contains(p));
        let thread = crate::string(&self.data["thread"], "id");
        let ask = cx.background_executor().spawn(async move { here.into_iter().filter(|p| attach::gone(&target, p)).collect::<Vec<_>>() });
        cx.spawn(async move |weak, cx| {
            let gone = ask.await;
            if !gone.is_empty() { let _ = weak.update(cx, |this, cx| this.files_gone(&thread, gone, cx)); }
        }).detach();
    }
    /// They leave the box with their marks in the words, and one line says so. Another thread is on show by now: when this one is again.
    fn files_gone(&mut self, thread: &str, gone: Vec<String>, cx: &mut Context<Self>) {
        if crate::string(&self.data["thread"], "id") != thread || self.data["thread"]["loading"] == true { self.screens.attacher.again.extend(gone); return }
        let numbers: Vec<usize> = attach::pictures(&self.data["thread"]).iter().enumerate().filter(|(_, p)| gone.contains(p)).map(|(i, _)| i + 1).collect();
        if numbers.is_empty() { return }
        self.remove_images(&numbers, cx);
        self.error = crate::i18n::t("gpui.imp.the.file.is.gone.choose"); self.ui_epoch += 1;
        cx.notify();
    }
    // An older picture may arrive between the click and the hub's acknowledgement.
    pub(super) fn sync_removed(&mut self) {
        let attacher = &mut self.screens.attacher;
        if !attacher.replied.is_empty() {
            if self.data["thread"]["replying"]["id"] == attacher.replied.as_str() { self.data["thread"]["replying"] = Value::Null; } else { attacher.replied.clear(); }
        }
        let removing = &mut attacher.removing;
        if removing.is_empty() { return }
        let mut listed = Vec::new();
        for at in ["/thread/attaching", "/bot/attaching"] {
            let Some(items) = self.data.pointer_mut(at).and_then(Value::as_array_mut) else { continue };
            items.retain(|a| match removing.iter().find(|p| a["path"] == **p) { Some(p) => { listed.push(p.clone()); false } None => true });
        }
        removing.retain(|p| listed.contains(p));
    }
    /// The thread on show is on a linked machine and takes no files: said before a file is looked for or a drawing made.
    pub(crate) fn files_stay(&mut self, pictures: bool, cx: &mut Context<Self>) -> bool {
        if self.project_page.is_some() || attach::room_target(&self.data["bot"]).is_some() { return false }
        let Some(why) = attach::elsewhere(&self.selected, pictures) else { return false };
        self.error = why; self.ui_epoch += 1; cx.notify();
        true
    }
    pub(crate) fn pick_files(&mut self, cx: &mut Context<Self>) {
        if self.files_stay(false, cx) { return }
        // test hook: BACKPLANE_GPUI_PICK_FILES=<path>:<path> stands in for the system file dialog (a private display has no portal)
        if let Some(v) = std::env::var_os("BACKPLANE_GPUI_PICK_FILES") { let paths: Vec<std::path::PathBuf> = std::env::split_paths(&v).filter(|p| !p.as_os_str().is_empty()).collect(); self.attach_event(&ComposerEvent::Files(paths), cx); return; }
        let rx = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: true, prompt: None });
        cx.spawn(async move |weak, cx| {
            if let Ok(Ok(Some(paths))) = rx.await { let _ = weak.update(cx, |this, cx| this.attach_event(&ComposerEvent::Files(paths), cx)); }
        }).detach();
    }
    /// On the list after a refused thread: what the person edits there is kept as that thread's draft, as it was while the thread was open. True when
    /// the box holds such an edit.
    pub(crate) fn keep_list_edit(&mut self, text: &str) -> bool {
        let Some(list) = self.refused_list.as_mut() else { return false };
        if let Some(draft) = list.keep(&mut self.drafts, text) { self.screens.drafts.set(&list.thread, &draft); }
        list.edited(text)
    }
    /// The list after a refused thread is left, or its hub is: None when the window was not on one, else whether the person had edited the words there.
    pub(crate) fn leave_refused_list(&mut self, cx: &App) -> Option<bool> {
        let text = self.input.read(cx).content.to_string();
        let edited = self.keep_list_edit(&text);
        self.refused_list.take()?;
        self.screens.drafts.kick();
        Some(edited)
    }
    /// The composer's text changed: keep it as this thread's draft (written in the background) and tell the hub,
    /// which decides the popup rows (`thread.skills`) from it. True when the text really changed.
    pub(crate) fn draft_changed(&mut self, text: &str) -> bool {
        self.keep_list_edit(text);
        if self.drafts.get(&self.selected).map_or(text.is_empty(), |d| d == text) { return false; }
        let old = self.drafts.get(&self.selected).cloned().unwrap_or_default(); self.voice_typed(&old, text);
        if box_thread(&self.selected, self.project_page.is_some()).is_empty() { return true; }
        if text.is_empty() { self.drafts.remove(&self.selected); } else { self.drafts.insert(self.selected.clone(), text.to_string()); }
        self.screens.drafts.set(&self.selected, text);
        true
    }
    /// A popup row was pressed: remember the draft at that moment and wait for the hub's completion of it.
    pub(crate) fn await_completion(&mut self, cx: &App) { self.screens.await_draft = Some((self.input.read(cx).content.to_string(), std::time::Instant::now())); }
    /// The hub's picture carries the completed draft after a row press. Wait for a draft that differs from the one at the
    /// press (a picture already in flight carries the old one), give up after 2 s, and never overwrite what was typed since.
    pub(crate) fn draft_from_hub(&mut self, cx: &mut Context<Self>) {
        let Some((at, since)) = self.screens.await_draft.clone() else { return };
        if since.elapsed() > std::time::Duration::from_secs(2) || self.input.read(cx).content != at { self.screens.await_draft = None; return; }
        let d = self.data["thread"]["draft"].as_str().unwrap_or("").to_string();
        if !d.is_empty() && d != at {
            self.screens.await_draft = None;
            let caret = self.data["thread"]["draftCaret"].as_u64().map(|n| n as usize).unwrap_or(d.len()).min(d.len());
            if !box_thread(&self.selected, self.project_page.is_some()).is_empty() {
                self.drafts.insert(self.selected.clone(), d.clone());
                self.screens.drafts.set(&self.selected, &d);
            }
            self.screens.last_caret = caret;
            self.screens.popup_off = None;
            self.input.update(cx, |i, cx| i.set_with_caret(d, caret, cx));
        }
    }
    /// The hub holds the box's newer text and nothing else changed (`Event::DraftSeen`): kept in the picture, where the popup, the pills and a picked
    /// row's completion compare it with the box. True when one of those is on screen and has to be drawn again.
    pub(crate) fn draft_seen(&mut self, seen: crate::delta::DraftSeen, cx: &mut Context<Self>) -> bool {
        let Some(thread) = self.data.get_mut("thread").and_then(Value::as_object_mut).filter(|t| t.get("id") == Some(&seen.thread)) else { return false };
        thread.insert("draft".into(), seen.draft);
        if seen.caret.is_null() { thread.remove("draftCaret"); } else { thread.insert("draftCaret".into(), seen.caret); }
        let rows = |k: &str| thread.get(k).and_then(Value::as_array).is_some_and(|a| !a.is_empty());
        let drawn = rows("skills") || rows("draftRefs") || !self.screens.draft_skills.1.is_empty();
        self.draft_from_hub(cx);
        drawn
    }
    /// Flush any coalesced pending draft immediately before sending a popup pick (`skill`) so the hub sees the latest text and caret.
    pub(crate) fn flush_pending_draft(&mut self) {
        if let Some((t, c)) = self.screens.pending_draft.take() {
            let _ = self.tx.try_send(crate::hub::Command::DraftAt(t, c));
        }
    }
    /// Send the draft to the hub with caret at the end (compat wrapper for callers without a caret).
    pub(crate) fn send_draft(&mut self, text: String, cx: &mut Context<Self>) {
        let caret = text.len();
        self.send_draft_at(text, caret, cx);
    }
    /// Send the draft (and caret offset) to the hub:
    /// - When the caret is on a sigil or slash token (`@ % > # & ~ $ /`), fire the sub-ms `composer.popup` RPC immediately (0 ms) and trailing-edge debounce
    ///   `Command::DraftAt` (150 ms) so heavy `view.action("draft")` rebuilds never contend with popup open latency.
    /// - For plain text edits, send the leading edge immediately and coalesce the burst for 30 ms.
    pub(crate) fn send_draft_at(&mut self, text: String, caret: usize, cx: &mut Context<Self>) {
        let slash = text.trim_start().starts_with('/');
        let on_token = slash || composer_token::anchor(&text, caret).is_some();
        if on_token {
            self.screens.popup_seq = self.screens.popup_seq.wrapping_add(1);
            let seq = self.screens.popup_seq;
            let to = box_thread(&self.selected, self.project_page.is_some()).to_string();
            if self.tx.try_send(Command::Rpc(
                "composer.popup".into(),
                super::settings::Secret(serde_json::json!({
                    "thread": to,
                    "draft": text,
                    "caret": caret,
                    "seq": seq,
                })),
                "composer-popup",
            )).is_err() {
                // No answer will replace the held rows. Let the regular draft view take over.
                self.screens.popup_fast = None;
            }
            self.screens.pending_draft = Some((text, caret));
            if !self.screens.draft_timer {
                self.screens.draft_timer = true;
                cx.spawn(async move |weak, cx| {
                    cx.background_executor().timer(std::time::Duration::from_millis(150)).await;
                    let _ = weak.update(cx, |this, _| {
                        this.screens.draft_timer = false;
                        if let Some((t, c)) = this.screens.pending_draft.take() {
                            let _ = this.tx.try_send(crate::hub::Command::DraftAt(t, c));
                        }
                    });
                }).detach();
            }
            return;
        }
        self.screens.popup_fast = None;
        if self.screens.draft_timer { self.screens.pending_draft = Some((text, caret)); return; }
        self.screens.draft_timer = true;
        let _ = self.tx.try_send(crate::hub::Command::DraftAt(text, caret));
        cx.spawn(async move |weak, cx| {
            cx.background_executor().timer(std::time::Duration::from_millis(30)).await;
            let _ = weak.update(cx, |this, _| {
                this.screens.draft_timer = false;
                if let Some((t, c)) = this.screens.pending_draft.take() { let _ = this.tx.try_send(crate::hub::Command::DraftAt(t, c)); }
            });
        }).detach();
    }
    /// A picture without a thread arrived. A room's is one: `picture_arrived` is not called for it.
    pub(crate) fn room_arrived(&mut self, cx: &mut Context<Self>) { if self.room_pictures() { self.sync_removed(); } else { self.list_arrived(cx); } }
    /// The list is on show, no thread is selected and the box is empty: the words typed on it before the hub changed are back in the box, and saved no
    /// more, so that they do not come again once they are sent.
    fn list_arrived(&mut self, cx: &mut Context<Self>) {
        if !self.data.is_object() || self.data["bot"].is_object() || self.project_page.is_some() || !self.selected.is_empty() { return }
        if !self.input.read(cx).content.trim().is_empty() { return }
        let Some(words) = self.drafts.remove(super::drafts::LIST) else { return };
        self.leave_refused_list(cx); // the box is not the refused thread's any more
        self.screens.drafts.list_taken(&words);
        self.screens.drafts.kick();
        self.screens.last_caret = words.len();
        self.input.update(cx, |i, cx| i.set(words, cx));
    }
    /// The hub is left with no thread selected: what the box holds is the list's, and waits under its own name in this hub's drafts. A Send whose chat
    /// was not made yet has not gone either: its text is kept with it, and is not given back on the next hub.
    pub(crate) fn keep_list_words(&mut self, cx: &App) {
        if self.project_page.is_some() || !self.selected.is_empty() { return }
        let text = self.input.read(cx).content.to_string();
        let sent = super::projects::take_back(&mut self.screens.projects.first_send);
        if sent.is_some() { self.arm_new = None; }
        for words in [sent.filter(|t| *t != text), Some(text)].into_iter().flatten() {
            self.list_words_wait(&words);
        }
    }
    /// The person goes from the list to a thread or a project's page: the words in the box have no thread and wait for the list. Not a refused thread's (they
    /// are under it), and not those of a Send whose chat is still being made: they go to that chat.
    pub(crate) fn leave_list(&mut self, cx: &App) {
        if self.leave_refused_list(cx).is_some() || !self.selected.is_empty() { return }
        let words = self.input.read(cx).content.to_string();
        if self.screens.projects.first_send.as_ref().is_none_or(|(_, sent, _)| *sent != words) { self.list_words_wait(&words); }
    }
    /// Words of the list, kept under its name until it is on show again.
    pub(crate) fn list_words_wait(&mut self, words: &str) {
        let Some(all) = super::drafts::list_words(&self.drafts, words) else { return };
        self.screens.drafts.list_put(words);
        self.drafts.insert(super::drafts::LIST.into(), all);
    }
    /// Every text not sent yet, written before this program ends: the threads' drafts, the rooms', and the words typed on the list, which are nowhere
    /// but in the box (an update restarts the window by itself, and they were gone).
    pub(crate) fn texts_put_away(&mut self, cx: &App) {
        self.list_words_stay(cx); // (put away already: not a second time)
        self.keep_list_words(cx);
        super::asks::save_boxes(self, cx);
        self.screens.drafts.flush();
        self.screens.unsent.flush(); self.screens.unsent_rooms.flush();
    }
    /// The program did not end after all: the list's words are still in the box, so they are saved no more and do not come a second time.
    pub(crate) fn list_words_stay(&mut self, cx: &App) {
        let words = self.input.read(cx).content.to_string();
        if self.drafts.get(super::drafts::LIST) != Some(&words) { return }
        self.drafts.remove(super::drafts::LIST);
        self.screens.drafts.list_taken(&words);
        self.screens.drafts.kick();
    }
    /// The uploads the hub lists above the box of the room on screen are over, and its box can post again. False: no room is shown.
    fn room_pictures(&mut self) -> bool {
        let Some(room) = attach::room_target(&self.data["bot"]) else { return false };
        let paths = attach::pictures(&self.data["bot"]);
        self.screens.attacher.show(&room);
        self.screens.attacher.previews.reconcile(&room, &paths);
        self.say_lost();
        for b in self.screens.attacher.batches.iter().filter(|b| b.thread == room) {
            b.paths.lock().unwrap().retain(|p| !paths.contains(p));
        }
        true
    }
    /// A picture arrived: startup restores its saved draft, and a hub-driven thread/bot switch swaps the composer's draft.
    pub(crate) fn picture_arrived(&mut self, selected: &str, cx: &mut Context<Self>) {
        // every picture names the thread on screen, so an upload that ends later is reported only if it is still the one shown (a bot's chat is opened by its row, which never goes through thread_switch)
        if !self.room_pictures() && !selected.is_empty() { self.screens.attacher.show(selected); }
        let box_now = self.input.read(cx).content.to_string();
        // A link skips select_id. After a refusal the words are saved under the thread left: the original with
        // its image marks, or what the person made of it. Restore only the destination's draft, even when it is blank.
        let next = if self.leave_refused_list(cx).is_some() {
            Some(self.drafts.get(selected).cloned().unwrap_or_default())
        } else {
            super::drafts::on_picture(&mut self.drafts, &self.selected, selected, &box_now, self.project_page.is_some())
        };
        if let Some(next) = next {
            if !self.selected.is_empty() {
                self.screens.drafts.set(&self.selected, if box_now.trim().is_empty() { "" } else { &box_now });
                self.screens.drafts.kick();
            }
            self.screens.pending_draft = None;
            self.screens.await_draft = None;
            self.screens.last_caret = next.len();
            self.screens.popup_off = None;
            self.screens.popup_shut = false;
            self.screens.popup_fast = None;
            self.input.update(cx, |i, cx| i.set(next, cx));
        }
        // Pictures are acknowledged below, at the point their tokens are inserted.
        for b in self.screens.attacher.batches.iter().filter(|b| b.thread == attach::raw_id(selected)) {
            b.paths.lock().unwrap().retain(|p| attach::is_image(p) || !self.data["thread"]["attaching"]
                .as_array().into_iter().flatten().any(|a| a["path"] == p.as_str()));
        }
        self.sync_removed();
        if self.project_page.is_none() {
            let paths = attach::pictures(&self.data["thread"]);
            if self.data["thread"]["loading"] != true && self.data["thread"]["attaching"].is_array() {
                self.screens.attacher.previews.reconcile(selected, &paths);
            }
            self.input.update(cx, |i, cx| i.uploaded_images(&mut self.screens.attacher.batches, selected, &paths, cx));
        }
        self.place_restore(selected);
        super::viewer::sync_shelf(self);
        super::viewer::sync_asked(self, selected, cx);
        super::order::sync(self, cx);
        self.apply_pending_notify_target(selected, cx);
    }
    /// Leaving `self.selected` for `raw`: flush its draft and remember its place. (The picture itself is the window's `thread_cache`.)
    pub(crate) fn thread_switch(&mut self, raw: &str) {
        self.screens.drafts.kick();
        self.screens.pending_draft = None;
        self.screens.await_draft = None;
        self.screens.popup_off = None;
        self.screens.popup_shut = false;
        self.screens.popup_fast = None;
        self.screens.paging = None; // a page on its way was the last thread's: this one asks for its own
        self.screens.paging_cursor = None;
        self.screens.paging_error = None;
        self.screens.paging_slow_armed = false;
        if !self.selected.is_empty() && self.screens.seeking.is_none() {
            match self.timeline_place() { Some(p) => { self.screens.offsets.insert(self.selected.clone(), p); } None => { self.screens.offsets.remove(&self.selected); } }
        }
        self.screens.seeking = None;
        self.screens.attacher.show(raw);
        self.screens.images.retry();
    }
    /// Where the reader is in the thread on screen; none at its end.
    pub(crate) fn timeline_place(&self) -> Option<place::RowPlace> {
        let top = self.timeline.logical_scroll_top();
        place::kept_place(self.data["thread"]["entries"].as_array().map_or(&[], |r| r.as_slice()), top.item_ix, f32::from(top.offset_in_item))
    }
    /// The rows on screen are another thread's: the list starts over, at the end or at the place this thread was left.
    pub(crate) fn timeline_show(&mut self, raw: &str) {
        self.timeline_start(raw, self.screens.offsets.get(raw).cloned());
    }
    fn timeline_start(&mut self, raw: &str, place: Option<place::RowPlace>) {
        let tid = crate::string(&self.data["thread"], "id");
        let thread_key = if tid.is_empty() { raw } else { tid.as_str() };
        if self.data["thread"]["loading"] != true {
            if let Value::Array(rows) = self.data["thread"]["entries"].take() {
                self.data["thread"]["entries"] = Value::Array(self.screens.unsent.merge_into_entries(rows, thread_key));
            }
        }
        self.timeline.reset(self.data["thread"]["entries"].as_array().map_or(0, |r| r.len()));
        self.screens.born.clear(); self.screens.shown_at = std::time::Instant::now();
        self.screens.paging_cursor = None;
        self.screens.paging_error = None;
        self.screens.paging_slow_armed = false;
        self.screens.seeking = history::begin_return(&mut self.screens.pages_read, place.as_ref());
        // another thread on show: the find bar of the last one shuts with its mark (a find opening this one keeps its own)
        if raw != self.screens.find.thread { let f = &mut self.screens.find; f.open = false; f.mark.clear(); f.going = None; }
        self.find_landed();
        self.timeline_seek();
    }
    /// A place being looked for: taken as soon as its row is held, unless the reader has moved off the end in the meantime.
    fn timeline_seek(&mut self) {
        let Some((id, off)) = self.screens.seeking.clone() else { return };
        if self.timeline.logical_scroll_top().item_ix < self.timeline.item_count() { self.screens.seeking = None; return; }
        if let Some(ix) = self.data["thread"]["entries"].as_array().and_then(|r| history::seek_row(r, &id)) {
            self.timeline.scroll_to(ListOffset { item_ix: ix, offset_in_item: px(off) });
            self.screens.seeking = None;
        }
    }
    /// `held_popup` for this window; none while the hub is away, when no answer is coming.
    pub(crate) fn popup_held(&self, box_th: &str, text: &str, caret: usize) -> Option<&super::PopupFast> {
        held_popup(self.screens.popup_fast.as_ref(), box_th, text, caret, self.screens.popup_seq).filter(|_| self.status == "Connected")
    }
    /// The rows on screen are the last text's (`popup_held`): not to be picked from.
    pub(crate) fn popup_waits(&self, cx: &App) -> bool {
        let input = self.input.read(cx);
        self.popup_held(box_thread(&self.selected, self.project_page.is_some()), input.content.as_ref(), input.editor().head()).is_some()
    }
    /// The words of the popup rows on screen (none while it offers none).
    pub(crate) fn popup_rows(&self, cx: &App) -> Vec<String> {
        if self.screens.popup_shut { return vec![]; }
        let box_th = box_thread(&self.selected, self.project_page.is_some());
        let input = self.input.read(cx);
        let (text, caret) = (input.content.as_ref(), input.editor().head());
        let rows = match self.popup_held(box_th, text, caret) {
            Some(f) => f.rows.as_slice(),
            None => effective_popup_skills(&self.data["thread"], self.screens.popup_fast.as_ref(), box_th, text, caret).unwrap_or_default(),
        };
        rows.iter().map(|s| s.get("word").or_else(|| s.get("name")).and_then(Value::as_str).unwrap_or("").to_string()).filter(|w| !w.is_empty()).collect()
    }
    /// Choose the highlighted row: the hub puts its word where the one being typed is.
    pub(crate) fn popup_pick(&mut self, cx: &mut Context<Self>) -> bool { self.popup_pick_by(cx, false) }
    /// Up (-1) or Down (1) in the empty message box: what this person sent before in this thread, from its own rows (newest first), as a shell's history.
    fn recall_sent(&mut self, dir: i32, cx: &mut Context<Self>) {
        let history: Vec<String> = self.data["thread"]["entries"].as_array().into_iter().flatten().rev()
            .filter(|e| e["kind"] == "user").map(|e| crate::string(e, "text")).filter(|t| !t.trim().is_empty()).collect();
        let (text, held) = { let i = self.input.read(cx); (i.content.to_string(), i.recalled.clone()) };
        let at = super::composer::recalled_at(&text, held.as_ref());
        let next = super::composer::recall(&history, at, dir);
        if next == at { return }
        self.input.update(cx, |c, cx| match next {
            Some(i) => { c.set(history[i].clone(), cx); c.recalled = Some((i, history[i].clone())); }
            None => { c.set(String::new(), cx); c.recalled = None; }
        });
    }
    /// Enter on an open popup: completes the row, except a command typed in full, which is sent.
    pub(crate) fn popup_enter(&mut self, cx: &mut Context<Self>) -> bool { self.popup_pick_by(cx, true) }
    fn popup_pick_by(&mut self, cx: &mut Context<Self>, enter: bool) -> bool {
        let rows = self.popup_rows(cx);
        if enter { if let Some(w) = rows.get(self.screens.popup_ix.min(rows.len().saturating_sub(1))) { if !enter_completes(w, &self.input.read(cx).content) { return false; } } }
        let Some(word) = rows.get(self.screens.popup_ix.min(rows.len().saturating_sub(1))).cloned() else { return false };
        self.pick_word(word,cx);
        true
    }
    pub(crate) fn pick_word(&mut self, word:String, cx:&mut Context<Self>) {
        if self.popup_waits(cx) { return }
        self.screens.popup_off = None;
        let input = self.input.read(cx);
        let text = input.content.as_ref();
        let caret = input.editor().head();
        if text.trim_start().starts_with('/') {
            let edit = if word.starts_with('/') && !text[..caret].contains(char::is_whitespace) {
                let mut next = word.clone();
                next.push(' ');
                Some((format!("{next}{}",text[caret..].trim_start()),next.len()))
            } else if let Some(f) = &self.screens.popup_fast {
                if f.draft != text || f.caret != caret { return }
                f.rows.iter().find(|r|r["word"]==word).and_then(|r| positional_edit(text,&f.position,r))
            } else {None};
            if let Some((next,at)) = edit {
                self.screens.pending_draft = None; // popup_fast stays: held on screen until the next parameter's rows are here
                self.input.update(cx, |i,cx|i.set_with_caret(next,at,cx));
                cx.notify();
                return
            }
        }
        self.flush_pending_draft();
        let _ = self.tx.try_send(Command::Action("skill".into(), word)); self.await_completion(cx); cx.notify();
    }
    /// Go to a message by its entry id (a reply's link); nothing when the rows held do not have it.
    pub(crate) fn timeline_goto(&mut self, id: &str) {
        if let Some(ix) = self.data["thread"]["entries"].as_array().and_then(|r| r.iter().position(|e| e["id"].as_str() == Some(id))) {
            self.timeline.scroll_to(ListOffset { item_ix: ix, offset_in_item: px(0.) });
        }
    }
    /// The message a reply answers: at once when its row is held, else the older pages are read until it is there (screens/find.rs).
    pub(crate) fn reply_goto(&mut self, id: &str) {
        if self.data["thread"]["entries"].as_array().is_some_and(|r| r.iter().any(|e| e["id"].as_str() == Some(id))) { return self.timeline_goto(id) }
        let raw = crate::string(&self.data["thread"], "id");
        self.screens.find.thread = raw.rsplit('|').next().unwrap_or("").to_string();
        self.find_go(id.to_string());
    }
    /// A line in the client's log for a wheel turn over the thread (at most one in 400 ms): how far, where the list is, how long it is, and whether a history read or a place
    /// being looked for is going on. For finding why the list stops following the wheel.
    pub(crate) fn scroll_note(&mut self, e: &ScrollWheelEvent) {
        let now = std::time::Instant::now();
        if self.screens.scroll_logged.map_or(false, |t| now.duration_since(t).as_millis() < 400) { return; }
        self.screens.scroll_logged = Some(now);
        let top = self.timeline.logical_scroll_top();
        let dy = f32::from(e.delta.pixel_delta(px(20.)).y);
        self.m("wheel", serde_json::json!({"dy": dy, "item": top.item_ix, "in_item": f32::from(top.offset_in_item), "count": self.timeline.item_count(),
            "y": -f32::from(self.timeline.scroll_px_offset_for_scrollbar().y), "max": f32::from(self.timeline.max_offset_for_scrollbar().height),
            "seeking": self.screens.seeking.is_some(), "paging": self.screens.paging.is_some(), "older": !crate::string(&self.data["thread"], "historyOlder").is_empty()}));
    }
    /// The end of the thread, and following it again. (Past the last row: the list takes it for its end.)
    pub(crate) fn timeline_to_end(&self) { self.timeline.scroll_to(ListOffset { item_ix: self.timeline.item_count(), offset_in_item: px(0.) }); }
    /// Scroll the timeline up (`dir < 0`) or down (`dir > 0`) by ~85% of one viewport (PageUp / PageDown),
    /// proactively triggering older-history prefetch when scrolling up and resuming stick-to-bottom at the end.
    pub(crate) fn timeline_page(&mut self, dir: i32, cx: &mut Context<Self>) {
        if self.data["thread"]["entries"].as_array().map_or(true, |a| a.is_empty()) { return; }
        let vh = f32::from(self.timeline.viewport_bounds().size.height);
        let step = if vh > 40. { (vh * 0.85).max(120.) } else { 480. };
        let (max, y) = (f32::from(self.timeline.max_offset_for_scrollbar().height), -f32::from(self.timeline.scroll_px_offset_for_scrollbar().y));
        if dir > 0 && y + step >= max - 2. {
            self.timeline_to_end();
        } else {
            self.timeline.scroll_by(px(dir.signum() as f32 * step));
            if dir < 0 { self.history_want(cx); }
        }
        cx.notify();
    }
    /// Jump to the top of loaded history and trigger older-history prefetch if more exists.
    pub(crate) fn timeline_to_top(&mut self, cx: &mut Context<Self>) {
        if self.data["thread"]["entries"].as_array().map_or(true, |a| a.is_empty()) { return; }
        self.timeline.scroll_to(ListOffset { item_ix: 0, offset_in_item: px(0.) });
        self.history_want(cx);
        cx.notify();
    }
    /// The open room's page with this window's own posts that are on their way (unsent.rs), after the hub's.
    pub(crate) fn sync_room_posts(&mut self) {
        let Some(bot) = self.data.pointer_mut("/bot").filter(|b| b["kind"] == "room") else { return };
        if self.screens.unsent_rooms.into_room(bot) { self.send_room_posts(); }
    }
    /// The next post to a room goes, when none is on its way.
    pub(crate) fn send_room_posts(&mut self) {
        if !self.screens.unsent_rooms.live { return }
        let Some((tag, i)) = self.screens.unsent_rooms.next_asked() else { return };
        if self.tx.try_send(Command::Ask(super::unsent::Unsent::method(&i).into(), super::unsent::Unsent::request(&i), tag)).is_err() { self.screens.unsent_rooms.not_asked(tag); }
    }
    /// The list of room posts changed: what can go goes, and the open room is drawn anew.
    pub(crate) fn room_posts_changed(&mut self, cx: &mut Context<Self>) {
        self.send_room_posts(); self.sync_room_posts(); self.ui_epoch += 1; cx.notify();
    }
    /// Reconcile the current thread's optimistic outbox bubbles (`local-unsent-*`) in-place at the tail of the timeline.
    pub(crate) fn sync_unsent_bubbles(&mut self) {
        let id = crate::string(&self.data["thread"], "id");
        if id.is_empty() || self.data["thread"]["loading"] == true { return; }
        let old = match self.data["thread"]["entries"].take() {
            Value::Array(a) => a,
            other => { self.data["thread"]["entries"] = other; return; }
        };
        let first_unsent = old.iter()
            .position(|e| e["id"].as_str().is_some_and(|s| s.starts_with(super::unsent::LOCAL_PREFIX)))
            .unwrap_or(old.len());
        let old_len = old.len();
        let merged = self.screens.unsent.merge_into_entries(old, &id);
        let new_tail = merged.len().saturating_sub(first_unsent);
        self.data["thread"]["entries"] = Value::Array(merged);
        if first_unsent != old_len || new_tail > 0 {
            splice_keeping(&self.timeline, first_unsent..old_len, new_tail);
        }
    }
    /// A picture was applied. `prev` is the thread that was on screen: this picture of the same thread is laid over the rows it held, so what was
    /// read of its history stays, and the list keeps the reader where they are (or at the end, if that is where they are).
    pub(crate) fn timeline_picture(&mut self, mut prev: Value, window: &Value) {
        const ECHO: &str = "local-echo-"; const ECHO_FOR: std::time::Duration = std::time::Duration::from_secs(20);
        let id = crate::string(&self.data["thread"], "id"); let raw = attach::raw_id(&id).to_string();
        if raw.is_empty() { self.timeline.reset(0); return; }
        // The hub's display count excludes drawer children even when expanded.
        self.data["thread"]["historyTotal"] = window["total"].clone();
        // Used only when restarting the list. A page read before the reset
        // is no longer held and must remain available to the new seek.
        let older = history::next_older("", window["older"].as_str().unwrap_or(""), window["hasMore"] == true, 0, &Default::default());
        let mut fresh = match self.data["thread"]["entries"].take() { Value::Array(a) => a, _ => vec![] };
        fresh.retain(history::visible_row);
        // Reconcile outbox items whose `msg` id has already landed in the hub's picture (e.g. committed just before a restart).
        self.screens.unsent.ack_seen(&id, &fresh);
        let prev_id = crate::string(&prev, "id");
        let mut held = if attach::raw_id(&prev_id) == raw && prev["loading"] != true { match prev["entries"].take() { Value::Array(a) => a, _ => vec![] } } else { vec![] };
        for (old, new) in history::land(&mut held, &fresh) {
            if let Some(t) = self.screens.born.remove(&old) { self.screens.born.insert(new.clone(), t); }
            self.screens.reg.borrow_mut().rename(&old, &new);
        }
        // the window's own echo of a message just sent: kept at the end until a picture has the hub's row for it (a picture made before
        // the hub took the message, by the draft's last change or a turn's progress, would take it away again for a second or two)
        let has_echo = self.screens.born.keys().any(|id| id.starts_with(ECHO));
        let fresh = if has_echo {
            let echoes: Vec<Value> = held.iter().filter(|r| r["id"].as_str().map_or(false, |id| id.starts_with(ECHO) && self.screens.born.get(id).map_or(false, |t| t.elapsed() < ECHO_FOR))).cloned().collect();
            if echoes.is_empty() {
                fresh
            } else {
                let held_ids: std::collections::HashSet<String> = held.iter().filter_map(|r| r["id"].as_str().map(str::to_string)).collect();
                keep_echoes(fresh, &echoes, &held_ids)
            }
        } else {
            fresh
        };
        // Append active outbox bubbles (`sending` / `queued` / `failed`) for this thread, deduplicated against real hub entries.
        let fresh = self.screens.unsent.merge_into_entries(fresh, &id);
        let anchor = self.capture_timeline_anchor(&held);
        let (rows, top) = if !held.is_empty() {
            match history::merge_changed(held, fresh) {
                Ok((rows, i, a, b, new_ids)) => {
                    if !a.is_empty() || !b.is_empty() {
                        splice_anchored(&self.timeline, a, b.len(), &anchor, &rows);
                    }
                    // a row that came in with this picture arrives (ui.rs fades it in); one only drawn for the first time does not
                    if !new_ids.is_empty() {
                        let now = std::time::Instant::now();
                        for id in new_ids { self.screens.born.insert(id, now); }
                    }
                    let top = history::older_after_picture(i, &crate::string(&prev, "historyOlder"), window["older"].as_str().unwrap_or(""), window["hasMore"] == true, &self.screens.pages_read);
                    (rows, top)
                }
                Err(fresh) => {
                    // A new window of this thread can have no overlap after a reconnect.
                    // The saved place belongs to the previous visit. Keep the live row
                    // (or a return already in progress), including None for Latest.
                    let place = if anchor.was_following {
                        self.screens.seeking.clone()
                    } else {
                        // A cut fold changes ID on another page. Prefer a stable
                        // neighbour, without carrying the vanished row's offset.
                        anchor.anchors.iter().find(|(id, _)| !id.starts_with("fold:") && !id.starts_with('@'))
                            .or_else(|| anchor.anchors.first())
                            .map(|(id, delta)| (id.clone(), if *delta == 0 { anchor.offset_in_item } else { 0. }))
                    };
                    self.data["thread"]["entries"] = Value::Array(fresh);
                    self.data["thread"]["historyOlder"] = Value::String(older);
                    self.timeline_start(&raw, place);
                    return;
                }
            }
        } else {
            self.data["thread"]["entries"] = Value::Array(fresh); self.data["thread"]["historyOlder"] = Value::String(older); self.timeline_show(&raw); return;
        };
        self.data["thread"]["entries"] = Value::Array(rows); self.data["thread"]["historyOlder"] = Value::String(top);
        self.find_landed();
        self.timeline_seek();
    }
    /// The hub deleted this message (screens/msgdel.rs): it leaves the rows held at once, also where it sits above the newest page (a row read for
    /// history, which no later picture replaces). The list drops that one row and the reader stays where they are.
    pub(crate) fn drop_row(&mut self, id: &str, cx: &mut Context<Self>) {
        let old = match self.data["thread"]["entries"].take() { Value::Array(a) => a, other => { self.data["thread"]["entries"] = other; return } };
        let (rows, at) = history::without(old, id);
        self.data["thread"]["entries"] = Value::Array(rows);
        if let Some(i) = at { splice_keeping(&self.timeline, i..i + 1, 0); cx.notify(); }
    }
    /// A history page landed: laid into the rows held, the reader staying where they are.
    pub(crate) fn older_landed(&mut self, cursor: String, page: Option<Value>, cx: &mut Context<Self>) {
        // how long the page took, asked to landed (the wheel's notes say whether the reader waited for it at the top)
        if let Some(t) = self.screens.paging.take() { self.m("history", serde_json::json!({"ms": t.elapsed().as_millis() as u64, "page": history::page_mark(&cursor), "landed": page.is_some(), "rows": page.as_ref().and_then(|r| r["shown"]["thread"]["entries"].as_array()).map_or(0, |a| a.len())})); }
        if self.screens.paging_cursor.as_deref() == Some(cursor.as_str()) {
            self.screens.paging_cursor = None;
        }
        self.screens.paging_slow_armed = false;
        let Some(mut r) = page else {
            if !cursor.is_empty() && self.data["thread"]["historyOlder"] == cursor.as_str() {
                self.screens.paging_error = Some(cursor);
            }
            cx.notify();
            return;
        };
        let (a, b) = (crate::string(&r["shown"]["thread"], "id"), crate::string(&self.data["thread"], "id"));
        if attach::raw_id(&a) != attach::raw_id(&b) { return; }
        self.screens.paging_error = None;
        let mut rows = match r["shown"]["thread"]["entries"].take() { Value::Array(a) => a, _ => vec![] };
        for row in &mut rows { history::stamp(row, cursor.clone()); }
        let old = match self.data["thread"]["entries"].take() { Value::Array(a) => a, _ => vec![] };
        let (held, anchor) = (old.len(), self.capture_timeline_anchor(&old));
        let (merged, x, y) = history::splice_changed(old, rows);
        splice_anchored(&self.timeline, x, y.len(), &anchor, &merged);
        self.screens.pages_read.insert(history::page_mark(&cursor));
        // a page that brought no row the list did not hold asks for no other at once unless the cursor strictly advanced
        let grew = merged.len() > held;
        let mut cursor_advanced = false;
        if self.data["thread"]["historyOlder"] == cursor.as_str() {
            let next = history::next_older(&cursor, r["window"]["older"].as_str().unwrap_or(""), r["window"]["hasMore"] == true, merged.len(), &self.screens.pages_read);
            cursor_advanced = !next.is_empty() && next != cursor;
            self.data["thread"]["historyOlder"] = Value::String(next);
        }
        self.data["thread"]["entries"] = Value::Array(merged);
        self.find_landed();
        self.timeline_seek();
        let top = self.timeline.logical_scroll_top();
        let (max, y_px) = (f32::from(self.timeline.max_offset_for_scrollbar().height), -f32::from(self.timeline.scroll_px_offset_for_scrollbar().y));
        if (grew || cursor_advanced)
            && history::should_prefetch_older(top.item_ix, self.timeline.item_count(), y_px, max, self.screens.seeking.is_some(), timeline::RUNWAY)
        {
            self.history_want_now(cx);
        }
        cx.notify();
    }
    /// Capture the reader's exact visual anchor (top item + offset + fallback anchors) before mutating rows.
    fn capture_timeline_anchor(&self, rows: &[Value]) -> history::ScrollAnchor {
        let top = self.timeline.logical_scroll_top();
        history::capture_anchor(rows, top.item_ix, f32::from(top.offset_in_item))
    }
    /// Arm a single one-shot timer so the subtle "Loading earlier…" overlay appears only if a fetch exceeds `SLOW_PAGING_MS`.
    fn arm_slow_paging(&mut self, cx: &mut Context<Self>) {
        if self.screens.paging_slow_armed { return; }
        self.screens.paging_slow_armed = true;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(std::time::Duration::from_millis(history::SLOW_PAGING_MS + 15)).await;
            let _ = this.update(cx, |this, cx| {
                this.screens.paging_slow_armed = false;
                if this.screens.paging.is_some() { cx.notify(); }
            });
        }).detach();
    }
    /// Another connection: a page on its way was asked for on the last one and does not come. It is asked for again when the reader is near it; the rows
    /// held and the pages read stay.
    pub(crate) fn history_lost(&mut self) {
        self.screens.paging = None;
        self.screens.paging_cursor = None;
    }
    /// Retry a failed older-history fetch (invoked by the non-intrusive top retry chip).
    pub(crate) fn retry_older(&mut self, cx: &mut Context<Self>) {
        self.screens.paging_error = None;
        self.screens.paging_cursor = None;
        self.history_want_now(cx);
        cx.notify();
    }
    /// The next older page, now (none while one is on its way, at the start of the thread, or on a project's page).
    fn history_want_now(&mut self, cx: &mut Context<Self>) {
        let older = crate::string(&self.data["thread"], "historyOlder");
        if older.is_empty()
            || self.data["projectHome"].is_object()
            || self.screens.paging.is_some()
            || self.screens.paging_cursor.as_deref() == Some(older.as_str())
            || self.screens.pages_read.contains(&history::page_mark(&older))
        {
            return;
        }
        if self.tx.try_send(Command::History(older.clone())).is_ok() {
            self.screens.paging = Some(std::time::Instant::now());
            self.screens.paging_cursor = Some(older);
            self.screens.paging_error = None;
            self.arm_slow_paging(cx);
        }
    }
    /// After each frame: the reader is within reach of the top of the rows held and more are there, so ask for them before they get there.
    pub(crate) fn history_want(&mut self, cx: &mut Context<Self>) {
        let older = crate::string(&self.data["thread"], "historyOlder");
        if older.is_empty() { if self.data["thread"]["loading"] != true { self.screens.seeking = None; } return; } // the start of the thread: the place is not there
        if self.screens.paging_error.is_some() && self.screens.seeking.is_none() { return; }
        if self.data["projectHome"].is_object()
            || self.screens.paging.is_some_and(|t| t.elapsed().as_secs() < 10)
            || self.screens.paging_cursor.as_deref() == Some(older.as_str())
            || self.screens.pages_read.contains(&history::page_mark(&older))
        {
            return;
        }
        let top = self.timeline.logical_scroll_top();
        let (max, y) = (f32::from(self.timeline.max_offset_for_scrollbar().height), -f32::from(self.timeline.scroll_px_offset_for_scrollbar().y));
        if history::should_prefetch_older(top.item_ix, self.timeline.item_count(), y, max, self.screens.seeking.is_some(), timeline::RUNWAY)
            && self.tx.try_send(Command::History(older.clone())).is_ok()
        {
            self.screens.paging = Some(std::time::Instant::now());
            self.screens.paging_cursor = Some(older);
            self.screens.paging_error = None;
            self.arm_slow_paging(cx);
        }
    }
    /// A run of tool calls opened or shut. A row read for history is outside the hub's newest page, so its page is read again to show it.
    pub(crate) fn fold_click(&self, value: String) {
        let rows = self.data["thread"]["entries"].as_array().map(Vec::as_slice).unwrap_or_default();
        let Some(i) = rows.iter().position(|e| e["value"].as_str() == Some(&value)) else {
            let _ = self.tx.try_send(Command::Action("fold".into(), value));
            return;
        };
        let mut pages = Vec::new();
        let mut blocks = Vec::new();
        let mut note_page = |row: &Value| {
            if let Some(page) = row[history::PAGE_KEY].as_str().filter(|s| !s.is_empty()) {
                if !pages.iter().any(|p| p == page) { pages.push(page.to_owned()); }
            }
        };
        if rows[i]["activity"].is_object() {
            for row in history::activity_blocks(&rows[i..]) {
                blocks.push(crate::string(row, "id"));
                note_page(row);
            }
        } else { note_page(&rows[i]); }
        let _ = self.tx.try_send(Command::Fold { value, blocks, pages });
    }
    /// A picture was applied: the drafts, the asks' boxes and the settings fields follow what the hub just drew.
    pub(crate) fn picture_applied(&mut self, cx: &mut Context<Self>) {
        let thread = &self.data["thread"];
        let owner = thread["id"].as_str().unwrap_or("");
        let open = super::viewer::is_open(thread);
        self.screens.plots.sync(owner, open, thread["viewer"]["open"] == "split");
        self.screens.plots.sync_tiles(&thread["viewer"]);
        self.sync_solid_slot();
        self.studio_sync();
        self.sync_tile_solids(cx);
        self.show_kept_plot();
        self.draft_from_hub(cx);
        // the pressed rail kind gives way when the hub marks it (or after PRESS_WAIT): a streamed picture arriving first does not flicker it back
        if let Some(p) = self.screens.rail_pending.clone() {
            let hub_on = super::viewer::active_kind(&self.data["thread"]["viewer"], None);
            if hub_on == p || self.screens.rail_at.map_or(true, |t| t.elapsed() > super::viewer::PRESS_WAIT) { self.screens.rail_pending = None; self.screens.rail_at = None; }
        }
        super::settings::sync(self, cx);
        self.post_box_follows(cx);
        super::onboard::sync(self, cx);
        super::accounts::poll(self, cx); super::google::poll(self, cx); // (Accounts or setup is back on screen)
        super::projects::sync(self, cx);
        super::bots::reveal_follows(&self.data);
        super::plotview::report_state(self);
        super::follow::tick(self);
        super::histbar::follow_focus(self);
        super::filesui::sync(self, cx);
        self.browser_page(cx);
        self.solidcraft_sync(cx);
        // a form or a room page opened: its first field takes the keys; closed: back to the composer
        let mut open = super::bots::focus_target(&self.data);
        if matches!(open.as_str(), "rpost" | "rtext") && !matches!(self.keys_go(), super::shown::Keys::Field(_)) { open.clear(); } // (a project's page is over it)
        if open != self.screens.bots_open { self.screens.bots_open = open.clone(); if open.is_empty() { self.want_focus = true; } else { self.screens.focus_field = Some(open); } }
        // settings opened: the keys go into it; closed: back to the composer
        let open = super::settings::is_open(self);
        if open != self.screens.settings_was_open { self.screens.settings_was_open = open; if open { self.screens.focus_settings = true; } else { self.want_focus = true; } }
    }
    pub(crate) fn dock_watch(&mut self, watch: &Value, cx: &mut Context<Self>) {
        if self.screens.plots.bind_watch(watch) {
            if watch["pending"] != true {
                let keys = self.screens.plots.tiles.values().flat_map(|tile| tile.keys.iter().cloned()).collect::<Vec<_>>();
                self.screens.plot.retain_keys(&keys);
            }
            self.sync_tile_solids(cx);
            cx.notify();
        }
    }

    pub(super) fn sync_mech_view(&mut self, cx: &mut Context<Self>) {
        self.sync_solid_slot();
        self.sync_tile_solids(cx);
    }

    fn sync_tile_solids(&mut self, cx: &mut Context<Self>) {
        let thread = &self.data["thread"];
        let screens = &mut self.screens;
        let missing = solid_pages_to_bind(&thread["viewer"], super::viewer::mech_native(thread),
            &screens.plots.tiles, &screens.solids, &mut screens.tile_pages, &mut screens.retired_solids);
        for (slot, (key, source)) in missing {
            let back = self.local.viewer_backdrop(self.light());
            let page = cx.new(|cx| {
                let mut page = crate::viewers::solid::SolidPage::for_source(&source, cx);
                page.set_backdrop(back);
                page
            });
            self.subscribe_solid(&page, slot, cx);
            cx.observe(&page, move |this, observed, cx| {
                if this.screens.tile_pages.get(&slot).is_some_and(|(_, page)| page == &observed) {
                    this.screens.parts.notify(Backplane::viewer_part, cx);
                }
            }).detach();
            self.screens.tile_pages.insert(slot, (key, page));
        }
    }

    fn subscribe_solid(&self, page: &Entity<crate::viewers::solid::SolidPage>, slot: usize, cx: &mut Context<Self>) {
        // the page's Retry: routed through the presenter's `"retry"` action (preserves Split, board/sheet and far `on`); throttled by 1 s client cooldown, error stays until next frame
        cx.subscribe(page, move |this, sender, ev: &crate::viewers::solid::SolidEvent, cx| match ev {
            crate::viewers::solid::SolidEvent::Retry => {
                let now = std::time::Instant::now();
                if !super::panestate::retry_ready(this.screens.plots[slot].last_retry, now) { return }
                if slot >= 3 {
                    let Some(tile) = this.screens.plots.tile_for_slot(slot) else { return };
                    if this.data["thread"]["viewer"]["layout"]["focus"] != tile
                        && this.tx.try_send(Command::Action("layout-focus".into(), serde_json::json!({"tile":tile}).to_string())).is_err() { return; }
                }
                if this.tx.try_send(Command::Action("view".into(), "retry".into())).is_ok() {
                    this.screens.plots[slot].last_retry = Some(now);
                    sender.update(cx, |p, cx| p.retry_sent(cx));
                }
            }
            // zoomed in on a STEP: its solids there meshed finer by the hub, the model replaced when they are
            // "Load it anyway": a model the hub refused for its size, read past the limit
            crate::viewers::solid::SolidEvent::LoadBig(key) => { let _ = this.tx.try_send(Command::Rpc("kicad.big".into(), super::settings::Secret(serde_json::json!({"key": key})), "big")); }
            crate::viewers::solid::SolidEvent::Refine(key, at, r) => { let _ = this.tx.try_send(Command::Rpc("kicad.refine".into(), super::settings::Secret(serde_json::json!({"key": key, "at": at, "r": r})), "refine")); }
            // a part clicked on the board's model: the board's probe, lit on the schematic and the board as a tap there is
            crate::viewers::solid::SolidEvent::Pick(r) => super::plotview::probe_part(this, r),
        }).detach();
    }

    /// The Board or Schematic page on show draws its source's last frame at once when the window holds it (a thread switched back to): the
    /// hub's frame follows its watch and replaces it. Not under Diff, Gerbers or a layout of tiles (those draw per tile, `frame_for`).
    fn show_kept_plot(&mut self) {
        let thread = &self.data["thread"];
        let v = &thread["viewer"];
        if let Some(key) = kept_plot_key(v, thread["diff"].is_object()) { self.screens.plot.show_kept(key); }
    }
    fn sync_solid_slot(&mut self) {
        let thread = &self.data["thread"];
        let viewer = &thread["viewer"];
        let source = match viewer["open"].as_str() {
            Some("split") => viewer["panes"][2]["key"].as_str(),
            Some("3d") => viewer["key"].as_str(),
            Some("mech") if super::viewer::mech_native(thread) => viewer["key"].as_str(),
            _ => None,
        };
        let slot = source.filter(|s| !s.is_empty() && !thread["diff"].is_object()).map(str::to_owned);
        self.screens.solid_slot = slot;
    }

    pub(super) fn resync_plot(&mut self, key: &str) -> bool {
        self.tx.try_send(Command::Rpc("kicad.resync".into(), super::settings::Secret(serde_json::json!({"key":key})), "plot-resync")).is_ok()
    }

    /// A plot-lane frame arrived on the socket: a solid (3D) frame goes to the 3D page, anything else to the plot store.
    pub(crate) fn plot_received(&mut self, bytes: Vec<u8>, cx: &mut Context<Self>) {
        let key = crate::viewers::solid::peek_key(&bytes);
        if let Some(k) = &key { eprintln!("GPUI_LOG {}", serde_json::json!({"plot_frame":{"key":k,"bytes":bytes.len()}})); }
        if !self.screens.plots.tiles.is_empty()
            && !key.as_deref().is_some_and(|k| self.screens.plots.watches(k)) { return; }
        if !key.as_deref().is_some_and(crate::viewers::solid::is_solid_key) {
            if let Err(e) = self.screens.plot.receive(&bytes) {
                eprintln!("GPUI_LOG {{\"plot\":\"{e}\"}}");
                if let Some(k) = self.screens.plot.take_recovery() {
                    let sent = if self.screens.plot.can_resync(&k) { self.resync_plot(&k) }
                        else { super::histbar::retry_watch(self).unwrap_or_else(|| self.tx.try_send(Command::Action("view".into(), "retry".into())).is_ok()) };
                    if sent { self.screens.plot.retrying.insert(k, std::time::Instant::now()); }
                }
            }
            return;
        }
        // The socket watch is keyed by source. Split and the standalone 3D page
        // can share that watch, including frames delivered before the picture.
        let slot = key.unwrap();
        self.screens.solid_order.retain(|key| key != &slot);
        self.screens.solid_order.push_back(slot.clone());
        while self.screens.solid_order.len() > SOLIDS_KEPT {
            if let Some(i) = self.screens.solid_order.iter().position(|key| Some(key) != self.screens.solid_slot.as_ref() && !self.screens.plots.watches(key)) {
                let old = self.screens.solid_order.remove(i).unwrap();
                if let Some(page) = self.screens.solids.remove(&old) { self.screens.retired_solids.push(page); }
            } else { break; }
        }
        if !self.screens.solids.contains_key(&slot) {
            let page = cx.new(crate::viewers::solid::SolidPage::new);
            let back = self.local.viewer_backdrop(self.light()); page.update(cx, |p, _| p.set_backdrop(back));
            self.subscribe_solid(&page, 0, cx);
            self.screens.solids.insert(slot.clone(), page);
            self.sync_tile_solids(cx);
        }
        set_kept_models(self.screens.solids.keys().cloned().collect());
        self.screens.solids[&slot].update(cx, |p, _| { p.accept(bytes); });
        cx.notify();
    }
    /// Whether the Browser is on show: the viewer's page, a tile, or a bot's tab.
    pub(crate) fn browser_open(&self) -> bool {
        let viewer = &self.data["thread"]["viewer"];
        let docked_browser = crate::screens::viewer::is_tiled(viewer) && viewer["tiles"].as_object().is_some_and(|tiles|
            tiles.iter().any(|(id, tile)| tile["kind"] == "browser"
                && viewer["layout"]["maximized"].as_str().is_none_or(|max| max == id)));
        docked_browser || viewer["open"].as_str() == Some("browser") || (self.data["bot"]["kind"] == "bot" && self.data["bot"]["tab"] == "browser")
    }
    /// A page an agent showed in the thread on screen, also before the person came to it: its Browser opens (browser_reveal.rs has the rule).
    pub(crate) fn browser_follow(&mut self) {
        if self.data["bot"]["kind"] == "bot" || !self.data["thread"]["viewer"].is_object() { return }
        let owner = browser_owner(&self.data, &self.selected);
        // (the picture may still be the thread's that was left)
        if self.data["thread"]["id"].as_str().and_then(|id| id.rsplit('|').next()) != Some(owner.as_str()) { return }
        let open = self.browser_open();
        if !self.screens.browser_reveal.loaded { self.screens.browser_reveal.load(super::place::take_browser()); }
        let tabs = self.screens.browser_tabs.get(&owner).map_or("", String::as_str);
        if self.screens.browser_reveal.step(&owner, tabs, open) { self.browser_show(); }
    }
    /// Whether the Browser may be asked for now (`Reveal::ask`); not while it is on show, as asking again could shut it.
    pub(crate) fn browser_ask(&mut self) -> bool {
        let owner = browser_owner(&self.data, &self.selected);
        !self.browser_open() && self.screens.browser_reveal.ask(&owner)
    }
    /// Opens the Browser of the thread, or of the bot, on screen.
    pub(crate) fn browser_show(&mut self) {
        if !self.browser_ask() { return }
        let bot = self.data["bot"]["kind"] == "bot";
        let _ = self.tx.try_send(if bot { crate::hub::Command::Action("bot-tab".into(), "browser".into()) } else { super::viewer::view_kind("browser") });
    }
    /// Whether a waiting question's card offers the Browser.
    pub(crate) fn browser_offered(&self) -> bool {
        let owner = browser_owner(&self.data, &self.selected);
        super::browser_reveal::offered(self.screens.browser_tabs.get(&owner).map_or("", String::as_str), self.browser_open())
    }
    /// The Browser page exists while the Browser kind is open (one per thread, polling only while shown); the owner is `browser_owner` (the bot's id on a bot's screen, else the thread).
    pub(crate) fn browser_page(&mut self, cx: &mut Context<Self>) {
        let open = self.browser_open();
        self.browser_follow();
        let owner = browser_owner(&self.data, &self.selected);
        if let Some((o, page)) = &self.screens.browser { if *o != owner || !open { let page = page.clone(); page.update(cx, |p, cx| p.set_visible(false, cx)); if *o != owner {
            // another thread's: kept hidden for a switch back (the oldest kept page goes past BROWSER_KEPT)
            if let Some(left) = self.screens.browser.take() { keep_browser(&mut self.screens.browser_kept, left); }
        } } }
        if !open || owner.is_empty() { return; }
        if self.screens.browser.is_none() {
            if let Some((o, page)) = take_browser(&mut self.screens.browser_kept, &owner) {
                // (its tabs and who drives it may have moved while it was hidden: what the window holds now, as a new page gets)
                let tabs = self.screens.browser_tabs.get(&o).cloned();
                let taken = self.screens.browser_drive.get(&o).is_some_and(|m| !m.is_empty());
                page.update(cx, |p, cx| { if let Some(t) = tabs { p.set_tabs(&t, cx); } p.set_taken(taken, cx); });
                self.screens.browser = Some((o, page));
            }
        }
        if self.screens.browser.is_none() {
            let Some(t) = self.screens.attacher.target.clone() else { return };
            let (base, tok) = (t.base(), t.token.clone());
            let o = owner.clone(); let hubtx = self.tx.clone();
            let cached_tabs = self.screens.browser_tabs.get(&owner).cloned();
            let cached_taken = self.screens.browser_drive.get(&owner).is_some_and(|m| !m.is_empty());
            let page = cx.new(|cx| {
                let mut p = crate::viewers::browser::BrowserPage::new(cx, base, o, tok, hubtx, cached_tabs.as_deref().unwrap_or(""));
                if let Some(tabs) = cached_tabs { p.set_tabs(&tabs, cx); }
                if cached_taken { p.set_taken(true, cx); }
                for draft in [false,true] {
                    if let Some(text) = self.screens.browser_teach.get(&(owner.clone(),draft)) {
                        p.tools.update(cx,|t,cx|t.info(draft,text,cx));
                    }
                }
                p
            });
            self.screens.browser = Some((owner, page));
        }
        let light = self.light();
        let start = start_page(&self.data);
        let header_owner = (self.data["bot"]["kind"] != "bot").then(|| cx.weak_entity());
        if let Some((_, page)) = &self.screens.browser { page.update(cx, |p, cx| {
            p.header_owner = header_owner.clone();
            #[cfg(feature = "cef")]
            if let Some(c) = &p.cef { c.update(cx, |cef, _| cef.header_owner = header_owner); }
            p.set_start(&start, cx); p.set_light(light, cx); p.set_visible(true, cx) }); }
    }

}

/// How many 3D models (their meshes, on the GPU while drawn) the window keeps by source: the one on show and those of the threads switched
/// from last, so a switch back draws at once instead of receiving and uploading the model again. (Was 2: a third 3D thread always reloaded.)
pub(crate) const SOLIDS_KEPT: usize = 4;
static KEPT_MODELS: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
/// The 3D sources whose models this window holds (its kept 3D pages), told to the hub with each `kicad.watch` (`keptModels`): a model it
/// sent before is then not sent again when a thread is switched back to (kicad/watch.rs take_left).
pub(crate) fn kept_models() -> Vec<String> { KEPT_MODELS.lock().unwrap().clone() }
fn set_kept_models(keys: Vec<String>) { *KEPT_MODELS.lock().unwrap() = keys; }
/// How many hidden Browser pages of other threads are kept (each may hold an embedded browser: a few, not one per thread).
pub(crate) const BROWSER_KEPT: usize = 2;
/// A page left by a thread switch goes to the back of the kept pages; past BROWSER_KEPT the oldest is let go.
pub(crate) fn keep_browser<P>(kept: &mut std::collections::VecDeque<(String, P)>, left: (String, P)) {
    kept.retain(|(o, _)| *o != left.0);
    kept.push_back(left);
    while kept.len() > BROWSER_KEPT { kept.pop_front(); }
}
/// The kept page of `owner`, taken out of the kept ones (it is the one on show now).
pub(crate) fn take_browser<P>(kept: &mut std::collections::VecDeque<(String, P)>, owner: &str) -> Option<(String, P)> {
    let i = kept.iter().position(|(o, _)| o == owner)?;
    kept.remove(i)
}

/// Who owns the page the Browser tab shows: a bot's id on a bot's screen, else the thread's own id (as the hub's `BT.World.page` names it),
/// without the `<hub>|` a phone-style id may carry.
pub fn browser_owner(data: &serde_json::Value, selected: &str) -> String {
    if data["bot"]["kind"] == "bot" { if let Some(id) = data["bot"]["id"].as_str().filter(|s| !s.is_empty()) { return id.rsplit('|').next().unwrap_or(id).to_string(); } }
    selected.rsplit('|').next().unwrap_or(selected).to_string()
}

/// The start page a new or empty Browser tab opens: the hub's `browserStart` (Settings › Browser › Start page; about:blank for a blank one),
/// the default for a hub from before it said.
pub fn start_page(data: &serde_json::Value) -> String {
    data["browserStart"].as_str().filter(|s| !s.is_empty()).unwrap_or("https://www.google.com").to_string() /* i18n-ok: an address */
}

#[cfg(test)]
mod tests {
    #[core::prelude::v1::test]
    fn positional_edit_keeps_the_suffix_and_places_the_caret() {
        let p = serde_json::json!({"start":5,"end":10});
        let row = serde_json::json!({"insert":"\"A B\" "});
        assert_eq!(positional_edit("/cmd part tail",&p,&row),Some(("/cmd \"A B\" tail".into(),11)));
        assert!(positional_edit("/cmd a",&p,&row).is_none());
        assert!(!popup_matches_pair("/cmd @a",7,"/cmd @ab",8));
    }
    #[test] fn a_commands_popup_is_held_only_while_its_next_answer_is_on_the_way() {
        let f = crate::screens::PopupFast { thread: "t1".into(), draft: "/spawn o".into(), caret: 8, seq: 5, position: Value::Null, rows: vec![] };
        let held = |th: &str, text: &str, asked| held_popup(Some(&f), th, text, text.len(), asked).is_some();
        assert!(held("t1", "/spawn op", 6), "the next key's answer is not here yet");
        assert!(held("t1", "/spawn \"Open 3D Scanner\" ", 6), "nor the next parameter's after a pick");
        assert!(!held("t1", "/spawn o", 6), "the answer for this very text is no held one");
        assert!(!held("t1", "/spawn op", 5), "nothing was asked: nothing replaces it");
        assert!(!held("t2", "/spawn op", 6) && !held("t1", "spawn", 6) && !held("t1", "", 6));
    }
    #[test] fn a_project_pages_box_belongs_to_no_thread() {
        assert_eq!(super::box_thread("h|t1", false), "h|t1");
        assert_eq!(super::box_thread("h|t1", true), "", "over a project's page: no draft of, no picture for, the thread under it");
    }

    use super::*;
    use core::prelude::v1::test;
    #[test] fn late_rows_only_open_for_the_matching_text_and_byte_caret() {
        let draft = "🧭 $first and $";
        let thread = serde_json::json!({"draft": draft});
        assert!(popup_matches_editor(&thread, draft, draft.len()));
        assert!(!popup_matches_editor(&thread, draft, draft.find('$').unwrap() + 1));
        assert!(!popup_matches_editor(&thread, "🧭 $first and %", draft.len()));
        for suffix in ["k", "kag", "kaggle-review"] {
            let refined = format!("{draft}{suffix}");
            assert!(popup_matches_editor(&thread, &refined, refined.len()));
        }
        assert!(popup_matches_pair("~mac", 4, "~mac.lo", 7));
        assert!(enter_completes("~local", "~local"));
        for invalid in ["user@example.com", "100%off", "$a.b", "~/src", "~user/src", "link~id", "~~strike~~"] {
            assert!(composer_token::anchor(invalid, invalid.len()).is_none());
        }
    }
    #[test] fn fast_popup_rows_take_precedence_and_reject_stale_thread_or_token() {
        let stale_thread = serde_json::json!({
            "draft": "@",
            "skills": [{"word": "@old", "label": "@old", "desc": "stale"}]
        });
        let fast = crate::screens::PopupFast {
            thread: "t1".into(),
            draft: "@b".into(),
            caret: 2,
            seq: 5, position: Value::Null,
            rows: vec![serde_json::json!({"word": "@bub", "label": "@bub", "desc": "uberbot"})],
        };
        let got = effective_popup_skills(&stale_thread, Some(&fast), "t1", "@b", 2).unwrap();
        assert_eq!(got.len(), 1);
        assert_eq!(got[0]["word"], "@bub");
        // Prefix refinement on the same anchor keeps fast rows while next RPC is in flight
        let refined = effective_popup_skills(&stale_thread, Some(&fast), "t1", "@bu", 3).unwrap();
        assert_eq!(refined[0]["word"], "@bub");
        // Empty fast rows hides stale thread["skills"]
        let empty_fast = crate::screens::PopupFast { rows: vec![], ..fast.clone() };
        assert!(effective_popup_skills(&stale_thread, Some(&empty_fast), "t1", "@b", 2).unwrap().is_empty());
        // Wrong thread or different sigil falls back cleanly
        assert_eq!(effective_popup_skills(&stale_thread, Some(&fast), "t2", "@", 1).unwrap()[0]["word"], "@old");
        assert!(effective_popup_skills(&stale_thread, Some(&fast), "t1", "%", 1).is_none());
    }
}

/// Splice `old` -> `count` rows while preserving the reader's exact visual anchor (item + pixel offset),
/// including across overlapped history prepends, cut-fold merges, and streaming updates while scrolled up.
pub(crate) fn splice_anchored(list: &ListState, old: std::ops::Range<usize>, count: usize, anchor: &history::ScrollAnchor, new_rows: &[Value]) {
    list.splice(old.clone(), count);
    if let Some((ix, off)) = history::resolve_anchor(anchor, &old, count, new_rows) {
        list.scroll_to(ListOffset { item_ix: ix, offset_in_item: px(off) });
    }
}

/// Rows `old` replaced by `count` new ones. The list resets the offset inside the top row to 0 when that row is among those replaced, which threw a reader
/// scrolled inside a streaming message back to its top on every delta (they could never scroll down). A row replaced in place keeps its offset.
pub(crate) fn splice_keeping(list: &ListState, old: std::ops::Range<usize>, count: usize) {
    let top = list.logical_scroll_top();
    let was = list.item_count();
    list.splice(old.clone(), count);
    if top.item_ix < was && old.contains(&top.item_ix) && top.item_ix < old.start + count { list.scroll_to(top); }
}

#[cfg(test)]
mod splice_tests {
    use super::*;
    use serde_json::json;
    fn list(n: usize) -> ListState { ListState::new(n, ListAlignment::Bottom, px(100.)) }
    fn rows(ids: &[&str]) -> Vec<Value> { ids.iter().map(|i| json!({"id": i, "text": i})).collect() }
    #[core::prelude::v1::test] fn splice_anchored_preserves_zero_jump_on_prepend_cut_fold_and_streaming() {
        // 1. Prepending 32 older rows while scrolled at row 2 (+45px) keeps exact item & pixel offset
        let old = rows(&["m32", "m33", "m34", "m35", "m36"]);
        let l = list(old.len());
        l.scroll_to(ListOffset { item_ix: 2, offset_in_item: px(45.) });
        let anchor = history::capture_anchor(&old, 2, 45.0);
        let mut newer: Vec<Value> = (0..32).map(|i| json!({"id": format!("m{i}"), "text": "x"})).collect();
        newer.extend(old.clone());
        splice_anchored(&l, 0..0, 32, &anchor, &newer);
        let top = l.logical_scroll_top();
        assert_eq!((top.item_ix, f32::from(top.offset_in_item)), (34, 45.0));
        assert_eq!(newer[top.item_ix]["id"], "m34");

        // 2. Streaming update at the tail while scrolled up NEVER yanks the viewport to bottom
        let tail_anchor = history::capture_anchor(&newer, top.item_ix, f32::from(top.offset_in_item));
        let mut streamed = newer.clone();
        streamed.push(json!({"id": "m37", "text": "streaming chunk"}));
        splice_anchored(&l, newer.len()..newer.len(), 1, &tail_anchor, &streamed);
        let top_after = l.logical_scroll_top();
        assert_eq!((top_after.item_ix, f32::from(top_after.offset_in_item)), (34, 45.0));
        assert_eq!(streamed[top_after.item_ix]["id"], "m34");

        // 3. Cut fold at top replaced by merged fold on prepend anchors via surviving row below, not index 0
        let fold_old = rows(&["fold:7", "m10", "m11"]);
        let lf = list(fold_old.len());
        lf.scroll_to(ListOffset { item_ix: 0, offset_in_item: px(12.) });
        let f_anchor = history::capture_anchor(&fold_old, 0, 12.0);
        let fold_new = rows(&["m1", "m2", "m3", "fold:1", "m10", "m11"]);
        splice_anchored(&lf, 0..1, 4, &f_anchor, &fold_new);
        assert_eq!(lf.logical_scroll_top().item_ix, 3, "stays on merged fold:1 instead of jumping to index 0");
    }
}

/// A picture's rows with the window's echoes of messages just sent put back at the end, each until the hub's own row for it is there: a user row
/// the window did not hold before (the hub took the message; its text may differ: attachments, a command's own words). One new user row answers
/// one echo, oldest first; the others stay in the order they were sent.
pub(crate) fn keep_echoes(mut fresh: Vec<Value>, echoes: &[Value], held_ids: &std::collections::HashSet<String>) -> Vec<Value> {
    if echoes.is_empty() { return fresh }
    let fresh_ids: std::collections::HashSet<&str> = fresh.iter().filter_map(|r| r["id"].as_str()).collect();
    let mut remaining = Vec::with_capacity(echoes.len());
    let mut matched_by_id = 0usize;
    for e in echoes {
        if let Some(m) = e["localMsg"].as_str().filter(|m| !m.is_empty()) {
            if fresh_ids.contains(m) {
                matched_by_id += 1;
                continue;
            }
        }
        remaining.push(e);
    }
    let new_users = fresh.iter().filter(|r| r["kind"] == "user" && r["id"].as_str().map_or(false, |id| !held_ids.contains(id))).count();
    let extra_new = new_users.saturating_sub(matched_by_id);
    fresh.extend(remaining.into_iter().skip(extra_new).cloned());
    fresh
}

#[cfg(test)]
mod echo_tests {
    use super::keep_echoes;
    use serde_json::{json, Value};
    fn ids(rows: &[Value]) -> Vec<&str> { rows.iter().map(|r| r["id"].as_str().unwrap()).collect() }
    #[test]
    fn a_sent_message_stays_drawn_until_the_hubs_row_for_it_comes() {
        let held_ids = ["a", "b", "local-echo-1"].iter().map(|s| s.to_string()).collect();
        let echo = json!({"id":"local-echo-1","kind":"user","text":"hi"});
        let old = vec![json!({"id":"a","kind":"user","text":"hi"}), json!({"id":"b","kind":"assistant","text":"x"})];
        // a picture made before the hub took it (the same rows, or a reply's progress): the echo stays, even with an older "hi" above
        assert_eq!(ids(&keep_echoes(old.clone(), &[echo.clone()], &held_ids)), ["a", "b", "local-echo-1"]);
        // the hub's row came: the echo goes
        let mut took = old.clone(); took.push(json!({"id":"c","kind":"user","text":"hi"}));
        assert_eq!(ids(&keep_echoes(took, &[echo.clone()], &held_ids)), ["a", "b", "c"]);
        // two sent, one taken: the second stays
        let e2 = json!({"id":"local-echo-2","kind":"user","text":"more"});
        let mut one = old; one.push(json!({"id":"c","kind":"user","text":"hi"}));
        assert_eq!(ids(&keep_echoes(one, &[echo, e2], &held_ids)), ["a", "b", "c", "local-echo-2"]);
    }
    #[test]
    fn keep_echoes_deduplicates_exact_local_msg_id() {
        let held_ids = ["a", "local-echo-1"].iter().map(|s| s.to_string()).collect();
        let echo = json!({"id":"local-echo-1","kind":"user","text":"hi","localMsg":"u100-1","localState":"sending"});
        let arrived = vec![json!({"id":"a","kind":"user","text":"old"}), json!({"id":"u100-1","kind":"user","text":"hi","stamp":"14:33"})];
        assert_eq!(ids(&keep_echoes(arrived, &[echo], &held_ids)), ["a", "u100-1"]);
    }
}

/// The source a single Board or Schematic page draws from `plot.frame` (its `key`), when a kept frame may stand in for it: not under Diff,
/// on Gerbers, or in a layout of tiles. Pure, tested.
pub(crate) fn kept_plot_key(viewer: &Value, diff_on: bool) -> Option<&str> {
    if diff_on || viewer["gerbers"] == true || super::viewer::is_tiled(viewer) { return None }
    if !matches!(viewer["open"].as_str(), Some("board" | "schematic")) { return None }
    viewer["key"].as_str().filter(|k| !k.is_empty())
}


// Keep each tile's camera when its source is unchanged. A missing source will bind
// on its first frame, using this same reconciliation as a viewer switch.
fn solid_pages_to_bind<P: Clone>(
    viewer: &Value, native: bool, tiles: &std::collections::HashMap<String, super::TileSlot>,
    sources: &std::collections::HashMap<String, P>, pages: &mut std::collections::HashMap<usize, (String, P)>, retired: &mut Vec<P>,
) -> Vec<(usize, (String, P))> {
    let mut wanted: std::collections::HashMap<_, _> = tiles.iter().filter_map(|(id, tile)| {
        if !native && viewer["tiles"][id]["kind"] == "mech" { return None; }
        let key = tile.keys.iter().find(|k| crate::viewers::solid::is_solid_key(k))?;
        Some((tile.slot, key.clone()))
    }).collect();
    pages.retain(|slot, (key, page)| {
        if wanted.get(slot) == Some(key) { wanted.remove(slot); return true; }
        retired.push(page.clone());
        false
    });
    wanted.into_iter().filter_map(|(slot, key)| {
        let source = sources.get(&key)?.clone();
        Some((slot, (key, source)))
    }).collect()
}

#[cfg(test)]
mod mech_switch_tests {
    use super::solid_pages_to_bind;
    use super::super::TileSlot;
    use std::collections::HashMap;

    #[test]
    fn mech_switch_binds_before_or_after_the_first_frame_and_preserves_other_cameras() {
        let viewer = serde_json::json!({"tiles":{"a":{"kind":"mech"},"b":{"kind":"mech"},"pcb":{"kind":"3d"}}});
        let tile = |slot, key: &str| TileSlot {
            slot, source: serde_json::Value::Null, keys: vec![key.to_owned()], pending: vec![],
        };
        let tiles = HashMap::from([
            ("a".into(), tile(3, "2|p|a.step")), ("b".into(), tile(4, "2|p|b.step")),
            ("pcb".into(), tile(5, "2|p|pcb")),
        ]);
        // Frame handling and the click run serially on the window thread. Cover both orders.
        for held in [false, true] {
            let mut sources = HashMap::from([("2|p|b.step".into(), 20), ("2|p|pcb".into(), 30)]);
            let mut pages = HashMap::from([(5, ("2|p|pcb".into(), 99))]);
            let mut retired = Vec::new();
            if held { sources.insert("2|p|a.step".into(), 10); }
            assert!(solid_pages_to_bind(&viewer, false, &tiles, &sources, &mut pages, &mut retired).is_empty());
            let bind = solid_pages_to_bind(&viewer, true, &tiles, &sources, &mut pages, &mut retired);
            pages.extend(bind);
            assert_eq!(pages.contains_key(&3), held);
            assert_eq!(pages[&4].1, 20);
            pages.get_mut(&4).unwrap().1 = 21; // moved camera
            sources.insert("2|p|a.step".into(), 10);
            let bind = solid_pages_to_bind(&viewer, true, &tiles, &sources, &mut pages, &mut retired);
            assert_eq!(bind.len(), usize::from(!held));
            pages.extend(bind);
            assert_eq!((pages[&3].1, pages[&4].1), (10, 21));
            assert!(solid_pages_to_bind(&viewer, false, &tiles, &sources, &mut pages, &mut retired).is_empty());
            assert_eq!(retired.len(), 2);
            let again = solid_pages_to_bind(&viewer, true, &tiles, &sources, &mut pages, &mut retired);
            assert_eq!(again.len(), 2);
            pages.extend(again);
            assert_eq!((pages[&3].1, pages[&4].1, pages[&5].1), (10, 20, 99));
        }
    }
}
