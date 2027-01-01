//! Dictation in the window (docs/voice.md). The hub decides everything: what the strip says, where the words go, what a chip does. This keeps a thread's mark (where dictated
//! words end, in characters), applies the hub's edits at it, and draws the hub's `view`. Square corners, theme tokens only.
use crate::{hub::Command, screens::{composer::{Composer, ComposerEvent}, settings::Secret}, theme, Backplane as Win};
use gpui::{prelude::*, *};
use serde_json::{json, Value};
use std::collections::HashMap;

#[derive(Default)]
/// `cuts`: this session's sends while dictating, per thread; `seqs`: the number of the last edit written; `held`: edits that came after a send, kept until
/// the box is empty (the hub's answer to the send), then written at the new mark 0 (voice/dictation.rs `Reader::cut`).
pub struct Voice { pub views: HashMap<String, Value>, marks: HashMap<String, usize>, pub level: u32, pub fix: Option<Entity<Composer>>, upload: Option<super::voice_mic::Upload>,
    cuts: HashMap<String, u64>, seqs: HashMap<String, u64>, held: HashMap<String, (std::time::Instant, Vec<Value>)>,
    /// a voice command's message in its undo window; when the send button flashed for it; the line said after it ("Sent by voice") and until when
    pub pending: Option<Pending>, next: u64, pub flash: Option<std::time::Instant>, pub said: Option<(String, std::time::Instant)>,
    /// an end-of-turn countdown running (the hub's `countdown`): its thread and when it ends
    pub countdown: Option<(String, std::time::Instant)>,
    /// the mic chip pressed: when, and whether that press started dictation; threads whose dictation ends in a send (hold-to-talk released)
    press: Option<(std::time::Instant, bool)>, send_on_end: std::collections::HashSet<String>,
    /// always on (the hub's always.rs): this window runs it; the thread and focus last told; what the hub says of it (listening, why paused)
    pub always: bool, always_target: String, always_focus: Option<bool>, pub always_paused: String, pub always_live: bool,
    /// always on is turned on in Settings (the hub's `always` frame): the pill shows even while it is muted, to listen again
    pub always_wanted: bool,
    /// always-on with this window's own recorder: what pauses it, whether the recorder is to start when nothing does, what this machine cannot show, and which watcher looks (0: none)
    pub pause: super::voice_pause::Rules, always_due: bool, pub always_blind: &'static str, always_watch: u64, /** what is known of this machine */ always_seen: super::voice_pause::Seen,
    /// what the hub knows of each thread's dictated draft (its `meta` frame), and whether the person typed in it since; the message just sent by voice
    /// (its thread, id, words and when), whose bubble offers Undo for a moment
    meta: HashMap<String, Value>, typed: std::collections::HashSet<String>, pub recent: Option<(String, String, String, std::time::Instant)>,
    /// the mic pressed in a thread while another thread's dictation was still ending (the hub has one session at a time): that thread and when,
    /// started once the other one's strip goes off (`due`)
    after: Option<(String, std::time::Instant)>,
    /// threads whose last dictation from this machine's microphone did not all reach the hub: the strip says so until it is closed or dictation starts again
    lost: std::collections::HashSet<String> }
/// How long a message sent by voice offers Undo on its bubble.
pub const UNDO_ON_BUBBLE: std::time::Duration = std::time::Duration::from_secs(4);
/// Held this long, the mic chip is hold-to-talk: letting go stops and sends.
pub const PRESS_HOLD: std::time::Duration = std::time::Duration::from_millis(400);
/// What a press of the mic chip does on release: `held` how long, `started` whether its press started dictation.
#[derive(Debug, PartialEq, Eq)]
pub enum Release { /** a click that started dictation: it goes on */ Keep, /** a click while dictating: stop */ Stop, /** held: stop and send */ StopSend }
pub fn release(held: std::time::Duration, started: bool) -> Release { if held >= PRESS_HOLD && started { Release::StopSend } else if started { Release::Keep } else { Release::Stop } }
/// A draft a voice command took (cmds.rs): `send` goes when the window ends, `cancel` is gone then; Undo puts the text back in front of the draft.
#[derive(Clone, Debug)]
pub struct Pending { pub id: u64, pub thread: String, pub text: String, pub cmd: String }
/// The undo window, and how long the send button flashes and the line after it stays.
pub const UNDO: std::time::Duration = std::time::Duration::from_secs(3);
pub const FLASH: std::time::Duration = std::time::Duration::from_millis(600);
const SAID: std::time::Duration = std::time::Duration::from_secs(2);
/// Undo: the taken text back in front of what was dictated since, and where the mark moves (as typing before it would move it).
pub fn undo_text(taken: &str, now: &str, mark: usize) -> (String, usize) {
    if now.trim().is_empty() { return (taken.to_string(), taken.chars().count()) }
    let sep = if taken.ends_with('\n') { "" } else { " " }; let t = format!("{taken}{sep}{now}");
    let n = t.chars().count() - now.chars().count(); (t, mark + n)
}
/// An edit held after a send waits at most this long for the box to empty; past it the send did not go and the edits are written at the end.
const HOLD: std::time::Duration = std::time::Duration::from_secs(3);
/// A dictation waiting for another thread's to end starts only this soon after its press; later, the press is forgotten.
pub const AFTER: std::time::Duration = std::time::Duration::from_secs(8);
fn on_in(views: &HashMap<String, Value>, t: &str) -> bool { views.get(t).map_or(false, |v| v["on"] == true) }
/// Another thread opened: the one left stops dictating when it was (a click or hold-to-talk session; always on follows the open thread instead).
pub fn stops_on_leave(views: &HashMap<String, Value>, from: &str, to: &str, always: bool) -> bool { !always && !from.is_empty() && from != to && on_in(views, from) }
/// The mic pressed in `thread`: another thread still dictating (the hub refuses a second session), which is stopped first. None in always on.
pub fn other_on(views: &HashMap<String, Value>, thread: &str, always: bool) -> Option<String> {
    if always { return None } views.iter().find(|(t, v)| t.as_str() != thread && v["on"] == true).map(|(t, _)| t.clone())
}
/// A press waiting for another dictation to end starts now: no thread is dictating any more, it is for the open thread and it is recent.
pub fn due(after: Option<&(String, std::time::Instant)>, views: &HashMap<String, Value>, selected: &str) -> bool {
    after.map_or(false, |(t, at)| t == selected && at.elapsed() < AFTER) && !views.values().any(|v| v["on"] == true)
}
/// Whether hold-to-talk release may auto-send based on the hub's `view.auto_send` flag (defaults to true for older hubs).
pub fn should_send_on_end(view: &Value) -> bool { view["auto_send"].as_bool().unwrap_or(true) }
/// Whether an edit frame was made before this client's last send while dictating (the hub's `cut` count is behind ours): it belongs to nothing now.
pub fn stale(f: &Value, mine: u64) -> bool { f["cut"].as_u64().map_or(false, |c| c < mine) }

