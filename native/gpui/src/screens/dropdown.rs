//! Searchable dropdown control for a Settings row carrying `select` (`{id, action, current, currentLabel, placeholder, options}`).
//! Pure parsing, filtering and keyboard navigation, plus the GPUI trigger + deferred popover menu.
use super::composer::{Composer, ComposerEvent};
use crate::{hub::Command, i18n::trs, string, theme, Backplane};
use gpui::{prelude::*, *};
use serde_json::Value;

const POPOVER_ID: &str = "settings-select";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SelectOption {
    pub value: String,
    pub label: String,
    pub note: String,
    pub offset: String,
    pub abbr: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Select {
    pub id: String,
    pub action: String,
    pub current: String,
    pub current_label: String,
    pub placeholder: String,
    pub options: Vec<SelectOption>,
}

/// UI state for the open Settings searchable dropdown (held on `SettingsUi`).
#[derive(Default)]
pub struct SelectUi {
    /// `select.id` of the currently open dropdown, or None.
    pub open: Option<String>,
    /// Search input inside the open dropdown.
    pub find: Option<Entity<Composer>>,
    /// Current search query text.
    pub q: String,
    /// Highlighted row index in the filtered list (None -> current selection or 0).
    pub ix: Option<usize>,
    /// Scroll handle for the dropdown's option list.
    pub scroll: ScrollHandle,
    /// Snapshot of the open select row so keyboard events can navigate and commit it.
    pub active: Option<Select>,
}

/// Parse a row's `select` object; None when the row has none or it has no options.
pub fn parse(raw: &Value) -> Option<Select> {
    let o = raw.get("select")?.as_object()?;
    let id = o.get("id").and_then(Value::as_str).unwrap_or("").to_string();
    let action = o.get("action").and_then(Value::as_str).unwrap_or("").to_string();
    if id.is_empty() || action.is_empty() { return None; }
    let current = o.get("current").and_then(Value::as_str).unwrap_or("").to_string();
    let current_label = o.get("currentLabel").and_then(Value::as_str).filter(|s| !s.is_empty()).unwrap_or(&current).to_string();
    let placeholder = o.get("placeholder").and_then(Value::as_str).unwrap_or("").to_string();
    let options: Vec<SelectOption> = o.get("options").and_then(Value::as_array)?.iter().filter_map(|x| {
        let value = string(x, "value");
        if value.is_empty() { return None; }
        let label = { let l = string(x, "label"); if l.is_empty() { value.clone() } else { l } };
        Some(SelectOption { value, label, note: string(x, "note"), offset: string(x, "offset"), abbr: string(x, "abbr") })
    }).collect();
    if options.is_empty() { return None; }
    Some(Select { id, action, current, current_label, placeholder, options })
}

/// Short offset variants for matching queries like `UTC-5`, `-5`, `GMT+2`, `UTC+5:30`, `UTC+0`.
fn offset_tokens(offset: &str) -> Vec<String> {
    let low = offset.trim().to_ascii_lowercase();
    if low.is_empty() { return vec![]; }
    let mut out = vec![low.clone()];
    if let Some(rest) = low.strip_prefix("utc") {
        // rest is e.g. "-05:00" or "+05:30" or "+00:00"
        out.push(rest.to_string());
        out.push(format!("gmt{rest}"));
        if let Some((sign, hm)) = rest.chars().next().filter(|&c| c == '+' || c == '-').map(|c| (c, &rest[1..])) {
            if let Some((hh, mm)) = hm.split_once(':') {
                let h_trim = hh.trim_start_matches('0');
                let h_short = if h_trim.is_empty() { "0" } else { h_trim };
                out.push(format!("utc{sign}{h_short}:{mm}"));
                out.push(format!("gmt{sign}{h_short}:{mm}"));
                out.push(format!("{sign}{h_short}:{mm}"));
                if mm == "00" {
                    out.push(format!("utc{sign}{h_short}"));
                    out.push(format!("gmt{sign}{h_short}"));
                    out.push(format!("{sign}{h_short}"));
                    if h_short == "0" {
                        out.push("utc".into());
                        out.push("utc0".into());
                        out.push("gmt".into());
                        out.push("gmt0".into());
                    }
                }
            }
        }
    }
    out
}

/// Normalize an IANA name for human-friendly matching (`America/New_York` -> `america new york`).
fn norm_words(s: &str) -> String {
    s.chars().map(|c| if c == '/' || c == '_' || c == '-' { ' ' } else { c.to_ascii_lowercase() }).collect()
}

/// Display text for an option: `value` when a trailing `offset` is shown separately (time zones), else `label`.
pub fn option_primary(opt: &SelectOption) -> &str {
    if opt.offset.is_empty() { &opt.label } else { &opt.value }
}

/// Rank how well `opt` matches query `q` (0 = no match, higher = better match).
/// Matches display label/id, slash-separated leaf (city or model name), optional note, abbreviation, and UTC/GMT offset.
pub fn rank(opt: &SelectOption, q: &str) -> u8 {
    let trimmed = q.trim();
    if trimmed.is_empty() { return 1; }
    let q_low = trimmed.to_ascii_lowercase();
    let q_norm = norm_words(trimmed);
    let terms: Vec<String> = q_low.split_whitespace().map(str::to_string).collect();
    if terms.is_empty() { return 1; }

    let primary = option_primary(opt);
    let val_low = primary.to_ascii_lowercase();
    let val_norm = norm_words(primary);
    let localized_low = if primary == "default" { trs("default").to_lowercase() } else { String::new() };
    let city_raw = primary.rsplit('/').next().unwrap_or(primary);
    let city_norm = norm_words(city_raw);
    let note_low = opt.note.to_ascii_lowercase();
    let note_norm = norm_words(&opt.note);
    let abbr_low = opt.abbr.to_ascii_lowercase();
    let abbr_words: Vec<&str> = abbr_low.split_whitespace().collect();
    let off_toks = offset_tokens(&opt.offset);

    let term_matches = |t: &str| -> bool {
        let t_norm = norm_words(t);
        val_low.contains(t)
            || (!localized_low.is_empty() && localized_low.contains(t))
            || (!t_norm.trim().is_empty() && val_norm.contains(t_norm.trim()))
            || (!note_low.is_empty() && (note_low.contains(t) || (!t_norm.trim().is_empty() && note_norm.contains(t_norm.trim()))))
            || abbr_words.iter().any(|a| a.starts_with(t))
            || off_toks.iter().any(|o| o == t || o.starts_with(t))
    };
    if !terms.iter().all(|t| term_matches(t)) {
        return 0;
    }

    if val_low == q_low || city_norm == q_norm || abbr_words.iter().any(|a| *a == q_low) {
        return 4;
    }
    if city_norm.starts_with(&q_norm) || city_raw.to_ascii_lowercase().starts_with(&q_low) {
        return 3;
    }
    if val_low.starts_with(&q_low) || val_norm.starts_with(&q_norm) || off_toks.iter().any(|o| o == &q_low) {
        return 2;
    }
    1
}

/// Indices into `options` matching `q`: all options in order when `q` is blank, else best matches first (stable).
pub fn filter(options: &[SelectOption], q: &str) -> Vec<usize> {
    if q.trim().is_empty() {
        return (0..options.len()).collect();
    }
    let mut scored: Vec<(usize, u8)> = options.iter().enumerate()
        .filter_map(|(i, o)| { let r = rank(o, q); (r > 0).then_some((i, r)) })
        .collect();
    scored.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    scored.into_iter().map(|(i, _)| i).collect()
}

/// The highlighted index in `rows`: keyboard `ix`, else the currently selected option when present, else 0.
pub fn shown_ix(ix: Option<usize>, rows: &[usize], options: &[SelectOption], current: &str) -> Option<usize> {
    if rows.is_empty() { return None; }
    Some(ix.map_or_else(
        || rows.iter().position(|&i| options.get(i).is_some_and(|o| o.value == current)).unwrap_or(0),
        |i| i.min(rows.len() - 1),
    ))
}

/// Move highlight by `d` within `n` rows, wrapping around.
pub fn step(cur: Option<usize>, d: i32, n: usize) -> usize {
    if n == 0 { return 0; }
    match cur {
        Some(i) => (i as i32 + d).rem_euclid(n as i32) as usize,
        None => if d < 0 { n - 1 } else { 0 },
    }
}

/// Close any open dropdown.
pub fn close(ui: &mut SelectUi) {
    ui.open = None;
    ui.active = None;
    ui.ix = None;
    ui.q.clear();
}

/// Escape while a Settings dropdown is open shuts it. Returns true if it handled the key.
pub fn escape(this: &mut Backplane, cx: &mut Context<Backplane>) -> bool {
    if this.screens.settings_ui.select.open.is_none() { return false; }
    close(&mut this.screens.settings_ui.select);
    cx.notify();
    true
}

/// Commit a chosen option immediately and shut the dropdown.
fn pick(this: &mut Backplane, action: &str, value: &str, cx: &mut Context<Backplane>) {
    close(&mut this.screens.settings_ui.select);
    this.screens.settings_ui.refused = None;
    let _ = this.tx.try_send(Command::Action(action.to_string(), value.to_string()));
    cx.notify();
}

/// Toggle a Settings dropdown open or closed.
pub fn toggle(this: &mut Backplane, sel: Select, window: &mut Window, cx: &mut Context<Backplane>) {
    let was_open = this.screens.settings_ui.select.open.as_deref() == Some(sel.id.as_str());
    if !was_open && super::popover::just_shut(POPOVER_ID) {
        cx.notify();
        return;
    }
    if was_open {
        close(&mut this.screens.settings_ui.select);
        cx.notify();
        return;
    }
    if this.screens.settings_ui.select.find.is_none() {
        let f = cx.new(|cx| Composer::with_context(cx, "AskInput"));
        f.update(cx, |i, _| { i.popup_open = true; });
        cx.observe(&f, |this, f, cx| {
            let q = f.read(cx).content.to_string();
            let u = &mut this.screens.settings_ui.select;
            if q != u.q {
                u.q = q;
                u.ix = None;
                u.scroll.set_offset(point(px(0.), px(0.)));
                cx.notify();
            }
        }).detach();
        cx.subscribe(&f, |this, _, ev: &ComposerEvent, cx| match ev {
            ComposerEvent::Submit | ComposerEvent::PopupPick => {
                let picked = {
                    let u = &this.screens.settings_ui.select;
                    u.active.as_ref().and_then(|sel| {
                        let rows = filter(&sel.options, &u.q);
                        let i = shown_ix(u.ix, &rows, &sel.options, &sel.current)?;
                        Some((sel.action.clone(), sel.options[rows[i]].value.clone()))
                    })
                };
                if let Some((action, value)) = picked {
                    pick(this, &action, &value, cx);
                }
            }
            ComposerEvent::PopupMove(d) => {
                let u = &mut this.screens.settings_ui.select;
                if let Some(sel) = &u.active {
                    let rows = filter(&sel.options, &u.q);
                    let at = shown_ix(u.ix, &rows, &sel.options, &sel.current);
                    let next = step(at, *d, rows.len());
                    u.ix = Some(next);
                    u.scroll.scroll_to_item(next);
                    cx.notify();
                }
            }
            _ => {}
        }).detach();
        this.screens.settings_ui.select.find = Some(f);
    }
    let cur_pos = sel.options.iter().position(|o| o.value == sel.current);
    let placeholder = trs(&sel.placeholder);
    let u = &mut this.screens.settings_ui.select;
    u.open = Some(sel.id.clone());
    u.active = Some(sel);
    u.q.clear();
    u.ix = None;
    if let Some(pos) = cur_pos {
        u.scroll.scroll_to_item(pos);
    } else {
        u.scroll.set_offset(point(px(0.), px(0.)));
    }
    if let Some(f) = u.find.clone() {
        f.update(cx, |i, cx| {
            i.set_placeholder(&placeholder);
            i.set(String::new(), cx);
        });
        window.focus(&f.read(cx).focus_handle(cx));
    }
    cx.notify();
}

/// Render the trigger button and, while open, the anchored searchable dropdown menu.
pub fn control(cx: &mut Context<Backplane>, light: bool, sel: &Select, ui: &SelectUi, w: f32) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    let open = ui.open.as_deref() == Some(sel.id.as_str());
    let sel_click = sel.clone();
    let current_text = if sel.current_label == "default" { trs("default") } else { sel.current_label.clone() };
    let trigger = div()
        .id(SharedString::from(format!("set-select-{}", sel.id)))
        .w(px(w))
        .max_w_full()
        .px_2()
        .py(px(5.))
        .flex()
        .items_center()
        .justify_between()
        .gap_2()
        .bg(c("bg"))
        .border_1()
        .border_color(c(if open { "accent" } else { "line" }))
        .hover(|s| s.border_color(c(if open { "accent" } else { "dim" })))
        .cursor_pointer()
        .text_size(crate::scale::tpx(12.))
        .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().text_color(c("text")).child(current_text))
        .child(div().flex_none().child(crate::art::icon("chevron-down", 12., c("dim"))))
        .on_click(cx.listener(move |this, _, window, cx| toggle(this, sel_click.clone(), window, cx)));

    let mut wrap = div().relative().w(px(w)).max_w_full().child(trigger);
    if open {
        let q = ui.find.as_ref().map(|f| f.read(cx).content.to_string()).unwrap_or_default();
        let rows = filter(&sel.options, &q);
        let hi = shown_ix(ui.ix, &rows, &sel.options, &sel.current);
        let mut list = div()
            .id(SharedString::from(format!("set-select-{}-rows", sel.id)))
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&ui.scroll)
            .p_1()
            .pr(px(10.));
        for (n, &i) in rows.iter().enumerate() {
            let opt = &sel.options[i];
            let is_cur = opt.value == sel.current;
            let action = sel.action.clone();
            let value = opt.value.clone();
            let raw_primary = option_primary(opt);
            let primary_text = if raw_primary == "default" { trs("default") } else { raw_primary.to_string() };
            let show_note = opt.offset.is_empty() && !opt.note.is_empty() && opt.note != raw_primary;
            let label_col = if show_note {
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_color(c(if is_cur { "accent" } else { "text" }))
                            .child(primary_text),
                    )
                    .child(
                        div()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_size(crate::scale::tpx(10.5))
                            .text_color(c("dim"))
                            .child(trs(&opt.note)),
                    )
            } else {
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_color(c(if is_cur { "accent" } else { "text" }))
                    .child(primary_text)
            };
            list = list.child(
                div()
                    .id(SharedString::from(format!("set-select-{}-opt-{i}", sel.id)))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .min_w_0()
                    .px_2()
                    .py(px(4.))
                    .cursor_pointer()
                    .border_l_2()
                    .border_color(if is_cur { c("accent") } else { gpui::transparent_black().into() })
                    .when(hi == Some(n), |d| d.bg(c("raise")))
                    .hover(|s| s.bg(c("raise")))
                    .child(label_col)
                    .when(!opt.offset.is_empty(), |d| {
                        d.child(
                            div()
                                .flex_none()
                                .text_size(crate::scale::tpx(11.))
                                .text_color(c("dim"))
                                .child(opt.offset.clone()),
                        )
                    })
                    .on_click(cx.listener(move |this, _, _, cx| pick(this, &action, &value, cx))),
            );
        }
        if rows.is_empty() {
            list = list.child(div().px_2().py_2().text_color(c("dim")).child(trs("Nothing matches")));
        }
        let (view_h, max, y) = (f32::from(ui.scroll.bounds().size.height), f32::from(ui.scroll.max_offset().height), -f32::from(ui.scroll.offset().y));
        let bar = super::picker::thumb(view_h, view_h, max, y).map(|(top, h)| div().absolute().top(px(top)).right(px(2.)).w(px(6.)).h(px(h)).bg(c("faint")).opacity(0.7));
        let list_wrap = div().relative().flex().flex_col().flex_1().min_h_0().child(list).children(bar);
        let clear = (!q.is_empty()).then(|| {
            div()
                .id(SharedString::from(format!("set-select-{}-clear", sel.id)))
                .px_1()
                .cursor_pointer()
                .text_color(c("dim"))
                .hover(|s| s.text_color(c("text")))
                .child(crate::art::icon("x", 12., c("dim")))
                .on_click(cx.listener(|this, _, window, cx| {
                    if let Some(f) = this.screens.settings_ui.select.find.clone() {
                        f.update(cx, |i, cx| i.set(String::new(), cx));
                        window.focus(&f.read(cx).focus_handle(cx));
                    }
                    cx.notify();
                }))
        });
        let search_box = ui.find.clone().map(|f| {
            div()
                .id(SharedString::from(format!("set-select-{}-find", sel.id)))
                .m_1()
                .px_2()
                .py_1()
                .flex()
                .items_center()
                .gap_2()
                .bg(c("bg"))
                .border_1()
                .border_color(c("line"))
                .child(crate::art::icon("search", 13., c("dim")))
                .child(div().flex_1().min_w_0().child(f))
                .children(clear)
        });
        let menu_w = w.max(380.);
        let menu = div()
            .id(SharedString::from(format!("set-select-{}-menu", sel.id)))
            .mt(px(2.))
            .w(px(menu_w))
            .max_h(crate::scale::tpx(320.))
            .flex()
            .flex_col()
            .text_size(crate::scale::tpx(12.))
            .bg(c("panel"))
            .border_1()
            .border_color(c("line"))
            .shadow_lg()
            .occlude()
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                close(&mut this.screens.settings_ui.select);
                super::popover::shut(POPOVER_ID);
                cx.notify();
            }))
            .children(search_box)
            .child(list_wrap);
        wrap = wrap.child(
            div()
                .absolute()
                .left_0()
                .top(crate::scale::tpx(30.))
                .child(deferred(anchored().snap_to_window_with_margin(px(8.)).child(menu)).with_priority(3)),
        );
    }
    wrap.into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    fn sample_options() -> Vec<SelectOption> {
        vec![
            SelectOption { value: "America/Los_Angeles".into(), label: "America/Los_Angeles (UTC-08:00)".into(), note: String::new(), offset: "UTC-08:00".into(), abbr: "PST PDT".into() },
            SelectOption { value: "America/New_York".into(), label: "America/New_York (UTC-05:00)".into(), note: String::new(), offset: "UTC-05:00".into(), abbr: "EST EDT".into() },
            SelectOption { value: "UTC".into(), label: "UTC (UTC+00:00)".into(), note: String::new(), offset: "UTC+00:00".into(), abbr: "UTC".into() },
            SelectOption { value: "Europe/London".into(), label: "Europe/London (UTC+00:00)".into(), note: String::new(), offset: "UTC+00:00".into(), abbr: "GMT BST".into() },
            SelectOption { value: "Europe/Helsinki".into(), label: "Europe/Helsinki (UTC+02:00)".into(), note: String::new(), offset: "UTC+02:00".into(), abbr: "EET EEST".into() },
            SelectOption { value: "Asia/Kolkata".into(), label: "Asia/Kolkata (UTC+05:30)".into(), note: String::new(), offset: "UTC+05:30".into(), abbr: "IST".into() },
            SelectOption { value: "Asia/Tokyo".into(), label: "Asia/Tokyo (UTC+09:00)".into(), note: String::new(), offset: "UTC+09:00".into(), abbr: "JST".into() },
        ]
    }

    #[test]
    fn filters_by_city_region_iana_abbreviation_and_offset() {
        let opts = sample_options();
        let names = |q: &str| -> Vec<String> { filter(&opts, q).into_iter().map(|i| opts[i].value.clone()).collect() };

        assert_eq!(names("").len(), opts.len(), "empty query returns every option in order");
        assert_eq!(names("New York"), vec!["America/New_York"]);
        assert_eq!(names("Helsinki"), vec!["Europe/Helsinki"]);
        assert_eq!(names("Tokyo"), vec!["Asia/Tokyo"]);
        assert_eq!(names("UTC-5"), vec!["America/New_York"]);
        assert_eq!(names("utc-05:00"), vec!["America/New_York"]);
        assert_eq!(names("+5:30"), vec!["Asia/Kolkata"]);
        assert_eq!(names("JST"), vec!["Asia/Tokyo"]);
        assert_eq!(names("EST"), vec!["America/New_York"]);
        assert_eq!(names("europe"), vec!["Europe/London", "Europe/Helsinki"]);
        assert!(names("Nowhere/Atlantis").is_empty());
    }

    #[test]
    fn parses_select_payload_and_tracks_highlight() {
        let raw = serde_json::json!({
            "label": "Time zone",
            "select": {
                "id": "tzname",
                "action": "tz-set",
                "current": "Europe/Helsinki",
                "currentLabel": "Europe/Helsinki (UTC+02:00)",
                "placeholder": "Search time zones…",
                "options": [
                    {"value": "America/New_York", "label": "America/New_York (UTC-05:00)", "offset": "UTC-05:00", "abbr": "EST EDT"},
                    {"value": "Europe/Helsinki", "label": "Europe/Helsinki (UTC+02:00)", "offset": "UTC+02:00", "abbr": "EET EEST"}
                ]
            }
        });
        let sel = parse(&raw).unwrap();
        assert_eq!(sel.id, "tzname");
        assert_eq!(sel.action, "tz-set");
        assert_eq!(sel.current_label, "Europe/Helsinki (UTC+02:00)");
        let rows = filter(&sel.options, "");
        assert_eq!(shown_ix(None, &rows, &sel.options, &sel.current), Some(1), "defaults to current selection");
        assert_eq!(step(Some(1), 1, rows.len()), 0, "wraps down");
        assert_eq!(step(Some(0), -1, rows.len()), 1, "wraps up");
    }

    #[test]
    fn model_select_displays_labels_filters_large_catalogs_and_ignores_setting_key_prefix() {
        let mut opts = vec![serde_json::json!({"value": "agent.model=", "label": "default", "note": "Pi's configured default"})];
        for i in 0..100 {
            opts.push(serde_json::json!({
                "value": format!("agent.model=openrouter/model-{i:02}"),
                "label": format!("openrouter/model-{i:02}"),
                "note": if i == 77 { "Special Reasoning Model" } else { "" }
            }));
        }
        let raw = serde_json::json!({
            "label": "Model",
            "select": {
                "id": "agent-model",
                "action": "setting",
                "current": "agent.model=openrouter/model-77",
                "currentLabel": "openrouter/model-77",
                "placeholder": "Search models",
                "options": opts
            }
        });
        let sel = parse(&raw).unwrap();
        assert_eq!(sel.options.len(), 101);
        assert_eq!(option_primary(&sel.options[0]), "default");
        assert_eq!(option_primary(&sel.options[78]), "openrouter/model-77");
        assert_eq!(filter(&sel.options, "").len(), 101, "no artificial truncation");
        let by_leaf: Vec<&str> = filter(&sel.options, "model-77").into_iter().map(|i| sel.options[i].label.as_str()).collect();
        assert_eq!(by_leaf, vec!["openrouter/model-77"]);
        let by_note: Vec<&str> = filter(&sel.options, "special reasoning").into_iter().map(|i| sel.options[i].label.as_str()).collect();
        assert_eq!(by_note, vec!["openrouter/model-77"]);
        let by_def: Vec<&str> = filter(&sel.options, "default").into_iter().map(|i| sel.options[i].label.as_str()).collect();
        assert_eq!(by_def, vec!["default"]);
        assert!(filter(&sel.options, "agent.model").is_empty(), "setting key prefix in value must not falsely match every model");
    }
}
