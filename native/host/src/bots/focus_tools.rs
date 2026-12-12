//! Uberbot MCP tools, client RPCs (`focus.*`), and activity-driven tick for Executive Focus.
use super::focus::{
    self, analyze_rhythm, build_view_payload, check_staged_action_autonomous, day_key_for,
    decay_candidates, evaluate_autonomy, synthesize_brief_event, ActionKind, AutonomyDecision,
    FocusSettings, MAX_ACTIVE_PILLARS, SETTING_ENABLED, SETTING_RHYTHM, SETTING_SOLO_CALENDAR,
};
use super::rpc::{now_s, Bots};
use crate::agents::mcp::ToolSet;
use crate::api::{Caller, Fut, RpcHandler};
use crate::hub::Hub;
use serde_json::{json, Value};
use std::sync::{Arc, Weak};

pub const TOOL_NAMES: [&str; 6] = [
    "focus_snapshot",
    "focus_set_pillar",
    "focus_stage_decision",
    "focus_track_commitment",
    "focus_publish_brief",
    "focus_calendar_block",
];

fn prop(ty: &str, d: &str) -> Value { json!({"type": ty, "description": d}) }
fn arr_str(d: &str) -> Value { json!({"type": "array", "items": {"type": "string"}, "description": d}) }
fn def(name: &str, d: &str, props: Value, req: &[&str]) -> Value {
    json!({"name": name, "description": d, "inputSchema": {"type": "object", "properties": props, "required": req}})
}
fn gs<'a>(v: &'a Value, k: &str) -> &'a str { v.get(k).and_then(Value::as_str).unwrap_or("") }
fn gn(v: &Value, k: &str) -> u64 { v.get(k).and_then(Value::as_u64).unwrap_or(0) }
fn ok(id: &Value, body: Value) -> Value { json!({"t": "reply", "id": id, "ok": true, "result": body}) }
fn err(id: &Value, msg: &str) -> Value { json!({"t": "reply", "id": id, "ok": false, "error": msg}) }

pub fn tool_defs() -> Vec<Value> {
    vec![
        def(
            "focus_snapshot",
            "Read the current Executive Focus state: North Star pillars, Decisions Waiting on You, Commitment & Drifting Radar, activity rhythm, and latest Morning Brief / End-of-Day Sweep.",
            json!({}),
            &[],
        ),
        def(
            "focus_set_pillar",
            "Create, update, or deactivate a North Star Focus Pillar (max 5 active pillars). Map projects to keep strategic focus clear.",
            json!({
                "id": prop("string", "Pillar id (omit to create a new pillar)."),
                "title": prop("string", "Short strategic pillar title."),
                "detail": prop("string", "1-line outcome or success criterion."),
                "projects": arr_str("Project ids mapped to this pillar."),
                "rank": prop("number", "Display order 1..5."),
                "active": prop("boolean", "true to keep active, false to archive.")
            }),
            &["title"],
        ),
        def(
            "focus_stage_decision",
            "Stage a Decision Waiting on You (fab hold, email reply draft, external calendar invite, PR approval, design sign-off) with prepared 1-click actions. Guardrail: emails and external calendar invites are ALWAYS staged here and NEVER auto-sent.",
            json!({
                "id": prop("string", "Decision id (omit to create a new decision)."),
                "title": prop("string", "Crisp decision title."),
                "context": prop("string", "Concise 1-2 sentence context for 5-second executive judgment."),
                "kind": prop("string", "fab_hold | email_draft | calendar_invite | pr_approval | design_signoff | general"),
                "deadline_at": prop("number", "Unix timestamp (seconds) for the deadline, or 0."),
                "pillar_id": prop("string", "Optional Focus Pillar id."),
                "thread_id": prop("string", "Optional related thread id."),
                "project_id": prop("string", "Optional related project id."),
                "staged_action": json!({"type": "object", "description": "Prepared 1-click payload (e.g. {type:'email_draft', to, subject, body} or {type:'delegate_thread', project, prompt})."})
            }),
            &["title", "kind"],
        ),
        def(
            "focus_track_commitment",
            "Track a commitment or pending project item for the Drifting / Pending Radar.",
            json!({
                "id": prop("string", "Commitment id (omit to create)."),
                "title": prop("string", "What was committed or is pending."),
                "context": prop("string", "Short context or blocker."),
                "owner": prop("string", "Person or team waiting."),
                "project_id": prop("string", "Optional project id."),
                "thread_id": prop("string", "Optional thread id."),
                "pillar_id": prop("string", "Optional pillar id."),
                "due_at": prop("number", "Unix timestamp (seconds), or 0."),
                "status": prop("string", "open | resumed | delegated | parked | archived | done")
            }),
            &["title"],
        ),
        def(
            "focus_publish_brief",
            "Publish a Morning Brief ('morning') or End-of-Day Sweep & Overnight Handoff ('eod') to the Focus view.",
            json!({
                "kind": prop("string", "morning | eod"),
                "summary": prop("string", "1-2 line executive summary."),
                "top_movers": json!({"type": "array", "description": "Morning Brief: top 3 needle-movers [{title, detail, kind}]."}),
                "meeting_prep": json!({"type": "array", "description": "Morning Brief: calendar/meeting prep items [{title, note}]."}),
                "shipped": json!({"type": "array", "description": "EOD Sweep: what actually shipped today [{title, project}]."}),
                "loose_commitments": json!({"type": "array", "description": "EOD Sweep: loose commitments captured [{title, owner}]."}),
                "overnight_proposals": json!({"type": "array", "description": "EOD Sweep: autonomous overnight tasks [{id, title, project, prompt}]."})
            }),
            &["kind", "summary"],
        ),
        def(
            "focus_calendar_block",
            "Schedule a personal solo focus calendar block (ZERO external attendees). Hard guardrail: any external attendee is rejected and staged as a 1-click Decision instead; solo blocks require focus.solo_calendar=on.",
            json!({
                "summary": prop("string", "Focus block title."),
                "start": prop("string", "Start RFC 3339 timestamp."),
                "end": prop("string", "End RFC 3339 timestamp."),
                "attendees": arr_str("Attendee emails (must be empty or owner-only for autonomous execution)."),
                "owner_email": prop("string", "Optional owner email address.")
            }),
            &["summary", "start", "end"],
        ),
    ]
}