fn chars(s: &str) -> Vec<char> { s.chars().collect() }
fn byte_at(s: &str, c: usize) -> usize { s.char_indices().nth(c).map_or(s.len(), |(i, _)| i) }
/// The hub's edit applied at the mark: the byte range it replaces, the new mark and the new caret (characters). A mark past the end is the end.
/// `back`: characters before the mark replaced too (a voice command taking words back); the mark and caret are then counted from where that begins.
pub fn edit_range(text: &str, mark: usize, del: usize, adv: usize, to: usize, back: usize) -> (std::ops::Range<usize>, usize, usize) {
    let n = text.chars().count(); let m = mark.min(n); let end = (m + del).min(n); let s = m.saturating_sub(back);
    (byte_at(text, s)..byte_at(text, end), s + adv, s + to)
}
/// The person typed: the mark moves with what changed before it.
pub fn shift(old: &str, new: &str, mark: usize) -> usize {
    let (a, b) = (chars(old), chars(new));
    let p = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    if p >= mark { return mark }
    (mark + b.len()).saturating_sub(a.len()).max(p)
}
fn s<'a>(v: &'a Value, k: &str) -> &'a str { v[k].as_str().unwrap_or("") }
fn rpc(w: &Win, p: Value) { let _ = w.tx.try_send(Command::Rpc("bots.voice".into(), Secret(p), "voice")); }
impl Win {
    fn voice_text(&self, thread: &str) -> String { self.drafts.get(thread).cloned().unwrap_or_default() }
    /// Sets a thread's draft from the hub's words: the open thread's box (its undo keeps it), or the kept draft of one not on screen.
    fn voice_put(&mut self, thread: &str, range: std::ops::Range<usize>, ins: &str, caret: usize, cx: &mut Context<Self>) {
        let mut text = self.voice_text(thread); if thread == self.selected { text = self.input.read(cx).content.to_string(); }
        text.replace_range(range.clone(), ins);
        if text.is_empty() { self.drafts.remove(thread); } else { self.drafts.insert(thread.to_string(), text.clone()); } // before the box changes: draft_changed sees no typing here
        self.screens.drafts.set(thread, &text);
        if thread == self.selected { let at = byte_at(&text, caret); self.input.update(cx, |i, cx| i.dictate(range, ins, at, cx)); self.send_draft(text, cx); }
    }
    /// A `{"t":"voice"}` frame from the hub.
    pub fn voice_frame(&mut self, f: Value, cx: &mut Context<Self>) {
        let thread = s(&f, "thread").to_string();
        match s(&f, "ev") {
            "view" => {
                if f["view"]["always"]["on"] == true { self.screens.voice.always_live = f["view"]["on"] == true; self.screens.voice.always_paused = s(&f["view"]["always"], "paused").to_string(); }
                let on = f["view"]["on"] == true; if !on { let v = &mut self.screens.voice; v.marks.remove(&thread); v.cuts.remove(&thread); v.seqs.remove(&thread); v.held.remove(&thread); v.level = 0; self.voice_mic_stop(); }
                // hold-to-talk let go: the session has ended with its last words written; the draft goes unless auto-send is disabled
                if !on && self.screens.voice.send_on_end.remove(&thread) && should_send_on_end(&f["view"]) { self.voice_command(&thread, &json!({"cmd": "send", "cut": 0}), cx); }
                if f["view"]["ask"]["fixing"] == true { self.voice_fix_open(s(&f["view"]["ask"]["field"], "value").to_string(), cx); } else { self.screens.voice.fix = None; }
                self.screens.voice.views.insert(thread.clone(), f["view"].clone()); self.voice_finishing(&thread);
                if self.screens.voice.lost.contains(&thread) { self.voice_lost_note(&thread) }
                // the thread left has stopped: the mic pressed in the open one meanwhile starts now
                if !on && due(self.screens.voice.after.as_ref(), &self.screens.voice.views, &self.selected) { self.screens.voice.after = None; self.voice_press(cx); }
            }
            "level" => self.screens.voice.level = f["v"].as_u64().unwrap_or(0) as u32,
            "edit" => {
                if stale(&f, self.screens.voice.cuts.get(&thread).copied().unwrap_or(0)) { return cx.notify() }
                if let Some((at, q)) = self.screens.voice.held.get_mut(&thread) { if at.elapsed() < HOLD { q.push(f); return cx.notify() } }
                self.voice_release(&thread, true, cx); self.voice_edit(&thread, &f, cx);
            }
            "draft" => {
                let (old, new) = (if thread == self.selected { self.input.read(cx).content.to_string() } else { self.voice_text(&thread) }, s(&f, "text").to_string());
                if let Some(m) = self.screens.voice.marks.get_mut(&thread) { *m = shift(&old, &new, *m); }
                let caret = new.chars().count(); self.voice_put(&thread, 0..old.len(), &new, caret, cx);
            }
            "audio" => self.voice_mic_send(s(&f, "path")),
            "meta" => { self.screens.voice.meta.insert(thread.clone(), f["voice"].clone()); }
            // the hub: always-on is wanted (start it here, in the open thread), or not
            "always" => { self.screens.voice.always_wanted = f["want"] == true;
                if let Some(p) = f["pause"].as_object() { self.screens.voice.pause = super::voice_pause::Rules { lock: p["lock"] == true, call: p["call"] == true, away: p["away"] == true, ignore: p["ignore"].as_array().into_iter().flatten().filter_map(|x| x.as_str().map(String::from)).collect() } }
                 if f["want"] == true && f["running"] != true && !self.screens.voice.always { self.voice_always_start(cx) } else if f["want"] == false { let v = &mut self.screens.voice; v.always = false; v.always_live = false; v.always_paused.clear(); if self.voice_upload().as_ref().is_some_and(|u| u.always) { self.voice_mic_end(Value::Null) } } }
            // stopped, but not here (another window, a phone, Settings): this machine's microphone goes off now, and what it heard still goes
            "stop" => { let v = &mut self.screens.voice; if v.always { (v.always, v.always_live) = (false, false) } if self.voice_upload().as_ref().is_some_and(|u| u.always || u.thread == thread) { self.voice_mic_end(Value::Null); self.voice_finishing(&thread) } }
            "command" => { self.screens.voice.countdown = None; self.voice_command(&thread, &f, cx) }
            // end of turn: the hub will send when this runs out unless more is said (or Keep talking is pressed)
            "countdown" => {
                let ms = f["ms"].as_u64().unwrap_or(0);
                self.screens.voice.countdown = (ms > 0).then(|| (thread.clone(), std::time::Instant::now() + std::time::Duration::from_millis(ms)));
                if ms > 0 { cx.spawn(async move |w, cx| { for _ in 0..(ms / 100 + 2) { cx.background_executor().timer(std::time::Duration::from_millis(100)).await; prof_cause!("voice.meter"); if w.update(cx, |_, cx| cx.notify()).is_err() { break } } }).detach(); }
            }
            _ => {}
        }
        cx.notify();
    }
    fn voice_edit(&mut self, thread: &str, f: &Value, cx: &mut Context<Self>) {
        let text = if thread == self.selected { self.input.read(cx).content.to_string() } else { self.voice_text(thread) };
        let mark = self.screens.voice.marks.get(thread).copied().unwrap_or(text.chars().count());
        let n = |k: &str| f[k].as_u64().unwrap_or(0) as usize;
        let (range, m, caret) = edit_range(&text, mark, n("del"), n("adv"), n("to"), n("back"));
        self.screens.voice.marks.insert(thread.to_string(), m);
        if let Some(q) = f["seq"].as_u64() { self.screens.voice.seqs.insert(thread.to_string(), q); }
        self.voice_put(thread, range, s(f, "ins"), caret, cx);
    }
    /// The edits held since a send, written now: into the empty box (`sent`), or at the end of what is there when the send never went.
    fn voice_release(&mut self, thread: &str, late: bool, cx: &mut Context<Self>) {
        let Some((_, q)) = self.screens.voice.held.remove(thread) else { return };
        if late { let n = if thread == self.selected { self.input.read(cx).content.chars().count() } else { self.voice_text(thread).chars().count() }; self.screens.voice.marks.insert(thread.to_string(), n); }
        for f in q { self.voice_edit(thread, &f, cx) }
    }
    /// Send (or Steer) while dictating: what is in the box goes with the message, and so do the words the hub sent up to here; what is said after them
    /// starts the next draft. `hold`: the box empties only when the hub has the message, so edits meanwhile wait (`voice_sent` writes them).
    pub fn voice_cut(&mut self, hold: bool) {
        let t = self.selected.clone(); if !self.screens.voice.views.get(&t).map_or(false, |v| v["on"] == true) { return }
        let v = &mut self.screens.voice; let n = { let c = v.cuts.entry(t.clone()).or_insert(0); *c += 1; *c }; let seq = v.seqs.get(&t).copied().unwrap_or(0);
        v.marks.insert(t.clone(), 0); if hold { v.held.insert(t.clone(), (std::time::Instant::now(), vec![])); }
        rpc(self, json!({"op": "act", "thread": t, "action": "voice-clear", "value": "", "draft": "", "cut": n, "seq": seq}));
    }
    /// A voice command (the hub's `command` frame): "send" or "cancel". The whole draft is taken from the box now (dictation goes on into the empty
    /// box), the send button flashes, and the strip says so with Undo; when the window ends a send goes through the outbox (turn.start, mode steer: it
    /// steers a running turn as the button does, and waits for the hub when it is away), a cancel is dropped.
    pub(super) fn voice_command(&mut self, thread: &str, f: &Value, cx: &mut Context<Self>) {
        let cmd = s(f, "cmd").to_string(); if !matches!(cmd.as_str(), "send" | "cancel") { return }
        let v = &mut self.screens.voice; let c = v.cuts.entry(thread.to_string()).or_insert(0); *c = (*c).max(f["cut"].as_u64().unwrap_or(0));
        v.marks.insert(thread.to_string(), 0); v.held.remove(thread);
        if let Some(p) = self.screens.voice.pending.as_ref().map(|p| p.id) { self.voice_deliver(p, cx) } // the one before goes now
        let text = if thread == self.selected { self.input.read(cx).content.to_string() } else { self.voice_text(thread) };
        if cmd == "send" {
            let selected = thread == self.selected;
            let has_att = selected && self.data["thread"]["attaching"].as_array().map_or(false, |a| !a.is_empty());
            let replying = selected && self.data["thread"]["replying"].is_object();
            let uploading = selected && self.screens.attacher.batches.iter().any(|b| b.thread == crate::screens::attach::raw_id(thread) && b.active());
            let route = send_route(&text, self.status == "Connected", has_att, replying, uploading);
            if route == SendRoute::Skip { return }
            self.voice_put(thread, 0..text.len(), "", 0, cx); self.screens.voice.marks.insert(thread.to_string(), 0);
            match route {
                SendRoute::Skip => return,
                SendRoute::VoicePost => {
                    // it goes now, shown at once like a typed message; Undo is on its bubble for a moment (the composer is free for the next words)
                    let mut voice = f["voice"].clone(); if self.screens.voice.typed.remove(thread) { voice["edited"] = json!(true) } self.screens.voice.meta.remove(thread);
                    self.voice_post(thread, &text, voice, cx); self.screens.voice.flash = Some(std::time::Instant::now());
                    cx.spawn(async move |w, cx| { cx.background_executor().timer(UNDO_ON_BUBBLE).await; prof_cause!("voice.undo"); let _ = w.update(cx, |w, cx| { w.screens.voice.recent.take_if(|r| r.3.elapsed() >= UNDO_ON_BUBBLE); cx.notify() }); }).detach();
                }
                SendRoute::Composed => {
                    self.screens.voice.typed.remove(thread); self.screens.voice.meta.remove(thread);
                    self.screens.voice.flash = Some(std::time::Instant::now());
                    self.voice_send_composed(thread, text, cx);
                    cx.spawn(async move |w, cx| { cx.background_executor().timer(FLASH).await; prof_cause!("voice.flash"); let _ = w.update(cx, |_, cx| cx.notify()); }).detach();
                }
                SendRoute::WaitUpload => {
                    self.screens.voice.typed.remove(thread); self.screens.voice.meta.remove(thread);
                    self.screens.voice.flash = Some(std::time::Instant::now());
                    let thread_owned = thread.to_string();
                    let raw = crate::screens::attach::raw_id(thread).to_string();
                    let lost: Vec<_> = self.screens.attacher.batches.iter().filter(|b| b.thread == raw).map(|b| b.lost.clone()).collect();
                    cx.spawn(async move |w, cx| {
                        for _ in 0..300 {
                            cx.background_executor().timer(std::time::Duration::from_millis(100)).await;
                            let done = w.update(cx, |w, _| {
                                w.selected != thread_owned || !w.screens.attacher.batches.iter().any(|b| b.thread == raw && b.active())
                            }).unwrap_or(true);
                            if done { break }
                        }
                        let _ = w.update(cx, |w, cx| {
                            let lost = lost.iter().any(|l| l.load(std::sync::atomic::Ordering::Relaxed));
                            let going = w.screens.attacher.batches.iter().any(|b| b.thread == raw && b.active());
                            if !lost && (!going || w.selected != thread_owned) { return w.voice_send_composed(&thread_owned, text, cx) }
                            // not without its file: the words are back in the box, and the line says what became of it
                            w.voice_back(&thread_owned, &text, cx);
                            if !w.say_lost() && !lost { w.error = crate::i18n::trs("The file is still on its way. Send again when it is there."); }
                            cx.notify();
                        });
                    }).detach();
                }
            }
            return
        }
        if text.trim().is_empty() { return }
        self.voice_put(thread, 0..text.len(), "", 0, cx); self.screens.voice.marks.insert(thread.to_string(), 0);
        let v = &mut self.screens.voice; v.next += 1; let id = v.next;
        v.pending = Some(Pending { id, thread: thread.to_string(), text, cmd: cmd.clone() });
        cx.spawn(async move |w, cx| { cx.background_executor().timer(FLASH).await; prof_cause!("voice.flash"); let _ = w.update(cx, |_, cx| cx.notify()); cx.background_executor().timer(UNDO - FLASH).await; let _ = w.update(cx, |w, cx| w.voice_deliver(id, cx)); }).detach();
    }
    /// Send a dictated message with what waits above the box: the files and the message it answers.
    fn voice_send_composed(&mut self, thread: &str, text: String, cx: &mut Context<Self>) {
        // the person went to another thread while its file was on the way: the words wait there, in its box
        if thread != self.selected { return self.voice_back(thread, &text, cx) }
        let has_att = self.data["thread"]["attaching"].as_array().map_or(false, |a| !a.is_empty());
        if text.trim().is_empty() && !has_att { return }
        if !self.post_message(&text, cx) { return self.voice_back(thread, &text, cx) }
        self.send_unsent(); self.sync_unsent_bubbles(); self.timeline_to_end();
        self.error.clear();
        self.note.clear();
        cx.notify();
    }
    /// Words that do not go yet, back in front of what the thread's box holds by now.
    fn voice_back(&mut self, thread: &str, text: &str, cx: &mut Context<Self>) {
        if text.trim().is_empty() { return }
        let now = if thread == self.selected { self.input.read(cx).content.to_string() } else { self.voice_text(thread) };
        let ins = if now.trim().is_empty() { text.to_string() } else { format!("{text}\n") };
        self.voice_put(thread, 0..0, &ins, ins.len(), cx);
    }
    /// A dictated message goes now: through the outbox (turn.start, mode steer: it steers a running turn), with what the hub tells the agent of it,
    /// shown at once in the open thread.
    pub fn voice_post(&mut self, thread: &str, text: &str, voice: Value, cx: &mut Context<Self>) {
        let th = thread.rsplit('|').next().unwrap_or("").to_string();
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64);
        let msg = self.screens.unsent.push_voice(&th, text, now, voice); self.suggest_sent(&th); self.send_unsent();
        if thread == self.selected { self.sync_unsent_bubbles(); self.timeline_to_end(); }
        self.screens.voice.recent = Some((thread.to_string(), msg, text.to_string(), std::time::Instant::now())); cx.notify();
    }
    /// The Send button on a dictated draft: it goes marked as spoken (edited when typed in), as a voice send does. None when the draft is not dictated.
    pub fn voice_send_dictated(&mut self, text: &str, cx: &mut Context<Self>) -> bool {
        let t = self.selected.clone(); let Some(mut m) = self.screens.voice.meta.get(&t).cloned().filter(|m| m["conf"].is_number()) else { return false };
        if self.screens.voice.typed.remove(&t) { m["edited"] = json!(true) } m["via"] = json!("button"); self.screens.voice.meta.remove(&t);
        self.voice_cut(false); self.voice_post(&t, text, m, cx); true
    }
    /// Undo on the bubble of a message just sent by voice: the hub takes it back (out of the queue, or its turn stopped) and its words return to the draft.
    pub fn voice_unsend(&mut self, cx: &mut Context<Self>) {
        let Some((thread, msg, text, _)) = self.screens.voice.recent.take() else { return };
        rpc(self, json!({"op": "act", "thread": thread, "action": "voice-undo", "value": msg, "draft": ""}));
        rpc(self, json!({"op": "act", "thread": thread, "action": "voice-undid", "value": "send", "draft": ""}));
        let now = if thread == self.selected { self.input.read(cx).content.to_string() } else { self.voice_text(&thread) };
        let mark = self.screens.voice.marks.get(&thread).copied().unwrap_or(0);
        let (t, m) = undo_text(&text, &now, mark); let caret = t.chars().count();
        self.voice_put(&thread, 0..now.len(), &t, caret, cx); if self.screens.voice.marks.contains_key(&thread) { self.screens.voice.marks.insert(thread, m); }
        cx.notify();
    }
    /// The undo window of the cancel `id` ended (or another command came): the draft is gone. A send has no window here (`voice_command`).
    pub fn voice_deliver(&mut self, id: u64, cx: &mut Context<Self>) {
        if self.screens.voice.pending.take_if(|p| p.id == id).is_none() { return }
        /* i18n-ok: drawn through trs in pending_view */ self.screens.voice.said = Some(("Draft cleared by voice".to_string(), std::time::Instant::now()));
        cx.spawn(async move |w, cx| { cx.background_executor().timer(SAID).await; prof_cause!("voice.said"); let _ = w.update(cx, |_, cx| cx.notify()); }).detach();
        cx.notify();
    }
    /// Always on: listening starts in the open thread (the hub picks Bub's chat when none is), after what is typed there.
    pub fn voice_always_start(&mut self, cx: &mut Context<Self>) {
        // this window records: first a look whether the microphone may be on (a reconnect behind a locked screen)
        if self.voice_mic_here() { let t = self.selected.clone(); let v = &mut self.screens.voice; v.always = true; v.always_due = true; v.always_target = t; v.always_paused.clear(); return self.voice_pause_watch(cx) }
        self.voice_always_go(cx)
    }
    fn voice_always_go(&mut self, cx: &mut Context<Self>) {
        let thread = self.selected.clone(); let text = self.input.read(cx).content.to_string(); let caret = text.chars().count();
        self.screens.voice.marks.insert(thread.clone(), caret);
        let src = if self.voice_mic_begin(&thread, true, cx) { "client" } else { "hub" };
        let v = &mut self.screens.voice; v.always = true; v.always_due = false; v.always_target = thread.clone(); if src == "hub" { v.always_focus = None } let blind = v.always_blind;
        rpc(self, json!({"op": "start", "thread": thread, "draft": text, "caret": caret, "src": src, "always": true, "blind": blind})); cx.notify();
    }
    /// Looks at this machine every 2 s for as long as always-on is on (voice_pause.rs): the hub's own pauses are about its machine, not this one.
    fn voice_pause_watch(&mut self, cx: &mut Context<Self>) {
        let v = &mut self.screens.voice; v.always_watch += 1; v.always_seen = Default::default(); let n = v.always_watch;
        cx.spawn(async move |w, cx| { let mut m = super::voice_pause::Machine::default(); loop {
            let seen; (m, seen) = cx.background_executor().spawn(async move { let s = super::voice_pause::look(&mut m); (m, s) }).await;
            if !w.update(cx, |w, cx| w.voice_pause_seen(n, seen, cx)).unwrap_or(false) { return }
            cx.background_executor().timer(super::voice_pause::EVERY).await;
        } }).detach(); cx.notify();
    }
    /// One look now, by the watcher there is or was: with always-on off, none comes by itself any more.
    #[cfg(test)] pub fn voice_look(&mut self, cx: &mut Context<Self>) { let n = self.screens.voice.always_watch; self.voice_pause_seen(n, super::voice_pause::look(&mut Default::default()), cx); }
    /// False: this watcher is done.
    fn voice_pause_seen(&mut self, n: u64, seen: super::voice_pause::Seen, cx: &mut Context<Self>) -> bool {
        let connected = self.status == "Connected"; let v = &mut self.screens.voice; if !v.always || v.always_watch != n { return false }
        let seen = seen.after(std::mem::take(&mut v.always_seen)); v.always_seen = seen.clone();
        v.always_blind = seen.blind(); let why = super::voice_pause::reason(&v.pause, &seen, v.always_focus != Some(false)); // i18n-ok: protocol status above
        if why != v.always_paused { v.always_paused = why.clone(); cx.notify(); }
        let on = v.upload.as_ref().is_some_and(|u| u.always && !u.ended);
        // as the person's own stop: the recorder ends now, what was said before still goes. On again only from here
        if !why.is_empty() { if on { v.always_due = true; self.voice_mic_end(json!({"op": "stop"})); } }
        else if v.always_due && v.upload.is_none() && connected { self.voice_always_go(cx) }
        #[cfg(test)] super::voice_pause::LOOKS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        true
    }
    /// Always on: mute (the hub stops listening until it is turned on again), or listen.
    pub fn voice_always_toggle(&mut self, cx: &mut Context<Self>) {
        if self.screens.voice.always { self.screens.voice.always = false; self.screens.voice.always_live = false; self.voice_mic_end(json!({"op": "stop"})); cx.notify(); } else { self.voice_always_start(cx) }
    }
    /// Always on, every frame drawn: the hub hears when another thread opens (the next message goes there) and when the window's focus changes.
    pub fn voice_watch(&mut self, active: bool) {
        if !self.screens.voice.always { return }
        if self.selected != self.screens.voice.always_target { let t = self.selected.clone(); self.screens.voice.always_target = t.clone(); rpc(self, json!({"op": "act", "thread": "", "action": "voice-target", "value": t, "draft": ""})); }
        if self.screens.voice.always_focus != Some(active) { self.screens.voice.always_focus = Some(active); rpc(self, json!({"op": "act", "thread": "", "action": "voice-focus", "value": if active { "1" } else { "0" }, "draft": ""})); }
    }
    /// The mic chip pressed: dictation starts now when it was off (hold-to-talk or a click; the release tells which).
    pub fn voice_down(&mut self, cx: &mut Context<Self>) {
        let t = self.selected.clone(); let on = self.screens.voice.views.get(&t).map_or(false, |v| v["on"] == true);
        if !on { self.voice_press(cx) }
        self.screens.voice.press = Some((std::time::Instant::now(), !on));
    }
    /// The mic chip let go: a click keeps what it started or stops dictation; held, it stops and the message goes once the last words are in.
    pub fn voice_up(&mut self, cx: &mut Context<Self>) {
        let Some((at, started)) = self.screens.voice.press.take() else { return };
        match release(at.elapsed(), started) {
            Release::Keep => {}
            Release::Stop => self.voice_press(cx),
            Release::StopSend => { let t = self.selected.clone(); self.screens.voice.send_on_end.insert(t); self.voice_press(cx) }
        }
    }
    /// Keep talking: no end-of-turn send for this pause.
    pub fn voice_hold(&mut self, cx: &mut Context<Self>) {
        let Some((t, _)) = self.screens.voice.countdown.take() else { return };
        rpc(self, json!({"op": "act", "thread": t, "action": "voice-hold", "value": "", "draft": ""})); cx.notify();
    }
    /// Undo: the message stays; its text goes back in front of whatever was dictated since. The hub hears of it (an end-of-turn send undone
    /// teaches its threshold to wait a little more; only on this machine).
    pub fn voice_undo(&mut self, cx: &mut Context<Self>) {
        let Some(p) = self.screens.voice.pending.take() else { return };
        rpc(self, json!({"op": "act", "thread": p.thread, "action": "voice-undid", "value": p.cmd, "draft": ""}));
        let now = if p.thread == self.selected { self.input.read(cx).content.to_string() } else { self.voice_text(&p.thread) };
        let mark = self.screens.voice.marks.get(&p.thread).copied().unwrap_or(0);
        let (text, m) = undo_text(&p.text, &now, mark); let caret = text.chars().count();
        self.voice_put(&p.thread, 0..now.len(), &text, caret, cx);
        if self.screens.voice.marks.contains_key(&p.thread) { self.screens.voice.marks.insert(p.thread.clone(), m); }
        self.screens.voice.flash = None; cx.notify();
    }
    /// The person typed in the open thread: `draft_changed` calls this with the old and new text.
    pub fn voice_typed(&mut self, old: &str, new: &str) { let t = self.selected.clone(); if let Some(m) = self.screens.voice.marks.get_mut(&t) { *m = shift(old, new, *m); } if self.screens.voice.meta.contains_key(&t) { self.screens.voice.typed.insert(t); } }
    /// Another thread opens (`select_id`, before `selected` changes): dictation in the one left stops. Its last words are still written into that
    /// thread's kept draft (`voice_put`), never into the box of the one opened; nothing is sent and nothing starts in the new thread.
    pub fn voice_leave(&mut self, from: &str, to: &str, cx: &mut Context<Self>) {
        let v = &mut self.screens.voice; if v.after.as_ref().is_some_and(|a| a.0 != to) { v.after = None }
        if !stops_on_leave(&v.views, from, to, v.always) { return }
        v.press = None; v.send_on_end.remove(from); v.countdown.take_if(|c| c.0 == from);
        self.voice_mic_end(json!({"op": "stop", "thread": from})); cx.notify();
    }
    /// The mic chip: start listening into the open thread, or stop.
    pub fn voice_press(&mut self, cx: &mut Context<Self>) {
        let thread = self.selected.clone(); if thread.is_empty() { return }
        if self.screens.voice.views.get(&thread).map_or(false, |v| v["on"] == true) { self.voice_mic_end(json!({"op": "stop", "thread": thread})); self.voice_finishing(&thread); return cx.notify() }
        // pressed again while waiting: it does not start after all
        if self.screens.voice.after.as_ref().is_some_and(|a| a.0 == thread) { self.screens.voice.after = None; self.screens.voice.send_on_end.remove(&thread); return cx.notify() }
        // another thread is still dictating (or its last words are still coming): it stops, and this one starts when it has
        if let Some(o) = other_on(&self.screens.voice.views, &thread, self.screens.voice.always) {
            self.voice_mic_end(json!({"op": "stop", "thread": o})); self.screens.voice.after = Some((thread, std::time::Instant::now())); return cx.notify()
        }
        self.screens.voice.lost.remove(&thread);
        let i = self.input.read(cx); let text = i.content.to_string(); let head = i.editor().head(); let caret = text[..head.min(text.len())].chars().count();
        self.screens.voice.marks.insert(thread.clone(), caret); self.screens.voice.cuts.remove(&thread); self.screens.voice.seqs.remove(&thread); self.screens.voice.held.remove(&thread);
        let src = if self.voice_mic_begin(&thread, false, cx) { "client" } else { "hub" };
        rpc(self, json!({"op": "start", "thread": thread, "draft": text, "caret": caret, "src": src})); cx.notify();
    }
    /// Stopped, with sound of this machine's microphone still on its way: the strip says Finishing until the hub has it.
    pub fn voice_finishing(&mut self, thread: &str) {
        if !self.voice_upload().as_ref().is_some_and(|u| u.ended) { return }
        /* i18n-ok: drawn through trs in view */ if let Some(v) = self.screens.voice.views.get_mut(thread).filter(|v| v["on"] == true) { v["status"] = json!("Finishing…"); }
    }
    /// Some of what was said did not reach the hub: the strip says so, and a message held to talk stays in the draft instead of going out with words missing.
    /// `last`: no newer dictation runs (its held message is not touched).
    pub fn voice_lost(&mut self, thread: &str, last: bool, cx: &mut Context<Self>) {
        self.screens.voice.lost.insert(thread.to_string()); if last { self.screens.voice.send_on_end.remove(thread); } self.voice_lost_note(thread); cx.notify();
    }
    fn voice_lost_note(&mut self, thread: &str) {
        let v = self.screens.voice.views.entry(thread.to_string()).or_insert_with(|| json!({}));
        if v["bad"] != true { v["note"] = json!(crate::i18n::tf("voice.error", &[("error", crate::i18n::trs("the upload did not arrive whole").into())])); v["bad"] = json!(true); }
    }
    pub fn voice_act(&mut self, action: &str, value: &str, cx: &mut Context<Self>) {
        if action == "voice-err" { let t = self.selected.clone(); if self.screens.voice.lost.remove(&t) { if let Some(v) = self.screens.voice.views.get_mut(&t) { v["note"] = json!(""); v["bad"] = json!(false); } cx.notify(); } }
        let t = self.selected.clone(); let draft = self.input.read(cx).content.to_string();
        rpc(self, json!({"op": "act", "thread": t, "action": action, "value": value, "draft": draft}));
    }
    /// The message went: what was left to clarify in it goes too.
    pub fn voice_sent(&mut self, cx: &mut Context<Self>) { let t = self.selected.clone(); self.voice_release(&t, false, cx); let v = self.screens.voice.views.get(&self.selected); if v.map_or(false, |v| !v["ask"].is_null() || v["fixes"].as_array().map_or(false, |a| !a.is_empty())) { self.voice_act("voice-clear", "", cx); } }
    fn voice_fix_open(&mut self, seed: String, cx: &mut Context<Self>) {
        if self.screens.voice.fix.is_some() { return }
        /* i18n-ok: the hint, drawn through trs by the composer */ let input = cx.new(|cx| { let mut c = Composer::one_row(cx, "AskInput"); c.set_placeholder("The right spelling"); c.set(seed, cx); c });
        cx.subscribe(&input, |this, i, e: &ComposerEvent, cx| if matches!(e, ComposerEvent::Submit) { let t = i.read(cx).content.to_string(); this.voice_act("voice-fixed", &t, cx); }).detach();
        self.screens.voice.fix = Some(input);
    }
}

