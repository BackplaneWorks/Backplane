//! Executive Focus & Chief-of-Staff engine: native extension of the Uberbot.
//!
//! Design invariants:
//! - Opt-in (`focus.enabled == "on"`), OFF by default. When off, zero proactive triggers run and
//!   the Focus/Brief view is hidden across all clients.
//! - Event-sourced: every pillar, decision, commitment, brief, and overnight handoff is stored as
//!   append-only events in the hub log and folded deterministically into `FocusState`.
//! - Activity-driven rhythm: observes actual `MessagePosted` (`role == "user"`) timestamps to learn
//!   when the person starts work, is in a creative burst (stay silent!), and winds down — never a
//!   rigid clock or Clippy tab-switch counter.
//! - Strict Action Autonomy Guardrails (enforced in code, never just prompt text):
//!   * Emails: NEVER auto-sent; always staged for explicit 1-click human approval.
//!   * External calendar invites: NEVER auto-sent/auto-created; always staged for 1-click approval.
//!   * Solo personal calendar blocks (zero external attendees): allowed autonomously ONLY when
//!     `focus.solo_calendar == "on"` (default off).
//!   * Internal research, drafting, summarizing & background thread delegation: autonomous.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};

pub const SETTING_ENABLED: &str = "focus.enabled";
pub const SETTING_SOLO_CALENDAR: &str = "focus.solo_calendar";
pub const SETTING_RHYTHM: &str = "focus.rhythm";

pub const MAX_ACTIVE_PILLARS: usize = 5;
pub const ACTIVE_WINDOW_S: u64 = 25 * 60;
pub const BURST_WINDOW_S: u64 = 10 * 60;
pub const BURST_MSG_THRESHOLD: usize = 4;
pub const OVERNIGHT_GAP_S: u64 = 4 * 3600;
pub const DECAY_COOLDOWN_S: u64 = 90 * 60;
pub const DEADLINE_SOON_S: u64 = 24 * 3600;
pub const STALE_IDLE_S: u64 = 48 * 3600;
pub const EOD_MIN_WORK_SPAN_S: u64 = 2 * 3600;
pub const EOD_FULL_DAY_SPAN_S: u64 = 7 * 3600;
/// Earliest local minute-of-day (16:00) at which an adaptive End-of-Day Sweep may fire.
pub const EOD_EARLIEST_LOCAL_MIN: u64 = 16 * 60;

/// Event types owned by the Focus engine (all append-only).
pub const FOCUS_EVENTS: [&str; 8] = [
    "FocusPillarSet",
    "FocusDecisionSet",
    "FocusDecisionActed",
    "FocusCommitmentSet",
    "FocusCommitmentActed",
    "FocusBriefLogged",
    "FocusOvernightLaunched",
    "FocusCalendarBlockLogged",
];

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FocusSettings {
    pub enabled: bool,
    pub solo_calendar: bool,
    /// "adaptive" (default) or "manual"
    pub rhythm: String,
}

impl FocusSettings {
    pub fn from_lookup<'a>(get: impl Fn(&str) -> Option<&'a str>) -> Self {
        let enabled = get(SETTING_ENABLED).map(|v| v == "on").unwrap_or(false);
        let solo_calendar = get(SETTING_SOLO_CALENDAR).map(|v| v == "on").unwrap_or(false);
        let rhythm = match get(SETTING_RHYTHM).unwrap_or("adaptive") {
            "manual" => "manual".to_string(),
            _ => "adaptive".to_string(),
        };
        Self { enabled, solo_calendar, rhythm }
    }

    pub fn is_adaptive(&self) -> bool {
        self.enabled && self.rhythm != "manual"
    }
}

// ---------------------------------------------------------------------------
// Strict Action Autonomy Guardrails
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ActionKind {
    EmailSend { to: Vec<String>, subject: String },
    EmailDraft { to: Vec<String>, subject: String },
    CalendarCreate { summary: String, attendees: Vec<String>, owner_email: Option<String> },
    CalendarUpdate { id: String, attendees: Vec<String>, owner_email: Option<String> },
    InternalResearch,
    DraftSummary,
    BackgroundThreadDelegate,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AutonomyDecision {
    AllowedAutonomous,
    RequireExplicitApproval { reason: &'static str, guardrail_code: &'static str },
}

/// Returns attendees that are external (i.e. not matching `owner_email` case-insensitively).
/// Empty/whitespace strings are ignored. If `owner_email` is None/empty, ANY non-empty attendee
/// is treated as external (fail-closed).
pub fn external_attendees(attendees: &[String], owner_email: Option<&str>) -> Vec<String> {
    let owner = owner_email.map(|s| s.trim().to_ascii_lowercase()).filter(|s| !s.is_empty());
    attendees
        .iter()
        .map(|a| a.trim())
        .filter(|a| !a.is_empty())
        .filter(|a| match &owner {
            Some(o) => a.to_ascii_lowercase() != *o,
            None => true,
        })
        .map(str::to_string)
        .collect()
}

/// Pure, unbypassable autonomy guardrail evaluator.
pub fn evaluate_autonomy(action: &ActionKind, settings: &FocusSettings) -> AutonomyDecision {
    match action {
        ActionKind::EmailSend { .. } => AutonomyDecision::RequireExplicitApproval {
            reason: "Emails are never auto-sent. Staged for explicit 1-click human approval.",
            guardrail_code: "email_never_autosend",
        },
        ActionKind::EmailDraft { .. } => AutonomyDecision::AllowedAutonomous,
        ActionKind::CalendarCreate { attendees, owner_email, .. }
        | ActionKind::CalendarUpdate { attendees, owner_email, .. } => {
            let ext = external_attendees(attendees, owner_email.as_deref());
            if !ext.is_empty() {
                AutonomyDecision::RequireExplicitApproval {
                    reason: "External calendar invites are never auto-sent. Staged for explicit 1-click human approval.",
                    guardrail_code: "external_calendar_never_auto",
                }
            } else if settings.solo_calendar {
                AutonomyDecision::AllowedAutonomous
            } else {
                AutonomyDecision::RequireExplicitApproval {
                    reason: "Personal solo calendar blocks require opting in under Settings → Agents → Executive Focus.",
                    guardrail_code: "solo_calendar_opt_in_required",
                }
            }
        }
        ActionKind::InternalResearch
        | ActionKind::DraftSummary
        | ActionKind::BackgroundThreadDelegate => AutonomyDecision::AllowedAutonomous,
    }
}

/// Enforces guardrails on a staged action JSON payload before any autonomous execution attempt.
pub fn check_staged_action_autonomous(
    staged: &Value,
    settings: &FocusSettings,
    owner_email: Option<&str>,
) -> AutonomyDecision {
    let ty = staged["type"].as_str().unwrap_or("");
    match ty {
        "email_send" | "email_draft" => {
            let to = staged["to"]
                .as_str()
                .map(|s| s.split(',').map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect())
                .unwrap_or_default();
            let subject = staged["subject"].as_str().unwrap_or("").to_string();
            // Sending an email draft always requires explicit human approval.
            evaluate_autonomy(&ActionKind::EmailSend { to, subject }, settings)
        }
        "calendar_invite" | "calendar_create" | "solo_calendar_block" => {
            let summary = staged["summary"].as_str().unwrap_or("").to_string();
            let attendees: Vec<String> = staged["attendees"]
                .as_array()
                .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect())
                .unwrap_or_default();
            evaluate_autonomy(
                &ActionKind::CalendarCreate {
                    summary,
                    attendees,
                    owner_email: owner_email.map(str::to_string),
                },
                settings,
            )
        }
        "delegate_thread" | "research" | "summary" => AutonomyDecision::AllowedAutonomous,
        _ => AutonomyDecision::RequireExplicitApproval {
            reason: "Prepared action requires explicit 1-click approval.",
            guardrail_code: "explicit_approval_required",
        },
    }
}

/// Human-readable guardrail badge for a decision card.
pub fn guardrail_note_for_kind(kind: &str, staged: &Value) -> &'static str {
    match kind {
        "email_draft" => "Never auto-sent · requires 1-click approval",
        "calendar_invite" => "External invite · never auto-sent",
        "fab_hold" => "Production hold · explicit sign-off",
        "pr_approval" => "Code merge · explicit sign-off",
        "design_signoff" => "Hardware revision · explicit sign-off",
        _ => match staged["type"].as_str().unwrap_or("") {
            "email_send" | "email_draft" => "Never auto-sent · requires 1-click approval",
            "calendar_invite" | "calendar_create" => "External invite · never auto-sent",
            _ => "Prepared action · 1-click approval",
        },
    }
}

// ---------------------------------------------------------------------------
// Event-Sourced Focus State
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FocusPillar {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub detail: String,
    #[serde(default)]
    pub projects: Vec<String>,
    #[serde(default)]
    pub rank: u64,
    #[serde(default = "default_true")]
    pub active: bool,
    #[serde(default)]
    pub updated_at: u64,
}

fn default_true() -> bool { true }

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FocusDecision {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub context: String,
    /// fab_hold | email_draft | calendar_invite | pr_approval | design_signoff | general
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub deadline_at: u64,
    #[serde(default)]
    pub pillar_id: String,
    #[serde(default)]
    pub thread_id: String,
    #[serde(default)]
    pub project_id: String,
    #[serde(default)]
    pub staged_action: Value,
    /// pending | approved | delegated | snoozed | dropped
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub snooze_until: u64,
    #[serde(default)]
    pub delegated_thread: String,
    #[serde(default)]
    pub note: String,
    #[serde(default)]
    pub rev: u64,
    #[serde(default)]
    pub created_at: u64,
    #[serde(default)]
    pub updated_at: u64,
}