pub struct FocusTools(pub Weak<Bots>);

impl ToolSet for FocusTools {
    fn list(&self, thread: &str) -> Vec<Value> {
        let Some(b) = self.0.upgrade() else { return vec![] };
        if !b.is_focus_uber_thread(thread) {
            return vec![];
        }
        tool_defs()
    }

    fn owns(&self, name: &str) -> bool {
        TOOL_NAMES.contains(&name)
    }

    fn call<'a>(&'a self, thread: &'a str, name: &'a str, args: &'a Value) -> Fut<'a, (bool, Value)> {
        Box::pin(async move {
            let Some(b) = self.0.upgrade() else {
                return (false, Value::String("error: bots lane not running".into()));
            };
            b.focus_tool_call(thread, name, args).await
        })
    }
}

fn with_state<R>(hub: &Arc<Hub>, f: impl FnOnce(&crate::state::State) -> R) -> R {
    let mut f = Some(f);
    if let Some(r) = crate::statehost::with_state_of(hub, |st| (f.take().unwrap())(st)) {
        return r;
    }
    let empty = crate::state::State::default();
    (f.take().unwrap())(&empty)
}

/// Computes local timezone offset in seconds east of UTC from hub settings (`person.tz` / `tz.machine`).
pub fn tz_offset_for_state(st: &crate::state::State, now: u64) -> i64 {
    let tz = st
        .settings
        .get("person.tz")
        .or_else(|| st.settings.get("person.tz.device"))
        .or_else(|| st.settings.get("tz.machine"))
        .map(String::as_str)
        .unwrap_or("");
    if tz.is_empty() {
        return 0;
    }
    if let Some(rule_str) = st.settings.get(&format!("tz.rule.{tz}")) {
        if let Some(rule) = super::clock::TzRule::parse(rule_str) {
            return rule.off(now).off;
        }
    }
    0
}

impl Bots {
    /// True when `thread` belongs to the Uberbot AND Executive Focus is opted-in.
    pub fn is_focus_uber_thread(&self, thread: &str) -> bool {
        if !self.is_bot_thread(thread) {
            return false;
        }
        // Check cached focus enabled flag via hub model without blocking async mutex (fail-closed on contention).
        let Some(bot_id) = self.thread_bot(thread) else { return false };
        let Ok(w) = self.world_try_lock() else { return false };
        w.uber_is(&bot_id) && w.setting(SETTING_ENABLED, "off") == "on"
    }

