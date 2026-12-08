//! Executive Focus & Chief-of-Staff screen (opt-in Uberbot extension).
//!
//! Hidden completely when `data["focusEnabled"] != true` (default OFF).
//! Renders 3 calm, scannable zones + the Morning Brief / End-of-Day Sweep & Overnight Handoff strip:
//!   1. North Star / Focus Pillars (max 3–5)
//!   2. Decisions Waiting on You (1-click Decision Cards with strict email/calendar guardrails)
//!   3. Drifting & Pending Radar (5-second disposition)

use crate::hub::Command;
use crate::i18n::trs;
use crate::scale::tpx;
use crate::screens::settings::Secret;
use crate::ui::{ic, with_rect};
use crate::{string, theme, Backplane};
use gpui::{prelude::*, *};
use serde_json::{json, Value};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum BriefTab {
    #[default]
    Morning,
    Eod,
}

#[derive(Default)]
pub struct State {
    pub open: bool,
    pub loading: bool,
    pub brief_tab: BriefTab,
    pub data: Value,
    pub error: Option<String>,
    pub scroll: ScrollHandle,
}

pub fn is_enabled(data: &Value) -> bool {
    data["focusEnabled"].as_bool().unwrap_or(false)
}

pub fn pending_count(state: &State) -> u64 {
    state.data["pendingCount"].as_u64().unwrap_or(0)
}

pub fn refresh(this: &mut Backplane, cx: &mut Context<Backplane>) {
    this.screens.focus.loading = true;
    this.screens.focus.error = None;
    let _ = this.tx.try_send(Command::Rpc(
        "focus.get".into(),
        Secret(json!({})),
        "focus-get",
    ));
    cx.notify();
}

pub fn open(this: &mut Backplane, cx: &mut Context<Backplane>) {
    if !is_enabled(&this.data) {
        return;
    }
    this.screens.focus.open = true;
    refresh(this, cx);
}

pub fn close(this: &mut Backplane, cx: &mut Context<Backplane>) {
    if this.screens.focus.open {
        this.screens.focus.open = false;
        cx.notify();
    }
}

pub fn toggle(this: &mut Backplane, cx: &mut Context<Backplane>) {
    if this.screens.focus.open {
        close(this, cx);
    } else {
        open(this, cx);
    }
}

pub fn escape(this: &mut Backplane, cx: &mut Context<Backplane>) -> bool {
    if this.screens.focus.open {
        close(this, cx);
        true
    } else {
        false
    }
}

pub fn apply_reply(this: &mut Backplane, v: Value, cx: &mut Context<Backplane>) {
    this.screens.focus.loading = false;
    if v["ok"].as_bool() == Some(false) {
        this.screens.focus.error = Some(string(&v, "error"));
    } else {
        let payload = if v["result"].is_object() {
            v["result"].clone()
        } else {
            v
        };
        if payload["enabled"].as_bool() == Some(false) {
            this.screens.focus.open = false;
        }
        this.screens.focus.data = payload;
        this.screens.focus.error = None;
    }
    cx.notify();
}

