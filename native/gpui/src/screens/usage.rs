//! The Context & Usage panel: the composer's token chip opens it, floating over the thread from the chip, so the composer never moves. It draws the hub's
//! picture as it is (host `present/tokstats.rs` `usage`): the context meter, what feeds a bot's turns, this turn and the last split four ways, the thread's
//! totals with an interactive 24-turn sparkline, unified Models & roles breakdown, optional task budget, the account the thread runs on (`thread.combo`),
//! and panel actions (Compact, Switch model, Accounts).
//! Exact figures are in each figure's hover. No decision lives here: colours of parts and model swatches are the only presentation mapping.
use crate::{i18n::trs, string, theme, Backplane};
use gpui::{prelude::*, *};
use serde_json::Value;
use std::{cell::Cell, rc::Rc};

/// The panel's width at 100% text (it keeps to the window).
pub const W: f32 = 440.;
/// Wider panel when the totals strip has 3 columns (legacy payloads).
pub const W_THREE: f32 = 468.;
/// Panel width clamped to the window width with a 12px margin per side.
pub fn panel_width(totals_count: usize, scale: f32, win_w: f32) -> f32 {
    let base = if totals_count >= 3 { W_THREE } else { W };
    (base * scale).min(win_w - 24.).max(0.)
}
/// Horizontal gap between columns in the totals strip.
pub fn totals_gap(totals_count: usize) -> f32 {
    if totals_count >= 3 { 10. } else { 14. }
}
/// The four parts of a turn and the colour each is drawn in (the same in the bar and its legend).
pub fn part_color(key: &str) -> &'static str { match key { "input" => "input", "cread" => "accent", "cwrite" => "queued", _ => "ok" } }
/// The meter's colour: the hub's tone, else the accent.
pub fn tone_color(tone: &str) -> &'static str { match tone { "bad" => "bad", "warn" => "warn", _ => "accent" } }
/// Distinct model swatch palette shared by the 24-turn sparkline and the Models & roles table.
pub fn model_color(idx: usize) -> &'static str {
    const PALETTE: &[&str] = &["accent", "input", "ok", "queued", "waiting", "warn"];
    PALETTE[idx % PALETTE.len()]
}
/// A sparkline's bars: each value's height in px, at least 1 px (and at least 2 px for nonzero turns so quiet turns remain clearly visible).
pub fn spark_heights(v: &[f64], h: f32) -> Vec<f32> {
    v.iter().map(|x| spark_bar_height(*x, h)).collect()
}
pub fn spark_bar_height(x: f64, h: f32) -> f32 {
    let c = (x as f32).clamp(0., 1.);
    if c > 0. { (c * h).max(2.).min(h.max(2.)) } else { 1. }
}

/// Collapse legacy multi-line `unpriced` array into a single compact footnote (capped at 3 names) when `unpricedNote` is not provided.
pub fn compact_unpriced_note(u: &Value) -> String {
    let note = string(u, "unpricedNote");
    if !note.is_empty() { return note }
    let arr: Vec<String> = u["unpriced"].as_array()
        .map(|a| a.iter().filter_map(|v| v.as_str()).map(|s| s.trim_start_matches("No cost data for ").trim().to_string()).filter(|s| !s.is_empty()).collect())
        .unwrap_or_default();
    if arr.is_empty() { return String::new() }
    if arr.len() == 1 {
        format!("1 model has no published rate: {}", arr[0]) /* i18n-ok: legacy fallback for older hubs without unpricedNote */
    } else if arr.len() <= 3 {
        format!("{} models have no published rate: {}", arr.len(), arr.join(", ")) /* i18n-ok: legacy fallback for older hubs without unpricedNote */
    } else {
        format!("{} models have no published rate: {}, +{} more", arr.len(), arr[..2].join(", "), arr.len() - 2) /* i18n-ok: legacy fallback for older hubs without unpricedNote */
    }
}

/// What a press in the panel asks for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Act { Compact, Model, Accounts, Guardrails }
pub fn act_of(id: &str) -> Option<Act> { match id { "compact" => Some(Act::Compact), "model" => Some(Act::Model), "accounts" => Some(Act::Accounts), "guardrails" => Some(Act::Guardrails), _ => None } }