    pub async fn focus_tool_call(&self, thread: &str, name: &str, args: &Value) -> (bool, Value) {
        let now = now_s();
        let w = self.world_read().await;
        let Some(bot) = w.run_bot(thread) else {
            return (false, Value::String("error: focus tools are only available to the Uberbot".into()));
        };
        if !w.uber_is(&bot.id) {
            return (false, Value::String("error: Executive Focus is a native extension of the Uberbot".into()));
        }
        let settings = {
            let e = w.setting(SETTING_ENABLED, "off");
            let s = w.setting(SETTING_SOLO_CALENDAR, "off");
            let r = w.setting(SETTING_RHYTHM, "adaptive");
            FocusSettings::from_lookup(|k| match k {
                SETTING_ENABLED => Some(e.as_str()),
                SETTING_SOLO_CALENDAR => Some(s.as_str()),
                SETTING_RHYTHM => Some(r.as_str()),
                _ => None,
            })
        };
        if !settings.enabled {
            return (false, Value::String("error: Executive Focus is disabled. The person can enable it in Settings → Agents → Executive Focus.".into()));
        }
        drop(w);

        match name {
            "focus_snapshot" => {
                let focus_snap = { self.world_read().await.focus.clone() };
                let snap = with_state(&self.hub, |st| {
                    let tz = tz_offset_for_state(st, now);
                    build_view_payload(&focus_snap, st, now, tz)
                });
                (true, snap)
            }
            "focus_set_pillar" => {
                let title = gs(args, "title").trim();
                if title.is_empty() {
                    return (false, Value::String("error: title is required".into()));
                }
                let active = args.get("active").and_then(Value::as_bool).unwrap_or(true);
                let _tx = self.tx_lock().await;
                let w = self.world_read().await;
                let id = {
                    let given = gs(args, "id").trim();
                    if given.is_empty() { self.id("fp", now) } else { given.to_string() }
                };
                let existing_active = w.focus.pillars.get(&id).map(|p| p.active).unwrap_or(false);
                if active && !existing_active && w.focus.active_pillars().len() >= MAX_ACTIVE_PILLARS {
                    return (
                        false,
                        Value::String(format!("error: at most {MAX_ACTIVE_PILLARS} active Focus Pillars are allowed; deactivate one first")),
                    );
                }
                let rank = gn(args, "rank");
                let ev = json!({
                    "$": "FocusPillarSet",
                    "id": id,
                    "title": title,
                    "detail": gs(args, "detail").trim(),
                    "projects": args.get("projects").cloned().unwrap_or_else(|| json!([])),
                    "rank": if rank == 0 { (w.focus.active_pillars().len() as u64 + 1).min(MAX_ACTIVE_PILLARS as u64) } else { rank },
                    "active": active,
                    "at": now,
                });
                drop(w);
                match self.hub.commit(&ev).await {
                    Ok(_) => (true, json!({"ok": true, "id": id})),
                    Err(e) => (false, Value::String(format!("error: {e:#}"))),
                }
            }
            "focus_stage_decision" => {
                let title = gs(args, "title").trim();
                let kind = gs(args, "kind").trim();
                if title.is_empty() || kind.is_empty() {
                    return (false, Value::String("error: title and kind are required".into()));
                }
                let id = {
                    let given = gs(args, "id").trim();
                    if given.is_empty() { self.id("fd", now) } else { given.to_string() }
                };
                let staged = args.get("staged_action").cloned().unwrap_or(Value::Null);
                let decision_check = check_staged_action_autonomous(&staged, &settings, None);
                let ev = json!({
                    "$": "FocusDecisionSet",
                    "id": id,
                    "title": title,
                    "context": gs(args, "context").trim(),
                    "kind": kind,
                    "deadline_at": gn(args, "deadline_at"),
                    "pillar_id": gs(args, "pillar_id").trim(),
                    "thread_id": gs(args, "thread_id").trim(),
                    "project_id": gs(args, "project_id").trim(),
                    "staged_action": staged,
                    "status": "pending",
                    "created_at": now,
                    "at": now,
                });
                match self.hub.commit(&ev).await {
                    Ok(_) => (
                        true,
                        json!({
                            "ok": true,
                            "id": id,
                            "staged": true,
                            "requiresHumanApproval": matches!(decision_check, AutonomyDecision::RequireExplicitApproval { .. }),
                            "guardrail": focus::guardrail_note_for_kind(kind, &ev["staged_action"]),
                        }),
                    ),
                    Err(e) => (false, Value::String(format!("error: {e:#}"))),
                }
            }
            "focus_track_commitment" => {
                let title = gs(args, "title").trim();
                if title.is_empty() {
                    return (false, Value::String("error: title is required".into()));
                }
                let id = {
                    let given = gs(args, "id").trim();
                    if given.is_empty() { self.id("fc", now) } else { given.to_string() }
                };
                let status = {
                    let s = gs(args, "status").trim();
                    if s.is_empty() { "open" } else { s }
                };
                let ev = json!({
                    "$": "FocusCommitmentSet",
                    "id": id,
                    "title": title,
                    "context": gs(args, "context").trim(),
                    "owner": gs(args, "owner").trim(),
                    "project_id": gs(args, "project_id").trim(),
                    "thread_id": gs(args, "thread_id").trim(),
                    "pillar_id": gs(args, "pillar_id").trim(),
                    "due_at": gn(args, "due_at"),
                    "status": status,
                    "last_activity_at": now,
                    "created_at": now,
                    "at": now,
                });
                match self.hub.commit(&ev).await {
                    Ok(_) => (true, json!({"ok": true, "id": id})),
                    Err(e) => (false, Value::String(format!("error: {e:#}"))),
                }
            }
            "focus_publish_brief" => {
                let kind = gs(args, "kind").trim();
                if !matches!(kind, "morning" | "eod" | "decay") {
                    return (false, Value::String("error: kind must be morning, eod, or decay".into()));
                }
                let day_key = with_state(&self.hub, |st| {
                    let tz = tz_offset_for_state(st, now);
                    day_key_for(now, tz)
                });
                let id = self.id("fb", now);
                let ev = json!({
                    "$": "FocusBriefLogged",
                    "id": id,
                    "kind": kind,
                    "day_key": day_key,
                    "summary": gs(args, "summary").trim(),
                    "top_movers": args.get("top_movers").cloned().unwrap_or_else(|| json!([])),
                    "meeting_prep": args.get("meeting_prep").cloned().unwrap_or_else(|| json!([])),
                    "shipped": args.get("shipped").cloned().unwrap_or_else(|| json!([])),
                    "loose_commitments": args.get("loose_commitments").cloned().unwrap_or_else(|| json!([])),
                    "overnight_proposals": args.get("overnight_proposals").cloned().unwrap_or_else(|| json!([])),
                    "at": now,
                });
                match self.hub.commit(&ev).await {
                    Ok(_) => (true, json!({"ok": true, "id": id, "kind": kind, "dayKey": day_key})),
                    Err(e) => (false, Value::String(format!("error: {e:#}"))),
                }
            }
            "focus_calendar_block" => {
                let summary = gs(args, "summary").trim().to_string();
                let start = gs(args, "start").trim().to_string();
                let end = gs(args, "end").trim().to_string();
                if summary.is_empty() || start.is_empty() || end.is_empty() {
                    return (false, Value::String("error: summary, start, and end are required".into()));
                }
                let attendees: Vec<String> = args
                    .get("attendees")
                    .and_then(Value::as_array)
                    .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect())
                    .unwrap_or_default();
                let owner_email = {
                    let o = gs(args, "owner_email").trim();
                    if o.is_empty() { None } else { Some(o.to_string()) }
                };
                match evaluate_autonomy(
                    &ActionKind::CalendarCreate {
                        summary: summary.clone(),
                        attendees: attendees.clone(),
                        owner_email,
                    },
                    &settings,
                ) {
                    AutonomyDecision::AllowedAutonomous => {
                        // Solo block with zero external attendees AND explicit opt-in enabled: persist event.
                        let id = self.id("cb", now);
                        let ev = json!({
                            "$": "FocusCalendarBlockLogged",
                            "id": id,
                            "summary": summary,
                            "start": start,
                            "end": end,
                            "status": "scheduled",
                            "at": now,
                        });
                        match self.hub.commit(&ev).await {
                            Ok(_) => (true, json!({
                                "ok": true,
                                "id": id,
                                "autonomous": true,
                                "persisted": true,
                                "summary": summary,
                                "start": start,
                                "end": end,
                                "attendees": []
                            })),
                            Err(e) => (false, Value::String(format!("error: failed to persist calendar block: {e:#}"))),
                        }
                    }
                    AutonomyDecision::RequireExplicitApproval { reason, guardrail_code } => {
                        // Guardrail enforced: automatically stage as a Decision Waiting on You instead!
                        let id = self.id("fd", now);
                        let ev = json!({
                            "$": "FocusDecisionSet",
                            "id": id,
                            "title": summary,
                            "context": format!("{reason} ({start} → {end})"),
                            "kind": "calendar_invite",
                            "deadline_at": 0,
                            "staged_action": {
                                "type": "calendar_invite",
                                "summary": summary,
                                "start": start,
                                "end": end,
                                "attendees": attendees,
                            },
                            "status": "pending",
                            "created_at": now,
                            "at": now,
                        });
                        let _ = self.hub.commit(&ev).await;
                        (
                            false,
                            Value::String(format!(
                                "error: guardrail [{guardrail_code}]: {reason} Staged as decision {id} for 1-click human approval."
                            )),
                        )
                    }
                }
            }
            _ => (false, Value::String(format!("error: unknown focus tool {name}"))),
        }
    }

    /// Activity-driven proactive Chief-of-Staff tick (called from `Bots::start_ticker`).
    /// Strictly silent when `focus.enabled != "on"` or `focus.rhythm == "manual"` or during creative bursts.
    pub async fn focus_tick(&self, now: u64) {
        if crate::copy::on() || crate::guard::safe() {
            return;
        }
        let (settings, uber_thread, focus_snap) = {
            let w = self.world_read().await;
            let settings = {
                let e = w.setting(SETTING_ENABLED, "off");
                let s = w.setting(SETTING_SOLO_CALENDAR, "off");
                let r = w.setting(SETTING_RHYTHM, "adaptive");
                FocusSettings::from_lookup(|k| match k {
                    SETTING_ENABLED => Some(e.as_str()),
                    SETTING_SOLO_CALENDAR => Some(s.as_str()),
                    SETTING_RHYTHM => Some(r.as_str()),
                    _ => None,
                })
            };
            if !settings.is_adaptive() || !w.holder_me() {
                return;
            }
            (settings, w.triage_thread(), w.focus.clone())
        };
        let (urgent_d, stale_c) = decay_candidates(&focus_snap, now);
        let (rhythm, tb_decay_n, morning_ev, eod_ev) = with_state(&self.hub, |st| {
            let tz = tz_offset_for_state(st, now);
            let tb_decay = focus::task_board_decay_ids(st, now, tz);
            let has_decay = !urgent_d.is_empty() || !stale_c.is_empty() || !tb_decay.is_empty();
            let r = analyze_rhythm(&focus_snap, &settings, now, tz, has_decay);
            let m = if r.morning_brief_due {
                Some(synthesize_brief_event(self.id("fb", now), "morning", &focus_snap, st, now, tz))
            } else {
                None
            };
            let e = if !r.morning_brief_due && r.eod_sweep_due {
                Some(synthesize_brief_event(self.id("fb", now), "eod", &focus_snap, st, now, tz))
            } else {
                None
            };
            (r, tb_decay.len(), m, e)
        });

        if let Some(ev) = morning_ev {
            if self.hub.commit(&ev).await.is_ok() && !uber_thread.is_empty() {
                let msg_id = self.id("m", now);
                let _ = self.inbox.deliver_system_idle(
                    &uber_thread,
                    &msg_id,
                    "[focus:morning] Activity started for today. A Morning Brief was synthesized from live workspace state. Review with focus_snapshot and refine if needed; never auto-send emails or external calendar invites.",
                ).await;
            }
            return;
        }

        if let Some(ev) = eod_ev {
            if self.hub.commit(&ev).await.is_ok() && !uber_thread.is_empty() {
                let msg_id = self.id("m", now);
                let _ = self.inbox.deliver_system_idle(
                    &uber_thread,
                    &msg_id,
                    "[focus:eod] Wind-down rhythm detected. An End-of-Day Sweep & Overnight Handoff was synthesized. Review with focus_snapshot and stage any loose commitments or overnight proposals; never auto-send emails or external calendar invites.",
                ).await;
            }
            return;
        }

        if rhythm.decay_due {
            let id = self.id("fb", now);
            let ev = json!({
                "$": "FocusBriefLogged",
                "id": id,
                "kind": "decay",
                "day_key": rhythm.day_key,
                "summary": format!(
                    "{} urgent decision(s), {} stale commitment(s), {} task board item(s) surfaced calmly.",
                    urgent_d.len(),
                    stale_c.len(),
                    tb_decay_n
                ),
                "at": now,
            });
            let _ = self.hub.commit(&ev).await;
        }
    }
}