impl FocusDecision {
    pub fn is_open_at(&self, now: u64) -> bool {
        match self.status.as_str() {
            "" | "pending" => true,
            "snoozed" => self.snooze_until > 0 && now >= self.snooze_until,
            _ => false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FocusCommitment {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub context: String,
    #[serde(default)]
    pub owner: String,
    #[serde(default)]
    pub project_id: String,
    #[serde(default)]
    pub thread_id: String,
    #[serde(default)]
    pub pillar_id: String,
    #[serde(default)]
    pub due_at: u64,
    /// open | resumed | delegated | parked | archived | done
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub last_activity_at: u64,
    #[serde(default)]
    pub delegated_thread: String,
    #[serde(default)]
    pub created_at: u64,
    #[serde(default)]
    pub updated_at: u64,
}

impl FocusCommitment {
    pub fn is_open(&self) -> bool {
        matches!(self.status.as_str(), "" | "open" | "resumed")
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FocusBrief {
    pub id: String,
    /// morning | eod | decay
    pub kind: String,
    pub day_key: String,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub top_movers: Vec<Value>,
    #[serde(default)]
    pub meeting_prep: Vec<Value>,
    #[serde(default)]
    pub shipped: Vec<Value>,
    #[serde(default)]
    pub loose_commitments: Vec<Value>,
    #[serde(default)]
    pub overnight_proposals: Vec<Value>,
    #[serde(default)]
    pub at: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FocusCalendarBlock {
    pub id: String,
    pub summary: String,
    pub start: String,
    pub end: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub at: u64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct FocusState {
    pub pillars: BTreeMap<String, FocusPillar>,
    pub decisions: BTreeMap<String, FocusDecision>,
    pub commitments: BTreeMap<String, FocusCommitment>,
    pub briefs: Vec<FocusBrief>,
    pub calendar_blocks: Vec<FocusCalendarBlock>,
    /// Rolling recent user message timestamps (capped at 512) for activity-driven rhythm.
    pub activity_ts: Vec<u64>,
    pub last_morning_day: String,
    pub last_eod_day: String,
    pub last_decay_at: u64,
}

fn gs<'a>(e: &'a Value, k: &str) -> &'a str {
    e.get(k).and_then(Value::as_str).unwrap_or("")
}
fn gn(e: &Value, k: &str) -> u64 {
    e.get(k).and_then(Value::as_u64).unwrap_or(0)
}
fn gstr_vec(e: &Value, k: &str) -> Vec<String> {
    e.get(k)
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect())
        .unwrap_or_default()
}
fn gval_vec(e: &Value, k: &str) -> Vec<Value> {
    e.get(k).and_then(Value::as_array).cloned().unwrap_or_default()
}

impl FocusState {
    pub fn apply_event(&mut self, e: &Value) {
        let kind = gs(e, "$");
        let at = gn(e, "at");
        match kind {
            "MessagePosted" => {
                // Only count real human turns — ignore system/synthetic/bot-originated deliveries.
                let is_synthetic = e.get("system").and_then(Value::as_bool).unwrap_or(false)
                    || e.get("synthetic").and_then(Value::as_bool).unwrap_or(false)
                    || {
                        let from = gs(e, "from");
                        !from.is_empty()
                            && (from.starts_with("bot:")
                                || from.starts_with("system")
                                || from.starts_with("hub"))
                    }
                    || {
                        let txt = gs(e, "text").trim_start();
                        txt.starts_with("[focus:")
                            || txt.starts_with("[system")
                            || txt.starts_with("[routine")
                            || txt.starts_with("[wake")
                            || txt.starts_with("[mailroom")
                            || txt.starts_with("[hook")
                            || txt.starts_with("[bot:")
                    };
                if gs(e, "role") == "user" && !is_synthetic && at > 0 {
                    // Normalize ms timestamps to seconds if needed
                    let ts = if at > 10_000_000_000 { at / 1000 } else { at };
                    if self.activity_ts.last().copied().unwrap_or(0) <= ts {
                        self.activity_ts.push(ts);
                    } else {
                        self.activity_ts.push(ts);
                        self.activity_ts.sort_unstable();
                    }
                    if self.activity_ts.len() > 512 {
                        let drop_n = self.activity_ts.len() - 512;
                        self.activity_ts.drain(0..drop_n);
                    }
                }
            }
            "FocusPillarSet" => {
                let id = gs(e, "id").to_string();
                if id.is_empty() { return; }
                let active = e.get("active").and_then(Value::as_bool).unwrap_or(true);
                let rank = gn(e, "rank");
                let pillar = FocusPillar {
                    id: id.clone(),
                    title: gs(e, "title").to_string(),
                    detail: gs(e, "detail").to_string(),
                    projects: gstr_vec(e, "projects"),
                    rank: if rank == 0 { (self.pillars.len() as u64) + 1 } else { rank },
                    active,
                    updated_at: at,
                };
                self.pillars.insert(id, pillar);
            }
            "FocusDecisionSet" => {
                let id = gs(e, "id").to_string();
                if id.is_empty() { return; }
                let created = self
                    .decisions
                    .get(&id)
                    .map(|d| d.created_at)
                    .filter(|&c| c > 0)
                    .unwrap_or_else(|| {
                        let c = gn(e, "created_at");
                        if c > 0 { c } else { at }
                    });
                let status = {
                    let s = gs(e, "status");
                    if s.is_empty() { "pending" } else { s }.to_string()
                };
                let prev_rev = self.decisions.get(&id).map(|d| d.rev).unwrap_or(0);
                let dec = FocusDecision {
                    id: id.clone(),
                    title: gs(e, "title").to_string(),
                    context: gs(e, "context").to_string(),
                    kind: {
                        let k = gs(e, "kind");
                        if k.is_empty() { "general" } else { k }.to_string()
                    },
                    deadline_at: gn(e, "deadline_at"),
                    pillar_id: gs(e, "pillar_id").to_string(),
                    thread_id: gs(e, "thread_id").to_string(),
                    project_id: gs(e, "project_id").to_string(),
                    staged_action: e.get("staged_action").cloned().unwrap_or(Value::Null),
                    status,
                    snooze_until: gn(e, "snooze_until"),
                    delegated_thread: gs(e, "delegated_thread").to_string(),
                    note: gs(e, "note").to_string(),
                    rev: prev_rev + 1,
                    created_at: created,
                    updated_at: at,
                };
                self.decisions.insert(id, dec);
            }
            "FocusDecisionActed" => {
                let id = gs(e, "id");
                if let Some(d) = self.decisions.get_mut(id) {
                    let act = gs(e, "action");
                    d.status = match act {
                        "approve" => "approved",
                        "delegate" => "delegated",
                        "snooze" => "snoozed",
                        "drop" => "dropped",
                        "reopen" => "pending",
                        other if !other.is_empty() => other,
                        _ => &d.status,
                    }
                    .to_string();
                    let su = gn(e, "snooze_until");
                    if su > 0 {
                        d.snooze_until = su;
                    } else if act != "snooze" {
                        d.snooze_until = 0;
                    }
                    let dt = gs(e, "delegated_thread");
                    if !dt.is_empty() {
                        d.delegated_thread = dt.to_string();
                    }
                    let note = gs(e, "note");
                    if !note.is_empty() {
                        d.note = note.to_string();
                    }
                    d.rev = d.rev.saturating_add(1);
                    d.updated_at = at;
                }
            }
            "FocusCommitmentSet" => {
                let id = gs(e, "id").to_string();
                if id.is_empty() { return; }
                let created = self
                    .commitments
                    .get(&id)
                    .map(|c| c.created_at)
                    .filter(|&c| c > 0)
                    .unwrap_or_else(|| {
                        let c = gn(e, "created_at");
                        if c > 0 { c } else { at }
                    });
                let last_act = {
                    let la = gn(e, "last_activity_at");
                    if la > 0 { la } else { at }
                };
                let status = {
                    let s = gs(e, "status");
                    if s.is_empty() { "open" } else { s }.to_string()
                };
                let c = FocusCommitment {
                    id: id.clone(),
                    title: gs(e, "title").to_string(),
                    context: gs(e, "context").to_string(),
                    owner: gs(e, "owner").to_string(),
                    project_id: gs(e, "project_id").to_string(),
                    thread_id: gs(e, "thread_id").to_string(),
                    pillar_id: gs(e, "pillar_id").to_string(),
                    due_at: gn(e, "due_at"),
                    status,
                    last_activity_at: last_act,
                    delegated_thread: gs(e, "delegated_thread").to_string(),
                    created_at: created,
                    updated_at: at,
                };
                self.commitments.insert(id, c);
            }
            "FocusCommitmentActed" => {
                let id = gs(e, "id");
                if let Some(c) = self.commitments.get_mut(id) {
                    let act = gs(e, "action");
                    c.status = match act {
                        "resume" => "resumed",
                        "delegate" => "delegated",
                        "park" => "parked",
                        "archive" => "archived",
                        "done" => "done",
                        other if !other.is_empty() => other,
                        _ => &c.status,
                    }
                    .to_string();
                    let dt = gs(e, "delegated_thread");
                    if !dt.is_empty() {
                        c.delegated_thread = dt.to_string();
                    }
                    c.last_activity_at = at;
                    c.updated_at = at;
                }
            }
            "FocusBriefLogged" => {
                let id = gs(e, "id").to_string();
                let bkind = gs(e, "kind").to_string();
                let day_key = gs(e, "day_key").to_string();
                let brief = FocusBrief {
                    id: id.clone(),
                    kind: bkind.clone(),
                    day_key: day_key.clone(),
                    summary: gs(e, "summary").to_string(),
                    top_movers: gval_vec(e, "top_movers"),
                    meeting_prep: gval_vec(e, "meeting_prep"),
                    shipped: gval_vec(e, "shipped"),
                    loose_commitments: gval_vec(e, "loose_commitments"),
                    overnight_proposals: gval_vec(e, "overnight_proposals"),
                    at,
                };
                if bkind == "morning" && !day_key.is_empty() {
                    self.last_morning_day = day_key;
                } else if bkind == "eod" && !day_key.is_empty() {
                    self.last_eod_day = day_key;
                } else if bkind == "decay" {
                    self.last_decay_at = at;
                }
                // Replace if same id, else append and keep last 30 briefs.
                if let Some(slot) = self.briefs.iter_mut().find(|b| b.id == id && !id.is_empty()) {
                    *slot = brief;
                } else {
                    self.briefs.push(brief);
                    if self.briefs.len() > 30 {
                        let drop_n = self.briefs.len() - 30;
                        self.briefs.drain(0..drop_n);
                    }
                }
            }
            "FocusOvernightLaunched" => {
                let brief_id = gs(e, "brief_id");
                let prop_id = gs(e, "proposal_id");
                let thread_id = gs(e, "thread_id");
                if let Some(brief) = self.briefs.iter_mut().rev().find(|b| b.id == brief_id) {
                    for p in &mut brief.overnight_proposals {
                        if p["id"].as_str() == Some(prop_id) {
                            p["launchedThreadId"] = Value::String(thread_id.to_string());
                            p["launchedAt"] = json!(at);
                        }
                    }
                }
            }
            "FocusCalendarBlockLogged" => {
                let id = gs(e, "id").to_string();
                let summary = gs(e, "summary").to_string();
                if id.is_empty() || summary.is_empty() { return; }
                let blk = FocusCalendarBlock {
                    id: id.clone(),
                    summary,
                    start: gs(e, "start").to_string(),
                    end: gs(e, "end").to_string(),
                    status: {
                        let s = gs(e, "status");
                        if s.is_empty() { "scheduled" } else { s }.to_string()
                    },
                    at,
                };
                if let Some(slot) = self.calendar_blocks.iter_mut().find(|b| b.id == id) {
                    *slot = blk;
                } else {
                    self.calendar_blocks.push(blk);
                    if self.calendar_blocks.len() > 64 {
                        let drop_n = self.calendar_blocks.len() - 64;
                        self.calendar_blocks.drain(0..drop_n);
                    }
                }
            }
            _ => {}
        }
    }

    pub fn active_pillars(&self) -> Vec<&FocusPillar> {
        let mut v: Vec<&FocusPillar> = self.pillars.values().filter(|p| p.active).collect();
        v.sort_by_key(|p| (p.rank, p.id.clone()));
        v
    }

    pub fn latest_brief(&self, kind: &str) -> Option<&FocusBrief> {
        self.briefs.iter().rev().find(|b| b.kind == kind)
    }

    pub fn open_decisions(&self, now: u64) -> Vec<&FocusDecision> {
        let mut v: Vec<&FocusDecision> = self
            .decisions
            .values()
            .filter(|d| d.is_open_at(now))
            .collect();
        // Sort by urgency: soonest non-zero deadline first, then newest updated.
        v.sort_by_key(|d| {
            let dl = if d.deadline_at == 0 { u64::MAX } else { d.deadline_at };
            (dl, std::cmp::Reverse(d.updated_at))
        });
        v
    }
}

// ---------------------------------------------------------------------------
// Activity-Driven Autonomous Rhythm Engine
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RhythmAnalysis {
    pub day_key: String,
    pub active: bool,
    pub in_burst: bool,
    pub today_start_at: u64,
    pub last_activity_at: u64,
    pub today_msg_count: usize,
    pub typical_start_min: Option<u64>,
    pub typical_end_min: Option<u64>,
    pub morning_brief_due: bool,
    pub decay_due: bool,
    pub eod_sweep_due: bool,
}

/// Convert UTC epoch seconds + signed timezone offset (seconds east of UTC) to local day number
/// and minute-of-day (0..1439).
pub fn local_day_and_minute(ts: u64, tz_offset_s: i64) -> (u64, u64) {
    let shifted = if tz_offset_s >= 0 {
        ts.saturating_add(tz_offset_s as u64)
    } else {
        ts.saturating_sub(tz_offset_s.unsigned_abs())
    };
    (shifted / 86400, (shifted % 86400) / 60)
}

pub fn day_key_for(ts: u64, tz_offset_s: i64) -> String {
    let (d, _) = local_day_and_minute(ts, tz_offset_s);
    let (y, m, dd) = super::clock::civil(d);
    format!("{y:04}-{m:02}-{dd:02}")
}

/// Pure, deterministic activity-driven rhythm analyzer.
/// Never triggers on a blind clock when the person isn't active; stays silent during creative bursts.
pub fn analyze_rhythm(
    state: &FocusState,
    settings: &FocusSettings,
    now: u64,
    tz_offset_s: i64,
    has_decay_items: bool,
) -> RhythmAnalysis {
    let (today_day, now_min) = local_day_and_minute(now, tz_offset_s);
    let day_key = day_key_for(now, tz_offset_s);

    // Group timestamps by local day to observe real start/wind-down habits.
    let mut by_day: BTreeMap<u64, Vec<u64>> = BTreeMap::new();
    for &ts in &state.activity_ts {
        if ts <= now {
            let (d, _) = local_day_and_minute(ts, tz_offset_s);
            by_day.entry(d).or_default().push(ts);
        }
    }

    let today_msgs = by_day.get(&today_day).cloned().unwrap_or_default();
    let today_start_at = today_msgs.first().copied().unwrap_or(0);
    let last_activity_at = state
        .activity_ts
        .iter()
        .copied()
        .filter(|&t| t <= now)
        .last()
        .unwrap_or(0);

    let active = last_activity_at > 0 && now.saturating_sub(last_activity_at) <= ACTIVE_WINDOW_S;
    let recent_burst_count = state
        .activity_ts
        .iter()
        .filter(|&&t| t <= now && now.saturating_sub(t) <= BURST_WINDOW_S)
        .count();
    let in_burst = recent_burst_count >= BURST_MSG_THRESHOLD;

    // Learn typical start & end minute-of-day from prior active days (median).
    let mut prior_starts: Vec<u64> = vec![];
    let mut prior_ends: Vec<u64> = vec![];
    for (&d, msgs) in &by_day {
        if d < today_day && msgs.len() >= 2 {
            let (_, smin) = local_day_and_minute(*msgs.first().unwrap(), tz_offset_s);
            let (_, emin) = local_day_and_minute(*msgs.last().unwrap(), tz_offset_s);
            prior_starts.push(smin);
            prior_ends.push(emin);
        }
    }
    prior_starts.sort_unstable();
    prior_ends.sort_unstable();
    let typical_start_min = if prior_starts.is_empty() {
        None
    } else {
        Some(prior_starts[prior_starts.len() / 2])
    };
    let typical_end_min = if prior_ends.is_empty() {
        None
    } else {
        Some(prior_ends[prior_ends.len() / 2])
    };

    if !settings.is_adaptive() {
        return RhythmAnalysis {
            day_key,
            active,
            in_burst,
            today_start_at,
            last_activity_at,
            today_msg_count: today_msgs.len(),
            typical_start_min,
            typical_end_min,
            morning_brief_due: false,
            decay_due: false,
            eod_sweep_due: false,
        };
    }

    // 1. Morning Brief: fires around when the person actually starts their day.
    let prev_before_today = state
        .activity_ts
        .iter()
        .copied()
        .filter(|&t| t < today_start_at)
        .last()
        .unwrap_or(0);
    let had_overnight_gap =
        today_start_at > 0 && (prev_before_today == 0 || today_start_at.saturating_sub(prev_before_today) >= OVERNIGHT_GAP_S);
    let early_in_session = today_start_at > 0 && now.saturating_sub(today_start_at) <= 45 * 60;
    let morning_brief_due = state.last_morning_day != day_key
        && active
        && today_start_at > 0
        && (had_overnight_gap || early_in_session);

    // 2. Quiet Deadline / Commitment Decay Surfacing: silent during bursts, respects cooldown.
    let cooldown_ok =
        state.last_decay_at == 0 || now.saturating_sub(state.last_decay_at) >= DECAY_COOLDOWN_S;
    let decay_due = active && !in_burst && !morning_brief_due && cooldown_ok && has_decay_items;

    // 3. End-of-Day Sweep & Overnight Handoff: driven by actual work span & learned wind-down.
    // Must only fire AFTER today's Morning Brief has been logged (with sufficient elapsed time)
    // and within the afternoon/evening window (>= EOD_EARLIEST_LOCAL_MIN).
    let morning_done_today = state.last_morning_day == day_key;
    let morning_at = state
        .latest_brief("morning")
        .filter(|b| b.day_key == day_key)
        .map(|b| b.at)
        .unwrap_or(0);
    let enough_time_since_morning =
        morning_done_today && (morning_at == 0 || now.saturating_sub(morning_at) >= EOD_MIN_WORK_SPAN_S);

    let work_span = if today_start_at > 0 {
        now.saturating_sub(today_start_at)
    } else {
        0
    };
    let worked_today = work_span >= EOD_MIN_WORK_SPAN_S && today_msgs.len() >= 2;
    let in_eod_window = now_min >= EOD_EARLIEST_LOCAL_MIN;
    let near_learned_wind_down = typical_end_min
        .filter(|&end_m| end_m >= EOD_EARLIEST_LOCAL_MIN)
        .map(|end_m| now_min + 20 >= end_m && now_min <= end_m.saturating_add(45))
        .unwrap_or(false);
    let evening_or_full_day = in_eod_window
        && (work_span >= EOD_FULL_DAY_SPAN_S || (work_span >= EOD_MIN_WORK_SPAN_S && now_min >= 17 * 60 + 30));
    let eod_sweep_due = state.last_eod_day != day_key
        && active
        && !in_burst
        && !morning_brief_due
        && enough_time_since_morning
        && worked_today
        && in_eod_window
        && (near_learned_wind_down || evening_or_full_day);

    RhythmAnalysis {
        day_key,
        active,
        in_burst,
        today_start_at,
        last_activity_at,
        today_msg_count: today_msgs.len(),
        typical_start_min,
        typical_end_min,
        morning_brief_due,
        decay_due,
        eod_sweep_due,
    }
}

/// Items that have genuinely crossed a deadline or staleness threshold for quiet decay surfacing.
pub fn decay_candidates(state: &FocusState, now: u64) -> (Vec<String>, Vec<String>) {
    let urgent_decisions: Vec<String> = state
        .open_decisions(now)
        .into_iter()
        .filter(|d| d.deadline_at > 0 && d.deadline_at <= now.saturating_add(DEADLINE_SOON_S))
        .map(|d| d.id.clone())
        .collect();
    let stale_commitments: Vec<String> = state
        .commitments
        .values()
        .filter(|c| c.is_open())
        .filter(|c| {
            let overdue = c.due_at > 0 && c.due_at <= now.saturating_add(DEADLINE_SOON_S);
            let idle = c.last_activity_at > 0 && now.saturating_sub(c.last_activity_at) >= STALE_IDLE_S;
            overdue || idle
        })
        .map(|c| c.id.clone())
        .collect();
    (urgent_decisions, stale_commitments)
}

// ---------------------------------------------------------------------------
// Task Board Bridge & Internal Thread Filtering
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
struct TaskBoardEntry {
    item: super::ledger::Item,
    due_at: u64,
    idle_h: u64,
    urgency: &'static str,
    reason: String,
    priority_rank: u8,
    surface_in_radar: bool,
    is_decay: bool,
}

fn parse_due_day(due: &str) -> Option<u64> {
    if !super::ledger::date(due) {
        return None;
    }
    let y = due[..4].parse::<u64>().ok()?;
    let m = due[5..7].parse::<u64>().ok()?;
    let d = due[8..10].parse::<u64>().ok()?;
    Some(super::clock::days(y, m, d))
}

fn due_end_of_day_ts(due_day: u64, tz_offset_s: i64) -> u64 {
    let local_end = (due_day + 1).saturating_mul(86400).saturating_sub(1);
    if tz_offset_s >= 0 {
        local_end.saturating_sub(tz_offset_s as u64)
    } else {
        local_end.saturating_add(tz_offset_s.unsigned_abs())
    }
}

fn has_priority_token(s: &str) -> bool {
    let low = s.to_ascii_lowercase();
    if low.contains("high priority") || low.contains("high-priority") || low.contains("[!]") {
        return true;
    }
    low.split(|c: char| !c.is_ascii_alphanumeric())
        .any(|tok| matches!(tok, "p0" | "p1" | "urgent" | "critical" | "asap" | "blocker"))
}

fn is_high_priority_task(item: &super::ledger::Item) -> bool {
    let first_note = item.notes.lines().next().unwrap_or("");
    has_priority_token(&item.title) || has_priority_token(&item.group) || has_priority_token(first_note)
}

fn task_board_context(item: &super::ledger::Item) -> String {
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

fn task_board_owner_label(st: &crate::state::State, owner: &str) -> String {
    if owner.is_empty() {
        return String::new();
    }
    st.bots_nav
        .get(owner)
        .map(|b| b.name.clone())
        .unwrap_or_else(|| owner.to_string())
}

fn open_task_board_entries(
    st: &crate::state::State,
    now: u64,
    tz_offset_s: i64,
) -> Vec<TaskBoardEntry> {
    let (today_day, _) = local_day_and_minute(now, tz_offset_s);
    let mut entries = Vec::new();
    for (k, v) in st.settings_prefix("board.") {
        let Some(id) = k.strip_prefix("board.") else { continue };
        let Ok(o) = serde_json::from_str::<Value>(v) else { continue };
        let item = super::ledger::Item::stored(id, &o);
        if !matches!(item.status.as_str(), "doing" | "blocked" | "todo") {
            continue;
        }
        let due_day = parse_due_day(&item.due);
        let due_at = due_day.map(|d| due_end_of_day_ts(d, tz_offset_s)).unwrap_or(0);
        let last_ts = item.updated.max(item.at);
        let idle_h = if last_ts > 0 { now.saturating_sub(last_ts) / 3600 } else { 0 };
        let overdue = due_day.is_some_and(|d| d < today_day);
        let due_today = due_day.is_some_and(|d| d == today_day);
        let due_soon = due_day.is_some_and(|d| d > today_day && d <= today_day + 2);
        let stale = idle_h >= STALE_IDLE_S / 3600;
        let high_prio = is_high_priority_task(&item);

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
                // "todo"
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
        entries.push(TaskBoardEntry {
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

/// Task Board item IDs that warrant quiet decay surfacing (blocked, overdue, due today, or stale >= 48h).
pub fn task_board_decay_ids(st: &crate::state::State, now: u64, tz_offset_s: i64) -> Vec<String> {
    open_task_board_entries(st, now, tz_offset_s)
        .into_iter()
        .filter(|e| e.is_decay)
        .map(|e| e.item.id)
        .collect()
}

/// Returns true for internal coordination/mailroom/bot-pair threads that must not surface as
/// user-facing shipped work or radar threads.
pub fn is_internal_thread(st: &crate::state::State, tid: &str, t: &crate::state::Thread) -> bool {
    if st.run_hidden(tid) || st.bot_threads_has(tid) || t.project.is_empty() {
        return true;
    }
    let title_low = t.title.to_ascii_lowercase();
    title_low.contains("private coordination") || t.title.contains(" <-> ")
}

fn is_internal_shipped_entry(st: &crate::state::State, entry: &Value) -> bool {
    if let Some(tid) = entry["threadId"].as_str().filter(|s| !s.is_empty()) {
        if crate::state::is_mail_run_id(tid) || st.run_hidden(tid) || st.bot_threads_has(tid) {
            return true;
        }
        if let Some(t) = st.threads.get(tid) {
            if is_internal_thread(st, tid, t) {
                return true;
            }
        }
    }
    let title = entry["title"].as_str().unwrap_or("");
    let title_low = title.to_ascii_lowercase();
    title_low.contains("private coordination") || title.contains(" <-> ")
}

// ---------------------------------------------------------------------------
// Live Snapshot & Brief Synthesis (combines FocusState + hub State)
// ---------------------------------------------------------------------------

pub fn kind_label(kind: &str) -> &'static str {
    match kind {
        "fab_hold" => "Fab Hold",
        "email_draft" => "Email Draft",
        "calendar_invite" => "Calendar Invite",
        "pr_approval" => "PR Approval",
        "design_signoff" => "Design Sign-off",
        _ => "Decision",
    }
}

pub fn deadline_badge(deadline_at: u64, now: u64) -> (&'static str, String) {
    if deadline_at == 0 {
        return ("normal", "No deadline".to_string());
    }
    if deadline_at <= now {
        let over_h = (now - deadline_at) / 3600;
        let label = if over_h < 1 {
            "Overdue".to_string()
        } else if over_h < 24 {
            format!("Overdue {over_h}h")
        } else {
            format!("Overdue {}d", over_h / 24)
        };
        return ("overdue", label);
    }
    let rem = deadline_at - now;
    if rem <= 4 * 3600 {
        let h = (rem / 3600).max(1);
        ("urgent", format!("Due in {h}h"))
    } else if rem <= 24 * 3600 {
        let h = rem / 3600;
        ("soon", format!("Due in {h}h"))
    } else {
        let d = rem / 86400;
        ("normal", format!("Due in {d}d"))
    }
}

/// Builds the full cross-client JSON snapshot for `focus.get` (used by GPUI, Web, iOS, Android).
pub fn build_view_payload(
    focus: &FocusState,
    st: &crate::state::State,
    now: u64,
    tz_offset_s: i64,
) -> Value {
    let settings = FocusSettings::from_lookup(|k| st.settings.get(k).map(String::as_str));
    if !settings.enabled {
        return json!({
            "enabled": false,
            "soloCalendar": settings.solo_calendar,
            "rhythm": settings.rhythm,
            "pendingCount": 0
        });
    }

    let (urgent_d, stale_c) = decay_candidates(focus, now);
    let tb_entries = open_task_board_entries(st, now, tz_offset_s);
    let tb_by_id: HashMap<&str, &TaskBoardEntry> = tb_entries
        .iter()
        .map(|e| (e.item.id.as_str(), e))
        .collect();
    let has_tb_decay = tb_entries.iter().any(|e| e.is_decay);
    let rhythm = analyze_rhythm(
        focus,
        &settings,
        now,
        tz_offset_s,
        !urgent_d.is_empty() || !stale_c.is_empty() || has_tb_decay,
    );

    let pillar_titles: HashMap<&str, &str> = focus
        .pillars
        .values()
        .map(|p| (p.id.as_str(), p.title.as_str()))
        .collect();

    // Open decisions sorted by deadline urgency.
    let open_decs = focus.open_decisions(now);
    let decisions_json: Vec<Value> = open_decs
        .iter()
        .map(|d| {
            let (urgency, due_label) = deadline_badge(d.deadline_at, now);
            let proj_title = st
                .projects
                .get(&d.project_id)
                .map(|p| p.title.as_str())
                .unwrap_or("");
            let pillar_title = pillar_titles.get(d.pillar_id.as_str()).copied().unwrap_or("");
            json!({
                "id": d.id,
                "title": d.title,
                "context": d.context,
                "kind": d.kind,
                "kindLabel": kind_label(&d.kind),
                "deadlineAt": d.deadline_at,
                "urgency": urgency,
                "dueLabel": due_label,
                "pillarId": d.pillar_id,
                "pillarTitle": pillar_title,
                "threadId": d.thread_id,
                "projectId": d.project_id,
                "projectTitle": proj_title,
                "stagedAction": d.staged_action,
                "guardrailNote": guardrail_note_for_kind(&d.kind, &d.staged_action),
                "status": d.status,
                "rev": d.rev,
                "snoozeUntil": d.snooze_until,
            })
        })
        .collect();

    // Radar: explicit open commitments + live drifting/needs-you threads & idle projects from hub State.
    let mut radar: Vec<Value> = vec![];
    let mut seen_threads: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut seen_projects: std::collections::HashSet<String> = std::collections::HashSet::new();

    for c in focus.commitments.values().filter(|c| c.is_open()) {
        if !c.thread_id.is_empty() {
            seen_threads.insert(c.thread_id.clone());
        }
        let idle_h = if c.last_activity_at > 0 {
            now.saturating_sub(c.last_activity_at) / 3600
        } else {
            0
        };
        let (urgency, due_label) = if c.due_at > 0 {
            deadline_badge(c.due_at, now)
        } else if idle_h >= 48 {
            ("soon", format!("Idle {}d", idle_h / 24))
        } else {
            ("normal", "Open".to_string())
        };
        let proj_title = st
            .projects
            .get(&c.project_id)
            .map(|p| p.title.as_str())
            .unwrap_or("");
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

    // Surface active Task Board items (`doing`, `blocked`, and overdue/high-priority/stale `todo`) into Radar.
    let active_pillars = focus.active_pillars();
    for e in tb_entries.iter().filter(|e| e.surface_in_radar).take(10) {
        let proj_title = st
            .projects
            .get(&e.item.project)
            .map(|p| p.title.as_str())
            .unwrap_or("");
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
            "context": task_board_context(&e.item),
            "owner": task_board_owner_label(st, &e.item.owner),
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

    // Add live threads waiting on the person (`pending > 0`) or idle open threads (>= 48h).
    let mut live_threads: Vec<(&String, &crate::state::Thread)> = st
        .threads
        .iter()
        .filter(|(tid, t)| {
            !t.deleted
                && !t.archived
                && t.settled_at == 0
                && !is_internal_thread(st, tid, t)
                && !seen_threads.contains(tid.as_str())
                && (t.pending > 0 || (t.activity > 0 && now.saturating_sub(t.activity) >= STALE_IDLE_S))
        })
        .collect();
    live_threads.sort_by_key(|(_, t)| (std::cmp::Reverse(t.pending), t.activity));
    for (tid, t) in live_threads.into_iter().take(6) {
        let idle_h = if t.activity > 0 {
            now.saturating_sub(t.activity) / 3600
        } else {
            0
        };
        let (urgency, reason) = if t.pending > 0 {
            ("urgent", "Needs you".to_string())
        } else {
            ("soon", format!("Drifting {}d", (idle_h / 24).max(1)))
        };
        let proj_title = st
            .projects
            .get(&t.project)
            .map(|p| p.title.as_str())
            .unwrap_or("");
        seen_projects.insert(t.project.clone());
        radar.push(json!({
            "id": format!("thread:{tid}"),
            "source": "thread",
            "title": if t.title.is_empty() { tid.as_str() } else { t.title.as_str() },
            "context": format!("Thread in {}", if proj_title.is_empty() { "workspace" } else { proj_title }),
            "owner": "",
            "projectId": t.project,
            "projectTitle": proj_title,
            "threadId": tid,
            "pillarId": "",
            "pillarTitle": "",
            "dueAt": 0,
            "idleHours": idle_h,
            "urgency": urgency,
            "reason": reason,
            "status": "open",
        }));
    }

    // Add live projects that have open threads all idle >= 72h.
    for (pid, proj) in &st.projects {
        if proj.removed || seen_projects.contains(pid) {
            continue;
        }
        let open_ts: Vec<&crate::state::Thread> = st
            .threads
            .values()
            .filter(|t| t.project == *pid && !t.deleted && !t.archived && t.settled_at == 0)
            .collect();
        if open_ts.is_empty() {
            continue;
        }
        let newest = open_ts.iter().map(|t| t.activity).max().unwrap_or(0);
        if newest > 0 && now.saturating_sub(newest) >= 72 * 3600 {
            let idle_h = now.saturating_sub(newest) / 3600;
            radar.push(json!({
                "id": format!("project:{pid}"),
                "source": "project",
                "title": proj.title,
                "context": format!("{} open thread(s) idle", open_ts.len()),
                "owner": "",
                "projectId": pid,
                "projectTitle": proj.title,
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
    }

    // Pillars enriched with mapped project names & open decision/radar counts.
    let pillars_json: Vec<Value> = focus
        .active_pillars()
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
                .map(|pid| {
                    st.projects
                        .get(pid)
                        .map(|pr| pr.title.clone())
                        .unwrap_or_else(|| pid.clone())
                })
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

    let morning_brief = focus.latest_brief("morning").map(|b| {
        // Reconcile topMovers deadlines, pillar titles, and live open status against decisions/commitments
        // so the brief never disagrees with the cards below after an approve/delegate/snooze/drop.
        let dec_titles: std::collections::HashSet<&str> =
            open_decs.iter().map(|d| d.title.as_str()).collect();
        let top_movers: Vec<Value> = b
            .top_movers
            .iter()
            .filter_map(|m| {
                let mut obj = m.clone();
                let mid = m["decisionId"]
                    .as_str()
                    .or_else(|| m["id"].as_str())
                    .unwrap_or("");
                let mtitle = m["title"].as_str().unwrap_or("");
                if let Some(d) = focus
                    .decisions
                    .get(mid)
                    .or_else(|| focus.decisions.values().find(|d| !mtitle.is_empty() && d.title == mtitle))
                {
                    if !open_decs.iter().any(|od| od.id == d.id) {
                        return None;
                    }
                    let (_, live_due) = deadline_badge(d.deadline_at, now);
                    if !live_due.is_empty() {
                        obj["detail"] = Value::String(live_due);
                    }
                    if let Some(&pt) = pillar_titles.get(d.pillar_id.as_str()) {
                        obj["pillarTitle"] = Value::String(pt.to_string());
                    }
                } else if let Some(c) = focus
                    .commitments
                    .get(mid)
                    .or_else(|| focus.commitments.values().find(|c| !mtitle.is_empty() && c.title == mtitle))
                {
                    if !c.is_open() {
                        return None;
                    }
                    let idle_h = if c.last_activity_at > 0 { now.saturating_sub(c.last_activity_at) / 3600 } else { 0 };
                    let live_due = if c.due_at > 0 {
                        deadline_badge(c.due_at, now).1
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
        // Re-derive the summary lead line dynamically from live open decisions & active task board items so counts never go stale after acting.
        let surfaced_tb: Vec<&TaskBoardEntry> = tb_entries.iter().filter(|e| e.surface_in_radar).collect();
        let open_commitments: Vec<&FocusCommitment> = focus.commitments.values().filter(|c| c.is_open()).collect();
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
        // Omit meetingPrep rows that duplicate open decision titles.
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
    let eod_sweep = focus.latest_brief("eod").map(|b| {
        // Filter out internal mailcoord-* / run* / bot-pair coordination noise even from previously logged briefs.
        let shipped: Vec<Value> = b
            .shipped
            .iter()
            .filter(|s| !is_internal_shipped_entry(st, s))
            .cloned()
            .collect();
        // Reconcile looseCommitments against live commitments and open Task Board items.
        let loose_commitments: Vec<Value> = b
            .loose_commitments
            .iter()
            .filter(|lc| {
                let id = lc["id"].as_str().unwrap_or("");
                if let Some(tb_id) = id.strip_prefix("task_board:") {
                    tb_by_id.contains_key(tb_id)
                } else if let Some(c) = focus.commitments.get(id) {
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
            "morningBriefAt": focus.latest_brief("morning").map(|b| b.at).unwrap_or(0),
            "eodSweepAt": focus.latest_brief("eod").map(|b| b.at).unwrap_or(0),
        },
        "pillars": pillars_json,
        "decisions": decisions_json,
        "radar": radar,
        "morningBrief": morning_brief,
        "eodSweep": eod_sweep,
    })
}

/// Synthesizes a fresh Morning Brief or End-of-Day Sweep event from live hub state + FocusState.
pub fn synthesize_brief_event(
    id: String,
    kind: &str,
    focus: &FocusState,
    st: &crate::state::State,
    now: u64,
    tz_offset_s: i64,
) -> Value {
    let day_key = day_key_for(now, tz_offset_s);
    let open_decs = focus.open_decisions(now);
    let pillars = focus.active_pillars();
    let tb_entries = open_task_board_entries(st, now, tz_offset_s);
    let surfaced_tb: Vec<&TaskBoardEntry> = tb_entries.iter().filter(|e| e.surface_in_radar).collect();

    if kind == "eod" {
        let (today_day, _) = local_day_and_minute(now, tz_offset_s);
        let mut shipped_threads: Vec<(&String, &crate::state::Thread)> = st
            .threads
            .iter()
            .filter(|(tid, t)| {
                !t.deleted
                    && !is_internal_thread(st, tid, t)
                    && t.activity > 0
                    && local_day_and_minute(t.activity, tz_offset_s).0 == today_day
                    && (t.settled_at > 0 || t.turn == crate::state::Turn::Completed)
            })
            .collect();
        shipped_threads.sort_by(|(aid, a), (bid, b)| {
            (b.settled_at > 0)
                .cmp(&(a.settled_at > 0))
                .then_with(|| b.activity.cmp(&a.activity))
                .then_with(|| aid.cmp(bid))
        });
        let mut shipped: Vec<Value> = shipped_threads
            .into_iter()
            .take(5)
            .map(|(tid, t)| {
                let proj = st.projects.get(&t.project).map(|p| p.title.as_str()).unwrap_or("");
                json!({"threadId": tid, "title": t.title, "project": proj})
            })
            .collect();
        if shipped.is_empty() {
            shipped.push(json!({"title": "Active progress captured across workspace threads", "project": ""}));
        }

        let mut loose_commitments: Vec<Value> = focus
            .commitments
            .values()
            .filter(|c| c.is_open())
            .take(4)
            .map(|c| json!({"id": c.id, "source": "commitment", "title": c.title, "owner": c.owner}))
            .collect();
        for e in surfaced_tb.iter().take(6usize.saturating_sub(loose_commitments.len())) {
            loose_commitments.push(json!({
                "id": format!("task_board:{}", e.item.id),
                "source": "task_board",
                "title": e.item.title,
                "owner": task_board_owner_label(st, &e.item.owner),
                "status": e.item.status,
                "reason": e.reason,
            }));
        }

        let mut overnight: Vec<Value> = vec![];
        for (idx, p) in pillars.iter().take(2).enumerate() {
            let proj = p.projects.first().cloned().unwrap_or_default();
            overnight.push(json!({
                "id": format!("ov-{}-{}", day_key, idx + 1),
                "title": format!("Overnight prep: {}", p.title),
                "project": proj,
                "prompt": format!("Review open threads and blockers for pillar '{}', draft concise next-step notes, and stage any external messages for morning approval.", p.title),
                "launchedThreadId": "",
            }));
        }
        if overnight.is_empty() {
            overnight.push(json!({
                "id": format!("ov-{}-1", day_key),
                "title": "Overnight workspace triage & morning brief prep",
                "project": "",
                "prompt": "Summarize today's open threads, identify stale commitments, and stage morning decisions for 1-click review.",
                "launchedThreadId": "",
            }));
        }

        let summary = if loose_commitments.is_empty() {
            format!(
                "{} shipped today · {} pending decision(s) · {} overnight handoff proposal(s) ready.",
                shipped.len(),
                open_decs.len(),
                overnight.len()
            )
        } else {
            format!(
                "{} shipped today · {} pending decision(s) · {} open commitment(s)/task(s) · {} overnight handoff proposal(s) ready.",
                shipped.len(),
                open_decs.len(),
                loose_commitments.len(),
                overnight.len()
            )
        };
        json!({
            "$": "FocusBriefLogged",
            "id": id,
            "kind": "eod",
            "day_key": day_key,
            "summary": summary,
            "shipped": shipped,
            "loose_commitments": loose_commitments,
            "overnight_proposals": overnight,
            "at": now,
        })
    } else {
        // Morning brief
        let mut top_movers: Vec<Value> = open_decs
            .iter()
            .take(3)
            .map(|d| {
                let (_, due) = deadline_badge(d.deadline_at, now);
                json!({"decisionId": d.id, "title": d.title, "detail": due, "kind": kind_label(&d.kind)})
            })
            .collect();
        if top_movers.len() < 3 {
            for e in surfaced_tb.iter().take(3 - top_movers.len()) {
                top_movers.push(json!({
                    "taskBoardId": e.item.id,
                    "title": e.item.title,
                    "detail": e.reason,
                    "kind": "Task Board",
                }));
            }
        }
        if top_movers.len() < 3 {
            for c in focus.commitments.values().filter(|c| c.is_open()).take(3 - top_movers.len()) {
                let detail = if c.due_at > 0 {
                    deadline_badge(c.due_at, now).1
                } else {
                    "Open commitment".to_string()
                };
                top_movers.push(json!({
                    "id": c.id,
                    "title": c.title,
                    "detail": detail,
                    "kind": "Commitment",
                }));
            }
        }
        if top_movers.len() < 3 {
            for p in pillars.iter().take(3 - top_movers.len()) {
                top_movers.push(json!({"pillarId": p.id, "title": p.title, "detail": p.detail, "kind": "Pillar"}));
            }
        }
        let meeting_prep: Vec<Value> = open_decs
            .iter()
            .filter(|d| d.kind == "calendar_invite" || d.kind == "email_draft")
            .take(3)
            .map(|d| json!({"decisionId": d.id, "title": d.title, "note": guardrail_note_for_kind(&d.kind, &d.staged_action)}))
            .collect();

        let summary = if open_decs.is_empty() && !surfaced_tb.is_empty() {
            let blocked_or_overdue = surfaced_tb
                .iter()
                .filter(|e| e.item.status == "blocked" || e.urgency == "overdue")
                .count();
            if blocked_or_overdue > 0 {
                format!(
                    "Top {} needle-movers ready · {} active task(s) on your task board ({} blocked/overdue).",
                    top_movers.len(),
                    surfaced_tb.len(),
                    blocked_or_overdue
                )
            } else {
                format!(
                    "Top {} needle-movers ready · {} active task(s) on your task board.",
                    top_movers.len(),
                    surfaced_tb.len()
                )
            }
        } else if !surfaced_tb.is_empty() {
            format!(
                "Top {} needle-movers ready · {} decision(s) waiting on your 1-click sign-off · {} active task(s) on board.",
                top_movers.len(),
                open_decs.len(),
                surfaced_tb.len()
            )
        } else {
            format!(
                "Top {} needle-movers ready · {} decision(s) waiting on your 1-click sign-off.",
                top_movers.len(),
                open_decs.len()
            )
        };
        json!({
            "$": "FocusBriefLogged",
            "id": id,
            "kind": "morning",
            "day_key": day_key,
            "summary": summary,
            "top_movers": top_movers,
            "meeting_prep": meeting_prep,
            "at": now,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(enabled: bool, solo_calendar: bool, rhythm: &str) -> FocusSettings {
        FocusSettings { enabled, solo_calendar, rhythm: rhythm.to_string() }
    }

    #[test]
    fn default_settings_are_strictly_off() {
        let s = FocusSettings::from_lookup(|_| None);
        assert!(!s.enabled);
        assert!(!s.solo_calendar);
        assert!(!s.is_adaptive());
    }

    #[test]
    fn guardrails_never_auto_send_email_or_external_calendar_invite() {
        let permissive = settings(true, true, "adaptive");
        let strict = settings(true, false, "adaptive");

        // 1. Emails are NEVER auto-sent even with all settings ON.
        assert!(matches!(
            evaluate_autonomy(
                &ActionKind::EmailSend { to: vec!["investor@example.com".into()], subject: "Q4 update".into() },
                &permissive
            ),
            AutonomyDecision::RequireExplicitApproval { guardrail_code: "email_never_autosend", .. }
        ));
        // Drafting an email is autonomous.
        assert_eq!(
            evaluate_autonomy(
                &ActionKind::EmailDraft { to: vec!["investor@example.com".into()], subject: "Q4 update".into() },
                &strict
            ),
            AutonomyDecision::AllowedAutonomous
        );

        // 2. External calendar invites are NEVER auto-created even when solo_calendar is ON.
        assert!(matches!(
            evaluate_autonomy(
                &ActionKind::CalendarCreate {
                    summary: "Investor sync".into(),
                    attendees: vec!["partner@vc.example.com".into()],
                    owner_email: Some("founder@example.com".into()),
                },
                &permissive
            ),
            AutonomyDecision::RequireExplicitApproval { guardrail_code: "external_calendar_never_auto", .. }
        ));

        // 3. Solo personal calendar blocks (0 external attendees) are gated by solo_calendar setting.
        assert!(matches!(
            evaluate_autonomy(
                &ActionKind::CalendarCreate {
                    summary: "Deep work: schematic review".into(),
                    attendees: vec![],
                    owner_email: Some("founder@example.com".into()),
                },
                &strict
            ),
            AutonomyDecision::RequireExplicitApproval { guardrail_code: "solo_calendar_opt_in_required", .. }
        ));
        assert_eq!(
            evaluate_autonomy(
                &ActionKind::CalendarCreate {
                    summary: "Deep work: schematic review".into(),
                    attendees: vec!["founder@example.com".into()],
                    owner_email: Some("founder@example.com".into()),
                },
                &permissive
            ),
            AutonomyDecision::AllowedAutonomous
        );

        // 4. Internal research, drafting, and background thread delegation are autonomous.
        assert_eq!(evaluate_autonomy(&ActionKind::InternalResearch, &strict), AutonomyDecision::AllowedAutonomous);
        assert_eq!(evaluate_autonomy(&ActionKind::DraftSummary, &strict), AutonomyDecision::AllowedAutonomous);
        assert_eq!(evaluate_autonomy(&ActionKind::BackgroundThreadDelegate, &strict), AutonomyDecision::AllowedAutonomous);
    }

    #[test]
    fn activity_rhythm_morning_burst_decay_and_eod() {
        let mut fs = FocusState::default();
        let cfg = settings(true, false, "adaptive");
        let tz = -5 * 3600; // EST
        // Day 1 (prior day): started 08:30 local, ended 18:00 local
        let day1_base: u64 = 1_796_500_800; // 2026-12-05 00:00 UTC -> let's align cleanly via clock::days
        let d1 = super::super::clock::days(2026, 12, 5) * 86400 + 5 * 3600; // 00:00 EST
        let d2 = super::super::clock::days(2026, 12, 6) * 86400 + 5 * 3600; // 00:00 EST
        let _ = day1_base;

        fs.apply_event(&json!({"$":"MessagePosted","role":"user","at":d1 + 8*3600 + 30*60}));
        fs.apply_event(&json!({"$":"MessagePosted","role":"user","at":d1 + 18*3600}));

        // Day 2: user has NOT started yet at 08:30 -> must NOT fire morning brief blindly!
        let r0 = analyze_rhythm(&fs, &cfg, d2 + 8 * 3600 + 30 * 60, tz, true);
        assert!(!r0.active);
        assert!(!r0.morning_brief_due);
        assert!(!r0.decay_due);

        // Day 2: user sends their first message at 09:15 -> Morning Brief fires!
        let start2 = d2 + 9 * 3600 + 15 * 60;
        fs.apply_event(&json!({"$":"MessagePosted","role":"user","at":start2}));
        let r1 = analyze_rhythm(&fs, &cfg, start2 + 60, tz, true);
        assert!(r1.active);
        assert!(r1.morning_brief_due);
        assert!(!r1.decay_due, "morning brief takes precedence over decay");

        // Record morning brief fired for today
        fs.apply_event(&json!({"$":"FocusBriefLogged","id":"mb-1","kind":"morning","day_key":r1.day_key,"summary":"hi","at":start2 + 60}));

        // Creative burst: 4 messages in 6 minutes -> decay MUST stay silent!
        let burst_t = d2 + 11 * 3600;
        for off in [0, 90, 180, 270] {
            fs.apply_event(&json!({"$":"MessagePosted","role":"user","at":burst_t + off}));
        }
        let r_burst = analyze_rhythm(&fs, &cfg, burst_t + 300, tz, true);
        assert!(r_burst.in_burst);
        assert!(!r_burst.decay_due, "must stay silent during creative bursts");

        // Calm active moment at 14:00 -> decay surfaces!
        let calm_t = d2 + 14 * 3600;
        fs.apply_event(&json!({"$":"MessagePosted","role":"user","at":calm_t}));
        let r_decay = analyze_rhythm(&fs, &cfg, calm_t + 120, tz, true);
        assert!(r_decay.active && !r_decay.in_burst);
        assert!(r_decay.decay_due);

        // Wind-down around 17:50 (within 20m of prior 18:00 end) -> EOD Sweep fires!
        let eod_t = d2 + 17 * 3600 + 50 * 60;
        fs.apply_event(&json!({"$":"MessagePosted","role":"user","at":eod_t}));
        let r_eod = analyze_rhythm(&fs, &cfg, eod_t + 60, tz, false);
        assert!(r_eod.eod_sweep_due);

        // When focus.enabled is OFF, nothing ever fires.
        let off = settings(false, false, "adaptive");
        let r_off = analyze_rhythm(&fs, &off, eod_t + 60, tz, true);
        assert!(!r_off.morning_brief_due && !r_off.decay_due && !r_off.eod_sweep_due);
    }

    #[test]
    fn event_fold_decisions_snooze_and_overnight_launch() {
        let mut fs = FocusState::default();
        let now = 1_796_670_000;
        fs.apply_event(&json!({"$":"FocusPillarSet","id":"p1","title":"Ship Rev C","detail":"Fab release","projects":["proj1"],"rank":1,"active":true,"at":now}));
        fs.apply_event(&json!({
            "$":"FocusDecisionSet","id":"d1","title":"Release Rev C Gerbers","context":"Fab hold on impedance",
            "kind":"fab_hold","deadline_at":now + 7200,"pillar_id":"p1","status":"pending",
            "staged_action":{"type":"fab_release","order_id":"FAB-442"},"at":now
        }));
        assert_eq!(fs.open_decisions(now).len(), 1);

        // Snooze for 2h -> hidden at now+60, reopens at now+7200
        fs.apply_event(&json!({"$":"FocusDecisionActed","id":"d1","action":"snooze","snooze_until":now + 7200,"at":now + 10}));
        assert_eq!(fs.open_decisions(now + 60).len(), 0);
        assert_eq!(fs.open_decisions(now + 7200).len(), 1);

        // Approve -> closed
        fs.apply_event(&json!({"$":"FocusDecisionActed","id":"d1","action":"approve","at":now + 7210}));
        assert_eq!(fs.open_decisions(now + 7220).len(), 0);

        // Overnight launch updates brief proposal
        fs.apply_event(&json!({
            "$":"FocusBriefLogged","id":"eod-1","kind":"eod","day_key":"2026-12-07","summary":"Done",
            "overnight_proposals":[{"id":"ov-1","title":"Run DRC sweep","project":"proj1","prompt":"Run DRC","launchedThreadId":""}],
            "at":now
        }));
        fs.apply_event(&json!({"$":"FocusOvernightLaunched","brief_id":"eod-1","proposal_id":"ov-1","thread_id":"t-99","at":now + 5}));
        assert_eq!(fs.latest_brief("eod").unwrap().overnight_proposals[0]["launchedThreadId"], "t-99");
    }

    #[test]
    fn restart_and_midnight_duplicate_brief_suppression() {
        let tz = -5 * 3600;
        let cfg = settings(true, false, "adaptive");
        // Day 1: 2026-12-07 09:00 local (UTC 14:00)
        let d1_start = 1_796_652_000u64;
        let events = vec![
            json!({"$":"MessagePosted","role":"user","text":"Morning check-in","at":d1_start}),
            json!({"$":"FocusBriefLogged","id":"fb-1","kind":"morning","day_key":day_key_for(d1_start, tz),"summary":"Morning brief","at":d1_start + 30}),
        ];
        // Simulate hub restart by folding events into a brand-new FocusState.
        let mut restarted = FocusState::default();
        for ev in &events {
            restarted.apply_event(ev);
        }
        // Same day after restart -> must NOT emit duplicate morning brief.
        let r_same = analyze_rhythm(&restarted, &cfg, d1_start + 120, tz, false);
        assert!(!r_same.morning_brief_due, "duplicate morning brief after restart on same day");

        // Next day after midnight + overnight gap (2026-12-08 08:30 local) -> morning brief due!
        let d2_start = d1_start + 23 * 3600 + 1800;
        restarted.apply_event(&json!({"$":"MessagePosted","role":"user","text":"Starting day 2","at":d2_start}));
        let r_next = analyze_rhythm(&restarted, &cfg, d2_start + 60, tz, false);
        assert!(r_next.morning_brief_due, "morning brief should fire on new local day after overnight gap");
    }

    #[test]
    fn activity_ignores_synthetic_and_bot_messages_and_tracks_calendar_blocks() {
        let mut fs = FocusState::default();
        let now = 1_796_670_000u64;
        // Synthetic / system / bot messages must NOT pollute activity_ts
        fs.apply_event(&json!({"$":"MessagePosted","role":"user","text":"[focus:morning] synth","at":now}));
        fs.apply_event(&json!({"$":"MessagePosted","role":"user","system":true,"text":"wake","at":now + 10}));
        fs.apply_event(&json!({"$":"MessagePosted","role":"user","from":"bot:uber","text":"ping","at":now + 20}));
        assert!(fs.activity_ts.is_empty());

        // Real human message is recorded
        fs.apply_event(&json!({"$":"MessagePosted","role":"user","text":"Review Rev C gerbers","at":now + 30}));
        assert_eq!(fs.activity_ts, vec![now + 30]);

        // Calendar block event persists cleanly
        fs.apply_event(&json!({"$":"FocusCalendarBlockLogged","id":"cb-1","summary":"Deep PCB routing","start":"2026-12-07T14:00:00Z","end":"2026-12-07T15:30:00Z","status":"recorded","at":now + 40}));
        assert_eq!(fs.calendar_blocks.len(), 1);
        assert_eq!(fs.calendar_blocks[0].summary, "Deep PCB routing");

        // CalendarUpdate with external attendees is ALWAYS blocked from autonomous execution
        let solo_on = settings(true, true, "adaptive");
        let upd = evaluate_autonomy(
            &ActionKind::CalendarUpdate {
                id: "ev-1".into(),
                attendees: vec!["partner@external.example.com".into()],
                owner_email: Some("founder@acme.example.com".into()),
            },
            &solo_on,
        );
        assert!(matches!(upd, AutonomyDecision::RequireExplicitApproval { guardrail_code: "external_calendar_never_auto", .. }));
    }

    #[test]
    fn morning_brief_rederives_after_decision_act() {
        let mut fs = FocusState::default();
        let now = 1_796_670_000u64;
        fs.apply_event(&json!({"$":"FocusPillarSaved","id":"pil-1","title":"Ship Rev C","rank":1,"at":now}));
        fs.apply_event(&json!({"$":"FocusDecisionSet","id":"d-1","kind":"fab_hold","pillar_id":"pil-1","title":"Approve Rev C stackup","deadline_at":now + 7200,"at":now}));
        fs.apply_event(&json!({"$":"FocusDecisionSet","id":"d-2","kind":"email_draft","pillar_id":"pil-1","title":"Reply to Sarah Chen","deadline_at":now + 18000,"at":now}));
        fs.apply_event(&json!({
            "$":"FocusBriefLogged","id":"mb-1","kind":"morning","day_key":"2026-12-07",
            "summary":"2 decisions need your sign-off today; Approve Rev C stackup is first.",
            "top_movers":[
                {"decisionId":"d-1","kind":"Fab Hold","title":"Approve Rev C stackup","detail":"Due in 2h"},
                {"decisionId":"d-2","kind":"Email Draft","title":"Reply to Sarah Chen","detail":"Due in 5h"}
            ],
            "at":now
        }));

        let mut st = crate::state::State::default();
        st.settings.insert(SETTING_ENABLED.to_string(), "on".to_string());
        let before = build_view_payload(&fs, &st, now, -5 * 3600);
        assert_eq!(before["morningBrief"]["topMovers"].as_array().unwrap().len(), 2);
        assert!(before["morningBrief"]["summary"].as_str().unwrap().starts_with("2 decisions"));

        // Approve d-2 -> morning brief must immediately drop d-2 and update summary count to 1.
        fs.apply_event(&json!({"$":"FocusDecisionActed","id":"d-2","action":"approve","at":now + 10}));
        let after = build_view_payload(&fs, &st, now + 10, -5 * 3600);
        let movers = after["morningBrief"]["topMovers"].as_array().unwrap();
        assert_eq!(movers.len(), 1);
        assert_eq!(movers[0]["title"], "Approve Rev C stackup");
        assert!(after["morningBrief"]["summary"].as_str().unwrap().starts_with("1 decision needs"));
    }

    #[test]
    fn task_board_bridges_into_radar_morning_brief_and_eod_sweep() {
        let mut fs = FocusState::default();
        let tz = -5 * 3600;
        // 2026-12-08 14:00 EST
        let d_today = super::super::clock::days(2026, 12, 8) * 86400 + 5 * 3600;
        let now = d_today + 14 * 3600;

        let mut st = crate::state::State::default();
        st.settings.insert(SETTING_ENABLED.to_string(), "on".to_string());
        st.apply(&json!({"$":"ProjectCreated","id":"p1","title":"Hardware Rev C","path":"/tmp/p1","at":now - 7200}));

        let add_board = |st: &mut crate::state::State, id: &str, item: Value| {
            st.apply(&json!({"$":"SettingSet","key":format!("board.{id}"),"value":item.to_string(),"at":now}));
        };
        add_board(&mut st, "tb-blocked", json!({"id":"tb-blocked","title":"Fix SPI clock skew","status":"blocked","owner":"","project":"p1","due":"2026-12-08","group":"Bringup","notes":"Waiting on scope capture","at":now - 3600,"updated":now - 3600,"by":"person"}));
        add_board(&mut st, "tb-doing", json!({"id":"tb-doing","title":"Route USB-C diff pair","status":"doing","owner":"","project":"p1","due":"","group":"Layout","notes":"","at":now - 3600,"updated":now - 1800,"by":"person"}));
        add_board(&mut st, "tb-overdue", json!({"id":"tb-overdue","title":"Order Rev C stencil","status":"todo","owner":"","project":"p1","due":"2026-12-05","group":"","notes":"","at":now - 86400 * 4,"updated":now - 86400 * 4,"by":"person"}));
        add_board(&mut st, "tb-high", json!({"id":"tb-high","title":"P0: Verify thermal shutdown","status":"todo","owner":"","project":"p1","due":"","group":"Safety","notes":"","at":now - 1800,"updated":now - 1800,"by":"person"}));
        add_board(&mut st, "tb-normal", json!({"id":"tb-normal","title":"Clean up bench cables","status":"todo","owner":"","project":"","due":"","group":"","notes":"","at":now - 1800,"updated":now - 1800,"by":"person"}));
        add_board(&mut st, "tb-done", json!({"id":"tb-done","title":"Ship Rev B","status":"done","owner":"","project":"p1","due":"","group":"","notes":"","at":now - 7200,"updated":now - 3600,"by":"person"}));

        let snap = build_view_payload(&fs, &st, now, tz);
        let radar = snap["radar"].as_array().unwrap();
        let tb_ids: Vec<&str> = radar
            .iter()
            .filter(|r| r["source"].as_str() == Some("task_board"))
            .filter_map(|r| r["id"].as_str())
            .collect();
        assert!(tb_ids.contains(&"task_board:tb-blocked"), "blocked task must appear in radar: {tb_ids:?}");
        assert!(tb_ids.contains(&"task_board:tb-doing"), "doing task must appear in radar: {tb_ids:?}");
        assert!(tb_ids.contains(&"task_board:tb-overdue"), "overdue todo must appear in radar: {tb_ids:?}");
        assert!(tb_ids.contains(&"task_board:tb-high"), "high-priority todo must appear in radar: {tb_ids:?}");
        assert!(!tb_ids.contains(&"task_board:tb-normal"), "low-priority fresh todo should not clutter radar");
        assert!(!tb_ids.contains(&"task_board:tb-done"), "done task must never appear in radar");

        // Decay candidates include blocked and overdue tasks.
        let tb_decay = task_board_decay_ids(&st, now, tz);
        assert!(tb_decay.contains(&"tb-blocked".to_string()));
        assert!(tb_decay.contains(&"tb-overdue".to_string()));

        // Morning brief surfaces Task Board items even with pillars: [] and decisions: [].
        let mb_ev = synthesize_brief_event("mb-tb".into(), "morning", &fs, &st, now, tz);
        fs.apply_event(&mb_ev);
        let movers = mb_ev["top_movers"].as_array().unwrap();
        assert_eq!(movers.len(), 3, "morning brief top_movers should fill from task board");
        assert!(movers.iter().all(|m| m["kind"].as_str() == Some("Task Board")));
        assert!(mb_ev["summary"].as_str().unwrap().contains("task board"));

        // EOD sweep includes open Task Board items in loose_commitments.
        let eod_ev = synthesize_brief_event("eod-tb".into(), "eod", &fs, &st, now, tz);
        fs.apply_event(&eod_ev);
        let loose = eod_ev["loose_commitments"].as_array().unwrap();
        assert!(
            loose.iter().any(|l| l["source"].as_str() == Some("task_board") && l["id"].as_str() == Some("task_board:tb-blocked")),
            "eodSweep loose_commitments must include blocked task board items: {loose:?}"
        );

        // Marking tb-overdue done reconciles both radar and morningBrief.topMovers immediately.
        add_board(&mut st, "tb-overdue", json!({"id":"tb-overdue","title":"Order Rev C stencil","status":"done","owner":"","project":"p1","due":"2026-12-05","group":"","notes":"","at":now - 86400 * 4,"updated":now + 10,"by":"person"}));
        let snap_after = build_view_payload(&fs, &st, now + 10, tz);
        let radar_after = snap_after["radar"].as_array().unwrap();
        assert!(!radar_after.iter().any(|r| r["id"].as_str() == Some("task_board:tb-overdue")));
        let movers_after = snap_after["morningBrief"]["topMovers"].as_array().unwrap();
        assert!(!movers_after.iter().any(|m| m["taskBoardId"].as_str() == Some("tb-overdue")));
    }

    #[test]
    fn eod_shipped_filters_internal_mailcoord_and_bot_pair_runs() {
        let mut fs = FocusState::default();
        let tz = -5 * 3600;
        let d_today = super::super::clock::days(2026, 12, 8) * 86400 + 5 * 3600;
        let now = d_today + 18 * 3600;

        let mut st = crate::state::State::default();
        st.settings.insert(SETTING_ENABLED.to_string(), "on".to_string());
        st.apply(&json!({"$":"ProjectCreated","id":"p1","title":"Backplane","path":"/tmp/bp","at":now - 7200}));

        // Real user-facing shipped thread
        st.apply(&json!({"$":"ThreadCreated","id":"t-real-1","project":"p1","title":"Fix impedance calculator","at":now - 3600}));
        st.apply(&json!({"$":"TurnChanged","thread":"t-real-1","state":"completed","at":now - 600}));
        st.apply(&json!({"$":"ThreadSettled","id":"t-real-1","at":now - 600}));

        // Internal mailcoord private coordination lane
        st.apply(&json!({"$":"ThreadCreated","id":"mailcoord-b1-turn42","project":"","title":"Bub: private coordination","at":now - 1200}));
        st.apply(&json!({"$":"TurnChanged","thread":"mailcoord-b1-turn42","state":"completed","at":now - 300}));

        // Internal run* bot-pair coordination thread
        st.apply(&json!({"$":"ThreadCreated","id":"run1796747500-1","project":"p1","title":"Bub: Backplane-Perf <-> Bub","at":now - 900}));
        st.apply(&json!({"$":"TurnChanged","thread":"run1796747500-1","state":"completed","at":now - 200}));

        // Arbitrary thread registered via RunSet
        st.apply(&json!({"$":"ThreadCreated","id":"t-botrun","project":"p1","title":"Routine check","at":now - 800}));
        st.apply(&json!({"$":"RunSet","thread":"t-botrun","bot":"b1","conv":"routine:r1","mail":"","at":now - 800}));
        st.apply(&json!({"$":"TurnChanged","thread":"t-botrun","state":"completed","at":now - 100}));

        // Mirrored remote mailcoord thread
        st.apply(&json!({"$":"ThreadCreated","id":"L~mailcoord-b1-turn9","project":"L~p1","title":"Bub: private coordination","at":now - 700}));
        st.apply(&json!({"$":"TurnChanged","thread":"L~mailcoord-b1-turn9","state":"completed","at":now - 50}));

        let eod_ev = synthesize_brief_event("eod-clean".into(), "eod", &fs, &st, now, tz);
        let shipped = eod_ev["shipped"].as_array().unwrap();
        assert_eq!(shipped.len(), 1, "only the real user-facing thread should be shipped: {shipped:?}");
        assert_eq!(shipped[0]["threadId"], "t-real-1");
        assert_eq!(shipped[0]["title"], "Fix impedance calculator");

        // Even if a previously-logged EOD brief contained internal entries, build_view_payload strips them.
        fs.apply_event(&json!({
            "$": "FocusBriefLogged",
            "id": "eod-legacy",
            "kind": "eod",
            "day_key": day_key_for(now, tz),
            "summary": "Legacy EOD",
            "shipped": [
                {"threadId": "mailcoord-b1-turn42", "title": "Bub: private coordination", "project": ""},
                {"threadId": "run1796747500-1", "title": "Bub: Backplane-Perf <-> Bub", "project": "Backplane"},
                {"threadId": "t-real-1", "title": "Fix impedance calculator", "project": "Backplane"}
            ],
            "at": now
        }));
        let snap = build_view_payload(&fs, &st, now, tz);
        let view_shipped = snap["eodSweep"]["shipped"].as_array().unwrap();
        assert_eq!(view_shipped.len(), 1);
        assert_eq!(view_shipped[0]["threadId"], "t-real-1");
    }

    #[test]
    fn eod_sweep_never_fires_before_morning_brief_or_during_morning() {
        let mut fs = FocusState::default();
        let cfg = settings(true, false, "adaptive");
        let tz = -5 * 3600;
        let d1 = super::super::clock::days(2026, 12, 7) * 86400 + 5 * 3600; // 00:00 EST
        let d2 = super::super::clock::days(2026, 12, 8) * 86400 + 5 * 3600; // 00:00 EST

        // Prior day had morning-only messages (09:00 and 11:40 EST) -> typical_end_min = 11:40!
        fs.apply_event(&json!({"$":"MessagePosted","role":"user","at":d1 + 9 * 3600}));
        fs.apply_event(&json!({"$":"MessagePosted","role":"user","at":d1 + 11 * 3600 + 40 * 60}));

        // Day 2: early activity at 04:00 EST + messages up to 11:33 EST (work_span = 7h33m, near prior 11:40).
        fs.apply_event(&json!({"$":"MessagePosted","role":"user","at":d2 + 4 * 3600}));
        fs.apply_event(&json!({"$":"MessagePosted","role":"user","at":d2 + 9 * 3600}));
        let t_1133 = d2 + 11 * 3600 + 33 * 60;
        fs.apply_event(&json!({"$":"MessagePosted","role":"user","at":t_1133}));

        // 1. At 11:33 AM before Morning Brief: EOD MUST NOT fire!
        let r_midday_before_mb = analyze_rhythm(&fs, &cfg, t_1133 + 60, tz, false);
        assert!(!r_midday_before_mb.eod_sweep_due, "EOD must never fire at 11:33 AM or before Morning Brief");

        // 2. Log Morning Brief at 11:38 AM -> 5 minutes later at 11:43 AM, EOD STILL MUST NOT fire!
        let t_1138 = d2 + 11 * 3600 + 38 * 60;
        fs.apply_event(&json!({
            "$":"FocusBriefLogged","id":"mb-d2","kind":"morning",
            "day_key":day_key_for(t_1138, tz),"summary":"Morning","at":t_1138
        }));
        let r_after_mb = analyze_rhythm(&fs, &cfg, t_1138 + 300, tz, false);
        assert!(!r_after_mb.eod_sweep_due, "EOD must not fire in the morning or right after Morning Brief");

        // 3. At 17:50 EST (afternoon/evening window, > 2h after Morning Brief): EOD SHOULD fire!
        let t_1750 = d2 + 17 * 3600 + 50 * 60;
        fs.apply_event(&json!({"$":"MessagePosted","role":"user","at":t_1750}));
        let r_evening = analyze_rhythm(&fs, &cfg, t_1750 + 60, tz, false);
        assert!(r_evening.eod_sweep_due, "EOD should fire in evening window after Morning Brief");

        // 4. Even at 17:50 EST on a new day WITHOUT a Morning Brief logged yet, EOD must NOT precede Morning Brief.
        let d3 = super::super::clock::days(2026, 12, 9) * 86400 + 5 * 3600;
        fs.apply_event(&json!({"$":"MessagePosted","role":"user","at":d3 + 9 * 3600}));
        fs.apply_event(&json!({"$":"MessagePosted","role":"user","at":d3 + 17 * 3600 + 50 * 60}));
        let r_no_mb = analyze_rhythm(&fs, &cfg, d3 + 17 * 3600 + 51 * 60, tz, false);
        assert!(!r_no_mb.eod_sweep_due, "EOD must not fire before today's Morning Brief is logged");
    }
}
