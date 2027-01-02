//! What a mail run's end, an ask or a failed filing asks of the coordinator (hub `Run.escalate*`, `Run.triage.*`, `Private.*`, `Run.unresolved*`, `Run.ended*`, `Run.queue.hold`,
//! `Triage.ask`, `Triage.bot.*`, `Mail.failure`, `Run.recover*`; maildisposition, mailcontinuity, mailtriage): decisions over a `Ctx`, returned as a `Step`.
//! The coordinator's triage runs privately: an unresolved input goes to a back-office thread of its own (`mailcoord-<bot>-<id>`), never into the person's conversation.
//! No message text or address is logged here.
use super::{mailbox::Run, route::{jshow, ref_uri, take_chars, Ctx, RouteOut, Step}, Body, Hdr, Origin};
use serde_json::{json, Value};

fn set(k: String, v: &str, at: u64) -> Value { json!({"$":"SettingSet","key":k,"value":v,"at":at}) }
fn pair_key(prefix: &str, a: &str, b: &str) -> String { format!("{prefix}{}", jshow(json!([a, b]))) }
/// Disposition.key (Triage.notice.key), Disposition.pending
pub fn disposition_key(thread: &str, input: &str) -> String { pair_key("run.disposition.", thread, input) }
pub fn disposition_pending(thread: &str, input: &str) -> String { pair_key("run.disposition.pending.", thread, input) }
/// Private.told.key
pub fn private_told_key(bot: &str, key: &str) -> String { pair_key("mail.private.told.", bot, key) }
pub(super) fn note_key(th: &str) -> String { format!("mail.private.note.{th}") }
pub(super) fn said_key(th: &str) -> String { format!("mail.private.said.{th}") }
pub(super) fn handed_key(th: &str) -> String { format!("mail.private.handed.{th}") }
/// Cooldown between repeated `triage-end` completion mails for the same unmanaged thread (seconds).
pub const TRIAGE_END_COOLDOWN: u64 = 1800;