/// Top bar entry button: returns `None` when Executive Focus is disabled (zero extra chrome).
pub fn top_button(
    this: &Backplane,
    cx: &mut Context<Backplane>,
    light: bool,
) -> Option<AnyElement> {
    if !is_enabled(&this.data) {
        return None;
    }
    let c = |n: &str| theme::color(light, n);
    let open_now = this.screens.focus.open;
    let pending = pending_count(&this.screens.focus);
    let border = if open_now { c("accent") } else { c("line") };
    let fg = if open_now { c("accent") } else { c("dim") };
    /* i18n-ok: ui: id for scripted e2e */
    Some(
        with_rect(div().id("focus-btn"), || "ui:Focus".to_string())
            .cursor_pointer()
            .on_click(cx.listener(|this, _, _, cx| toggle(this, cx)))
            .px_2()
            .flex()
            .items_center()
            .gap_2()
            .border_1()
            .border_color(border)
            .when(open_now, |d| d.bg(c("raise")))
            .text_size(tpx(12.))
            .text_color(fg)
            .child(ic(light, "star", 14., if open_now { "accent" } else { "dim" }))
            .child(trs("Focus"))
            .when(pending > 0, |d| {
                d.child(
                    div()
                        .px_1()
                        .bg(c("accent"))
                        .text_color(c("on-accent"))
                        .text_size(tpx(10.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(pending.to_string()),
                )
            })
            .into_any_element(),
    )
}

fn urgency_color(light: bool, urgency: &str) -> Rgba {
    match urgency {
        "overdue" | "urgent" => theme::color(light, "bad"),
        "soon" => theme::color(light, "warn"),
        _ => theme::color(light, "dim"),
    }
}

fn parse_inline_md(raw: &str, light: bool) -> (String, Vec<(std::ops::Range<usize>, HighlightStyle)>) {
    let c = |n: &str| theme::color(light, n);
    let mut out = String::with_capacity(raw.len());
    let mut hi: Vec<(std::ops::Range<usize>, HighlightStyle)> = Vec::new();
    let bytes = raw.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        // **bold**
        if raw[i..].starts_with("**") {
            if let Some(end) = raw[i + 2..].find("**") {
                let inner = &raw[i + 2..i + 2 + end];
                let s = out.len();
                out.push_str(inner);
                let e = out.len();
                if e > s {
                    hi.push((s..e, HighlightStyle { font_weight: Some(FontWeight::SEMIBOLD), color: Some(c("text").into()), ..Default::default() }));
                }
                i += 2 + end + 2;
                continue;
            }
        }
        // `code`
        if bytes[i] == b'`' {
            if let Some(end) = raw[i + 1..].find('`') {
                let inner = &raw[i + 1..i + 1 + end];
                let s = out.len();
                out.push_str(inner);
                let e = out.len();
                if e > s {
                    hi.push((s..e, HighlightStyle { color: Some(c("accent").into()), background_color: Some(c("raise").into()), ..Default::default() }));
                }
                i += 1 + end + 1;
                continue;
            }
        }
        // [label](url)
        if bytes[i] == b'[' {
            if let Some(cb) = raw[i + 1..].find("](") {
                let label = &raw[i + 1..i + 1 + cb];
                let after = i + 1 + cb + 2;
                if let Some(cp) = raw[after..].find(')') {
                    let url = &raw[after..after + cp];
                    if url.starts_with("http://") || url.starts_with("https://") {
                        let s = out.len();
                        out.push_str(label);
                        let e = out.len();
                        if e > s {
                            hi.push((s..e, HighlightStyle {
                                color: Some(c("accent").into()),
                                underline: Some(UnderlineStyle { thickness: px(1.), color: Some(c("accent").into()), wavy: false }),
                                ..Default::default()
                            }));
                        }
                        i = after + cp + 1;
                        continue;
                    }
                }
            }
        }
        // bare https:// or http://
        if raw[i..].starts_with("https://") || raw[i..].starts_with("http://") {
            let end = raw[i..].find(|ch: char| ch.is_whitespace() || matches!(ch, ')' | ']' | ',' | ';')).unwrap_or(raw.len() - i);
            let url = &raw[i..i + end];
            let s = out.len();
            out.push_str(url);
            let e = out.len();
            if e > s {
                hi.push((s..e, HighlightStyle {
                    color: Some(c("accent").into()),
                    underline: Some(UnderlineStyle { thickness: px(1.), color: Some(c("accent").into()), wavy: false }),
                    ..Default::default()
                }));
            }
            i += end;
            continue;
        }
        let ch = raw[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    (out, hi)
}

fn md_line(raw: &str, light: bool, size: Pixels, color: Rgba) -> AnyElement {
    let (plain, hi) = parse_inline_md(raw, light);
    div()
        .min_w_0()
        .w_full()
        .text_size(size)
        .text_color(color)
        .child(StyledText::new(plain).with_highlights(hi))
        .into_any_element()
}

fn staged_preview_text(staged: &Value) -> String {
    match staged["type"].as_str().unwrap_or("") {
        "email_draft" | "email_send" => {
            let to = staged["to"]
                .as_array()
                .map(|a| a.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", "))
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| staged["to"].as_str().unwrap_or("").to_string());
            let subj = staged["subject"].as_str().unwrap_or("");
            let body = staged["body"].as_str().unwrap_or("").trim();
            let head = if !to.is_empty() && !subj.is_empty() {
                /* i18n-ok: structured email draft preview from hub payload */ format!("Draft to {to} · {subj}")
            } else if !subj.is_empty() {
                /* i18n-ok: structured email draft preview from hub payload */ format!("Email draft · {subj}")
            } else {
                String::new()
            };
            if !head.is_empty() && !body.is_empty() {
                let snippet: String = body.chars().take(180).collect();
                /* i18n-ok: structured email draft preview with body snippet */ format!("{head}\n{snippet}")
            } else {
                head
            }
        }
        "calendar_invite" | "calendar_create" => {
            let sum = staged["summary"].as_str().unwrap_or("");
            let when = staged["when"].as_str().or_else(|| staged["start"].as_str()).unwrap_or("");
            let att: Vec<&str> = staged["attendees"]
                .as_array()
                .map(|a| a.iter().filter_map(Value::as_str).collect())
                .unwrap_or_default();
            if sum.is_empty() {
                String::new()
            } else {
                let head = if when.is_empty() {
                    /* i18n-ok: structured calendar invite preview */ format!("Invite: {sum} ({} attendee(s))", att.len())
                } else {
                    /* i18n-ok: structured calendar invite preview with time */ format!("Invite: {sum} · {when}")
                };
                if att.is_empty() {
                    head
                } else {
                    /* i18n-ok: calendar invite attendee list */ format!("{head}\nGuests: {}", att.join(", "))
                }
            }
        }
        "fab_release" => {
            let oid = staged["order_id"].as_str().unwrap_or("");
            let note = staged["summary"].as_str().or_else(|| staged["note"].as_str()).unwrap_or("");
            if !oid.is_empty() {
                /* i18n-ok: structured fab release preview from hub payload */ format!("Release {oid} · {note}").trim().to_string()
            } else {
                note.to_string()
            }
        }
        "approve_pr" => {
            let note = staged["note"].as_str().unwrap_or("");
            let url = staged["url"].as_str().unwrap_or("");
            if !note.is_empty() { note.to_string() } else { url.to_string() }
        }
        "delegate_thread" => {
            let prompt = staged["prompt"].as_str().unwrap_or("");
            prompt.chars().take(120).collect()
        }
        _ => String::new(),
    }
}

/// Full Executive Focus & Brief overlay panel.
pub fn view(
    cx: &mut Context<Backplane>,
    light: bool,
    st: &State,
) -> Option<AnyElement> {
    prof!("ui.focus.page");
    if !st.open {
        return None;
    }
    let c = |n: &str| theme::color(light, n);
    let data = &st.data;
    let pillars = data["pillars"].as_array().cloned().unwrap_or_default();
    let decisions = data["decisions"].as_array().cloned().unwrap_or_default();
    let radar = data["radar"].as_array().cloned().unwrap_or_default();
    let morning = &data["morningBrief"];
    let eod = &data["eodSweep"];
    let solo_on = data["soloCalendar"].as_bool().unwrap_or(false);
    let rhythm_mode = data["rhythm"].as_str().unwrap_or("adaptive");

    // Header bar
    let header = div()
        .w_full()
        .px_5()
        .py_3()
        .bg(c("panel"))
        .border_b_1()
        .border_color(c("rule"))
        .flex()
        .items_center()
        .justify_between()
        .gap_3()
        .child(
            div()
                .flex()
                .items_center()
                .gap_3()
                .min_w_0()
                .child(
                    div()
                        .text_size(tpx(15.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(c("text"))
                        .child(trs("Executive Focus")),
                )
                .child(
                    div()
                        .px_2()
                        .py(px(2.))
                        .bg(c("raise"))
                        .border_1()
                        .border_color(c("line"))
                        .text_size(tpx(11.))
                        .text_color(c("accent"))
                        .child(trs("Chief of Staff")),
                )
                .child(
                    div()
                        .px_2()
                        .py(px(2.))
                        .bg(c("bg"))
                        .border_1()
                        .border_color(c("line"))
                        .text_size(tpx(11.))
                        .text_color(c("dim"))
                        .child(if solo_on {
                            trs("Guardrails: emails & external invites staged · solo blocks on")
                        } else {
                            trs("Guardrails: emails & external invites staged")
                        }),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .flex_shrink_0()
                .child(
                    div()
                        .id("focus-gen-morning")
                        .cursor_pointer()
                        .px_2()
                        .py_1()
                        .bg(c("raise"))
                        .border_1()
                        .border_color(c("line"))
                        .hover(|s| s.border_color(c("accent")))
                        .text_size(tpx(11.))
                        .text_color(c("text"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.screens.focus.brief_tab = BriefTab::Morning;
                            let _ = this.tx.try_send(Command::Rpc(
                                "focus.brief.generate".into(),
                                Secret(json!({"kind": "morning"})),
                                "focus-act",
                            ));
                            cx.notify();
                        }))
                        .child(trs("Morning Brief")),
                )
                .child(
                    div()
                        .id("focus-gen-eod")
                        .cursor_pointer()
                        .px_2()
                        .py_1()
                        .bg(c("raise"))
                        .border_1()
                        .border_color(c("line"))
                        .hover(|s| s.border_color(c("accent")))
                        .text_size(tpx(11.))
                        .text_color(c("text"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.screens.focus.brief_tab = BriefTab::Eod;
                            let _ = this.tx.try_send(Command::Rpc(
                                "focus.brief.generate".into(),
                                Secret(json!({"kind": "eod"})),
                                "focus-act",
                            ));
                            cx.notify();
                        }))
                        .child(trs("EOD Sweep")),
                )
                .child(
                    div()
                        .id("focus-refresh")
                        .cursor_pointer()
                        .px_2()
                        .py_1()
                        .border_1()
                        .border_color(c("line"))
                        .hover(|s| s.bg(c("raise")))
                        .text_size(tpx(11.))
                        .text_color(c("dim"))
                        .on_click(cx.listener(|this, _, _, cx| refresh(this, cx)))
                        .child(trs("Refresh")),
                )
                .child(
                    div()
                        .id("focus-close")
                        .cursor_pointer()
                        .px_2()
                        .py_1()
                        .border_1()
                        .border_color(c("line"))
                        .hover(|s| s.bg(c("raise")))
                        .text_size(tpx(11.))
                        .text_color(c("dim"))
                        .on_click(cx.listener(|this, _, _, cx| close(this, cx)))
                        .child(trs("Close")),
                ),
        );

    // Brief & Overnight Handoff Strip
    let tab_morning_on = st.brief_tab == BriefTab::Morning;
    let brief_strip = div()
        .w_full()
        .p_4()
        .bg(c("panel"))
        .border_1()
        .border_color(c("line"))
        .flex()
        .flex_col()
        .gap_3()
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .id("focus-tab-morning")
                                .cursor_pointer()
                                .px_2()
                                .py(px(3.))
                                .border_1()
                                .border_color(if tab_morning_on { c("accent") } else { c("line") })
                                .bg(if tab_morning_on { c("raise") } else { c("bg") })
                                .text_size(tpx(11.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(if tab_morning_on { c("accent") } else { c("dim") })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.screens.focus.brief_tab = BriefTab::Morning;
                                    cx.notify();
                                }))
                                .child(trs("Morning Brief")),
                        )
                        .child(
                            div()
                                .id("focus-tab-eod")
                                .cursor_pointer()
                                .px_2()
                                .py(px(3.))
                                .border_1()
                                .border_color(if !tab_morning_on { c("accent") } else { c("line") })
                                .bg(if !tab_morning_on { c("raise") } else { c("bg") })
                                .text_size(tpx(11.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(if !tab_morning_on { c("accent") } else { c("dim") })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.screens.focus.brief_tab = BriefTab::Eod;
                                    cx.notify();
                                }))
                                .child(trs("End-of-Day Sweep & Overnight Handoff")),
                        ),
                )
                .child(
                    div()
                        .text_size(tpx(11.))
                        .text_color(c("faint"))
                        .child(if rhythm_mode == "manual" {
                            trs("Manual rhythm")
                        } else {
                            trs("Activity-driven rhythm · silent during bursts")
                        }),
                ),
        )
        .child(if tab_morning_on {
            if morning.is_object() {
                let summary = string(morning, "summary");
                let movers = morning["topMovers"].as_array().cloned().unwrap_or_default();
                let prep = morning["meetingPrep"].as_array().cloned().unwrap_or_default();
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(div().text_size(tpx(12.)).text_color(c("text")).child(summary))
                    .when(!movers.is_empty(), |d| {
                        d.child(
                            div()
                                .flex()
                                .flex_wrap()
                                .gap_2()
                                .children(movers.iter().enumerate().map(|(i, m)| {
                                    div()
                                        .flex_1()
                                        .min_w(px(200.))
                                        .p_2()
                                        .bg(c("bg"))
                                        .border_1()
                                        .border_color(c("line"))
                                        .flex()
                                        .flex_col()
                                        .gap_1()
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .justify_between()
                                                .child(
                                                    div()
                                                        .text_size(tpx(10.))
                                                        .text_color(c("accent"))
                                                        .child(format!("0{} · {}", i + 1, string(m, "kind"))),
                                                )
                                                .child(
                                                    div()
                                                        .text_size(tpx(10.))
                                                        .text_color(c("dim"))
                                                        .child(string(m, "detail")),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .text_size(tpx(12.))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(c("text"))
                                                .child(string(m, "title")),
                                        )
                                        .when(!string(m, "pillarTitle").is_empty(), |d| {
                                            d.child(
                                                div()
                                                    .text_size(tpx(10.))
                                                    .text_color(c("dim"))
                                                    .child(string(m, "pillarTitle")),
                                            )
                                        })
                                })),
                        )
                    })
                    .when(!prep.is_empty(), |d| {
                        d.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .pt_1()
                                .children(prep.iter().map(|p| {
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .gap_2()
                                        .text_size(tpx(11.))
                                        .child(div().text_color(c("text")).child(string(p, "title")))
                                        .child(div().text_color(c("dim")).child(string(p, "note")))
                                })),
                        )
                    })
                    .into_any_element()
            } else {
                div()
                    .text_size(tpx(12.))
                    .text_color(c("dim"))
                    .child(trs("No Morning Brief yet today. Click Morning Brief to synthesize one from live workspace activity."))
                    .into_any_element()
            }
        } else if eod.is_object() {
            let brief_id = string(eod, "id");
            let summary = string(eod, "summary");
            let shipped = eod["shipped"].as_array().cloned().unwrap_or_default();
            let proposals = eod["overnightProposals"].as_array().cloned().unwrap_or_default();
            div()
                .flex()
                .flex_col()
                .gap_3()
                .child(div().text_size(tpx(12.)).text_color(c("text")).child(summary))
                .when(!shipped.is_empty(), |d| {
                    d.child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_2()
                            .children(shipped.iter().map(|s| {
                                let proj = string(s, "project");
                                div()
                                    .px_2()
                                    .py_1()
                                    .bg(c("bg"))
                                    .border_1()
                                    .border_color(c("line"))
                                    .text_size(tpx(11.))
                                    .text_color(c("ok"))
                                    .child(if proj.is_empty() {
                                        string(s, "title")
                                    } else {
                                        format!("{} · {}", proj, string(s, "title"))
                                    })
                            })),
                    )
                })
                .when(!proposals.is_empty(), |d| {
                    d.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .children(proposals.iter().enumerate().map(|(idx, pr)| {
                                let bid = brief_id.clone();
                                let pid = string(pr, "id");
                                let launched = string(pr, "launchedThreadId");
                                div()
                                    .p_2()
                                    .bg(c("bg"))
                                    .border_1()
                                    .border_color(c("line"))
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap_3()
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .gap(px(2.))
                                            .min_w_0()
                                            .child(
                                                div()
                                                    .text_size(tpx(12.))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(c("text"))
                                                    .child(string(pr, "title")),
                                            )
                                            .child(
                                                div()
                                                    .text_size(tpx(11.))
                                                    .text_color(c("dim"))
                                                    .child(string(pr, "prompt")),
                                            ),
                                    )
                                    .child(if !launched.is_empty() {
                                        div()
                                            .px_2()
                                            .py_1()
                                            .bg(c("raise"))
                                            .border_1()
                                            .border_color(c("ok"))
                                            .text_size(tpx(11.))
                                            .text_color(c("ok"))
                                            .child(trs("Running overnight"))
                                            .into_any_element()
                                    } else {
                                        div()
                                            .id(("focus-ov", idx))
                                            .cursor_pointer()
                                            .flex_shrink_0()
                                            .px_2()
                                            .py_1()
                                            .bg(c("accent"))
                                            .text_color(c("on-accent"))
                                            .text_size(tpx(11.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                let _ = this.tx.try_send(Command::Rpc(
                                                    "focus.overnight.launch".into(),
                                                    Secret(json!({"briefId": bid, "proposalId": pid})),
                                                    "focus-act",
                                                ));
                                                cx.notify();
                                            }))
                                            .child(trs("Run overnight"))
                                            .into_any_element()
                                    })
                            })),
                    )
                })
                .into_any_element()
        } else {
            div()
                .text_size(tpx(12.))
                .text_color(c("dim"))
                .child(trs("No End-of-Day Sweep yet today. Click EOD Sweep to summarize shipped work and stage overnight runs."))
                .into_any_element()
        });

    // Zone 1: North Star / Focus Pillars
    let pillars_zone = div()
        .w_full()
        .flex()
        .flex_col()
        .gap_2()
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_size(tpx(11.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(c("dim"))
                        .child(trs("NORTH STAR · FOCUS PILLARS")),
                )
                .child(
                    div()
                        .text_size(tpx(11.))
                        .text_color(c("faint"))
                        .child(format!("{}/5", pillars.len())),
                ),
        )
        .child(if pillars.is_empty() {
            div()
                .p_3()
                .bg(c("panel"))
                .border_1()
                .border_color(c("line"))
                .text_size(tpx(12.))
                .text_color(c("dim"))
                .child(trs("Ask your Uberbot to set your 3–5 Focus Pillars and map active projects."))
                .into_any_element()
        } else {
            div()
                .w_full()
                .flex()
                .flex_wrap()
                .gap_3()
                .children(pillars.iter().enumerate().map(|(i, p)| {
                    let open_d = p["openDecisions"].as_u64().unwrap_or(0);
                    let drift = p["driftingCount"].as_u64().unwrap_or(0);
                    let projs = p["projectLabels"].as_array().cloned().unwrap_or_default();
                    div()
                        .flex_1()
                        .min_w(px(220.))
                        .p_3()
                        .bg(c("panel"))
                        .border_1()
                        .border_color(c("line"))
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(
                                    div()
                                        .text_size(tpx(10.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(c("accent"))
                                        .child(format!("0{}", i + 1)),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .text_size(tpx(10.))
                                        .when(open_d > 0, |d| {
                                            d.child(div().text_color(c("warn")).child(/* i18n-ok: compact numeric counter */ format!("{open_d} waiting")))
                                        })
                                        .when(drift > 0, |d| {
                                            d.child(div().text_color(c("dim")).child(/* i18n-ok: compact numeric counter */ format!("{drift} radar")))
                                        }),
                                ),
                        )
                        .child(
                            div()
                                .text_size(tpx(13.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(c("text"))
                                .child(string(p, "title")),
                        )
                        .child(
                            div()
                                .text_size(tpx(11.))
                                .text_color(c("dim"))
                                .child(string(p, "detail")),
                        )
                        .when(!projs.is_empty(), |d| {
                            d.child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .gap_1()
                                    .children(projs.iter().filter_map(Value::as_str).map(|lbl| {
                                        div()
                                            .px_1()
                                            .py(px(1.))
                                            .bg(c("bg"))
                                            .border_1()
                                            .border_color(c("line"))
                                            .text_size(tpx(10.))
                                            .text_color(c("dim"))
                                            .child(lbl.to_string())
                                    })),
                            )
                        })
                }))
                .into_any_element()
        });

    // Zone 2: Decisions Waiting on You (1-Click Decision Cards)
    let decisions_zone = div()
        .w_full()
        .flex()
        .flex_col()
        .gap_2()
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_size(tpx(11.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(c("dim"))
                        .child(trs("DECISIONS WAITING ON YOU")),
                )
                .child(
                    div()
                        .text_size(tpx(11.))
                        .text_color(c("faint"))
                        .child(decisions.len().to_string()),
                ),
        )
        .child(if decisions.is_empty() {
            div()
                .p_3()
                .bg(c("panel"))
                .border_1()
                .border_color(c("line"))
                .text_size(tpx(12.))
                .text_color(c("dim"))
                .child(trs("Clear queue. No decisions waiting on your sign-off."))
                .into_any_element()
        } else {
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap_2()
                .children(decisions.iter().enumerate().map(|(idx, d)| {
                    let did = string(d, "id");
                    let urgency = string(d, "urgency");
                    let due_lbl = string(d, "dueLabel");
                    let kind_lbl = string(d, "kindLabel");
                    let pillar_lbl = string(d, "pillarTitle");
                    let guardrail = string(d, "guardrailNote");
                    let preview = staged_preview_text(&d["stagedAction"]);
                    let ucol = urgency_color(light, &urgency);

                    let act_btn = |cx: &mut Context<Backplane>, id_tag: &'static str, label: String, act: &'static str, primary: bool| {
                        let did2 = did.clone();
                        div()
                            .id((id_tag, idx))
                            .cursor_pointer()
                            .px_2()
                            .py_1()
                            .bg(if primary { c("accent") } else { c("raise") })
                            .border_1()
                            .border_color(if primary { c("accent") } else { c("line") })
                            .text_size(tpx(11.))
                            .font_weight(if primary { FontWeight::SEMIBOLD } else { FontWeight::NORMAL })
                            .text_color(if primary { c("on-accent") } else { c("text") })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let _ = this.tx.try_send(Command::Rpc(
                                    "focus.decision.act".into(),
                                    Secret(json!({"id": did2, "action": act})),
                                    "focus-act",
                                ));
                                cx.notify();
                            }))
                            .child(label)
                    };

                    div()
                        .w_full()
                        .p_3()
                        .bg(c("panel"))
                        .border_1()
                        .border_color(c("line"))
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .child(
                                            div()
                                                .px_2()
                                                .py(px(1.))
                                                .bg(c("raise"))
                                                .border_1()
                                                .border_color(c("line"))
                                                .text_size(tpx(10.))
                                                .text_color(c("accent"))
                                                .child(kind_lbl),
                                        )
                                        .when(!pillar_lbl.is_empty(), |el| {
                                            el.child(
                                                div()
                                                    .text_size(tpx(10.))
                                                    .text_color(c("dim"))
                                                    .child(pillar_lbl),
                                            )
                                        }),
                                )
                                .child(
                                    div()
                                        .text_size(tpx(11.))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(ucol)
                                        .child(due_lbl),
                                ),
                        )
                        .child(
                            div()
                                .text_size(tpx(13.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(c("text"))
                                .child(string(d, "title")),
                        )
                        .child(md_line(&string(d, "context"), light, tpx(12.), c("dim")))
                        .when(!preview.is_empty(), |el| {
                            el.child(
                                div()
                                    .min_w_0()
                                    .w_full()
                                    .px_2()
                                    .py_1()
                                    .bg(c("bg"))
                                    .border_1()
                                    .border_color(c("line"))
                                    .child(md_line(&preview, light, tpx(11.), c("text"))),
                            )
                        })
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .pt_1()
                                .child(
                                    div()
                                        .text_size(tpx(10.))
                                        .text_color(c("faint"))
                                        .child(guardrail),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .child(act_btn(cx, "fdec-app", trs("Approve"), "approve", true))
                                        .child(act_btn(cx, "fdec-del", trs("Delegate"), "delegate", false))
                                        .child(act_btn(cx, "fdec-snz", trs("Snooze"), "snooze", false))
                                        .child(act_btn(cx, "fdec-drp", trs("Drop"), "drop", false)),
                                ),
                        )
                }))
                .into_any_element()
        });

    // Zone 3: Drifting & Pending Radar
    let radar_zone = div()
        .w_full()
        .flex()
        .flex_col()
        .gap_2()
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_size(tpx(11.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(c("dim"))
                        .child(trs("DRIFTING & PENDING RADAR")),
                )
                .child(
                    div()
                        .text_size(tpx(11.))
                        .text_color(c("faint"))
                        .child(radar.len().to_string()),
                ),
        )
        .child(if radar.is_empty() {
            div()
                .p_3()
                .bg(c("panel"))
                .border_1()
                .border_color(c("line"))
                .text_size(tpx(12.))
                .text_color(c("dim"))
                .child(trs("Nothing drifting. Commitments and active projects are on track."))
                .into_any_element()
        } else {
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap_1()
                .children(radar.iter().enumerate().map(|(idx, r)| {
                    let rid = string(r, "id");
                    let src = string(r, "source");
                    let reason = string(r, "reason");
                    let urgency = string(r, "urgency");
                    let owner = string(r, "owner");
                    let proj = string(r, "projectTitle");
                    let meta = [proj, owner]
                        .into_iter()
                        .filter(|s| !s.is_empty())
                        .collect::<Vec<_>>()
                        .join(" · ");

                    let primary_act = if reason.starts_with("Idle") { "delegate" } else { "resume" };
                    let rbtn = |cx: &mut Context<Backplane>, id_tag: &'static str, label: String, act: &'static str| {
                        let rid2 = rid.clone();
                        let src2 = src.clone();
                        let is_primary = act == primary_act;
                        div()
                            .id((id_tag, idx))
                            .cursor_pointer()
                            .px_2()
                            .py(px(3.))
                            .bg(if is_primary { c("accent") } else { c("panel") })
                            .border_1()
                            .border_color(if is_primary { c("accent") } else { c("line") })
                            .hover(|s| s.border_color(c("accent")))
                            .text_size(tpx(11.))
                            .font_weight(if is_primary { FontWeight::SEMIBOLD } else { FontWeight::NORMAL })
                            .text_color(if is_primary { c("bg") } else { c("dim") })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let _ = this.tx.try_send(Command::Rpc(
                                    "focus.radar.act".into(),
                                    Secret(json!({"id": rid2, "source": src2, "action": act})),
                                    "focus-act",
                                ));
                                cx.notify();
                            }))
                            .child(label)
                    };

                    div()
                        .w_full()
                        .px_3()
                        .py_2()
                        .bg(c("panel"))
                        .border_1()
                        .border_color(c("line"))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_3()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(px(2.))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .child(
                                            div()
                                                .text_size(tpx(12.))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(c("text"))
                                                .child(string(r, "title")),
                                        )
                                        .child(
                                            div()
                                                .px_1()
                                                .py(px(1.))
                                                .bg(c("bg"))
                                                .border_1()
                                                .border_color(c("line"))
                                                .text_size(tpx(10.))
                                                .text_color(urgency_color(light, &urgency))
                                                .child(reason),
                                        ),
                                )
                                .child(md_line(
                                    &if meta.is_empty() {
                                        string(r, "context")
                                    } else {
                                        /* i18n-ok: joins project/owner metadata with hub context */ format!("{meta} — {}", string(r, "context"))
                                    },
                                    light,
                                    tpx(11.),
                                    c("dim"),
                                )),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1()
                                .flex_shrink_0()
                                .child(rbtn(cx, "frad-res", trs("Resume"), "resume"))
                                .child(rbtn(cx, "frad-del", trs("Delegate"), "delegate"))
                                .child(rbtn(cx, "frad-prk", trs("Park"), "park"))
                                .child(rbtn(cx, "frad-arc", trs("Archive"), "archive")),
                        )
                }))
                .into_any_element()
        });

    let err_banner = st.error.as_ref().map(|e| {
        div()
            .w_full()
            .px_3()
            .py_2()
            .bg(c("del-bg"))
            .border_1()
            .border_color(c("bad"))
            .text_size(tpx(12.))
            .text_color(c("bad"))
            .child(e.clone())
    });

    Some(
        div()
            .id("focus-backdrop")
            .absolute()
            .inset_0()
            .bg(gpui::rgba(0x00000088))
            .flex()
            .items_center()
            .justify_center()
            .p_6()
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| close(this, cx)))
            .child(
                div()
                    .id("focus-card")
                    .w(px(1040.))
                    .max_w_full()
                    .h_full()
                    .max_h(px(860.))
                    .bg(c("bg"))
                    .border_1()
                    .border_color(c("rule"))
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(header)
                    .child(
                        div()
                            .id("focus-scroll")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .track_scroll(&st.scroll)
                            .p_5()
                            .flex()
                            .flex_col()
                            .gap_5()
                            .children(err_banner)
                            .child(brief_strip)
                            .child(pillars_zone)
                            .child(decisions_zone)
                            .child(radar_zone),
                    ),
            )
            .into_any_element(),
    )
}

#[cfg(test)]
mod tests {
    #[test]
    fn inline_md_strips_raw_syntax_and_highlights_links_and_bold() {
        let raw = "**Urgent:** See [Rev C Stackup Report](https://fab.example.com/orders/FAB-442) and `impedance-90ohm.csv` — also https://docs.example.com/rev-c/impedance-check";
        let (plain, hi) = super::parse_inline_md(raw, false);
        assert!(!plain.contains("**"), "raw bold markers must be stripped: {plain}");
        assert!(!plain.contains("]("), "raw markdown link syntax must be stripped: {plain}");
        assert!(!plain.contains('`'), "raw backticks must be stripped: {plain}");
        assert!(plain.contains("Urgent:"));
        assert!(plain.contains("Rev C Stackup Report"));
        assert!(plain.contains("impedance-90ohm.csv"));
        assert!(plain.contains("https://docs.example.com/rev-c/impedance-check"));
        assert_eq!(hi.len(), 4, "bold + link + code + bare url highlights");
    }
}
