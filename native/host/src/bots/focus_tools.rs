//! Uberbot MCP tools, client RPCs (`focus.*`), and activity-driven tick for Executive Focus.
use super::focus::{
    self, analyze_rhythm, check_staged_action_autonomous, day_key_for,
    decay_candidates, evaluate_autonomy, synthesize_brief_event, ActionKind, AutonomyDecision,
    FocusBrief, FocusCommitment, FocusSettings, FocusState, MAX_ACTIVE_PILLARS, SETTING_ENABLED,
    SETTING_RHYTHM, SETTING_SOLO_CALENDAR, STALE_IDLE_S,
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
                let snap = build_view_payload_off_lock(&self.hub, &focus_snap, now);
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
        // Avoid copying the activity history while Focus is off or manual.
        // Read settings off-lock, and decide using the same snapshot as the activity.
        {
            let raw = { self.world_read().await.settings.clone() };
            if raw.get(SETTING_ENABLED).as_deref() != Some("on") || raw.get(SETTING_RHYTHM).as_deref() == Some("manual") {
                return;
            }
        }
        let (uber_thread, focus_snap, raw_settings) = {
            let w = self.world_read().await;
            if !w.holder_me() {
                return;
            }
            (w.triage_thread(), w.focus.clone(), w.settings.clone())
        };
        let settings = {
            let e = raw_settings.get(SETTING_ENABLED).map(|s| s.into_owned()).unwrap_or_else(|| "off".to_string());
            let s = raw_settings.get(SETTING_SOLO_CALENDAR).map(|s| s.into_owned()).unwrap_or_else(|| "off".to_string());
            let r = raw_settings.get(SETTING_RHYTHM).map(|s| s.into_owned()).unwrap_or_else(|| "adaptive".to_string());
            drop(raw_settings);
            FocusSettings::from_lookup(|k| match k {
                SETTING_ENABLED => Some(e.as_str()),
                SETTING_SOLO_CALENDAR => Some(s.as_str()),
                SETTING_RHYTHM => Some(r.as_str()),
                _ => None,
            })
        };
        if !settings.is_adaptive() {
            return;
        }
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
                    let snap = build_view_payload_off_lock(hub, &focus_snap, now);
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
                    let snap = build_view_payload_off_lock(hub, &focus_snap, now);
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
                    let snap = build_view_payload_off_lock(hub, &focus_snap, now);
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
                    let snap = build_view_payload_off_lock(hub, &focus_snap, now);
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
                    let snap = build_view_payload_off_lock(hub, &focus_snap, now);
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
                    let snap = build_view_payload_off_lock(hub, &focus_snap, now);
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
                    let snap = build_view_payload_off_lock(hub, &focus_snap, now);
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

#[inline]
fn contains_ascii_icase(haystack: &str, needle_lower: &[u8]) -> bool {
    let h = haystack.as_bytes();
    let n = needle_lower.len();
    if n == 0 { return true; }
    if h.len() < n { return false; }
    h.windows(n).any(|w| w.eq_ignore_ascii_case(needle_lower))
}

#[inline]
fn is_internal_thread_fast(st: &crate::state::State, tid: &str, t: &crate::state::Thread) -> bool {
    if st.run_hidden(tid) || st.bot_threads_has(tid) || t.project.is_empty() {
        return true;
    }
    t.title.contains(" <-> ") || contains_ascii_icase(&t.title, b"private coordination")
}

fn is_internal_shipped_entry_fast(st: &crate::state::State, entry: &Value) -> bool {
    if let Some(tid) = entry["threadId"].as_str().filter(|s| !s.is_empty()) {
        if crate::state::is_mail_run_id(tid) || st.run_hidden(tid) || st.bot_threads_has(tid) {
            return true;
        }
        if let Some(t) = st.threads.get(tid) {
            if is_internal_thread_fast(st, tid, t) {
                return true;
            }
        }
    }
    let title = entry["title"].as_str().unwrap_or("");
    title.contains(" <-> ") || contains_ascii_icase(title, b"private coordination")
}

struct FastTaskBoardEntry {
    item: super::ledger::Item,
    due_at: u64,
    idle_h: u64,
    urgency: &'static str,
    reason: String,
    priority_rank: u8,
    surface_in_radar: bool,
    is_decay: bool,
}

fn fast_parse_due_day(due: &str) -> Option<u64> {
    if !super::ledger::date(due) { return None; }
    let y = due[..4].parse::<u64>().ok()?;
    let m = due[5..7].parse::<u64>().ok()?;
    let d = due[8..10].parse::<u64>().ok()?;
    Some(super::clock::days(y, m, d))
}

fn fast_due_end_of_day_ts(due_day: u64, tz_offset_s: i64) -> u64 {
    let local_end = (due_day + 1).saturating_mul(86400).saturating_sub(1);
    if tz_offset_s >= 0 {
        local_end.saturating_sub(tz_offset_s as u64)
    } else {
        local_end.saturating_add(tz_offset_s.unsigned_abs())
    }
}

fn fast_has_priority_token(s: &str) -> bool {
    if contains_ascii_icase(s, b"high priority")
        || contains_ascii_icase(s, b"high-priority")
        || s.contains("[!]")
    {
        return true;
    }
    s.split(|c: char| !c.is_ascii_alphanumeric()).any(|tok| {
        tok.eq_ignore_ascii_case("p0")
            || tok.eq_ignore_ascii_case("p1")
            || tok.eq_ignore_ascii_case("urgent")
            || tok.eq_ignore_ascii_case("critical")
            || tok.eq_ignore_ascii_case("asap")
            || tok.eq_ignore_ascii_case("blocker")
    })
}

fn fast_is_high_priority_task(item: &super::ledger::Item) -> bool {
    let first_note = item.notes.lines().next().unwrap_or("");
    fast_has_priority_token(&item.title)
        || fast_has_priority_token(&item.group)
        || fast_has_priority_token(first_note)
}

fn fast_task_board_context(item: &super::ledger::Item) -> String {
    let first_note: String = item
        .notes
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("")
        .chars()
        .take(160)
        .collect();
    match (!item.group.is_empty(), !first_note.is_empty()) {
        (true, true) => format!("{} · {}", item.group, first_note),
        (false, true) => first_note,
        (true, false) => format!("Task board · {}", item.group),
        (false, false) => "Task board".to_string(),
    }
}

fn fast_task_board_owner_label_from_map(
    bot_names: &std::collections::HashMap<String, String>,
    owner: &str,
) -> String {
    if owner.is_empty() { return String::new(); }
    bot_names
        .get(owner)
        .cloned()
        .unwrap_or_else(|| owner.to_string())
}

fn fast_open_task_board_entries_from_raw(
    raw_board_items: &[(String, String)],
    now: u64,
    tz_offset_s: i64,
) -> Vec<FastTaskBoardEntry> {
    let (today_day, _) = focus::local_day_and_minute(now, tz_offset_s);
    let mut entries = Vec::new();
    for (id, v) in raw_board_items {
        let Ok(o) = serde_json::from_str::<Value>(v) else { continue };
        let item = super::ledger::Item::stored(id, &o);
        if !matches!(item.status.as_str(), "doing" | "blocked" | "todo") {
            continue;
        }
        let due_day = fast_parse_due_day(&item.due);
        let due_at = due_day.map(|d| fast_due_end_of_day_ts(d, tz_offset_s)).unwrap_or(0);
        let last_ts = item.updated.max(item.at);
        let idle_h = if last_ts > 0 { now.saturating_sub(last_ts) / 3600 } else { 0 };
        let overdue = due_day.is_some_and(|d| d < today_day);
        let due_today = due_day.is_some_and(|d| d == today_day);
        let due_soon = due_day.is_some_and(|d| d > today_day && d <= today_day + 2);
        let stale = idle_h >= STALE_IDLE_S / 3600;
        let high_prio = fast_is_high_priority_task(&item);

        let (urgency, reason, priority_rank, surface_in_radar, is_decay) = match item.status.as_str() {
            "blocked" => {
                let u = if overdue { "overdue" } else { "urgent" };
                let r = if overdue {
                    format!("Blocked · overdue ({})", item.due)
                } else if due_today {
                    "Blocked · due today".to_string()
                } else if !item.due.is_empty() {
                    format!("Blocked · due {}", item.due)
                } else {
                    "Blocked".to_string()
                };
                (u, r, if overdue { 0 } else { 1 }, true, true)
            }
            "doing" => {
                let u = if overdue {
                    "overdue"
                } else if due_today {
                    "urgent"
                } else if due_soon || stale {
                    "soon"
                } else {
                    "normal"
                };
                let r = if overdue {
                    format!("Doing · overdue ({})", item.due)
                } else if due_today {
                    "Doing · due today".to_string()
                } else if !item.due.is_empty() {
                    format!("Doing · due {}", item.due)
                } else if stale {
                    format!("Doing · idle {}d", idle_h / 24)
                } else {
                    "Doing".to_string()
                };
                let pr = if overdue { 0 } else if due_today { 2 } else if stale { 3 } else { 4 };
                (u, r, pr, true, overdue || due_today || stale)
            }
            _ => {
                let surface = overdue || due_today || due_soon || high_prio || stale;
                let u = if overdue {
                    "overdue"
                } else if due_today || high_prio {
                    "urgent"
                } else if due_soon || stale {
                    "soon"
                } else {
                    "normal"
                };
                let r = if overdue {
                    format!("Overdue · due {}", item.due)
                } else if due_today {
                    "Due today".to_string()
                } else if high_prio && !item.due.is_empty() {
                    format!("High priority · due {}", item.due)
                } else if high_prio {
                    "High priority".to_string()
                } else if due_soon {
                    format!("Due {}", item.due)
                } else if stale {
                    format!("Todo · idle {}d", idle_h / 24)
                } else {
                    "Todo".to_string()
                };
                let pr = if overdue { 0 } else if due_today { 2 } else if high_prio { 3 } else if due_soon { 5 } else { 6 };
                (u, r, pr, surface, overdue || due_today || stale)
            }
        };
        entries.push(FastTaskBoardEntry {
            item,
            due_at,
            idle_h,
            urgency,
            reason,
            priority_rank,
            surface_in_radar,
            is_decay,
        });
    }
    entries.sort_by(|a, b| {
        let da = if a.item.due.is_empty() { "9999-99-99" } else { a.item.due.as_str() };
        let db = if b.item.due.is_empty() { "9999-99-99" } else { b.item.due.as_str() };
        a.priority_rank
            .cmp(&b.priority_rank)
            .then_with(|| da.cmp(db))
            .then_with(|| a.item.at.cmp(&b.item.at))
            .then_with(|| a.item.id.cmp(&b.item.id))
    });
    entries
}

struct LiveThreadSnap {
    id: String,
    title: String,
    project: String,
    pending: u64,
    activity: u64,
}

struct IdleProjectSnap {
    id: String,
    title: String,
    open_count: usize,
    newest: u64,
}

/// Minimal owned snapshot extracted under `state.read` so all `board.*` JSON parsing,
/// sorting, urgency/badge formatting, and response JSON construction run off-lock.
pub(crate) struct FocusStateViewSnap {
    tz_offset_s: i64,
    settings: FocusSettings,
    raw_board_items: Vec<(String, String)>,
    bot_names: std::collections::HashMap<String, String>,
    project_titles: std::collections::HashMap<String, String>,
    top_live_threads: Vec<LiveThreadSnap>,
    idle_projects: Vec<IdleProjectSnap>,
    eod_shipped_internal: Vec<bool>,
}

impl FocusStateViewSnap {
    /// Extracts the minimal raw state needed for the Executive Focus view under `state.read`.
    /// Performs ZERO `serde_json::from_str`, ZERO `board.*` sorting, and ZERO response JSON assembly.
    pub(crate) fn capture_with_tz(
        focus_state: &FocusState,
        st: &crate::state::State,
        now: u64,
        tz_offset_s: i64,
    ) -> Self {
        use std::collections::{HashMap, HashSet};
        let settings = FocusSettings::from_lookup(|k| st.settings.get(k).map(String::as_str));
        if !settings.enabled {
            return Self {
                tz_offset_s,
                settings,
                raw_board_items: Vec::new(),
                bot_names: HashMap::new(),
                project_titles: HashMap::new(),
                top_live_threads: Vec::new(),
                idle_projects: Vec::new(),
                eod_shipped_internal: Vec::new(),
            };
        }

        let raw_board_items: Vec<(String, String)> = st
            .settings_prefix("board.")
            .filter_map(|(k, v)| k.strip_prefix("board.").map(|id| (id.to_string(), v.to_string())))
            .collect();

        let bot_names: HashMap<String, String> = st
            .bots_nav
            .iter()
            .map(|(k, b)| (k.clone(), b.name.clone()))
            .collect();

        let seen_threads: HashSet<&str> = focus_state
            .commitments
            .values()
            .filter(|c| c.is_open() && !c.thread_id.is_empty())
            .map(|c| c.thread_id.as_str())
            .collect();

        // Single O(|threads|) pass: aggregate per-project `(open_count, newest)` without cloning
        // project strings, and maintain top-6 drifting/pending threads in exact stable-sort order.
        let mut open_by_project: HashMap<&str, (usize, u64)> = HashMap::with_capacity(st.projects.len().min(256));
        let mut top6: Vec<(std::cmp::Reverse<u64>, u64, usize, &str, &crate::state::Thread)> = Vec::with_capacity(7);
        let mut seen_idx: usize = 0;
        for (tid, t) in &st.threads {
            if t.deleted || t.archived || t.settled_at != 0 {
                continue;
            }
            if !t.project.is_empty() {
                let entry = open_by_project.entry(t.project.as_str()).or_insert((0, 0));
                entry.0 += 1;
                if t.activity > entry.1 {
                    entry.1 = t.activity;
                }
            }
            if (t.pending > 0 || (t.activity > 0 && now.saturating_sub(t.activity) >= STALE_IDLE_S))
                && !seen_threads.contains(tid.as_str())
                && !is_internal_thread_fast(st, tid, t)
            {
                let key = (std::cmp::Reverse(t.pending), t.activity);
                let idx = seen_idx;
                seen_idx += 1;
                if top6.len() < 6 || key < (top6[5].0, top6[5].1) {
                    let pos = top6
                        .binary_search_by(|e| (e.0, e.1, e.2).cmp(&(key.0, key.1, idx)))
                        .unwrap_or_else(|p| p);
                    top6.insert(pos, (key.0, key.1, idx, tid.as_str(), t));
                    if top6.len() > 6 {
                        top6.pop();
                    }
                }
            }
        }

        let top_live_threads: Vec<LiveThreadSnap> = top6
            .into_iter()
            .map(|(_, _, _, tid, t)| LiveThreadSnap {
                id: tid.to_string(),
                title: t.title.clone(),
                project: t.project.clone(),
                pending: t.pending,
                activity: t.activity,
            })
            .collect();

        let mut project_titles: HashMap<String, String> = HashMap::with_capacity(st.projects.len());
        let mut idle_projects: Vec<IdleProjectSnap> = Vec::new();
        for (pid, proj) in &st.projects {
            project_titles.insert(pid.clone(), proj.title.clone());
            if proj.removed {
                continue;
            }
            if let Some(&(open_count, newest)) = open_by_project.get(pid.as_str()) {
                if open_count > 0 && newest > 0 && now.saturating_sub(newest) >= 72 * 3600 {
                    idle_projects.push(IdleProjectSnap {
                        id: pid.clone(),
                        title: proj.title.clone(),
                        open_count,
                        newest,
                    });
                }
            }
        }

        let eod_shipped_internal: Vec<bool> = focus_state
            .latest_brief("eod")
            .map(|b| {
                b.shipped
                    .iter()
                    .map(|s| is_internal_shipped_entry_fast(st, s))
                    .collect()
            })
            .unwrap_or_default();

        Self {
            tz_offset_s,
            settings,
            raw_board_items,
            bot_names,
            project_titles,
            top_live_threads,
            idle_projects,
            eod_shipped_internal,
        }
    }
}

/// Acquires `state.read` only to capture `FocusStateViewSnap`, drops the lock, then runs
/// `board.*` JSON parsing, sorting, formatting, and response JSON assembly off-lock.
fn build_view_payload_off_lock(hub: &Arc<Hub>, focus_state: &FocusState, now: u64) -> Value {
    let snap = with_state(hub, |st| {
        let tz = tz_offset_for_state(st, now);
        FocusStateViewSnap::capture_with_tz(focus_state, st, now, tz)
    });
    build_view_payload_from_snap(focus_state, &snap, now)
}

/// Off-lock builder for the Executive Focus view payload from a captured `FocusStateViewSnap`.
pub(crate) fn build_view_payload_from_snap(
    focus_state: &FocusState,
    snap: &FocusStateViewSnap,
    now: u64,
) -> Value {
    use std::collections::{HashMap, HashSet};
    let settings = &snap.settings;
    let tz_offset_s = snap.tz_offset_s;
    if !settings.enabled {
        return json!({
            "enabled": false,
            "soloCalendar": settings.solo_calendar,
            "rhythm": settings.rhythm,
            "pendingCount": 0
        });
    }

    let (urgent_d, stale_c) = decay_candidates(focus_state, now);
    let tb_entries = fast_open_task_board_entries_from_raw(&snap.raw_board_items, now, tz_offset_s);
    let tb_by_id: HashMap<&str, &FastTaskBoardEntry> = tb_entries
        .iter()
        .map(|e| (e.item.id.as_str(), e))
        .collect();
    let has_tb_decay = tb_entries.iter().any(|e| e.is_decay);
    let rhythm = analyze_rhythm(
        focus_state,
        settings,
        now,
        tz_offset_s,
        !urgent_d.is_empty() || !stale_c.is_empty() || has_tb_decay,
    );

    let pillar_titles: HashMap<&str, &str> = focus_state
        .pillars
        .values()
        .map(|p| (p.id.as_str(), p.title.as_str()))
        .collect();

    let open_decs = focus_state.open_decisions(now);
    let decisions_json: Vec<Value> = open_decs
        .iter()
        .map(|d| {
            let (urgency, due_label) = focus::deadline_badge(d.deadline_at, now);
            let proj_title = snap.project_titles.get(&d.project_id).map(String::as_str).unwrap_or("");
            let pillar_title = pillar_titles.get(d.pillar_id.as_str()).copied().unwrap_or("");
            json!({
                "id": d.id,
                "title": d.title,
                "context": d.context,
                "kind": d.kind,
                "kindLabel": focus::kind_label(&d.kind),
                "deadlineAt": d.deadline_at,
                "urgency": urgency,
                "dueLabel": due_label,
                "pillarId": d.pillar_id,
                "pillarTitle": pillar_title,
                "threadId": d.thread_id,
                "projectId": d.project_id,
                "projectTitle": proj_title,
                "stagedAction": d.staged_action,
                "guardrailNote": focus::guardrail_note_for_kind(&d.kind, &d.staged_action),
                "status": d.status,
                "rev": d.rev,
                "snoozeUntil": d.snooze_until,
            })
        })
        .collect();

    let mut radar: Vec<Value> = Vec::new();
    let mut seen_projects: HashSet<&str> = HashSet::new();

    for c in focus_state.commitments.values().filter(|c| c.is_open()) {
        let idle_h = if c.last_activity_at > 0 { now.saturating_sub(c.last_activity_at) / 3600 } else { 0 };
        let (urgency, due_label) = if c.due_at > 0 {
            focus::deadline_badge(c.due_at, now)
        } else if idle_h >= 48 {
            ("soon", format!("Idle {}d", idle_h / 24))
        } else {
            ("normal", "Open".to_string())
        };
        let proj_title = snap.project_titles.get(&c.project_id).map(String::as_str).unwrap_or("");
        let pillar_title = pillar_titles.get(c.pillar_id.as_str()).copied().unwrap_or("");
        radar.push(json!({
            "id": c.id,
            "source": "commitment",
            "title": c.title,
            "context": c.context,
            "owner": c.owner,
            "projectId": c.project_id,
            "projectTitle": proj_title,
            "threadId": c.thread_id,
            "pillarId": c.pillar_id,
            "pillarTitle": pillar_title,
            "dueAt": c.due_at,
            "idleHours": idle_h,
            "urgency": urgency,
            "reason": due_label,
            "status": c.status,
        }));
    }

    let active_pillars = focus_state.active_pillars();
    for e in tb_entries.iter().filter(|e| e.surface_in_radar).take(10) {
        let proj_title = snap.project_titles.get(&e.item.project).map(String::as_str).unwrap_or("");
        let (pillar_id, pillar_title) = if !e.item.project.is_empty() {
            active_pillars
                .iter()
                .find(|p| p.projects.iter().any(|pid| pid == &e.item.project))
                .map(|p| (p.id.as_str(), p.title.as_str()))
                .unwrap_or(("", ""))
        } else {
            ("", "")
        };
        radar.push(json!({
            "id": format!("task_board:{}", e.item.id),
            "source": "task_board",
            "title": e.item.title,
            "context": fast_task_board_context(&e.item),
            "owner": fast_task_board_owner_label_from_map(&snap.bot_names, &e.item.owner),
            "projectId": e.item.project,
            "projectTitle": proj_title,
            "threadId": "",
            "pillarId": pillar_id,
            "pillarTitle": pillar_title,
            "dueAt": e.due_at,
            "idleHours": e.idle_h,
            "urgency": e.urgency,
            "reason": e.reason,
            "status": e.item.status,
        }));
    }

    for t in &snap.top_live_threads {
        let idle_h = if t.activity > 0 { now.saturating_sub(t.activity) / 3600 } else { 0 };
        let (urgency, reason) = if t.pending > 0 {
            ("urgent", "Needs you".to_string())
        } else {
            ("soon", format!("Drifting {}d", (idle_h / 24).max(1)))
        };
        let proj_title = snap.project_titles.get(&t.project).map(String::as_str).unwrap_or("");
        seen_projects.insert(t.project.as_str());
        radar.push(json!({
            "id": format!("thread:{}", t.id),
            "source": "thread",
            "title": if t.title.is_empty() { t.id.as_str() } else { t.title.as_str() },
            "context": format!("Thread in {}", if proj_title.is_empty() { "workspace" } else { proj_title }),
            "owner": "",
            "projectId": t.project,
            "projectTitle": proj_title,
            "threadId": t.id,
            "pillarId": "",
            "pillarTitle": "",
            "dueAt": 0,
            "idleHours": idle_h,
            "urgency": urgency,
            "reason": reason,
            "status": "open",
        }));
    }

    for p in &snap.idle_projects {
        if seen_projects.contains(p.id.as_str()) {
            continue;
        }
        let idle_h = now.saturating_sub(p.newest) / 3600;
        radar.push(json!({
            "id": format!("project:{}", p.id),
            "source": "project",
            "title": p.title,
            "context": format!("{} open thread(s) idle", p.open_count),
            "owner": "",
            "projectId": p.id,
            "projectTitle": p.title,
            "threadId": "",
            "pillarId": "",
            "pillarTitle": "",
            "dueAt": 0,
            "idleHours": idle_h,
            "urgency": "soon",
            "reason": format!("Idle {}d", idle_h / 24),
            "status": "open",
        }));
    }

    let pillars_json: Vec<Value> = active_pillars
        .into_iter()
        .take(MAX_ACTIVE_PILLARS)
        .map(|p| {
            let open_dec_count = open_decs
                .iter()
                .filter(|d| d.pillar_id == p.id || (!d.project_id.is_empty() && p.projects.contains(&d.project_id)))
                .count();
            let radar_count = radar
                .iter()
                .filter(|r| {
                    r["pillarId"].as_str() == Some(p.id.as_str())
                        || r["projectId"]
                            .as_str()
                            .map(|pid| !pid.is_empty() && p.projects.iter().any(|x| x == pid))
                            .unwrap_or(false)
                })
                .count();
            let project_labels: Vec<String> = p
                .projects
                .iter()
                .map(|pid| snap.project_titles.get(pid).cloned().unwrap_or_else(|| pid.clone()))
                .collect();
            json!({
                "id": p.id,
                "rank": p.rank,
                "title": p.title,
                "detail": p.detail,
                "projects": p.projects,
                "projectLabels": project_labels,
                "openDecisions": open_dec_count,
                "driftingCount": radar_count,
            })
        })
        .collect();

    let latest_morning: Option<&FocusBrief> = focus_state.latest_brief("morning");
    let latest_eod: Option<&FocusBrief> = focus_state.latest_brief("eod");

    let morning_brief = latest_morning.map(|b| {
        let dec_titles: HashSet<&str> = open_decs.iter().map(|d| d.title.as_str()).collect();
        let top_movers: Vec<Value> = b
            .top_movers
            .iter()
            .filter_map(|m| {
                let mut obj = m.clone();
                let mid = m["decisionId"].as_str().or_else(|| m["id"].as_str()).unwrap_or("");
                let mtitle = m["title"].as_str().unwrap_or("");
                if let Some(d) = focus_state
                    .decisions
                    .get(mid)
                    .or_else(|| focus_state.decisions.values().find(|d| !mtitle.is_empty() && d.title == mtitle))
                {
                    if !open_decs.iter().any(|od| od.id == d.id) {
                        return None;
                    }
                    let (_, live_due) = focus::deadline_badge(d.deadline_at, now);
                    if !live_due.is_empty() {
                        obj["detail"] = Value::String(live_due);
                    }
                    if let Some(&pt) = pillar_titles.get(d.pillar_id.as_str()) {
                        obj["pillarTitle"] = Value::String(pt.to_string());
                    }
                } else if let Some(c) = focus_state
                    .commitments
                    .get(mid)
                    .or_else(|| focus_state.commitments.values().find(|c| !mtitle.is_empty() && c.title == mtitle))
                {
                    if !c.is_open() {
                        return None;
                    }
                    let idle_h = if c.last_activity_at > 0 { now.saturating_sub(c.last_activity_at) / 3600 } else { 0 };
                    let live_due = if c.due_at > 0 {
                        focus::deadline_badge(c.due_at, now).1
                    } else if idle_h >= 48 {
                        format!("Idle {}d", idle_h / 24)
                    } else {
                        String::new()
                    };
                    if !live_due.is_empty() {
                        obj["detail"] = Value::String(live_due);
                    }
                    if let Some(&pt) = pillar_titles.get(c.pillar_id.as_str()) {
                        obj["pillarTitle"] = Value::String(pt.to_string());
                    }
                } else if let Some(tb_id) = m["taskBoardId"]
                    .as_str()
                    .or_else(|| mid.strip_prefix("task_board:"))
                    .filter(|s| !s.is_empty())
                {
                    let Some(entry) = tb_by_id.get(tb_id) else {
                        return None;
                    };
                    obj["detail"] = Value::String(entry.reason.clone());
                }
                Some(obj)
            })
            .collect();
        let surfaced_tb: Vec<&FastTaskBoardEntry> = tb_entries.iter().filter(|e| e.surface_in_radar).collect();
        let open_commitments: Vec<&FocusCommitment> = focus_state.commitments.values().filter(|c| c.is_open()).collect();
        let live_summary = if open_decs.is_empty() {
            if !surfaced_tb.is_empty() {
                let blocked_or_overdue = surfaced_tb
                    .iter()
                    .filter(|e| e.item.status == "blocked" || e.urgency == "overdue")
                    .count();
                let first = surfaced_tb[0].item.title.as_str();
                if blocked_or_overdue > 0 {
                    format!(
                        "{} active task(s) on your task board ({} blocked/overdue); {} is first.",
                        surfaced_tb.len(),
                        blocked_or_overdue,
                        first
                    )
                } else {
                    format!(
                        "{} active task(s) on your task board; {} is first.",
                        surfaced_tb.len(),
                        first
                    )
                }
            } else if !open_commitments.is_empty() {
                format!(
                    "{} open commitment(s) on your radar; {} is first.",
                    open_commitments.len(),
                    open_commitments[0].title
                )
            } else {
                "All decisions cleared — focus on your active pillars.".to_string()
            }
        } else if b.summary.contains("decision") || b.summary.trim().is_empty() {
            let n = open_decs.len();
            let first = open_decs[0].title.as_str();
            if n == 1 {
                format!("1 decision needs your sign-off today; {first} is first.")
            } else {
                format!("{n} decisions need your sign-off today; {first} is first.")
            }
        } else {
            b.summary.clone()
        };
        let meeting_prep: Vec<Value> = b
            .meeting_prep
            .iter()
            .filter(|p| {
                let pt = p["title"].as_str().unwrap_or("");
                pt.is_empty() || !dec_titles.contains(pt)
            })
            .cloned()
            .collect();
        json!({
            "id": b.id,
            "kind": b.kind,
            "dayKey": b.day_key,
            "summary": live_summary,
            "topMovers": top_movers,
            "meetingPrep": meeting_prep,
            "at": b.at,
        })
    });

    let eod_sweep = latest_eod.map(|b| {
        let shipped: Vec<Value> = b
            .shipped
            .iter()
            .enumerate()
            .filter(|(i, _)| !snap.eod_shipped_internal.get(*i).copied().unwrap_or(false))
            .map(|(_, s)| s.clone())
            .collect();
        let loose_commitments: Vec<Value> = b
            .loose_commitments
            .iter()
            .filter(|lc| {
                let id = lc["id"].as_str().unwrap_or("");
                if let Some(tb_id) = id.strip_prefix("task_board:") {
                    tb_by_id.contains_key(tb_id)
                } else if let Some(c) = focus_state.commitments.get(id) {
                    c.is_open()
                } else {
                    true
                }
            })
            .cloned()
            .collect();
        json!({
            "id": b.id,
            "kind": b.kind,
            "dayKey": b.day_key,
            "summary": b.summary,
            "shipped": shipped,
            "looseCommitments": loose_commitments,
            "overnightProposals": b.overnight_proposals,
            "at": b.at,
        })
    });

    let pending_count = decisions_json.len() as u64;
    json!({
        "enabled": true,
        "soloCalendar": settings.solo_calendar,
        "rhythm": settings.rhythm,
        "pendingCount": pending_count,
        "guardrails": {
            "emailAutoSend": false,
            "externalCalendarAutoInvite": false,
            "soloCalendarBlocks": settings.solo_calendar,
            "internalAutonomous": true,
        },
        "rhythmState": {
            "dayKey": rhythm.day_key,
            "active": rhythm.active,
            "inBurst": rhythm.in_burst,
            "todayStartAt": rhythm.today_start_at,
            "lastActivityAt": rhythm.last_activity_at,
            "todayMsgCount": rhythm.today_msg_count,
            "morningBriefAt": latest_morning.map(|b| b.at).unwrap_or(0),
            "eodSweepAt": latest_eod.map(|b| b.at).unwrap_or(0),
        },
        "pillars": pillars_json,
        "decisions": decisions_json,
        "radar": radar,
        "morningBrief": morning_brief,
        "eodSweep": eod_sweep,
    })
}

/// O(|projects| + |threads|) equivalent of `focus::build_view_payload` (kept outside `bots/focus.rs`
/// so `ckpt::FOLDS` for `BOTS` is untouched and boots stay 0-refold).
/// Captures the minimal state snapshot and builds the response payload off-lock.
pub(crate) fn build_view_payload_fast(
    focus_state: &FocusState,
    st: &crate::state::State,
    now: u64,
    tz_offset_s: i64,
) -> Value {
    let snap = FocusStateViewSnap::capture_with_tz(focus_state, st, now, tz_offset_s);
    build_view_payload_from_snap(focus_state, &snap, now)
}

#[cfg(test)]
mod perf_tests {
    use super::*;

    #[test]
    fn build_view_payload_fast_matches_reference_and_beats_nested_scan() {
        let now = 1_798_534_800u64;
        let tz = -5 * 3600;
        let mut st = crate::state::State::new();
        st.apply(&json!({"$": "SettingSet", "key": SETTING_ENABLED, "value": "on", "at": now}));
        st.apply(&json!({"$": "SettingSet", "key": "board.tb1", "value": serde_json::to_string(&json!({"title":"Urgent PCB review","status":"blocked","project":"p0","owner":"person","due":"2026-12-28","group":"P0","notes":"Need signoff","at":now - 10_000,"updated":now - 5000})).unwrap(), "at": now}));
        st.apply(&json!({"$": "SettingSet", "key": "board.tb2", "value": serde_json::to_string(&json!({"title":"Routine task","status":"todo","project":"p1","owner":"person","due":"","group":"","notes":"","at":now - 200_000,"updated":now - 200_000})).unwrap(), "at": now}));

        // 100 projects × 100 threads = 10,000 threads (mirrors production scale).
        for p in 0..100usize {
            let pid = format!("p{p}");
            st.apply(&json!({"$": "ProjectCreated", "id": pid, "title": format!("Project {p}"), "root": format!("/w/p{p}"), "at": now - 500_000}));
            for j in 0..100usize {
                let tid = format!("t_{p}_{j}");
                let title = if j == 0 && p % 10 == 0 {
                    format!("Private Coordination {p}")
                } else if j == 1 && p % 10 == 0 {
                    "Alpha <-> Beta".to_string()
                } else {
                    format!("Work {p}-{j}")
                };
                let act = if p < 20 { now - 100 * 3600 } else { now - 1000 };
                st.apply(&json!({"$": "ThreadCreated", "id": tid, "project": pid, "title": title, "at": act}));
                if j == 2 && p < 3 {
                    st.apply(&json!({"$": "ApprovalRequested", "thread": tid, "id": format!("a_{p}"), "at": now - 100}));
                }
            }
        }

        let mut focus_state = FocusState::default();
        focus_state.apply_event(&json!({"$":"FocusPillarSet","id":"fp1","title":"Ship v1","detail":"Main goal","projects":["p0","p1"],"rank":1,"active":true,"at":now - 1000}));
        focus_state.apply_event(&json!({"$":"FocusDecisionSet","id":"fd1","title":"Approve fab","context":"Ready","kind":"fab_hold","deadline_at":now + 3600,"pillar_id":"fp1","project_id":"p0","status":"pending","at":now - 500}));
        focus_state.apply_event(&json!({"$":"FocusCommitmentSet","id":"fc1","title":"Follow up vendor","owner":"Alex","project_id":"p1","thread_id":"t_1_5","pillar_id":"fp1","status":"open","last_activity_at":now - 60*3600,"at":now - 60*3600}));
        focus_state.apply_event(&json!({"$":"FocusBriefPublished","id":"fb1","kind":"morning","day_key":"2026-12-29","summary":"1 decision","top_movers":[{"decisionId":"fd1","title":"Approve fab"},{"id":"fc1","title":"Follow up vendor"},{"taskBoardId":"tb1","title":"Urgent PCB review"}],"meeting_prep":[{"title":"Approve fab"},{"title":"Sync"}],"at":now - 100}));
        focus_state.apply_event(&json!({"$":"FocusBriefPublished","id":"fb2","kind":"eod","day_key":"2026-12-28","summary":"Done","shipped":[{"threadId":"t_0_0","title":"Private Coordination 0"},{"threadId":"t_2_3","title":"Shipped feature"}],"loose_commitments":[{"id":"task_board:tb1"},{"id":"fc1"}],"at":now - 86400}));

        let t0 = std::time::Instant::now();
        let ref_val = focus::build_view_payload(&focus_state, &st, now, tz);
        let ref_ms = t0.elapsed().as_secs_f64() * 1000.0;

        let t1 = std::time::Instant::now();
        let fast_val = build_view_payload_fast(&focus_state, &st, now, tz);
        let fast_ms = t1.elapsed().as_secs_f64() * 1000.0;

        assert_eq!(fast_val, ref_val, "build_view_payload_fast must match focus::build_view_payload byte-for-byte");
        eprintln!("BENCH focus build_view_payload (100p x 10k t): ref={ref_ms:.3}ms fast={fast_ms:.3}ms speedup={:.1}x", ref_ms / fast_ms.max(0.001));
    }

    #[test]
    fn build_view_payload_fast_edge_cases_parity() {
        let now = 1_798_534_800u64;
        let tz = -5 * 3600;

        // 1. Disabled focus returns identical payload.
        let mut st_off = crate::state::State::new();
        st_off.apply(&json!({"$": "SettingSet", "key": SETTING_ENABLED, "value": "off", "at": now}));
        let focus_empty = FocusState::default();
        assert_eq!(
            build_view_payload_fast(&focus_empty, &st_off, now, tz),
            focus::build_view_payload(&focus_empty, &st_off, now, tz),
        );

        // 2. Rich edge cases: archived/deleted/settled/internal threads, removed projects,
        //    all task board statuses + due dates + priority tokens, commitments, snoozed/acted decisions,
        //    morning brief summary branches, EOD shipped mail_run_id & loose commitments.
        let mut st = crate::state::State::new();
        st.apply(&json!({"$": "SettingSet", "key": SETTING_ENABLED, "value": "on", "at": now}));
        st.apply(&json!({"$": "SettingSet", "key": SETTING_SOLO_CALENDAR, "value": "on", "at": now}));
        st.apply(&json!({"$": "SettingSet", "key": SETTING_RHYTHM, "value": "manual", "at": now}));
        st.apply(&json!({"$": "ProjectCreated", "id": "p_act", "title": "Active", "root": "/w/a", "at": now - 500_000}));
        st.apply(&json!({"$": "ProjectCreated", "id": "p_idle", "title": "IdleProj", "root": "/w/i", "at": now - 500_000}));
        st.apply(&json!({"$": "ProjectCreated", "id": "p_rem", "title": "Removed", "root": "/w/r", "at": now - 500_000}));
        st.apply(&json!({"$": "ProjectRemoved", "id": "p_rem", "at": now - 10_000}));

        // Active, archived, deleted, settled, and internal threads.
        st.apply(&json!({"$": "ThreadCreated", "id": "t_arch", "project": "p_act", "title": "Archived", "at": now - 200 * 3600}));
        st.apply(&json!({"$": "ThreadArchived", "id": "t_arch", "archived": true, "at": now - 1000}));
        st.apply(&json!({"$": "ThreadCreated", "id": "t_set", "project": "p_act", "title": "Settled", "at": now - 200 * 3600}));
        st.apply(&json!({"$": "ThreadSettled", "id": "t_set", "at": now - 1000}));
        st.apply(&json!({"$": "ThreadCreated", "id": "t_idle1", "project": "p_idle", "title": "Old thread", "at": now - 90 * 3600}));
        st.apply(&json!({"$": "ThreadCreated", "id": "t_int", "project": "p_act", "title": "BotA <-> BotB", "at": now - 90 * 3600}));

        // Task board items covering blocked/doing/todo/done, overdue/today/soon/stale/high-priority.
        let tb_items = [
            ("tb_blk_ov", json!({"title":"Blocked overdue","status":"blocked","project":"p_act","owner":"person","due":"2026-12-20","group":"HW","notes":"Fix now","at":now - 10_000,"updated":now - 5000})),
            ("tb_blk_td", json!({"title":"Blocked today","status":"blocked","project":"p_act","owner":"person","due":"2026-12-29","group":"","notes":"","at":now - 10_000,"updated":now - 5000})),
            ("tb_do_st", json!({"title":"Doing stale","status":"doing","project":"p_idle","owner":"person","due":"","group":"SW","notes":"line1\nline2","at":now - 200 * 3600,"updated":now - 100 * 3600})),
            ("tb_td_p0", json!({"title":"[!] P0 critical","status":"todo","project":"p_act","owner":"person","due":"2026-12-30","group":"high-priority","notes":"blocker","at":now - 5000,"updated":now - 5000})),
            ("tb_done", json!({"title":"Already done","status":"done","project":"p_act","owner":"person","due":"2026-12-20","group":"","notes":"","at":now - 5000,"updated":now - 5000})),
        ];
        for (id, val) in tb_items {
            st.apply(&json!({"$": "SettingSet", "key": format!("board.{id}"), "value": val.to_string(), "at": now}));
        }

        let mut focus_state = FocusState::default();
        focus_state.apply_event(&json!({"$":"FocusPillarSet","id":"fp1","title":"Pillar 1","detail":"D1","projects":["p_act"],"rank":1,"active":true,"at":now - 1000}));
        focus_state.apply_event(&json!({"$":"FocusPillarSet","id":"fp2","title":"Inactive","detail":"D2","projects":["p_idle"],"rank":2,"active":false,"at":now - 1000}));
        // Snoozed decision (excluded from open_decisions) and acted decision.
        focus_state.apply_event(&json!({"$":"FocusDecisionSet","id":"fd_snz","title":"Snoozed","context":"Later","kind":"general","deadline_at":0,"project_id":"p_act","status":"pending","at":now - 500}));
        focus_state.apply_event(&json!({"$":"FocusDecisionActed","id":"fd_snz","action":"snooze","snooze_until":now + 7200,"at":now - 100}));
        focus_state.apply_event(&json!({"$":"FocusCommitmentSet","id":"fc_due","title":"Deliver BOM","owner":"Sam","project_id":"p_act","pillar_id":"fp1","due_at":now + 1800,"status":"open","last_activity_at":now - 1000,"at":now - 1000}));
        focus_state.apply_event(&json!({"$":"FocusCommitmentSet","id":"fc_done","title":"Old done","owner":"Sam","project_id":"p_act","status":"done","last_activity_at":now - 1000,"at":now - 1000}));
        focus_state.apply_event(&json!({"$":"FocusBriefLogged","id":"fb_m","kind":"morning","day_key":"2026-12-29","summary":"","top_movers":[{"decisionId":"fd_snz","title":"Snoozed"},{"id":"fc_due","title":"Deliver BOM"},{"taskBoardId":"tb_blk_ov","title":"Blocked overdue"},{"taskBoardId":"tb_done","title":"Already done"}],"meeting_prep":[{"title":"Standup"}],"at":now - 200}));
        focus_state.apply_event(&json!({"$":"FocusBriefLogged","id":"fb_e","kind":"eod","day_key":"2026-12-28","summary":"Wrapped","shipped":[{"threadId":"t_int","title":"BotA <-> BotB"},{"threadId":"t_idle1","title":"Real ship"}],"loose_commitments":[{"id":"task_board:tb_blk_ov"},{"id":"task_board:tb_done"},{"id":"fc_due"},{"id":"fc_done"}],"at":now - 86400}));

        assert_eq!(
            build_view_payload_fast(&focus_state, &st, now, tz),
            focus::build_view_payload(&focus_state, &st, now, tz),
            "edge cases must match reference byte-for-byte"
        );
    }

    #[test]
    fn build_view_payload_off_lock_16k_parity_and_bench() {
        let now = 1_798_534_800u64;
        let tz = -5 * 3600;
        let mut st = crate::state::State::new();
        st.apply(&json!({"$": "SettingSet", "key": SETTING_ENABLED, "value": "on", "at": now}));
        // 200 board.* items (realistic heavy task board)
        for i in 0..200usize {
            let status = match i % 4 { 0 => "blocked", 1 => "doing", 2 => "todo", _ => "done" };
            let due = if i % 3 == 0 { "2026-12-28" } else if i % 3 == 1 { "2026-12-30" } else { "" };
            let item = json!({
                "title": format!("Board item {i} P1"),
                "status": status,
                "project": format!("p_{:03}", i % 115),
                "owner": "person",
                "due": due,
                "group": "HW",
                "notes": format!("Detailed context for task board item {i}"),
                "at": now - 10_000 - (i as u64) * 100,
                "updated": now - 5_000 - (i as u64) * 50,
            });
            st.apply(&json!({"$": "SettingSet", "key": format!("board.tb_{i:03}"), "value": item.to_string(), "at": now}));
        }
        // 115 projects × 140 threads = 16,100 threads
        for p in 0..115usize {
            let pid = format!("p_{p:03}");
            st.apply(&json!({"$": "ProjectCreated", "id": pid, "title": format!("Project {p}"), "root": format!("/w/{pid}"), "at": now - 500_000}));
            for j in 0..140usize {
                let tid = format!("t_{p:03}_{j:03}");
                let act = if p < 25 { now - 100 * 3600 } else { now - 1000 };
                st.apply(&json!({"$": "ThreadCreated", "id": tid, "project": pid, "title": format!("Work {p}-{j}"), "at": act}));
            }
        }
        let mut focus_state = FocusState::default();
        focus_state.apply_event(&json!({"$":"FocusPillarSet","id":"fp1","title":"Ship v1","detail":"Main goal","projects":["p_000","p_001"],"rank":1,"active":true,"at":now - 1000}));
        focus_state.apply_event(&json!({"$":"FocusDecisionSet","id":"fd1","title":"Approve fab","context":"Ready","kind":"fab_hold","deadline_at":now + 3600,"pillar_id":"fp1","project_id":"p_000","status":"pending","at":now - 500}));

        let t_lock = std::time::Instant::now();
        let snap = FocusStateViewSnap::capture_with_tz(&focus_state, &st, now, tz);
        let lock_ms = t_lock.elapsed().as_secs_f64() * 1000.0;

        let t_build = std::time::Instant::now();
        let fast_val = build_view_payload_from_snap(&focus_state, &snap, now);
        let off_lock_ms = t_build.elapsed().as_secs_f64() * 1000.0;

        let ref_val = focus::build_view_payload(&focus_state, &st, now, tz);
        assert_eq!(fast_val, ref_val, "off-lock snapshot + build must match reference byte-for-byte at 16k scale");
        eprintln!(
            "BENCH focus off-lock (115p x 16.1k t, 200 board.*): state.read lock={lock_ms:.3}ms, off-lock build={off_lock_ms:.3}ms, total={:.3}ms (lock share {:.1}%)",
            lock_ms + off_lock_ms,
            100.0 * lock_ms / (lock_ms + off_lock_ms).max(0.001)
        );
    }
}