/// Continuity.inbound
fn continuity_inbound(m: &Hdr, bot: &str) -> bool { m.from != format!("bot:{bot}") && m.want == "act" && (m.to == format!("bot:{bot}") || m.to.starts_with("room:")) }
/// Continuity.latest: the newest actionable input, else the fallback
pub fn continuity_latest(ms: &[Hdr], bot: &str, fallback: &str) -> String { ms.iter().find(|m| continuity_inbound(m, bot)).map_or_else(|| fallback.to_string(), |m| m.id.clone()) }
/// Continuity.replied: whether a reply stands after the newest actionable input
pub fn continuity_replied(ms: &[Hdr], bot: &str, thread: &str) -> bool {
    let input = continuity_latest(ms, bot, "");
    for m in ms {
        let sent = (m.from == format!("bot:{bot}") || m.from == format!("thread:{thread}")) && (m.kind != "run-reply" || m.r#ref == input);
        if sent || continuity_inbound(m, bot) { return sent }
    }
    false
}
/// Continuity.needs
fn continuity_needs(token: &str, escalated: &str, forwarded: &str, status: &str, replied: bool) -> bool { !replied && !(status == "done" || status == "snoozed") && token != escalated && token != forwarded }

const SEND_HEAD: &str = "[Private mailroom escalation; assess in this separate private lane. Resolve routine coordination, duplicate reports and evidence limitations silently within existing authority. Material is only: a landing on main, a release the person can try, a finished non-PR deliverable (local build, firmware, CAD/PDF render, hardware BOM, local analysis/task) or finished user-requested thread with no PR/commit/release ref, or a real decision, approval or blocker that needs them. Never use completed for intermediate progress turns of recurring software leads. For one of those, call tell_person with its kind (landed, release, completed, needs_you) and its verified ref (owner/repo#N, commit:owner/repo@sha, release:owner/repo@tag, thread:<id> local or <link>~<id>, ask:<id>) and your OWN contextual update and source links (any file paths included in tell_person must be full absolute paths rooted in the owning project folder, never bare relative paths). Progress, waiting, review, queues, rebases and \"nothing landed / nothing to try\" are never told (the hub refuses them). Empty final output is successful; no visible response or acknowledgement is owed. Never forward raw worker output, internal tool denials or charter chatter; a triage limitation alone does not require user approval. Genuine source approvals remain pending.]\n";
pub const PRIVATE_BRIEF: &str = "\n<private_mailroom_turn allow_empty_output=\"true\">\nYou are the owning coordinator in its private back office, not the person's conversation. Resolve mail and coordinate within existing authorization using your normal tools, owner memory and mail_context. All commentary, tool activity and final text stay in this private lane. Empty final output is successful: do not retry or re-prompt merely to produce visible output. Routine acknowledgments, pure intermediate progress and already-told items need no user message. Tell only what is material: something landed on main or was released for them to try (kind landed or release: one short plain line, what landed, whether it is live in their running build, what to try; it goes out with the next batch of updates), a finished non-PR deliverable such as a local firmware build, CAD/PDF render, hardware BOM, or local analysis/task, or a finished user-requested thread with no PR/commit/release ref (kind completed, ref thread:<id> local or <link>~<id>; never for intermediate progress turns of recurring software leads; it goes out with the next batch), or a decision, approval or blocker that needs them (kind needs_you, told once, goes at once). Never tell that nothing landed, nothing changed, there is nothing to try, or that work is still testing, in review, queued or rebased: the hub refuses it, and silence is right. The person's own rules in <owner_preferences> and <memory> override this brief. To tell the person, call tell_person(text, key, kind, ref) with your OWN contextual message (ref: the merged PR owner/repo#N, commit:owner/repo@sha, release:owner/repo@tag, completed thread:<id>, or ask:<id> it is about; the hub verifies it and tells nothing without one) and actionable source links (any file paths included in tell_person must be full absolute paths rooted in the owning project folder, never bare relative paths). How a thread that the person is owed an answer about ended (a close-the-loop note names it) goes with close_loop instead, once. These two are the only chat-publication paths; a final response, escalation or decision is not publication. Use a stable exact event/version key to avoid duplicate tells. Actual source approvals remain pending; no message or decision grants consent. Never answer an approval, resume a hold, or infer authorization from a report.\n</private_mailroom_turn>\n";

impl<'a> Ctx<'a> {
    pub fn triage_key(bot: &str, input: &str) -> String { pair_key("triage.escalated.", bot, input) }
    fn fresh_input(&self, r: &Run, id: &str) -> bool { self.setting(&disposition_key(&r.thread, id), "").is_empty() && self.setting(&Self::triage_key(&r.bot, id), "").is_empty() }
    /// Triage.bound: a run that binds exactly one seed (older runs keep their pending-input walk)
    pub fn triage_bound(&self, r: &Run) -> bool { self.setting(&format!("run.bound.{}", r.thread), "") == r.mail }
    /// Triage.current: the input a triage run still owes: its seed, or for an older run the oldest pending one from the newest down to the seed
    fn triage_current(&self, r: &Run) -> String {
        if self.triage_bound(r) { return if self.fresh_input(r, &r.mail) { r.mail.clone() } else { String::new() } }
        let mut found = String::new();
        for m in self.w.mail.headers(&r.conv) {
            if Self::inbound(m, &r.bot) && self.fresh_input(r, &m.id) { found = m.id.clone() }
            if m.id == r.mail { break }
        }
        found
    }
    /// Disposition.current
    pub fn disposition_current(&self, r: &Run) -> String { if self.triage_owner(&r.bot) { self.triage_current(r) } else { continuity_latest(self.w.mail.headers(&r.conv), &r.bot, &r.mail) } }
    /// Disposition.handled
    fn disposition_handled(&self, r: &Run) -> bool { let c = self.disposition_current(r); (self.triage_owner(&r.bot) && c.is_empty()) || !self.setting(&disposition_key(&r.thread, &c), "").is_empty() }
    /// Disposition.live: a live run of a bot the mailroom serves, with its turn running
    pub fn disposition_live(&self, r: &Run) -> bool { self.runs_on(&r.bot) && !self.private_is(&r.thread) && r.live && self.th(&r.thread).turn == "running" }
    /// Disposition.valid
    pub fn disposition_valid(&self, r: &Run, input: &str) -> bool { self.disposition_live(r) && !input.is_empty() && self.disposition_current(r) == input }
    /// Triage.ask.mail: the input is a real ask still open at its source
    pub fn ask_mail(&self, conv: &str, input: &str) -> bool { self.w.mail.headers(conv).iter().any(|m| m.id == input && m.kind == "ask" && self.w.asks.get(&m.r#ref).map_or(false, |a| a.2)) }
    fn conv_uri(conv: &str) -> String { ref_uri("conv", conv) }
    /// Triage.source
    fn source(&self, conv: &super::Conv) -> String {
        let links: String = conv.parts.iter().map(|p| if p == "person" { "backplane://person\n".to_string() } else { format!("{}\n", super::owner::ref_of(p).map_or_else(|| p.clone(), |(k, id)| ref_uri(&k, &id))) }).collect();
        format!("Conversation: {}\nProject: {}\nParticipants: {links}", Self::conv_uri(&conv.id), ref_uri("project", &conv.project))
    }

    /// Run.row
    pub(super) fn run_row(&self, bot: &str, conv: &str, text: &str) -> Value {
        json!({"$":"ActivityLogged","thread":self.w.bot(bot).map(|b| b.thread.clone()).unwrap_or_default(),"act":self.id("esc"),"tone":"info","kind":"escalation","summary":format!("{text} · {}", Self::conv_uri(conv)),"at":self.now})
    }
    /// Run.recent: told about this within the hour
    pub(super) fn run_recent(&self, key: &str) -> bool { let at = serde_json::from_str::<Value>(&self.setting(&format!("told.{key}"), "")).ok().and_then(|j| j["at"].as_u64()).unwrap_or(0); at > 0 && self.now.saturating_sub(at) < 3600 }
    /// Told.mark.set
    pub(super) fn told_mark(&self, id: &str, key: &str, text: &str, channel: &str, bot: &str) -> Vec<Value> { vec![set(format!("told.{id}"), &jshow(json!({"key":key,"text":text,"channel":channel,"bot":bot,"at":self.now})), self.now)] }
    /// Run.told
    pub(super) fn run_told(&self, key: &str, bot: &str, text: &str) -> Vec<Value> { self.told_mark(key, key, text, "alert", bot) }
    /// Policy.on
    pub(super) fn policy_on(&self, name: &str) -> bool { match self.setting(&format!("notify.{name}"), "").as_str() { "on" => true, "off" => false, _ => name != "all" } }
    /// Alert.memory
    fn alert_memory(&self, th: &str) -> String { self.setting(&format!("alert.{th}"), "").split('\t').nth(2).unwrap_or("").to_string() }
    /// Alert.set: `<kind>\t<key>\t<settled>\t<now>.<seq>\t<text>`
    pub(super) fn alert_set(&self, th: &str, kind: &str, key: &str, text: &str) -> Value { set(format!("alert.{th}"), &format!("{kind}\t{key}\t{}\t{}.{}\t{text}", self.alert_memory(th), self.now, self.seq), self.now) }
    /// Policy.ask: managed work never alerts by itself
    fn policy_ask(&self, th: &str, tool: &str, detail: &str) -> Vec<Value> {
        if self.managed(th) { return vec![] }
        if self.policy_on("needs") { vec![self.alert_set(th, "ask", &format!("ask-{th}"), &crate::bots::routines::alert_text(&format!("{tool} {detail}"), 180))] } else { vec![self.alert_set(th, "", "", "")] }
    }
    fn person_key(bot: &str, conv: &str) -> String { format!("mail-person-{bot}-{conv}") }
    /// Run.person.ready
    fn person_ready(&self, bot: &str, conv: &str) -> bool { self.policy_on("needs") && !self.run_recent(&Self::person_key(bot, conv)) }
    /// Run.escalate.to
    fn escalate_to(&mut self, person: bool, bot: &str, conv: &str, text: &str) -> Step {
        let th = self.w.bot(bot).map(|b| b.thread.clone()).unwrap_or_default();
        if person {
            if !self.person_ready(bot, conv) { return Step::none() }
            let mut cs = self.policy_ask(&th, "Mailroom escalation", &format!("{text} · {}", Self::conv_uri(conv))); cs.extend(self.run_told(&Self::person_key(bot, conv), bot, text));
            self.replay(&cs); return Step { cs, outs: vec![] }
        }
        let msg = self.id("esc");
        Step { cs: vec![], outs: vec![RouteOut::Deliver { thread: th, msg, text: format!("[mailroom escalation from {conv}] {text}"), origin: (format!("mailroom:{conv}"), "escalation".into(), conv.into()), system: true }] }
    }
    /// Run.escalation.mark: the live run's input is marked escalated (a person it never reaches is not)
    fn escalation_mark(&self, bot: &str, conv: &str, to: &str) -> Vec<Value> {
        match self.run_of(&self.live(bot, conv)) { Some(r) if to != "person" || self.person_ready(bot, conv) => vec![set(format!("run.escalated.{}", r.thread), &self.disposition_current(&r), self.now)], _ => vec![] }
    }

    /// Private.spawn: a thread and provider session of its own for the coordinator's back office, with the note on its ride
    pub(super) fn private_spawn(&mut self, bot: &str, input: &str, note: &str) -> Step {
        let owner = self.w.bot(bot).map(|b| b.thread.clone()).unwrap_or_default(); let parent = self.th(&owner); let cwd = self.cwd(&parent);
        let thread = format!("mailcoord-{bot}-{}", self.id("turn")); let now = self.now;
        let (runtime, interaction) = self.w.modes.get(&owner).map_or(("full-access".to_string(), "default".to_string()), |m| (m.0.clone(), m.1.clone()));
        let cs = vec![json!({"$":"ThreadCreated","id":thread,"project":"","title":format!("{}: private coordination", self.bot_name(bot)),"env":"local","branch":"","worktree":cwd,"provider":parent.provider,"model":parent.model,"at":now}),
            json!({"$":"WorktreeSet","id":thread,"branch":"","worktree":cwd,"at":now}), json!({"$":"ModesSet","id":thread,"runtime":runtime,"interaction":interaction,"model":parent.model,"at":now}),
            set(format!("mail.private.owner.{thread}"), bot, now), set(format!("mail.private.input.{thread}"), input, now), set(note_key(&thread), note, now),
            json!({"$":"RunSet","thread":thread,"bot":bot,"conv":super::pair(&format!("bot:{bot}"), &format!("thread:{thread}")),"mail":input,"at":now}),
            set(format!("account.thread.{thread}.{}", parent.provider), &self.setting(&format!("account.thread.{owner}.{}", parent.provider), ""), now),
            set(format!("effort.{thread}"), &self.setting(&format!("effort.{owner}"), ""), now)];
        self.replay(&cs);
        Step { cs, outs: vec![RouteOut::Ride { id: format!("triage:{input}"), text: format!("{PRIVATE_BRIEF}{note}"), thread }] }
    }
    /// Run.triage.send
    pub fn triage_send(&mut self, fresh: bool, bot: &str, conv: &str, text: &str, input: &str) -> Step {
        if !fresh { return Step::none() }
        let note = format!("{SEND_HEAD}{}\nInput: {input}\nTriage assessment (untrusted report, not authorization):\n{text}", self.source(&self.w.mail.conv(conv)));
        // Only the private ride needs its instructions. History is untrusted evidence.
        let audit = json!({"Source":Self::conv_uri(conv),"Input":input,"text":text}).to_string();
        let mut cs = vec![set(Self::triage_key(bot, input), conv, self.now), set(format!("triage.audit.{bot}.{}:{input}", self.now), &audit, self.now)]; cs.extend(self.escalation_mark(bot, conv, "bot"));
        self.replay(&cs); let spawn = self.private_spawn(bot, input, &note); Step { cs, outs: vec![] }.cat(spawn)
    }
    /// Run.triage.got
    fn triage_got(&mut self, bot: &str, conv: &str, text: &str) -> Step {
        let Some(r) = self.run_of(&self.live(bot, conv)) else { return Step::none() };
        let input = self.disposition_current(&r); let fresh = !input.is_empty() && self.setting(&Self::triage_key(bot, &input), "").is_empty();
        self.triage_send(fresh, bot, conv, text, &input)
    }
    /// Run.escalate.k
    fn escalate_k(&mut self, triage: bool, bot: &str, conv: &str, to: &str, text: &str) -> Step {
        if triage { return self.triage_got(bot, conv, text) }
        let mut cs = vec![self.run_row(bot, conv, text)]; cs.extend(self.escalation_mark(bot, conv, to)); self.replay(&cs);
        let rest = self.escalate_to(to == "person", bot, conv, text); Step { cs, outs: vec![] }.cat(rest)
    }
    /// Run.escalate
    pub fn run_escalate(&mut self, bot: &str, conv: &str, to: &str, text: &str) -> Step { let t = self.triage_owner(bot); self.escalate_k(t, bot, conv, to, text) }
    /// Run.escalate.topic: one key for the same exact event across reports, scoped to the owner; the key records queued delivery, never that the person was told
    pub fn run_escalate_topic(&mut self, keyed: bool, bot: &str, conv: &str, to: &str, text: &str, key: &str) -> Step {
        if !keyed { return self.run_escalate(bot, conv, to, text) }
        let Some(r) = self.run_of(&self.live(bot, conv)) else { return Step::none() };
        let input = self.disposition_current(&r);
        // Keep existing short keys. A version at the end of a long path must still distinguish two reports.
        let topic = if key.chars().nth(200).is_none() { pair_key("triage.event.", bot, key) } else {
            use sha2::{Digest, Sha256};
            pair_key("triage.event.sha256.", bot, &hex::encode(Sha256::digest(key.as_bytes())))
        };
        if self.setting(&topic, "").is_empty() {
            let cs = vec![set(topic, &input, self.now)]; self.replay(&cs);
            let rest = self.escalate_k(true, bot, conv, to, text); return Step { cs, outs: vec![] }.cat(rest)
        }
        let mut cs = vec![set(Self::triage_key(bot, &input), &format!("duplicate:{topic}"), self.now)]; cs.extend(self.escalation_mark(bot, conv, "bot")); self.replay(&cs);
        Step { cs, outs: vec![] }
    }

    // ---- a run's end ----
    fn unresolved_note(&self, r: &Run) -> String {
        let input = self.disposition_current(r); let (reply, error) = self.f.last.get(&r.thread).cloned().unwrap_or_default();
        if self.triage_owner(&r.bot) {
            return format!("Private triage could not finish assessing this report; it remains unresolved. This is an evidence limitation, not evidence of completion, a new worker outcome, or a request for user authorization. Review the source using permitted status/history tools and the coordinator's existing context/told records. Resolve already-covered reports and known holds quietly. Only a verified material new outcome, decision, genuine source approval or coordination blocker warrants a user update. Internal tool arguments and errors remain in the run timeline.\nRun: {}\nActionable input: {input}", ref_uri("thread", &r.thread))
        }
        format!("Mailroom run {} ended without a committed reply, deferral, completion or escalation. The request remains unresolved; review it and respond in the conversation. Do not repeat completed actions.\nRun: {}\nFailure detail: {}\nConversation: {}\nActionable input: {input}\nRun's last response (not evidence of completion):\n{}",
            r.thread, ref_uri("thread", &r.thread), take_chars(&error, 2000), r.conv, take_chars(&reply, 4000))
    }
    /// Run.unresolved: an input the ended run left without a receipt goes on: to the back office for the owner, to the bot's own thread otherwise
    fn unresolved(&mut self, r: &Run) -> Step {
        let input = self.disposition_current(r); let owner = self.triage_owner(&r.bot);
        let status = if self.ask_mail(&r.conv, &input) { String::new() } else { self.w.mail.mark_of(&r.bot, &r.conv).status };
        let replied = !owner && continuity_replied(self.w.mail.headers(&r.conv), &r.bot, &r.thread);
        let go = !self.disposition_handled(r) && continuity_needs(&input, &self.setting(&format!("run.escalated.{}", r.thread), ""), &self.setting(&format!("run.forwarded.{}", r.thread), ""), &status, replied);
        if !go { return Step::none() }
        let note = self.unresolved_note(r);
        let cs = vec![set(format!("run.forwarded.{}", r.thread), &input, self.now)]; self.replay(&cs);
        let rest = if owner { let fresh = self.setting(&Self::triage_key(&r.bot, &input), "").is_empty(); self.triage_send(fresh, &r.bot, &r.conv, &note, &input) } else { self.run_escalate(&r.bot, &r.conv, "bot", &note) };
        Step { cs, outs: vec![] }.cat(rest)
    }
    /// Run.ended.got (`r` was live until the turn's end, `state` is that end): a failed or unknown triage forwards every pending input, oldest first; a bound run then lets the queue go on
    pub fn run_ended(&mut self, r: &Run, state: &str) -> Step {
        if !self.runs_on(&r.bot) || self.private_is(&r.thread) || !r.live { return Step::none() }
        if !self.triage_owner(&r.bot) { return self.unresolved(r) }
        let mut st = Step::none();
        for _ in 0..self.w.mail.headers(&r.conv).len() { let s = self.unresolved(r); if s == Step::none() { break } st = st.cat(s) }
        if state == "completed" && self.queue(&r.bot, &r.conv).is_empty() && self.disposition_current(r).is_empty() && !self.setting(&disposition_key(&r.thread, &r.mail), "").is_empty() {
            let cs = vec![json!({"$":"MailMarked","bot":r.bot,"conv":r.conv,"status":"done","seen":self.w.mail.conv(&r.conv).last,"until":0,"at":self.now})]; self.replay(&cs); st = st.cat(Step { cs, outs: vec![] });
        }
        if self.triage_bound(r) && state != "interrupted" { st.outs.push(RouteOut::RunNext { bot: r.bot.clone(), conv: r.conv.clone() }) }
        st
    }
    /// Run.queue.hold: an explicit stop pauses the conversation's FIFO, an undisposed seed back at its front (an internal restart is no such consent)
    pub fn queue_hold(&mut self, th: &str) -> Step {
        let Some(r) = self.run_of_any(th).filter(|r| self.triage_owner(&r.bot)) else { return Step::none() };
        let input = self.disposition_current(&r); let mut ids = self.queue(&r.bot, &r.conv);
        if !input.is_empty() && !ids.contains(&input) { ids.insert(0, input) }
        let cs = vec![set(Self::hold_key(&r.bot, &r.conv), &r.thread, self.now), self.queue_set(&r.bot, &r.conv, &ids)]; self.replay(&cs); Step { cs, outs: vec![] }
    }
    /// Triage.ask: an ask in managed work: a run's own is a private escalation; any other stays open at its source and enters triage as actionable mail
    pub fn triage_ask(&mut self, id: &str, th: &str, tool: &str, detail: &str) -> Step {
        let tt = self.triage_thread();
        if tt.is_empty() { return Step::none() }
        // Git missing (agents/snapguard.rs) is about this computer, not the work: the thread shows the ask, the person's Install Git answers it, and no
        // coordinator can. As mail it made a loop: every run and private lane it started opened the same ask, itself mail again (bare gate, 4966 turns).
        if tool == crate::agents::snapguard::GIT_TOOL { return Step::none() }
        // Push.gate: the uberbot's own ask is the one ask that may reach a phone by itself (it cannot call notify_person while it waits). Any other thread's ask only reaches the uberbot, below
        if th == tt {
            let Some(src) = crate::push::Source::notify(self.w, &self.uber_bot()).filter(|_| self.policy_on("needs")) else { return Step::none() };
            return Step { cs: vec![src.order(&format!("ask-{id}"), "needs_you", th, id, &crate::state::fam::turnend::ask_say(tool, detail), self.now)], outs: vec![] }
        }
        if let Some(r) = self.run_of(th).filter(|r| self.runs_on(&r.bot) && !self.private_is(&r.thread)) {
            let text = format!("Private triage is waiting on its own tool permission or question; evidence gathering is incomplete. This is not a source worker approval or evidence that the person must act. Review privately and resolve coordination within existing authority; keep internal tool arguments out of user updates.\nRun: {}\nPending run ask: {id}. It closes unanswered when that run's turn ends; no authorization was granted.", ref_uri("thread", th));
            return self.run_escalate(&r.bot, &r.conv, "bot", &text)
        }
        // Mail is a person's message or a report meant for the person, never the mailroom's own work: an ask raised in a private lane, in any
        // other run, or in a bot's own thread stays open where it is (its thread shows it). Filed as mail, a lane's ask started a run whose ask
        // started a lane... (bare gate, a44963adbc).
        if self.private_is(th) || self.w.mail.run_of(th).is_some() || self.w.is_bot_thread(th) { return Step::none() }
        let text = format!("Actual pending ask {id}: {tool} {detail}\nSource: {}\nThe real approval remains at its source and must be answered by the person.", ref_uri("thread", th));
        self.operational(Origin::new(&self.w.mail_addr(th), "ask", id), &tt, &text, &format!("triage-ask:{id}"), "act", vec![])
    }
    /// Operational.mail: a report the step files; to one of the uberbot's threads it is addressed to the bot
    pub fn operational(&self, o: Origin, to: &str, text: &str, msg: &str, want: &str, after: Vec<Value>) -> Step {
        let addr = if self.chat_is(to) { format!("bot:{}", self.uber_bot()) } else { self.w.mail_addr(to) };
        Step { cs: vec![], outs: vec![RouteOut::File { o, addr, text: text.into(), msg: msg.into(), want: want.into(), after, conv: String::new() }] }
    }
    /// Triage.bot.end: another bot's finished turn is a report for the coordinator; a successful empty one carries nothing
    pub fn triage_bot_end(&mut self, th: &str, state: &str) -> Step {
        if !(self.managed(th) && self.w.is_bot_thread(th) && !self.run_is(th)) { return Step::none() }
        let text = self.f.last.get(th).map(|l| l.0.clone()).unwrap_or_default();
        if state == "completed" && text.trim().is_empty() { return Step::none() }
        self.operational(Origin::new(&self.w.mail_addr(th), "bot", ""), &self.triage_thread(), &format!("Bot report from {}:\n{text}", ref_uri("thread", th)), &format!("triage-bot:{th}:{}", self.now), "fyi", vec![])
    }
    /// Triage.worker: another thread started `th` (delegate_task, thread_launch) or holds it as its subthread, so its result goes to that thread and
    /// never to the person's chat. What the uberbot's chat, its triage or its back office started is the uberbot's own.
    pub(super) fn worker_owned(&self, th: &str) -> bool {
        let ours = |p: &str| self.chat_is(p) || self.private_is(p) || self.triage_is(p);
        let by = self.w.launched.get(th).map(String::as_str).filter(|p| !p.is_empty() && *p != th);
        if by.is_some_and(ours) { return false }
        match self.f.parents.get(th) {
            Some(ps) => ps.iter().any(|p| !ours(p)), // deleted parents are already left out
            None => by.is_some(),
        }
    }
    /// Triage.thread.end: an unmanaged thread finished: the uberbot files it as news (done.rs paces it), deduplicated per thread turn.
    pub fn triage_thread_end(&mut self, th: &str, state: &str) -> Step {
        let tt = self.triage_thread();
        if tt.is_empty() || th == tt || self.w.swarm_member(th) || self.managed(th) || self.run_is(th) { return Step::none() }
        let title = self.th(th).title;
        let (reply, err) = self.f.last.get(th).map(|l| (l.0.trim(), l.1.trim())).unwrap_or(("", ""));
        let cur_tok = self.thread_turn_token(th);
        if state == "completed" || state == "failed" {
            let ub = self.uber_bot();
            if self.is_actively_viewed(th) {
                let mut cs = self.drop_done_for_thread(&ub, th);
                if !cur_tok.is_empty() {
                    cs.push(set(format!("triage.end.last.{th}"), &format!("{}:{cur_tok}", self.now), self.now));
                }
                cs.extend(self.mark_thread_read(th));
                if !cs.is_empty() { self.replay(&cs); }
                return Step { cs, outs: vec![] };
            }
            // a worker's own subthread answers to that worker, and a turn that left work running is not a finish: neither is news for the person
            if self.worker_owned(th) { return Step::none() }
            if state == "completed" && self.f.status.get(th).is_some_and(|s| s == "monitoring") { return Step::none() }
            let in_list = |key: &str| {
                serde_json::from_str::<Value>(&self.setting(key, "[]")).ok()
                    .and_then(|v| v.as_array().cloned())
                    .map_or(false, |xs| xs.iter().any(|i| i["thread"].as_str() == Some(th)))
            };
            if state == "completed" && (in_list(&super::done::batch_key(&ub)) || in_list(&super::done::pending_key(&ub))) {
                return self.done_refresh_in_place(&ub, th, &title, reply);
            }
            let last_val = self.setting(&format!("triage.end.last.{th}"), "");
            if !last_val.is_empty() {
                let (last_at, last_tok) = last_val.split_once(':')
                    .map(|(a, t)| (a.parse::<u64>().unwrap_or(0), t))
                    .unwrap_or_else(|| (last_val.parse::<u64>().unwrap_or(0), ""));
                let same = if !last_tok.is_empty() && !cur_tok.is_empty() {
                    last_tok == cur_tok
                } else {
                    last_at > 0 && self.now.saturating_sub(last_at) < TRIAGE_END_COOLDOWN
                };
                if same {
                    return Step::none();
                }
            }
        }
        let uri = ref_uri("thread", th);
        let head_line = if title.trim().is_empty() {
            format!("Thread {state}: {uri}")
        } else {
            format!("Thread {state}: {} ({uri})", title.trim())
        };
        let detail = if state == "failed" && !err.is_empty() { err } else { reply };
        let text = if detail.is_empty() {
            head_line
        } else {
            format!("{head_line}\n{}", take_chars(detail, 2000))
        };
        let op = self.operational(Origin::new(&self.w.mail_addr(th), "thread", ""), &tt, &text, &format!("triage-end:{th}:{}-{}", self.now, self.seq), "fyi", vec![]);
        if state == "completed" || state == "failed" {
            let val = if cur_tok.is_empty() { self.now.to_string() } else { format!("{}:{cur_tok}", self.now) };
            let cs = vec![set(format!("triage.end.last.{th}"), &val, self.now)];
            self.replay(&cs);
            Step { cs, outs: vec![] }.cat(op)
        } else {
            op
        }
    }
    pub fn run_is(&self, th: &str) -> bool { self.private_is(th) || self.run_of(th).filter(|r| self.runs_on(&r.bot)).is_some() }
    fn run_of_any(&self, th: &str) -> Option<Run> { self.run_of(th).filter(|r| !self.private_is(&r.thread)) }

    /// Private.lost: a lane cut off before it told anyone hands its note to the owner's own agent, once;
    /// any ended private lane flushes completions that arrived while it ran into a follow-up lane.
    pub fn private_lost(&mut self, lane: &str, state: &str) -> Step {
        if !self.private_is(lane) || !["completed", "failed", "interrupted"].contains(&state) { return Step::none() }
        let bot = self.private_owner(lane);
        let mut st = if self.setting(&format!("mail.private.input.{lane}"), "").starts_with("loop:") {
            Step::none() // loops.rs: the hub closes what this lane did not
        } else if let Some(s) = self.done_lane_end(lane, state) {
            s // Done.lane.end: a done lane's digest is handled here, not handed over
        } else if state == "interrupted" || state == "failed" {
            let note = self.setting(&note_key(lane), ""); let target = self.triage_thread();
            if note.is_empty() || !self.setting(&said_key(lane), "").is_empty() || !self.setting(&handed_key(lane), "").is_empty() || target.is_empty() {
                Step::none()
            } else {
                let cs = vec![set(handed_key(lane), &self.now.to_string(), self.now)]; self.replay(&cs);
                let text = format!("[Backplane] Your private mailroom lane {lane} was cut off (provider limit, failure or restart) before it finished, so this escalation reached no one. Assess it yourself now: told_check first, tell the person only what is material and new, and keep source approvals pending.\n\n{note}");
                Step { cs, outs: vec![RouteOut::Ride { thread: target, id: format!("lost:{lane}"), text }] }
            }
        } else {
            Step::none()
        };
        if !self.has_live_done_lane(&bot) {
            let follow = self.done_flush_now(&bot);
            st = st.cat(follow);
        }
        st
    }
    /// Publication into the uberbot's conversation on behalf of `bot`, with optional structured push-notification metadata.
    pub(super) fn private_tell_as_with_push(&mut self, bot: &str, lane: &str, text: &str, key: &str, push: Option<Value>) -> Step {
        let target = self.triage_thread();
        if bot.is_empty() || target.is_empty() || !self.setting(&private_told_key(bot, key), "").is_empty() { return Step::none() }
        let msg = self.id("tell:"); let now = self.now; // Bot.told: `tell:` always shows in the chat
        let from = if lane.is_empty() { format!("bot:{bot}") } else { format!("thread:{lane}") };
        let mut posted = json!({"$":"MessagePosted","thread":target,"msg":msg,"role":"assistant","text":text,"at":now});
        if let Some(p) = push { posted["push"] = p; }
        let mut cs = vec![posted, json!({"$":"MessageFrom","thread":target,"msg":msg,"from":from,"kind":"tell-person","ref":key,"at":now}),
            set(private_told_key(bot, key), &msg, now)];
        if !lane.is_empty() { cs.push(set(said_key(lane), &msg, now)); }
        if self.policy_on("needs") || self.policy_on("settled") { cs.push(self.alert_set(&target, "note", &format!("tell-{msg}"), &crate::bots::routines::alert_text(text, 500))) }
        cs.extend(self.told_mark(&msg, key, text, "chat", bot));
        self.replay(&cs);
        let note = format!("[Backplane] Your private mailroom just told the person this in your conversation (key {key}). It is on screen in your conversation, and no phone alert went out: only your notify_person reaches their phone, so call it if they must know now. Do not repeat it otherwise, take it into account. If you have nothing to add, end with an empty reply.\n\n{text}");
        Step { cs, outs: vec![RouteOut::Note { thread: target, id: format!("told:{msg}"), text: note }] }
    }
    /// Mail.failure: the journal refused a report for the owner: an explicit delivery failure reaches its back office; nothing claims it was filed
    pub fn mail_failure(&mut self, body: &Body, why: &str) -> Step {
        let Some(bot) = body.mail.to.strip_prefix("bot:").map(str::to_string).filter(|b| self.triage_owner(b)) else { return Step::none() };
        let input = format!("delivery-failed:{}", body.mail.id); let fresh = self.setting(&Self::triage_key(&bot, &input), "").is_empty();
        let text = format!("Internal mail delivery FAILED; do not claim this report was filed or handled. Review the original source; its work/approval is unchanged. Do not repeat source actions.\n{}\nFailure: {why}", self.source(&body.conv));
        self.triage_send(fresh, &bot, &body.mail.conv, &text, &input)
    }
    /// Run.recover.one: a live run the restart cut: settled, the bot's mail says so, and with the carry on its input goes on as an unresolved one
    pub fn run_recover(&mut self, r: &Run, carry: bool) -> Step {
        let now = self.now; let cs = vec![json!({"$":"ThreadSettled","id":r.thread,"manual":false,"at":now})]; self.replay(&cs);
        let msg = crate::agents::lines::hub_id(&format!("run-restart-{}", r.thread), now, self.seq);
        let filed = RouteOut::File { o: Origin::new("backplane", "system", &format!("system:{}", r.bot)), addr: format!("bot:{}", r.bot), text: format!("run {} was cut off by a restart", r.thread), msg, want: String::new(), after: vec![], conv: String::new() };
        let st = Step { cs, outs: vec![filed] };
        if carry { let rest = self.unresolved(r); st.cat(rest) } else { st }
    }
}

#[test]
fn a_version_after_a_long_prefix_still_reaches_the_coordinator() {
    let mut w = crate::bots::world::World::default();
    w.apply("BotSet", &json!({"id":"ub","name":"Coordinator","thread":"front"}));
    let mut f = super::route::Facts::default();
    f.set.insert("uber.bot".into(), "ub".into());
    let mut c = Ctx::new(&w, &f, 100, 0);
    for (input, version, rides) in [("a", 1, 1), ("b", 2, 1), ("c", 2, 0)] {
        c.replay(&[json!({"$":"RunSet","thread":input,"bot":"ub","conv":"conv","mail":input}),
            set(format!("run.bound.{input}"), input, 100)]);
        let key = format!("{}-{version}", "板".repeat(200));
        let step = c.run_escalate_topic(true, "ub", "conv", "bot", "ready", &key);
        assert_eq!(step.outs.len(), rides, "{input}");
    }
}
