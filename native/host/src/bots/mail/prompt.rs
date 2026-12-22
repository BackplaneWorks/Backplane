//! What a bot's agent is told: who it is, how it works, the uberbot's part, a triage run's and a back office's role, and the memory a turn starts
//! with. The words are generated from source (prompt_text.rs).
use super::{escalate::PRIVATE_BRIEF, prompt_text as T, route::{mem_block, pref_block, ref_uri, triage_audit_from_settings, triage_context_from, Ctx}};
use crate::bots::{clock::Zones, rpc::Bots, sched_text::zone_source, world::{Bot, Mem, World}};
use std::sync::Arc;

/// Bots.prompt.k
fn identity_from(settings: &crate::ckpt::DiskMap, is_uber: bool, b: &Bot, home: &str, tier: crate::agents::tier::ModelTier) -> String {
    let z = Zones { settings }; let h = T::HEAD;
    let persona = if b.persona.is_empty() { String::new() } else { format!("{}{}{}", T::PERSONA[0], b.persona, T::PERSONA[1]) };
    let focus_on = is_uber && settings.get(crate::bots::focus::SETTING_ENABLED).as_deref() == Some("on");
    let routing = if is_uber {
        "\nA person's ~machine assigns execution. Follow machine_route in <references> for thread_launch and each relevant swarm_create member. Use the link in machine_route, omit machine only if local=true, resolve %project on that target and honor &provider/model there. If the target is unclear or offline, clarify or report the blocker. Never silently switch machines.\n"
    } else { "" };
    if tier.is_frontier() {
        let k = T::WORK_FRONTIER;
        let uber = if is_uber { T::UBER_FRONTIER } else { "" };
        let focus_charter = if focus_on { T::FOCUS_FRONTIER } else { "" };
        return format!("{}{}{}{}{home}/{}{}{persona}{}{}{}{}{}{}{}{uber}{routing}{focus_charter}",
            h[0], b.name, h[1], h[2], b.id, h[3], k[0], crate::bots::gate::LIMITS.chatter, k[1], z.person(), k[2], zone_source(&z), k[3]);
    }
    let k = T::WORK;
    let uber = if is_uber { T::UBER } else { "" };
    let focus_charter = if focus_on {
        "\n\n## Executive Focus (Chief of Staff)\nExecutive Focus is enabled. Keep at most 3–5 active Focus Pillars (`focus_set_pillar`), stage high-leverage decisions (`focus_stage_decision`) with clear context and 1-click actions, track open commitments (`focus_track_commitment`), and publish concise Morning Briefs and End-of-Day Sweeps (`focus_publish_brief`) using live state (`focus_snapshot`). Stay silent during active creative bursts. Hard guardrails: NEVER auto-send emails or external calendar invites — always stage them for explicit 1-click human approval; personal solo calendar blocks (`focus_calendar_block`, zero external attendees) are autonomous only when `focus.solo_calendar=on`."
    } else {
        ""
    };
    format!("{}{}{}{}{home}/{}{}{persona}{}{}{}{}{}{}{}{uber}{routing}{focus_charter}", h[0], b.name, h[1], h[2], b.id, h[3], k[0], crate::bots::gate::LIMITS.chatter, k[1], z.person(), k[2], zone_source(&z), k[3])
}