fn button(cx: &mut Context<Win>, light: bool, id: SharedString, label: String, primary: bool, f: impl Fn(&mut Win, &mut Context<Win>) + 'static) -> Stateful<Div> {
    let c = |n: &str| theme::color(light, n);
    div().id(id).px_2().py_1().cursor_pointer().border_1().border_color(c(if primary { "accent" } else { "line" })).bg(c(if primary { "accent" } else { "panel" })).text_color(c(if primary { "on-accent" } else { "text" }))
        .text_size(crate::scale::tpx(12.)).whitespace_nowrap().child(crate::i18n::trs(&label)).on_click(cx.listener(move |this, _, _, cx| f(this, cx)))
}
/// What shows above the composer for this thread: a strip while on, a note when something is wrong, the fixes as chips that undo, the word to clarify.
pub fn view(cx: &mut Context<Win>, light: bool, v: &Value, level: u32, fix: Option<&Entity<Composer>>) -> Option<AnyElement> {
    let (note, on, ask) = (s(v, "note"), v["on"] == true, &v["ask"]); let fixes = v["fixes"].as_array().cloned().unwrap_or_default();
    if !on && note.is_empty() && fixes.is_empty() && ask.is_null() { return None }
    let c = |n: &str| theme::color(light, n);
    let mut col = div().id("voice").flex().flex_col().gap_1().text_size(crate::scale::tpx(12.));
    if !note.is_empty() {
        col = col.child(div().flex().items_center().gap_2().child(div().flex_1().min_w_0().text_color(c(if v["bad"] == true { "bad" } else { "dim" })).child(crate::i18n::trs(note)))
            /* i18n-ok: drawn through trs in button */ .child(button(cx, light, "voice-err".into(), "Close".into(), false, |w, cx| w.voice_act("voice-err", "", cx))));
    }
    if on {
        col = col.child(div().id("voice-strip").flex().items_center().gap_2().child(div().size(px(8.)).bg(c("bad"))).child(div().text_color(c("dim")).child(crate::i18n::trs(s(v, "status"))))
            .child(div().w(px(72.)).h(px(4.)).bg(c("line")).child(div().h_full().w(px(0.72 * level.min(100) as f32)).bg(c("accent"))))
            .child(div().flex_1()).child(button(cx, light, "voice-stop".into(), s(v, "stop").to_string(), false, |w, cx| w.voice_press(cx))));
    }
    if !fixes.is_empty() {
        let mut row = div().flex().flex_wrap().gap_1();
        for (i, f) in fixes.iter().enumerate() { let (a, val) = (s(f, "action").to_string(), s(f, "value").to_string()); row = row.child(button(cx, light, format!("voice-fix-{i}").into(), s(f, "label").to_string(), false, move |w, cx| w.voice_act(&a, &val, cx))); }
        col = col.child(row);
    }
    if !ask.is_null() {
        let mut row = div().flex().flex_wrap().items_center().gap_1().child(div().text_color(c("dim")).child(crate::i18n::trs(s(ask, "text"))));
        if let (true, Some(i)) = (ask["fixing"] == true, fix) { row = row.child(div().w(crate::scale::tpx(220.)).px_2().py_1().border_1().border_color(c("line")).bg(c("view")).child(i.clone())); }
        for (n, b) in ask["buttons"].as_array().cloned().unwrap_or_default().iter().enumerate() {
            let (a, val, input) = (s(b, "action").to_string(), s(b, "value").to_string(), fix.cloned());
            row = row.child(button(cx, light, format!("voice-ask-{n}").into(), s(b, "label").to_string(), b["primary"] == true, move |w, cx| { let typed = if a == "voice-fixed" { input.as_ref().map(|i| i.read(cx).content.to_string()) } else { None }; w.voice_act(&a, typed.as_deref().unwrap_or(&val), cx) }));
        }
        col = col.child(row);
    }
    Some(col.into_any_element())
}
/// Over the composer after a voice command: its undo window ("Sending by voice…" with Undo), then for a moment what happened.
pub fn pending_view(cx: &mut Context<Win>, light: bool, v: &Voice, thread: &str) -> Option<AnyElement> {
    let c = |n: &str| theme::color(light, n);
    if let Some((_, until)) = v.countdown.as_ref().filter(|(t, u)| t == thread && *u > std::time::Instant::now()) {
        let left = until.saturating_duration_since(std::time::Instant::now()).as_secs_f32();
        return Some(div().id("voice-countdown").flex().items_center().gap_2().text_size(crate::scale::tpx(12.)).child(div().size(px(8.)).bg(c("ok")))
            .child(div().text_color(c("dim")).child(crate::i18n::trs("Sending…")))
            .child(div().w(px(72.)).h(px(4.)).bg(c("line")).child(div().h_full().w(px(72. * (left / 2.0).min(1.0))).bg(c("ok")))).child(div().flex_1())
            /* i18n-ok: drawn through trs in button */ .child(button(cx, light, "voice-hold".into(), "Keep talking".into(), true, |w, cx| w.voice_hold(cx))).into_any_element());
    }
    if v.pending.as_ref().is_some_and(|p| p.thread == thread) {
        /* i18n-ok: drawn through trs */ return Some(div().id("voice-pending").flex().items_center().gap_2().text_size(crate::scale::tpx(12.)).child(div().size(px(8.)).bg(c("warn"))).child(div().flex_1().text_color(c("dim")).child(crate::i18n::trs("Draft cleared by voice")))
            /* i18n-ok: drawn through trs in button */ .child(button(cx, light, "voice-undo".into(), "Undo".into(), true, |w, cx| w.voice_undo(cx))).into_any_element());
    }
    let (line, at) = v.said.as_ref()?; if at.elapsed() > SAID { return None }
    Some(div().id("voice-said").text_size(crate::scale::tpx(12.)).text_color(c("dim")).child(crate::i18n::trs(line)).into_any_element())
}
/// What the always-on pill says, and whether its press stops (true) or listens again: listening, paused (why goes in the tip), muted.
pub fn pill(always: bool, paused: &str, wanted: bool) -> Option<(&'static str, &'static str, bool)> {
    /* i18n-ok: drawn through trs in always_pill */ if always { Some(if paused.is_empty() { ("Listening", "bad", true) } else { ("Paused", "warn", true) }) } else if wanted { Some(("Always on", "faint", false)) } else { None }
}
/// In the composer whenever always-on is on: "● Listening · Stop", one click stops it; muted, "Always on · Listen" starts it again.
pub fn always_pill(cx: &mut Context<Win>, light: bool, v: &Voice) -> Option<AnyElement> {
    let (what, dot, stops) = pill(v.always, &v.always_paused, v.always_wanted)?;
    let c = |n: &str| theme::color(light, n);
    /* i18n-ok: drawn through trs */ let act = if stops { "Stop" } else { "Listen" };
    Some(div().id("always-pill").flex().items_center().gap_1().px_2().py_1().border_1().border_color(c(if stops { "bad" } else { "line" })).cursor_pointer().text_size(crate::scale::tpx(12.)).flex_shrink_0()
        .child(div().size(px(8.)).bg(c(dot))).child(div().text_color(c("dim")).child(crate::i18n::trs(what))).child(div().text_color(c("faint")).child("·"))
        .child(div().text_color(c(if stops { "bad" } else { "accent" })).child(crate::i18n::trs(act)))
        .on_click(cx.listener(|w, _, _, cx| w.voice_always_toggle(cx))).into_any_element())
}
/// The sidebar's always-on line, at the top whenever it is on (listening, paused and why, or muted); a press mutes or listens.
pub fn always_row(cx: &mut Context<Win>, light: bool, v: &Voice, want: bool) -> Option<AnyElement> {
    if !v.always && !want { return None }
    let c = |n: &str| theme::color(light, n);
    /* i18n-ok: drawn through trs below */ let (dot, line) = if !v.always { ("faint", "Always on · muted".to_string()) } else if !v.always_paused.is_empty() { ("warn", "Always on · paused".to_string()) } else { ("bad", "Always on · listening".to_string()) };
    let tip = v.always_paused.clone();
    Some(div().id("always-on").flex().items_center().gap_2().px_3().py_1().text_size(crate::scale::tpx(12.)).cursor_pointer().child(div().size(px(8.)).bg(c(dot)))
        .child(div().text_color(c("dim")).child(crate::i18n::trs(&line))).children((!tip.is_empty()).then(|| div().text_color(c("faint")).text_ellipsis().overflow_hidden().whitespace_nowrap().child(tip)))
        .on_click(cx.listener(|w, _, _, cx| w.voice_always_toggle(cx))).into_any_element())
}
/// On a spoken message's bubble: the mic (its engine and confidence on hover, "edited" when typed in), and Undo while the message just sent by voice
/// may still be taken back.
pub fn bubble_mark(cx: &mut Context<Win>, light: bool, v: &Voice, id: &str, voice: &Value) -> Option<AnyElement> {
    let undo = v.recent.as_ref().filter(|r| r.1 == id && r.3.elapsed() < UNDO_ON_BUBBLE).is_some();
    if !voice.is_object() && !undo { return None }
    let c = |n: &str| theme::color(light, n);
    let tip = if voice.is_object() {
        let mut parts = vec![crate::i18n::tf("voice.mark.tip", &[("stt", voice["stt"].as_str().unwrap_or("").to_string().into()), ("conf", format!("{:.0}", voice["conf"].as_f64().unwrap_or(0.0) * 100.0).into())])];
        if let Some(a) = voice["doubt"].as_array().filter(|a| !a.is_empty()) { parts.push(crate::i18n::tf("voice.mark.unsure", &[("words", a.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join(", ").into())])) }
        if voice["edited"] == true { parts.push(crate::i18n::trs("edited")) }
        parts.join(" · ")
    } else { String::new() };
    let mut row = div().flex().items_center().gap_1();
    if voice.is_object() { row = row.child(div().id(SharedString::from(format!("vm-{id}"))).tooltip(crate::keys::tip(&tip, "", light)).child(crate::ui::ic(light, "mic", 12., "faint"))) }
    if undo { row = row.child(div().id(SharedString::from(format!("vu-{id}"))).px_1().border_1().border_color(c("line")).cursor_pointer().text_color(c("accent")).child(crate::i18n::trs("Undo")).on_click(cx.listener(|w, _, _, cx| w.voice_unsend(cx)))) }
    Some(row.into_any_element())
}
/// The send button flashes for a voice send.
pub fn flashing(v: &Voice) -> bool { v.flash.map_or(false, |t| t.elapsed() < FLASH) }
impl Win { pub(crate) fn voice_upload(&mut self) -> &mut Option<super::voice_mic::Upload> { &mut self.screens.voice.upload } }

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SendRoute { Skip, VoicePost, Composed, WaitUpload }
fn send_route(text: &str, connected: bool, has_att: bool, replying: bool, uploading: bool) -> SendRoute {
    if text.trim().is_empty() && !has_att && !uploading { return SendRoute::Skip }
    if connected && uploading { return SendRoute::WaitUpload }
    if has_att || replying { return SendRoute::Composed }
    if text.trim().is_empty() { return SendRoute::Skip }
    SendRoute::VoicePost
}