/// The panel, anchored over the composer's box at the chip's right edge (`chip`, `top`: their bounds as last drawn), or None while shut.
pub fn view(cx: &mut Context<Backplane>, light: bool, this: &Backplane, chip: &Rc<Cell<Bounds<Pixels>>>, top: &Rc<Cell<Bounds<Pixels>>>, win: (f32, f32)) -> Option<AnyElement> {
    if !this.screens.ctx_open { return None }
    let thread = &this.data["thread"];
    let u = &this.data["usage"];
    let c = |n: &str| theme::color(light, n);
    let s = (this.local.text_pct as f32 / 100.).clamp(0.7, 1.6);
    let z = |v: f32| px(v * s);
    let tots = u["totals"].as_array().cloned().unwrap_or_default();
    let w = panel_width(tots.len(), s, win.0);
    let b = chip.get();
    // over the composer's box (never over what is being typed), its right edge on the chip's, kept inside the window below the title bar
    let above = { let t = top.get(); if t.size.height > px(0.) && t.top() < b.top() { t.top() } else { b.top() } };
    let room = (f32::from(above) - 56.).clamp(240., (win.1 - 140.).max(240.));
    // Secondary labels use `dim` (contrast >= 5.6:1 on both dark #13161b and light #f1f0ec).
    let head = |t: String| div().text_size(z(10.5)).font_weight(FontWeight::SEMIBOLD).text_color(c("dim")).child(t.to_uppercase());
    let tip = |id: String, el: Div, t: &str| { let t = t.to_string(); el.id(SharedString::from(id)).when(!t.is_empty(), |d| d.tooltip(crate::keys::tip(&t, "", light))) };
    let rule = || div().h(px(1.)).bg(c("line"));
    let sect = || div().px(z(14.)).py(z(5.5)).flex().flex_col().gap(z(4.));
    let mut card = div().flex().flex_col();

    // 1. Model + Context meter (hero)
    let model = string(u, "model");
    let window = string(u, "window");
    let bot_name = string(u, "botName");
    let mut top_sec = sect().pt(z(12.)).child(
        div().min_w_0().flex().flex_wrap().items_baseline().gap_x(z(8.)).gap_y(z(2.))
            .child(div().min_w_0().text_size(z(13.5)).font_weight(FontWeight::BOLD).text_color(c("text")).child(trs(&model)))
            .when(!window.is_empty(), |d| d.child(div().flex_shrink_0().whitespace_nowrap().text_size(z(11.5)).text_color(c("dim")).child(trs(&window))))
            .child(div().flex_1())
            .when(!bot_name.is_empty(), |d| d.child(div().flex_shrink_0().whitespace_nowrap().text_size(z(10.5)).text_color(c("dim")).child(bot_name))),
    );
    let ctx = &u["ctx"];
    if ctx.is_object() {
        let tone = tone_color(ctx["tone"].as_str().unwrap_or(""));
        let frac = ctx["frac"].as_f64().unwrap_or(0.) as f32;
        top_sec = top_sec.child(
            tip("usage-ctx".into(), div().flex().flex_col().gap(z(6.)).pt(z(2.)), &string(ctx, "tip"))
                .child(div().flex().flex_wrap().items_baseline().gap_x(z(8.)).gap_y(z(2.))
                    .child(div().text_size(z(22.)).font_weight(FontWeight::BOLD).text_color(c(tone)).child(string(ctx, "big")))
                    .child(div().text_size(z(12.)).text_color(c("dim")).child(trs(&string(ctx, "line"))))
                    .child(div().flex_1())
                    .child(div().flex_shrink_0().whitespace_nowrap().text_size(z(11.5)).text_color(c("dim")).child(trs(&string(ctx, "room")))))
                .child(div().h(z(6.)).w_full().bg(c("line")).child(div().h_full().w(relative(frac.clamp(0., 1.))).bg(c(tone))))
                .when(!string(ctx, "hint").is_empty(), |d| d.child(div().text_size(z(11.)).text_color(c("dim")).child(trs(&string(ctx, "hint"))))),
        );
    } else if !string(u, "ctxNote").is_empty() {
        top_sec = top_sec.child(div().text_size(z(12.)).text_color(c("dim")).child(trs(&string(u, "ctxNote"))));
    }
    card = card.child(top_sec);

    // 2. Bot feeds & session metadata
    let session = u["session"].as_array().cloned().unwrap_or_default();
    let feeds = u["feeds"].as_array().cloned().unwrap_or_default();
    if !session.is_empty() || !feeds.is_empty() {
        let mut sec = sect().child(head(trs("Each turn starts with")));
        for (i, f) in feeds.iter().enumerate() {
            let frac = f["frac"].as_f64();
            let sub = string(f, "sub");
            let meter = string(f, "meter");
            sec = sec.child(
                tip(format!("usage-feed-{i}"), div().flex().items_start().gap(z(8.)).text_size(z(12.)), &string(f, "tip"))
                    .child(div().w(z(86.)).flex_shrink_0().text_color(c("dim")).child(trs(&string(f, "label"))))
                    .child(div().flex_1().min_w_0().flex().flex_col().gap(z(1.))
                        .child(div().text_color(c("text")).child(trs(&string(f, "value"))))
                        .when(!sub.is_empty(), |d| d.child(div().text_size(z(10.5)).text_color(c("dim")).child(trs(&sub)))))
                    .when(!meter.is_empty(), |d| d.child(div().flex_shrink_0().whitespace_nowrap().text_size(z(11.)).text_color(c("dim")).child(meter)))
                    .children(frac.map(|x| div().mt(z(5.)).w(z(40.)).h(z(4.)).flex_shrink_0().bg(c("line")).child(div().h_full().w(relative((x as f32).clamp(0.02, 1.))).bg(c("dim"))))),
            );
        }
        if !session.is_empty() {
            sec = sec.child(div().flex().flex_wrap().gap_x(z(14.)).gap_y(z(2.)).pt(z(2.)).text_size(z(11.)).children(session.iter().enumerate().map(|(i, r)|
                tip(format!("usage-sess-{i}"), div().flex().gap(z(5.)), &string(r, "tip"))
                    .child(div().text_color(c("dim")).child(trs(&string(r, "label"))))
                    .child(div().text_color(c("text")).child(trs(&string(r, "value")))))));
        }
        card = card.child(rule()).child(sec);
    }

    // 3. This turn so far & last turn: 4-part stacked bar + 2x2 legend
    let turns = u["turns"].as_array().cloned().unwrap_or_default();
    for (ti, t) in turns.iter().enumerate() {
        let live = t["live"] == true;
        let parts = t["parts"].as_array().cloned().unwrap_or_default();
        let cost = string(t, "cost");
        let mut sec = sect().child(
            div().flex().flex_wrap().items_center().gap_x(z(8.)).gap_y(z(2.))
                .when(live, |d| d.child(div().size(z(6.)).bg(c("accent"))))
                .child(head(trs(&string(t, "title"))))
                .child(div().flex_1())
                .child(tip(format!("usage-turn-total-{ti}"), div().flex_shrink_0().whitespace_nowrap().text_size(z(12.)).font_weight(FontWeight::SEMIBOLD).text_color(c("text")), &string(t, "totalTip")).child(string(t, "total")))
                .when(!cost.is_empty(), |d| d.child(div().text_size(z(12.)).text_color(c("dim")).child("·"))
                    .child(tip(format!("usage-turn-cost-{ti}"), div().flex_shrink_0().whitespace_nowrap().text_size(z(12.)).font_weight(FontWeight::SEMIBOLD).text_color(c("text")), &string(t, "costTip")).child(cost))),
        );
        if !parts.is_empty() {
            sec = sec.child(div().h(z(6.)).w_full().flex().bg(c("line")).children(parts.iter().filter(|p| p["frac"].as_f64().unwrap_or(0.) > 0.).map(|p|
                div().h_full().w(relative(p["frac"].as_f64().unwrap_or(0.) as f32)).bg(c(part_color(p["key"].as_str().unwrap_or("")))))));
            sec = sec.child(div().flex().flex_wrap().gap_y(z(3.)).children(parts.iter().enumerate().map(|(i, p)|
                tip(format!("usage-part-{ti}-{i}"), div().w(relative(0.5)).min_w_0().flex().items_center().gap(z(6.)).text_size(z(12.)), &string(p, "exact"))
                    .child(div().size(z(7.)).flex_shrink_0().bg(c(part_color(p["key"].as_str().unwrap_or("")))))
                    .child(div().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().text_color(c("dim")).child(trs(&string(p, "label"))))
                    .child(div().flex_1())
                    .child(div().flex_shrink_0().whitespace_nowrap().pr(z(if i % 2 == 0 { 16. } else { 0. })).text_color(c("text")).child(string(p, "short"))))));
        }
        if !string(t, "meta").is_empty() {
            sec = sec.child(div().text_size(z(11.)).text_color(c("dim")).child(trs(&string(t, "meta"))));
        }
        card = card.child(rule()).child(sec);
    }

    // 4. Totals strip (max 2 columns: This chat + Today; task delta inline) + full-width 24-turn sparkline
    if !tots.is_empty() {
        let tile = |i: usize, t: &Value| {
            let tokens = string(t, "tokens");
            let cost = string(t, "cost");
            let sub = string(t, "sub");
            let task_delta = string(t, "taskDelta");
            div().flex_1().min_w_0().flex().flex_col().gap(z(3.))
                .child(head(trs(&string(t, "title"))))
                .child(tip(format!("usage-tot-{i}"), div().w_full().min_w_0().flex().flex_col().gap(z(2.)), &string(t, "tip"))
                    .child(div().w_full().min_w_0().flex().flex_wrap().items_baseline().gap_x(z(4.))
                        .child(div().flex_shrink_0().whitespace_nowrap().text_size(z(16.)).font_weight(FontWeight::BOLD).text_color(c("text")).child(tokens.clone()))
                        .when(!tokens.is_empty(), |d| d.child(div().whitespace_nowrap().text_size(z(11.5)).text_color(c("dim")).child(trs("tokens")))))
                    .when(!cost.is_empty(), |d| d.child(div().w_full().min_w_0().text_size(z(13.)).font_weight(FontWeight::MEDIUM).text_color(c("text")).child(trs(&cost)))))
                .when(!sub.is_empty(), |d| {
                    let translated = trs(&sub);
                    let segs: Vec<String> = translated.split(" · ").map(str::trim).filter(|s| !s.is_empty()).map(str::to_string).collect();
                    d.child(div().w_full().min_w_0().flex().flex_col().gap(z(1.)).text_size(z(11.)).text_color(c("dim"))
                        .children(segs.into_iter().map(|seg| div().w_full().min_w_0().child(seg))))
                })
                .when(!task_delta.is_empty(), |d| d.child(div().w_full().min_w_0().text_size(z(11.)).text_color(c("dim")).child(trs(&task_delta))))
        };
        let mut row = div().w_full().min_w_0().flex().gap(z(totals_gap(tots.len())));
        for (i, t) in tots.iter().enumerate() {
            if i > 0 { row = row.child(div().w(px(1.)).flex_shrink_0().bg(c("line"))) }
            row = row.child(tile(i, t));
        }

        let mut sec = sect().child(row);

        // Full-width 24-turn sparkline (from totals[0].sparkBars or legacy totals[0].spark)
        let spark_bars = tots[0]["sparkBars"].as_array().cloned().unwrap_or_default();
        let legacy_spark: Vec<f64> = tots[0]["spark"].as_array().map(|a| a.iter().filter_map(Value::as_f64).collect()).unwrap_or_default();
        if !spark_bars.is_empty() {
            let max_h = 26. * s;
            let spark_title = string(&tots[0], "sparkTip");
            let mut distinct_models: Vec<(String, usize)> = vec![];
            for b in &spark_bars {
                let m = string(b, "model");
                let ci = b["colorIdx"].as_u64().unwrap_or(0) as usize;
                if !m.is_empty() && !distinct_models.iter().any(|(x, _)| x == &m) {
                    distinct_models.push((m, ci));
                }
            }
            let multi_model = distinct_models.len() > 1;
            let active_tip = this.screens.usage_spark_sel.and_then(|si| spark_bars.get(si)).map(|bar| {
                let t = string(bar, "tip");
                if !t.is_empty() { t } else {
                    [string(bar, "tokens"), string(bar, "model"), string(bar, "age")].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" · ")
                }
            });
            let mut spark_sec = div().pt(z(4.)).flex().flex_col().gap(z(4.))
                .child(div().flex().flex_wrap().items_center().gap_x(z(8.)).gap_y(z(2.))
                    .child(head(if spark_title.is_empty() { format!("Last {} turns", spark_bars.len()) /* i18n-ok */ } else { trs(&spark_title) }))
                    .child(div().flex_1())
                    .when_some(active_tip, |d, tip_str| d.child(div().text_size(z(10.5)).text_color(c("text")).child(tip_str)))
                    .when(multi_model, |d| d.child(div().flex().flex_wrap().items_center().gap_x(z(8.)).gap_y(z(2.)).children(distinct_models.iter().take(4).map(|(m, ci)|
                        div().flex().items_center().gap(z(4.)).text_size(z(10.5)).text_color(c("dim"))
                            .child(div().size(z(6.)).bg(c(model_color(*ci))))
                            .child(m.clone()))))));
            let sel_idx = this.screens.usage_spark_sel;
            let bars_row = div().w_full().h(px(max_h)).flex().items_end().gap(px(2.)).children(spark_bars.iter().enumerate().map(|(bi, bar)| {
                let frac = bar["frac"].as_f64().unwrap_or(0.);
                let bh = spark_bar_height(frac, max_h);
                let col = if multi_model { model_color(bar["colorIdx"].as_u64().unwrap_or(0) as usize) } else { "accent" };
                let is_sel = sel_idx == Some(bi);
                let bar_tip = {
                    let t = string(bar, "tip");
                    if !t.is_empty() { t } else {
                        let parts: Vec<String> = [string(bar, "tokens"), string(bar, "model"), string(bar, "age")].into_iter().filter(|x| !x.is_empty()).collect();
                        parts.join(" · ")
                    }
                };
                crate::ui::with_rect(
                    div().id(SharedString::from(format!("usage-spark-bar-{bi}")))
                        .flex_1().min_w(px(3.)).h(px(max_h)).flex().items_end().cursor_pointer()
                        .when(is_sel, |d| d.bg(c("raise")))
                        .hover(|d| d.bg(c("raise")))
                        .when(!bar_tip.is_empty(), |d| d.tooltip(crate::keys::tip(&bar_tip, "", light)))
                        .on_hover(cx.listener(move |this, hovering: &bool, _, cx| {
                            if *hovering { this.screens.usage_spark_sel = Some(bi); cx.notify(); }
                        }))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.screens.usage_spark_sel = if this.screens.usage_spark_sel == Some(bi) { None } else { Some(bi) };
                            cx.notify();
                        }))
                        .child(div().w_full().h(px(bh)).bg(c(col)).opacity(if frac > 0. { if is_sel { 1.0 } else { 0.85 } } else { 0.25 })),
                    move || format!("usage-spark-bar-{bi}"),
                )
            }));
            spark_sec = spark_sec.child(bars_row);
            sec = sec.child(spark_sec);
        } else if !legacy_spark.is_empty() {
            let max_h = 22. * s;
            let heights = spark_heights(&legacy_spark, max_h);
            sec = sec.child(
                div().pt(z(4.)).flex().flex_col().gap(z(4.))
                    .child(head(trs(&string(&tots[0], "sparkTip"))))
                    .child(tip("usage-spark-0".into(), div().w_full().h(px(max_h)).flex().items_end().gap(px(2.)), &string(&tots[0], "sparkTip"))
                        .children(heights.into_iter().map(|h| div().flex_1().min_w(px(3.)).h(px(h)).bg(c("accent")).opacity(0.75)))),
            );
        }

        let eff_line = u["efficiency"]["line"].as_str().unwrap_or("").to_string();
        if !eff_line.is_empty() {
            sec = sec.child(div().text_size(z(11.)).text_color(c("dim")).child(eff_line));
        }
        card = card.child(rule()).child(sec);
    }

    // actionable spend & quota insights (only shown when something needs attention)
    let insights = u["insights"].as_array().cloned().unwrap_or_default();
    if !insights.is_empty() {
        let mut sec = sect().child(head(trs("Spend insights")));
        for (i, ins) in insights.iter().enumerate() {
            let tone = tone_color(ins["tone"].as_str().unwrap_or(""));
            let title = string(ins, "title");
            let detail = string(ins, "detail");
            sec = sec.child(div().id(SharedString::from(format!("usage-ins-{i}"))).flex().items_start().gap(z(7.))
                .child(div().mt(z(4.)).size(z(6.)).flex_shrink_0().rounded_full().bg(c(tone)))
                .child(div().flex_1().min_w_0().flex().flex_col().gap(z(1.))
                    .child(div().text_size(z(11.5)).font_weight(FontWeight::SEMIBOLD).text_color(c("text")).child(title))
                    .when(!detail.is_empty(), |d| d.child(div().text_size(z(11.)).text_color(c("dim")).child(detail)))));
        }
        card = card.child(rule()).child(sec);
    }

    // 5. Unified "Models & roles" table (top 5 by default with expandable "+N more models" row so popover stays compact)
    let model_roles = u["modelRoles"].as_array().cloned().unwrap_or_default();
    let unpriced_note = compact_unpriced_note(u);
    let lanes_note = string(u, "lanesNote");
    if !model_roles.is_empty() {
        let mr_title = {
            let t = string(u, "modelRolesTitle");
            if t.is_empty() { trs("Models & roles") } else { trs(&t) }
        };
        let mr_right = {
            let t = string(u, "modelRolesTotal");
            if t.is_empty() { trs("TOKENS · COST") } else { t }
        };
        let expanded = this.screens.usage_models_expanded;
        let show_n = if !expanded && model_roles.len() > 5 { 5 } else { model_roles.len() };
        let mut sec = sect()
            .child(div().flex().items_center().gap(z(8.))
                .child(head(mr_title))
                .child(div().flex_1())
                .child(div().text_size(z(10.5)).text_color(c("dim")).child(mr_right)));
        for (i, mr) in model_roles.iter().take(show_n).enumerate() {
            let m_name = string(mr, "model");
            let provider = string(mr, "provider");
            let tokens = string(mr, "tokens");
            let cost = {
                let raw = string(mr, "cost");
                if raw.is_empty() || mr["priced"] == false { "—".into() } else { raw }
            };
            let turns_lbl = string(mr, "turnsLabel");
            let cache_lbl = string(mr, "cacheHitLabel");
            let role_split = string(mr, "roleBreakdownLine");
            let roles: Vec<String> = mr["roles"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default();
            let share = mr["share"].as_f64().unwrap_or(0.) as f32;
            let ci = mr["colorIdx"].as_u64().unwrap_or(i as u64) as usize;
            let meta_right = [turns_lbl, cache_lbl].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" · ");
            let row_tip = {
                let base = string(mr, "tip");
                if !role_split.is_empty() && !base.contains(&role_split) {
                    if base.is_empty() { role_split.clone() } else { format!("{role_split}\n{base}") /* i18n-ok: tooltip lines */ }
                } else { base }
            };

            let mut row_box = tip(
                format!("usage-mr-{i}"),
                div().flex().flex_col().gap(z(2.5)).py(z(2.5)),
                &row_tip,
            )
            // Top line: swatch + model id + provider (left) | tokens + cost (right, never clipped)
            .child(div().w_full().min_w_0().flex().flex_wrap().items_baseline().gap_x(z(6.)).gap_y(z(2.))
                .child(div().flex().flex_wrap().items_center().gap_x(z(6.)).gap_y(z(1.)).flex_1().min_w(z(140.))
                    .child(div().size(z(7.)).flex_shrink_0().bg(c(model_color(ci))))
                    .child(div().text_size(z(12.)).font_weight(FontWeight::SEMIBOLD).text_color(c("text")).child(trs(&m_name)))
                    .when(!provider.is_empty(), |d| d.child(div().text_size(z(11.)).text_color(c("dim")).child(provider))))
                .child(div().flex().items_baseline().gap(z(10.)).flex_shrink_0()
                    .child(div().whitespace_nowrap().text_size(z(12.)).font_weight(FontWeight::SEMIBOLD).text_color(c("text")).child(tokens))
                    .child(div().min_w(z(56.)).flex().justify_end().whitespace_nowrap().text_size(z(12.)).text_color(c("dim")).child(cost))));

            // Second line: role chips (wrapping cleanly) + turns & cache hit %
            if !roles.is_empty() || !meta_right.is_empty() {
                row_box = row_box.child(
                    div().w_full().min_w_0().flex().flex_wrap().items_center().gap_x(z(6.)).gap_y(z(3.)).pl(z(13.))
                        .children(roles.into_iter().map(|r|
                            div().px(z(5.)).py(z(1.)).bg(c("raise")).border_1().border_color(c("line")).text_size(z(10.5)).text_color(c("dim")).child(trs(&r))))
                        .child(div().flex_1())
                        .when(!meta_right.is_empty(), |d| d.child(div().flex_shrink_0().whitespace_nowrap().text_size(z(10.5)).text_color(c("dim")).child(meta_right))),
                );
            }
            if !role_split.is_empty() {
                row_box = row_box.child(div().w_full().pl(z(13.)).text_size(z(10.5)).text_color(c("dim")).child(role_split));
            }

            // Proportional share bar
            if share > 0. {
                row_box = row_box.child(
                    div().w_full().pl(z(13.)).child(
                        div().h(z(2.)).w_full().bg(c("line")).child(
                            div().h_full().w(relative(share.clamp(0.02, 1.))).bg(c(model_color(ci))).opacity(0.75),
                        ),
                    ),
                );
            }
            sec = sec.child(row_box);
        }
        if model_roles.len() > 5 {
            let hidden = model_roles.len() - 5;
            let toggle_label = if expanded {
                trs("Show fewer models")
            } else {
                let lbl = string(&u["modelRolesMore"], "label");
                if !lbl.is_empty() { lbl } else { format!("{hidden} more models") /* i18n-ok: fallback when hub omits modelRolesMore */ }
            };
            sec = sec.child(
                crate::ui::with_rect(
                    div().id("usage-mr-toggle").mt(z(2.)).px(z(8.)).py(z(4.)).bg(c("raise")).border_1().border_color(c("line"))
                        .flex().items_center().gap(z(6.)).cursor_pointer().hover(|d| d.border_color(c("rule")))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.screens.usage_models_expanded = !this.screens.usage_models_expanded;
                            if this.screens.usage_models_expanded {
                                this.screens.usage_scroll.scroll_to_bottom();
                            }
                            cx.notify();
                        }))
                        .child(div().text_size(z(11.)).font_weight(FontWeight::MEDIUM).text_color(c("text")).child(toggle_label))
                        .child(div().flex_1())
                        .child(div().text_size(z(10.5)).text_color(c("dim")).child(if expanded { "▴" } else { "▾" })),
                    || "usage-mr-toggle".to_string(),
                ),
            );
        }
        if !unpriced_note.is_empty() {
            sec = sec.child(div().pt(z(2.)).text_size(z(11.)).text_color(c("dim")).child(trs(&unpriced_note)));
        }
        if !lanes_note.is_empty() {
            sec = sec.child(div().text_size(z(11.)).text_color(c("dim")).child(trs(&lanes_note)));
        }
        card = card.child(rule()).child(sec);
    } else {
        // Legacy fallback when connected to an older hub that does not yet emit `modelRoles`
        let agents = u["agents"].as_array().cloned().unwrap_or_default();
        if !agents.is_empty() {
            card = card.child(rule()).child(sect().child(head(trs("This thread by agent"))).children(agents.iter().enumerate().map(|(i, m)|
                tip(format!("usage-agent-{i}"), div().flex().gap(z(8.)).text_size(z(12.)), &string(m, "tip"))
                    .child(div().flex_1().min_w_0().text_color(c("dim")).child(string(m, "name")))
                    .child(div().flex_shrink_0().whitespace_nowrap().text_color(c("text")).child(string(m, "tokens")))
                    .child(div().min_w(z(62.)).flex_shrink_0().whitespace_nowrap().flex().justify_end().text_color(c("dim")).child(trs(&string(m, "cost")))))));
        }
        let lanes = u["lanes"].as_array().cloned().unwrap_or_default();
        if !lanes.is_empty() || !lanes_note.is_empty() {
            let mut sec = sect().child(head(trs("Side lanes today")));
            for (i, l) in lanes.iter().enumerate() {
                sec = sec.child(tip(format!("usage-lane-{i}"), div().flex().items_center().gap(z(8.)).text_size(z(12.)), &string(l, "tip"))
                    .child(div().flex_1().min_w_0().flex().gap(z(6.))
                        .child(div().flex_shrink_0().text_color(c("text")).child(trs(&string(l, "name"))))
                        .child(div().min_w_0().text_size(z(11.)).text_color(c("dim")).child(trs(&string(l, "sub")))))
                    .child(div().min_w(z(54.)).flex_shrink_0().whitespace_nowrap().flex().justify_end().text_color(c("text")).child(string(l, "tokens")))
                    .child(div().min_w(z(54.)).flex_shrink_0().whitespace_nowrap().flex().justify_end().text_color(c("dim")).child(string(l, "cost"))));
            }
            if !lanes_note.is_empty() { sec = sec.child(div().text_size(z(11.)).text_color(c("dim")).child(trs(&lanes_note))) }
            card = card.child(rule()).child(sec);
        }
        let models = u["models"].as_array().cloned().unwrap_or_default();
        if !models.is_empty() {
            card = card.child(rule()).child(sect().child(head(trs("This session by model"))).children(models.iter().enumerate().map(|(i, m)|
                tip(format!("usage-model-{i}"), div().flex().gap(z(8.)).text_size(z(12.)), &string(m, "tip"))
                    .child(div().flex_1().min_w_0().text_color(c("dim")).child(trs(&string(m, "name"))))
                    .child(div().flex_shrink_0().whitespace_nowrap().text_color(c("text")).child(string(m, "tokens")))
                    .child(div().min_w(z(62.)).flex_shrink_0().whitespace_nowrap().flex().justify_end().text_color(c("dim")).child(string(m, "cost"))))));
        }
        if !unpriced_note.is_empty() {
            card = card.child(rule()).child(sect().child(div().text_size(z(11.)).text_color(c("dim")).child(trs(&unpriced_note))));
        }
    }

    // 6. Optional per-task budget
    let budget = &u["budget"];
    if budget.is_object() {
        let lim = string(budget, "limit");
        let spent = string(budget, "spent");
        let frac = budget["frac"].as_f64().unwrap_or(0.) as f32;
        let tone = if budget["reached"] == true { "warn" } else { "accent" };
        let btns = budget["buttons"].as_array().cloned().unwrap_or_default();
        let mut sec = sect()
            .child(div().flex().items_center().gap(z(8.))
                .child(head(trs("Task budget")))
                .child(div().flex_1())
                .child(div().text_size(z(12.)).text_color(c(if budget["reached"] == true { "warn" } else { "text" })).child(format!("{spent} / {}", trs(&lim)) /* i18n-ok: dollar amount and translated cap separated by slash */)));
        if lim != "Unlimited" {
            sec = sec.child(div().h(z(5.)).w_full().bg(c("line")).child(div().h_full().w(relative(frac.clamp(0., 1.))).bg(c(tone))));
        }
        if !btns.is_empty() {
            sec = sec.child(div().flex().flex_wrap().items_center().gap(z(6.)).children(btns.into_iter().enumerate().filter_map(|(i, b)| {
                let label = b["label"].as_str()?.to_string();
                let action = b["action"].as_str()?.to_string();
                let value = string(&b, "value");
                Some(div().id(SharedString::from(format!("usage-budget-{i}"))).px(z(8.)).py(z(2.)).border_1().border_color(c("line")).bg(c("raise")).text_size(z(11.5)).text_color(c("text")).cursor_pointer()
                    .hover(|d| d.border_color(c("rule"))).child(trs(&label))
                    .on_click(cx.listener(move |this, _, _, cx| { this.screens.ctx_open = false; this.go(&action, value.clone(), cx); })))
            })));
        }
        card = card.child(rule()).child(sec);
    }

    // 7. Account + Actions + Footer note
    let combo = &thread["combo"];
    let acct = string(combo, "account");
    let mut foot = sect().gap(z(8.));
    if !acct.is_empty() {
        let left = combo["left"].as_u64();
        let tone = super::combo::tone(combo);
        foot = foot.child(div().id("usage-account").flex().items_center().gap(z(8.)).text_size(z(12.)).cursor_pointer().tooltip(crate::keys::tip("Accounts in Settings", "", light))
            .on_click(cx.listener(|this, _, window, cx| act(this, Act::Accounts, window, cx)))
            .child(crate::ui::ic(light, "user", 13., "dim")).child(div().text_color(c("text")).child(acct))
            .children(left.map(|l| div().text_color(c(if tone == "text" { "dim" } else { tone })).child(crate::i18n::tf("gpui.combo.left", &[("pct", l.into())]))))
            .child(div().flex_1()).child(div().text_color(c("dim")).child(trs("Accounts"))).child(crate::ui::ic(light, "chevron-right", 12., "dim")));
    }
    let actions = u["actions"].as_array().cloned().unwrap_or_default();
    let note = string(u, "note");
    foot = foot.child(div().flex().flex_wrap().items_center().gap(z(6.))
        .children(actions.iter().filter_map(|a| {
            let id = string(a, "id");
            let what = act_of(&id)?;
            Some(div().id(SharedString::from(format!("usage-act-{id}"))).px(z(9.)).py(z(3.)).border_1().border_color(c("line")).bg(c("raise")).text_size(z(12.)).text_color(c("text")).cursor_pointer()
                .hover(|d| d.border_color(c("rule"))).tooltip(crate::keys::tip(&string(a, "tip"), "", light)).child(trs(&string(a, "label")))
                .on_click(cx.listener(move |this, _, window, cx| act(this, what, window, cx))))
        }))
        .child(div().flex_1()));
    card = card.child(rule()).child(foot).when(!note.is_empty(), |d| d.child(div().px(z(14.)).pb(z(9.)).mt(z(-2.)).text_size(z(10.5)).text_color(c("dim")).child(trs(&note))));

    let card = div().id("usage-panel").occlude().w(px(w)).max_h(px(room)).overflow_y_scroll().track_scroll(&this.screens.usage_scroll).border_1().border_color(c("line")).bg(c("panel")).shadow_lg().text_color(c("text"))
        .child(crate::art::probe("usage")).child(card)
        // a press anywhere else shuts it (the chip's own press toggles it)
        .on_mouse_down_out(cx.listener({ let chip = chip.clone(); move |this, e: &MouseDownEvent, _, cx| { if !chip.get().contains(&e.position) { this.screens.ctx_open = false; cx.notify(); } } }));
    let at = point(b.right(), above - px(6.));
    Some(deferred(anchored().position(at).anchor(Corner::BottomRight).snap_to_window_with_margin(px(8.)).child(card)).with_priority(1).into_any_element())
}