fn identity(w: &World, b: &Bot, home: &str, tier: crate::agents::tier::ModelTier) -> String {
    identity_from(&w.settings, w.uber_is(&b.id), b, home, tier)
}
impl<'a> Ctx<'a> {
    /// Bots.prompt.for (standard tier)
    pub fn bot_prompt(&self, thread: &str, home: &str) -> String {
        self.bot_prompt_for_tier(thread, home, crate::agents::tier::ModelTier::Standard)
    }
    /// Bots.prompt.for with model-tier awareness
    pub fn bot_prompt_for_tier(&self, thread: &str, home: &str, tier: crate::agents::tier::ModelTier) -> String {
        let bot = self.w.run_bot(thread).cloned();
        let who = |b: &Option<Bot>| b.as_ref().map_or(String::new(), |b| identity(self.w, b, home, tier));
        if self.w.private_is(thread) {
            let brief = if tier.is_frontier() { T::PRIVATE_BRIEF_FRONTIER } else { PRIVATE_BRIEF };
            return format!("{}{brief}", who(&bot));
        }
        if self.w.triage_is(thread) {
            let run = if tier.is_frontier() { &T::RUN_FRONTIER } else { &T::RUN };
            return format!("{}{}{}{}\n", run[0], ref_uri("thread", &self.w.triage_thread()), run[1], super::route::EVIDENCE_TOOLS);
        }
        who(&bot)
    }
}
/// Bots.turn.k: the memory a turn of a bot's thread starts with (the words of the message pick the memories)
pub fn memory(w: &World, thread: &str, text: &str, now: u64) -> String {
    let Some(b) = w.run_bot(thread) else { return String::new() };
    let ms: Vec<_> = w.mems.values().filter(|m| m.bot == b.id).collect(); mem_block(&ms, text, now)
}
impl Bots {
    /// Bots.prompt (the language line is the base prompt's, once)
    pub(crate) async fn bot_prompt(self: &Arc<Self>, thread: &str) -> String {
        self.bot_prompt_for_tier(thread, crate::agents::tier::ModelTier::Standard).await
    }
    pub(crate) async fn bot_prompt_for_tier(self: &Arc<Self>, thread: &str, tier: crate::agents::tier::ModelTier) -> String {
        if !self.is_bot_thread(thread) { return String::new() }
        // Only stable identity and instructions belong before the chat prefix.
        let (settings, bot, is_uber, private, triage, triage_thread) = {
            let w = self.world_read().await;
            let bot = w.run_bot(thread).cloned();
            let is_uber = bot.as_ref().is_some_and(|b| w.uber_is(&b.id));
            (w.settings.clone(), bot, is_uber, w.private_is(thread), w.triage_is(thread), w.triage_thread())
        };
        let home = crate::bots::relocate::root(&self.hub.cfg.home).to_string_lossy().to_string();
        let who = || bot.as_ref().map_or(String::new(), |b| identity_from(&settings, is_uber, b, &home, tier));
        if private {
            let brief = if tier.is_frontier() { T::PRIVATE_BRIEF_FRONTIER } else { PRIVATE_BRIEF };
            return format!("{}{brief}", who());
        }
        if triage {
            let run = if tier.is_frontier() { &T::RUN_FRONTIER } else { &T::RUN };
            return format!("{}{}{}{}\n", run[0], ref_uri("thread", &triage_thread), run[1], super::route::EVIDENCE_TOOLS);
        }
        who()
    }

    pub(super) async fn turn_context(&self, thread: &str, text: &str, now: u64) -> String {
        let (mems, chat, private, settings, owner, owner_thread, projects) = {
            let w = self.world_read().await;
            let Some(bot) = w.run_bot(thread) else { return String::new() };
            let private = w.private_is(thread);
            let owner = if private { w.private_owner(thread) } else { bot.id.clone() };
            let owner_thread = w.bots.get(&owner).map(|b| b.thread.clone()).unwrap_or_default();
            let ms: Vec<Mem> = w.mems.values().filter(|m| m.bot == owner).cloned().collect();
            (ms, w.triage_thread() == thread, private, w.settings.clone(), owner, owner_thread, w.projects.clone())
        };
        let mut project = self.hub.model().await.threads.get(thread).map(|t| t.project.clone()).unwrap_or_default();
        // A coordinator thread has no project of its own. Only bind a unique,
        // explicit project reference, never guess from the latest activity.
        if project.is_empty() {
            let words = text.to_lowercase();
            let mut matches = projects.iter().filter(|(id, (name,_,removed))| !removed &&
                [id.as_str(), name.as_str()].iter().any(|s| {
                    let s = s.to_lowercase();
                    !s.is_empty() && words.match_indices(&s).any(|(i,_)|
                        !words[..i].ends_with(char::is_alphanumeric) && !words[i+s.len()..].starts_with(char::is_alphanumeric))
                }));
            if let Some((id,_)) = matches.next() { if matches.next().is_none() { project = id.clone(); } }
        }
        let name = projects.get(&project).map_or("", |p| p.0.as_str());
        let refs: Vec<_> = mems.iter().collect();
        let memory = crate::bots::memory::block(&refs, text, now, &project, name);
        let index = if chat || private { self.project_index(now).await } else { String::new() };
        let mut context = String::new();
        if chat || private {
            let audit = triage_audit_from_settings(&settings, &owner);
            if private {
                let snap = self.hub.model().await.thread_ents_snap(&owner_thread, 0);
                let recent = crate::model::Model::hydrate_page(&self.hub.store, snap.resolve().page_picks(0,32))
                    .map(|p| p.rows.into_iter().filter(|r| r.kind == "msg" && r.thread == owner_thread).map(|r| r.text).collect::<Vec<_>>()).unwrap_or_default();
                context = triage_context_from(&owner_thread, &recent, &audit) + &pref_block(&refs);
            } else if !audit.trim().is_empty() {
                context = format!("{}{}{}", T::ASSESS[0], audit.chars().take(8000).collect::<String>(), T::ASSESS[1]);
            }
        }
        [memory, index, context].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("\n\n")
    }
}