#[cfg(test)]
mod tests {
    use super::*; use core::prelude::v1::test;
    fn run(text: &str, mark: usize, del: usize, ins: &str, adv: usize, to: usize) -> (String, usize, usize) { runb(text, mark, del, ins, adv, to, 0) }
    fn runb(text: &str, mark: usize, del: usize, ins: &str, adv: usize, to: usize, back: usize) -> (String, usize, usize) { let (r, m, c) = edit_range(text, mark, del, adv, to, back); let mut t = text.to_string(); t.replace_range(r, ins); (t, m, c) }
    #[test] fn undo_puts_the_message_back_in_front_of_what_was_said_since() {
        assert_eq!(undo_text("Buy milk.", "", 0), ("Buy milk.".into(), 9));
        assert_eq!(undo_text("Buy milk.", "And eggs.", 9), ("Buy milk. And eggs.".into(), 19), "the mark moves as typing before it would");
        assert_eq!(undo_text("Lines\n", "next", 4), ("Lines\nnext".into(), 10));
    }
    /// The clients' shared fixture (test/fixtures/voice-edits.json, its edits generated by the hub): the window must land where the hub's shadow does.
    #[test] fn the_shared_fixture() {
        let f: serde_json::Value = serde_json::from_str(include_str!("../../../../test/fixtures/voice-edits.json")).unwrap();
        let u = |v: &serde_json::Value| v.as_u64().unwrap() as usize;
        for c in f["edits"].as_array().unwrap() {
            let w = &c["want"]; let (mut text, mut mark, mut at) = (c["draft"].as_str().unwrap().to_string(), u(&c["caret"]), u(&c["caret"]));
            for e in w["edits"].as_array().unwrap() { (text, mark, at) = run(&text, mark, u(&e["del"]), e["ins"].as_str().unwrap(), u(&e["adv"]), u(&e["to"])); }
            assert_eq!((text.as_str(), mark, at), (w["text"].as_str().unwrap(), u(&w["mark"]), u(&w["caret"])), "{}", c["name"]);
        }
        for c in f["apply"].as_array().unwrap() {
            let (e, w) = (&c["edit"], &c["want"]);
            assert_eq!(runb(c["text"].as_str().unwrap(), u(&c["mark"]), u(&e["del"]), e["ins"].as_str().unwrap(), u(&e["adv"]), u(&e["to"]), e["back"].as_u64().unwrap_or(0) as usize), (w["text"].as_str().unwrap().to_string(), u(&w["mark"]), u(&w["caret"])), "{}", c["name"]);
        }
        for c in f["shift"].as_array().unwrap() { assert_eq!(shift(c["old"].as_str().unwrap(), c["new"].as_str().unwrap(), u(&c["mark"])), u(&c["want"]), "{}", c["name"]); }
    }
    fn views(on: &[&str], off: &[&str]) -> HashMap<String, Value> { on.iter().map(|t| (t.to_string(), json!({"on": true}))).chain(off.iter().map(|t| (t.to_string(), json!({"on": false})))).collect() }
    #[test] fn opening_another_thread_stops_dictation_in_the_one_left() {
        let v = views(&["a"], &["b"]);
        assert!(stops_on_leave(&v, "a", "b", false), "dictating in A, B opens: A stops");
        assert!(!stops_on_leave(&v, "a", "a", false), "the same thread again: it goes on");
        assert!(!stops_on_leave(&v, "b", "a", false), "B was not dictating: nothing to stop");
        assert!(!stops_on_leave(&v, "a", "b", true), "always on follows the open thread instead");
        assert!(!stops_on_leave(&v, "", "b", false));
        assert!(!stops_on_leave(&views(&[], &["a"]), "a", "b", false), "A already ended");
    }
    #[test] fn the_mic_in_the_new_thread_waits_for_the_old_one_to_end_then_starts_there() {
        // A is still ending (its strip is on) when the mic is pressed in B: A is stopped, B waits
        let mut v = views(&["a"], &[]);
        assert_eq!(other_on(&v, "b", false), Some("a".into()));
        assert_eq!(other_on(&v, "a", false), None, "its own thread is a stop, not this");
        assert_eq!(other_on(&v, "b", true), None, "always on: left to the hub");
        let after = ("b".to_string(), std::time::Instant::now());
        assert!(!due(Some(&after), &v, "b"), "A has not ended yet");
        v.insert("a".into(), json!({"on": false}));
        assert!(due(Some(&after), &v, "b"), "A ended: B starts, in B");
        assert!(!due(Some(&after), &v, "c"), "C opened meanwhile: nothing starts there");
        assert!(!due(None, &v, "b"), "no press waiting: nothing starts by itself");
        let old = ("b".to_string(), std::time::Instant::now() - AFTER - std::time::Duration::from_millis(1));
        assert!(!due(Some(&old), &v, "b"), "a press long ago is forgotten");
    }
    #[test] fn send_route_handles_attachments_replies_and_uploads() {
        assert_eq!(send_route("", true, false, false, false), SendRoute::Skip);
        assert_eq!(send_route("hi", true, false, false, false), SendRoute::VoicePost);
        assert_eq!(send_route("hi", true, true, false, false), SendRoute::Composed);
        assert_eq!(send_route("", true, true, false, false), SendRoute::Composed);
        assert_eq!(send_route("hi", true, false, true, false), SendRoute::Composed);
        assert_eq!(send_route("hi", true, false, false, true), SendRoute::WaitUpload);
        assert_eq!(send_route("", true, false, false, true), SendRoute::WaitUpload);
        assert_eq!(send_route("hi", false, true, false, false), SendRoute::Composed, "no line: its picture goes with it all the same");
        assert_eq!(send_route("", false, true, false, false), SendRoute::Composed);
    }
    #[test] fn should_send_on_end_respects_auto_send_view_flag() {
        assert!(should_send_on_end(&json!({})), "older hubs omit auto_send: preserve hold-to-talk send");
        assert!(should_send_on_end(&json!({"auto_send": true})));
        assert!(!should_send_on_end(&json!({"auto_send": false})), "disabled auto_send keeps dictated text in the composer");
    }
}