/// Client-facing RPC handler for GPUI, Web, iOS, and Android.
pub struct FocusRpc(pub Arc<Bots>);

impl RpcHandler for FocusRpc {
    fn methods(&self) -> &'static [&'static str] {
        &[
            "focus.get",
            "focus.decision.act",
            "focus.radar.act",
            "focus.brief.generate",
            "focus.overnight.launch",
            "focus.pillar.save",
            "focus.setting.set",
        ]
    }

    fn call<'a>(
        &'a self,
        hub: &'a Arc<Hub>,
        _who: &'a Caller,
        id: &'a Value,
        method: &'a str,
        p: &'a Value,
    ) -> Fut<'a, Vec<Value>> {
        Box::pin(async move {
            let now = now_s();
            match method {
                "focus.get" => {
                    let focus_snap = { self.0.world_read().await.focus.clone() };
                    let snap = with_state(hub, |st| {
                        let tz = tz_offset_for_state(st, now);
                        build_view_payload(&focus_snap, st, now, tz)
                    });
                    vec![ok(id, snap)]
                }
                "focus.decision.act" => {
                    let did = gs(p, "id").trim().to_string();
                    let action = gs(p, "action").trim().to_string();
                    if did.is_empty() || !matches!(action.as_str(), "approve" | "delegate" | "snooze" | "drop" | "reopen") {
                        return vec![err(id, "id and valid action (approve|delegate|snooze|drop) required")];
                    }
                    let expected_rev = gn(p, "expectedRev");
                    let w = self.0.world_read().await;
                    if w.setting(SETTING_ENABLED, "off") != "on" {
                        return vec![err(id, "Executive Focus is disabled")];
                    }
                    let Some(dec) = w.focus.decisions.get(&did).cloned() else {
                        return vec![err(id, "decision not found")];
                    };
                    if expected_rev > 0 && dec.rev != expected_rev {
                        return vec![err(id, "stale decision revision; refresh and retry")];
                    }
                    if action != "reopen" && !dec.is_open_at(now) {
                        return vec![err(id, "decision has already been acted on")];
                    }
                    let uber_thread = w.triage_thread();
                    drop(w);

                    let snooze_until = if action == "snooze" {
                        let hrs = gn(p, "snoozeHours").clamp(1, 168);
                        let hrs = if hrs == 0 { 4 } else { hrs };
                        now + hrs * 3600
                    } else {
                        0
                    };

                    // If delegating (or approving a delegate_thread staged action), launch a real background thread.
                    let mut delegated_thread = String::new();
                    let should_launch = action == "delegate"
                        || (action == "approve" && dec.staged_action["type"].as_str() == Some("delegate_thread"));
                    if should_launch {
                        let proj = dec.staged_action["project"]
                            .as_str()
                            .filter(|s| !s.is_empty())
                            .unwrap_or(&dec.project_id);
                        if proj.is_empty() {
                            return vec![err(id, "cannot delegate decision without a target project")];
                        }
                        let prompt = dec.staged_action["prompt"]
                            .as_str()
                            .filter(|s| !s.is_empty())
                            .map(str::to_string)
                            .unwrap_or_else(|| format!("Handle delegated decision '{}': {}", dec.title, dec.context));
                        match self.0.inbox.launch(
                            &uber_thread,
                            json!({"project": proj, "title": format!("Focus: {}", dec.title), "prompt": prompt}),
                        ).await {
                            Ok(tid) => delegated_thread = tid,
                            Err(e) => return vec![err(id, &format!("failed to launch delegated thread: {e}"))],
                        }
                    }

                    let ev = json!({
                        "$": "FocusDecisionActed",
                        "id": did,
                        "action": action,
                        "note": gs(p, "note"),
                        "snooze_until": snooze_until,
                        "delegated_thread": delegated_thread,
                        "at": now,
                    });
                    if let Err(e) = hub.commit(&ev).await {
                        return vec![err(id, &format!("{e:#}"))];
                    }
                    // When the human explicitly approves an external/gated staged action, wake the Uberbot to execute it.
                    if action == "approve"
                        && !should_launch
                        && !uber_thread.is_empty()
                        && matches!(dec.kind.as_str(), "email_draft" | "calendar_invite" | "fab_hold" | "pr_approval")
                    {
                        let msg_id = self.0.id("m", now);
                        let payload = serde_json::to_string(&dec.staged_action).unwrap_or_default();
                        let _ = self.0.inbox.deliver_system_idle(
                            &uber_thread,
                            &msg_id,
                            &format!(
                                "[focus:approved] The person explicitly approved decision '{did}' ({}): '{}'. Execute the approved staged action now: {payload}",
                                dec.kind, dec.title
                            ),
                        ).await;
                    }
                    let focus_snap = { self.0.world_read().await.focus.clone() };
                    let snap = with_state(hub, |st| {
                        let tz = tz_offset_for_state(st, now);
                        build_view_payload(&focus_snap, st, now, tz)
                    });
                    vec![ok(id, snap)]
                }
                "focus.radar.act" => {
                    let rid = gs(p, "id").trim().to_string();
                    let source = gs(p, "source").trim().to_string();
                    let action = gs(p, "action").trim().to_string();
                    if rid.is_empty() || !matches!(action.as_str(), "resume" | "delegate" | "park" | "archive" | "done") {
                        return vec![err(id, "id and valid action (resume|delegate|park|archive) required")];
                    }
                    let (enabled, uber_thread, existing_commitment) = {
                        let w = self.0.world_read().await;
                        (
                            w.setting(SETTING_ENABLED, "off") == "on",
                            w.triage_thread(),
                            w.focus.commitments.get(&rid).cloned(),
                        )
                    };
                    if !enabled {
                        return vec![err(id, "Executive Focus is disabled")];
                    }
                    if source == "commitment" || !rid.contains(':') {
                        let Some(c) = existing_commitment else {
                            return vec![err(id, "commitment not found")];
                        };
                        let mut delegated_thread = String::new();
                        if action == "delegate" {
                            if c.project_id.is_empty() {
                                return vec![err(id, "cannot delegate commitment without a target project")];
                            }
                            let prompt = format!("Follow up on delegated commitment '{}': {}", c.title, c.context);
                            match self.0.inbox.launch(
                                &uber_thread,
                                json!({"project": c.project_id, "title": format!("Focus: {}", c.title), "prompt": prompt}),
                            ).await {
                                Ok(tid) => delegated_thread = tid,
                                Err(e) => return vec![err(id, &format!("failed to launch delegated thread: {e}"))],
                            }
                        }
                        let ev = json!({
                            "$": "FocusCommitmentActed",
                            "id": rid,
                            "action": action,
                            "note": gs(p, "note"),
                            "delegated_thread": delegated_thread,
                            "at": now,
                        });
                        if let Err(e) = hub.commit(&ev).await {
                            return vec![err(id, &format!("{e:#}"))];
                        }
                    } else if let Some(tb_id) = rid.strip_prefix("task_board:") {
                        let existing_item = with_state(hub, |st| {
                            st.settings
                                .get(&format!("board.{tb_id}"))
                                .and_then(|raw| serde_json::from_str::<Value>(raw).ok())
                                .map(|o| super::ledger::Item::stored(tb_id, &o))
                        });
                        let Some(mut item) = existing_item else {
                            return vec![err(id, "task board item not found")];
                        };
                        if action == "delegate" {
                            if item.project.is_empty() {
                                return vec![err(id, "cannot delegate task board item without a target project")];
                            }
                            let prompt = if item.notes.trim().is_empty() {
                                format!("Work on task board item '{}'.", item.title)
                            } else {
                                format!("Work on task board item '{}': {}", item.title, item.notes.trim())
                            };
                            if let Err(e) = self.0.inbox.launch(
                                &uber_thread,
                                json!({"project": item.project, "title": format!("Task: {}", item.title), "prompt": prompt}),
                            ).await {
                                return vec![err(id, &format!("failed to delegate task board item: {e}"))];
                            }
                            item.status = "doing".to_string();
                        } else {
                            item.status = match action.as_str() {
                                "resume" => "doing",
                                "done" => "done",
                                "archive" => "dropped",
                                "park" => "todo",
                                _ => item.status.as_str(),
                            }
                            .to_string();
                        }
                        item.updated = now;
                        item.by = "person".to_string();
                        let ev = json!({
                            "$": "SettingSet",
                            "key": format!("board.{tb_id}"),
                            "value": item.raw().to_string(),
                            "at": now,
                        });
                        if let Err(e) = hub.commit(&ev).await {
                            return vec![err(id, &format!("{e:#}"))];
                        }
                    } else if let Some(tid) = rid.strip_prefix("thread:") {
                        if action == "delegate" {
                            let (proj, title) = with_state(hub, |st| {
                                st.threads.get(tid).map(|t| (t.project.clone(), t.title.clone())).unwrap_or_default()
                            });
                            if proj.is_empty() {
                                return vec![err(id, "thread not found or has no project")];
                            }
                            if let Err(e) = self.0.inbox.launch(
                                &uber_thread,
                                json!({"project": proj, "title": format!("Follow-up: {title}"), "prompt": format!("Pick up and resolve thread '{title}' ({tid}).")}),
                            ).await {
                                return vec![err(id, &format!("failed to delegate thread: {e}"))];
                            }
                        } else {
                            let ev = match action.as_str() {
                                "archive" => json!({"$": "ThreadArchived", "id": tid, "archived": true, "at": now}),
                                "park" => json!({"$": "ThreadSettled", "id": tid, "at": now}),
                                _ => json!({"$": "ThreadUnsettled", "id": tid, "at": now}),
                            };
                            if let Err(e) = hub.commit(&ev).await {
                                return vec![err(id, &format!("{e:#}"))];
                            }
                        }
                    } else if let Some(pid) = rid.strip_prefix("project:") {
                        let (proj_title, latest_tid) = with_state(hub, |st| {
                            let title = st.projects.get(pid).map(|pr| pr.title.clone()).unwrap_or_default();
                            let tid = st.threads.iter()
                                .filter(|(_, t)| t.project == pid && !t.archived)
                                .max_by_key(|(_, t)| t.activity)
                                .map(|(tid, _)| tid.clone())
                                .unwrap_or_default();
                            (title, tid)
                        });
                        if proj_title.is_empty() {
                            return vec![err(id, "project not found")];
                        }
                        if action == "delegate" {
                            let tid = match self.0.inbox.launch(
                                &uber_thread,
                                json!({"project": pid, "title": format!("Focus: {proj_title}"), "prompt": format!("Review idle project '{proj_title}' and propose next concrete steps.")}),
                            ).await {
                                Ok(t) => t,
                                Err(e) => return vec![err(id, &format!("failed to delegate project: {e}"))],
                            };
                            let ev = json!({
                                "$": "FocusCommitmentSet",
                                "id": format!("fc-proj-{pid}"),
                                "title": format!("Follow up on {proj_title}"),
                                "project_id": pid,
                                "delegated_thread": tid,
                                "status": "delegated",
                                "last_activity_at": now,
                                "created_at": now,
                                "at": now,
                            });
                            if let Err(e) = hub.commit(&ev).await {
                                return vec![err(id, &format!("{e:#}"))];
                            }
                        } else if action == "resume" && !latest_tid.is_empty() {
                            let ev = json!({"$": "ThreadUnsettled", "id": latest_tid, "at": now});
                            if let Err(e) = hub.commit(&ev).await {
                                return vec![err(id, &format!("{e:#}"))];
                            }
                        } else {
                            let status = match action.as_str() {
                                "park" => "parked",
                                "archive" => "archived",
                                "done" => "done",
                                _ => "resumed",
                            };
                            let ev = json!({
                                "$": "FocusCommitmentSet",
                                "id": format!("fc-proj-{pid}"),
                                "title": proj_title,
                                "project_id": pid,
                                "status": status,
                                "last_activity_at": now,
                                "created_at": now,
                                "at": now,
                            });
                            if let Err(e) = hub.commit(&ev).await {
                                return vec![err(id, &format!("{e:#}"))];
                            }
                        }
                    } else {
                        return vec![err(id, "unsupported radar item id")];
                    }
                    let focus_snap = { self.0.world_read().await.focus.clone() };
                    let snap = with_state(hub, |st| {
                        let tz = tz_offset_for_state(st, now);
                        build_view_payload(&focus_snap, st, now, tz)
                    });
                    vec![ok(id, snap)]
                }
                "focus.brief.generate" => {
                    let kind = match gs(p, "kind") {
                        "eod" => "eod",
                        _ => "morning",
                    };
                    let focus_snap = {
                        let w = self.0.world_read().await;
                        if w.setting(SETTING_ENABLED, "off") != "on" {
                            return vec![err(id, "Executive Focus is disabled")];
                        }
                        w.focus.clone()
                    };
                    let bid = self.0.id("fb", now);
                    let ev = with_state(hub, |st| {
                        let tz = tz_offset_for_state(st, now);
                        synthesize_brief_event(bid, kind, &focus_snap, st, now, tz)
                    });
                    if let Err(e) = hub.commit(&ev).await {
                        return vec![err(id, &format!("{e:#}"))];
                    }
                    let focus_snap = { self.0.world_read().await.focus.clone() };
                    let snap = with_state(hub, |st| {
                        let tz = tz_offset_for_state(st, now);
                        build_view_payload(&focus_snap, st, now, tz)
                    });
                    vec![ok(id, snap)]
                }
                "focus.overnight.launch" => {
                    let brief_id = gs(p, "briefId").trim().to_string();
                    let prop_id = gs(p, "proposalId").trim().to_string();
                    if brief_id.is_empty() || prop_id.is_empty() {
                        return vec![err(id, "briefId and proposalId are required")];
                    }
                    let w = self.0.world_read().await;
                    if w.setting(SETTING_ENABLED, "off") != "on" {
                        return vec![err(id, "Executive Focus is disabled")];
                    }
                    let uber_thread = w.triage_thread();
                    let found = w.focus.briefs.iter().rev().find(|b| b.id == brief_id).and_then(|b| {
                        b.overnight_proposals.iter().find(|pr| pr["id"].as_str() == Some(&prop_id)).cloned()
                    });
                    drop(w);
                    let Some(prop_val) = found else {
                        return vec![err(id, "overnight proposal not found")];
                    };
                    let title = prop_val["title"].as_str().unwrap_or("Overnight task");
                    let proj = prop_val["project"].as_str().unwrap_or("");
                    if proj.is_empty() {
                        return vec![err(id, "overnight proposal has no target project")];
                    }
                    let prompt = prop_val["prompt"].as_str().unwrap_or(title);
                    let thread_id = match self.0.inbox.launch(
                        &uber_thread,
                        json!({"project": proj, "title": title, "prompt": prompt}),
                    ).await {
                        Ok(tid) => tid,
                        Err(e) => return vec![err(id, &format!("failed to launch overnight thread: {e}"))],
                    };
                    let ev = json!({
                        "$": "FocusOvernightLaunched",
                        "brief_id": brief_id,
                        "proposal_id": prop_id,
                        "thread_id": thread_id,
                        "at": now,
                    });
                    if let Err(e) = hub.commit(&ev).await {
                        return vec![err(id, &format!("{e:#}"))];
                    }
                    let focus_snap = { self.0.world_read().await.focus.clone() };
                    let snap = with_state(hub, |st| {
                        let tz = tz_offset_for_state(st, now);
                        build_view_payload(&focus_snap, st, now, tz)
                    });
                    vec![ok(id, snap)]
                }
                "focus.pillar.save" => {
                    let title = gs(p, "title").trim();
                    if title.is_empty() {
                        return vec![err(id, "title is required")];
                    }
                    let active = p.get("active").and_then(Value::as_bool).unwrap_or(true);
                    let w = self.0.world_read().await;
                    if w.setting(SETTING_ENABLED, "off") != "on" {
                        return vec![err(id, "Executive Focus is disabled")];
                    }
                    let pid = {
                        let given = gs(p, "id").trim();
                        if given.is_empty() { self.0.id("fp", now) } else { given.to_string() }
                    };
                    let existing_active = w.focus.pillars.get(&pid).map(|x| x.active).unwrap_or(false);
                    if active && !existing_active && w.focus.active_pillars().len() >= MAX_ACTIVE_PILLARS {
                        return vec![err(id, "at most 5 active Focus Pillars are allowed")];
                    }
                    let rank = gn(p, "rank");
                    let ev = json!({
                        "$": "FocusPillarSet",
                        "id": pid,
                        "title": title,
                        "detail": gs(p, "detail").trim(),
                        "projects": p.get("projects").cloned().unwrap_or_else(|| json!([])),
                        "rank": if rank == 0 { (w.focus.active_pillars().len() as u64 + 1).min(MAX_ACTIVE_PILLARS as u64) } else { rank },
                        "active": active,
                        "at": now,
                    });
                    drop(w);
                    if let Err(e) = hub.commit(&ev).await {
                        return vec![err(id, &format!("{e:#}"))];
                    }
                    let focus_snap = { self.0.world_read().await.focus.clone() };
                    let snap = with_state(hub, |st| {
                        let tz = tz_offset_for_state(st, now);
                        build_view_payload(&focus_snap, st, now, tz)
                    });
                    vec![ok(id, snap)]
                }
                "focus.setting.set" => {
                    let key = gs(p, "key").trim();
                    let val = gs(p, "value").trim();
                    if !matches!(key, SETTING_ENABLED | SETTING_SOLO_CALENDAR | SETTING_RHYTHM) {
                        return vec![err(id, "unsupported focus setting key")];
                    }
                    if let Err(msg) = validate_setting(key, val) {
                        return vec![err(id, msg)];
                    }
                    let ev = json!({"$": "SettingSet", "key": key, "value": val, "at": now});
                    if let Err(e) = hub.commit(&ev).await {
                        return vec![err(id, &format!("{e:#}"))];
                    }
                    let focus_snap = { self.0.world_read().await.focus.clone() };
                    let snap = with_state(hub, |st| {
                        let tz = tz_offset_for_state(st, now);
                        build_view_payload(&focus_snap, st, now, tz)
                    });
                    vec![ok(id, snap)]
                }
                _ => vec![err(id, "unknown focus method")],
            }
        })
    }
}

/// Validates Focus settings written via `setting.set`.
pub fn validate_setting(key: &str, value: &str) -> Result<(), &'static str> {
    match key {
        SETTING_ENABLED | SETTING_SOLO_CALENDAR => {
            if matches!(value, "" | "on" | "off") {
                Ok(())
            } else {
                Err("focus setting must be on or off")
            }
        }
        SETTING_RHYTHM => {
            if matches!(value, "" | "adaptive" | "manual") {
                Ok(())
            } else {
                Err("focus.rhythm must be adaptive or manual")
            }
        }
        _ => Ok(()),
    }
}