fn act(this: &mut Backplane, what: Act, window: &mut Window, cx: &mut Context<Backplane>) {
    this.screens.ctx_open = false;
    match what {
        /* i18n-ok: Claude's own command, sent as the person would type it */ Act::Compact => { let _ = this.tx.try_send(crate::hub::Command::Send("/compact".into())); }
        Act::Model => this.combo_model(window, cx),
        Act::Accounts => { this.want_focus = true; this.open_settings(cx); this.screens.settings_ui.keys = false; this.screens.settings_ui.hubs = false; this.screens.settings_ui.accounts = true; super::accounts::open_page(this, cx); }
        Act::Guardrails => { this.want_focus = true; this.open_settings(cx); super::settings::go_page(this, "usage"); }
    }
    cx.notify();
}

#[cfg(test)]
mod tests {
    use super::{act_of, compact_unpriced_note, model_color, panel_width, part_color, spark_bar_height, spark_heights, tone_color, totals_gap, Act, W, W_THREE};
    use serde_json::json;

    #[test]
    fn parts_tones_sparks_and_acts() {
        assert_eq!(part_color("input"), "input");
        assert_eq!(part_color("cread"), "accent");
        assert_eq!(part_color("cwrite"), "queued");
        assert_eq!(part_color("output"), "ok");
        assert_eq!(tone_color(""), "accent");
        assert_eq!(tone_color("warn"), "warn");
        assert_eq!(tone_color("bad"), "bad");
        assert_eq!(spark_heights(&[0., 0.05, 0.5, 1., 2.], 10.), vec![1., 2., 5., 10., 10.]);
        assert_eq!(spark_bar_height(0.0, 26.), 1.);
        assert_eq!(spark_bar_height(0.01, 26.), 2.);
        assert_eq!(model_color(0), "accent");
        assert_eq!(model_color(1), "input");
        assert_eq!(model_color(6), "accent");
        assert_eq!(act_of("compact"), Some(Act::Compact));
        assert_eq!(act_of("model"), Some(Act::Model));
        assert_eq!(act_of("accounts"), Some(Act::Accounts));
        assert_eq!(act_of("guardrails"), Some(Act::Guardrails));
        assert_eq!(act_of("x"), None);
    }

    #[test]
    fn panel_width_and_totals_gap_scale_and_clamp() {
        assert_eq!(panel_width(1, 1.0, 1200.), W);
        assert_eq!(panel_width(2, 1.0, 1200.), W);
        assert_eq!(panel_width(3, 1.0, 1200.), W_THREE);
        assert_eq!(panel_width(3, 0.7, 1200.), W_THREE * 0.7);
        assert_eq!(panel_width(3, 1.6, 1200.), W_THREE * 1.6);
        assert_eq!(panel_width(3, 1.6, 500.), 476.);
        assert_eq!(panel_width(3, 1.0, 380.), 356.);
        assert_eq!(panel_width(2, 1.0, 16.), 0.);
        assert_eq!(totals_gap(1), 14.);
        assert_eq!(totals_gap(2), 14.);
        assert_eq!(totals_gap(3), 10.);
    }

    #[test]
    fn unpriced_note_is_always_a_single_line() {
        assert_eq!(compact_unpriced_note(&json!({"unpricedNote": "2 models have no published rate: a, b"})), "2 models have no published rate: a, b");
        assert_eq!(compact_unpriced_note(&json!({"unpriced": ["No cost data for x", "No cost data for y"]})), "2 models have no published rate: x, y");
        assert_eq!(compact_unpriced_note(&json!({"unpriced": ["No cost data for x"]})), "1 model has no published rate: x");
        assert_eq!(compact_unpriced_note(&json!({})), "");
    }
}
