//! GPUI delivery ladder renderer for outgoing-message queue rows (`present/delivery.rs` + `net/farsend.rs`).
//!
//! Pure keyed-catalog decoder (`keyed_line`, `format_money_cents`, `format_clock_time`) +
//! GPUI square-corner row view (`row_el`). Never draws raw catalog keys, unfilled `{braces}`,
//! or internal message IDs.
use crate::{hub::Command, i18n, theme, Backplane};
use gpui::{prelude::*, *};
use serde_json::Value;

/// Format a unix timestamp (seconds or milliseconds) as local `HH:MM`.
pub fn format_clock_time(raw: u64) -> String {
    let ms = if raw < 100_000_000_000 { raw.saturating_mul(1000) } else { raw };
    let secs = (ms / 1000) as i64;
    let day = secs.rem_euclid(86_400);
    let h = day / 3600;
    let m = (day % 3600) / 60;
    format!("{h:02}:{m:02}")
}

/// Format a money value given in cents (possibly fractional, e.g. `1.8` -> `"$0.018"`,
/// `1314` -> `"$13.14"`). Preserves 3 decimal places for sub-cent hourly rates so `$0.018`
/// is never rounded to `$0.02`.
pub fn format_money_cents(cents: f64, currency: &str) -> String {
    let dollars = cents / 100.0;
    let is_sub_cent = (cents - cents.round()).abs() > 1e-6;
    let sym = match currency.trim().to_ascii_uppercase().as_str() {
        "USD" | "" => "$",
        "EUR" => "€",
        "GBP" => "£",
        "JPY" => "¥",
        other => return if is_sub_cent { /* i18n-ok: ISO currency code + numeric amount */ format!("{other} {dollars:.3}") } else { /* i18n-ok: ISO currency code + numeric amount */ format!("{other} {dollars:.2}") },
    };
    let num = if is_sub_cent {
        format!("{dollars:.3}")
    } else {
        format!("{dollars:.2}")
    };
    let (int_part, frac_part) = num.split_once('.').unwrap_or((&num, ""));
    let mut grouped = String::with_capacity(int_part.len() + 4);
    let chars: Vec<char> = int_part.chars().collect();
    let neg = chars.first() == Some(&'-');
    let digits = if neg { &chars[1..] } else { &chars[..] };
    if neg {
        grouped.push('-');
    }
    for (idx, ch) in digits.iter().enumerate() {
        if idx > 0 && (digits.len() - idx) % 3 == 0 {
            grouped.push(',');
        }
        grouped.push(*ch);
    }
    if frac_part.is_empty() {
        format!("{sym}{grouped}")
    } else {
        format!("{sym}{grouped}.{frac_part}")
    }
}

/// Resolve a hub-provided `{label_key, args: [{k, v, as?, currency?}]}` against the GPUI i18n
/// catalog (`en`/`ja`/`es`). Returns `None` if the key is unknown or any `{placeholder}` remains
/// unfilled (never draws raw keys or braces on screen).
pub fn keyed_line(key: &str, args: Option<&Value>) -> Option<String> {
    if key.is_empty() {
        return None;
    }
    let mut built: Vec<(String, i18n::Arg)> = Vec::new();
    if let Some(arr) = args.and_then(Value::as_array) {
        for a in arr {
            let k = a["k"].as_str().unwrap_or("");
            if k.is_empty() {
                continue;
            }
            let as_kind = a["as"].as_str().unwrap_or("");
            let arg = match as_kind {
                "time" => a["v"]
                    .as_u64()
                    .map(|ms| i18n::Arg::Str(format_clock_time(ms)))
                    .unwrap_or_else(|| i18n::Arg::Str(String::new())),
                "money" => {
                    let cents = a["v"].as_f64().unwrap_or(0.0);
                    let cur = a["currency"].as_str().unwrap_or(/* i18n-ok: ISO currency code */ "USD");
                    i18n::Arg::Str(format_money_cents(cents, cur))
                }
                _ => match &a["v"] {
                    Value::Number(n) => n
                        .as_u64()
                        .map(i18n::Arg::Num)
                        .unwrap_or_else(|| i18n::Arg::Str(n.to_string())),
                    Value::String(s) => {
                        if k == "memory" && s.trim().chars().all(|c| c.is_ascii_digit() || c == '.') && !s.trim().is_empty() {
                            i18n::Arg::Str(format!("{} GB", s.trim()))
                        } else {
                            i18n::Arg::Str(s.clone())
                        }
                    }
                    other => i18n::Arg::Str(other.to_string()),
                },
            };
            built.push((k.to_string(), arg));
        }
    }
    let refs: Vec<(&str, i18n::Arg)> = built.iter().map(|(k, v)| (k.as_str(), v.clone())).collect();
    let rendered = i18n::tf(key, &refs);
    if rendered.is_empty() || rendered == key || has_unfilled_placeholder(&rendered) {
        return None;
    }
    Some(rendered)
}

fn has_unfilled_placeholder(s: &str) -> bool {
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'{' {
            if let Some(rel) = s[i + 1..].find('}') {
                let inner = &s[i + 1..i + 1 + rel];
                if !inner.is_empty()
                    && inner
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'.' || b == b'-')
                {
                    return true;
                }
            }
        }
        i += 1;
    }
    false
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeliveryButton {
    pub id: String,
    pub label: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeliveryRowState {
    pub message_id: String,
    pub state: String,
    pub text: String,
    pub attention: bool,
    pub buttons: Vec<DeliveryButton>,
}

/// Pure decoder for a hub `DeliveryView` JSON object (`row["delivery"]`).
pub fn decode(d: &Value) -> Option<DeliveryRowState> {
    if !d.is_object() {
        return None;
    }
    let key = d["label_key"].as_str()?;
    let text = keyed_line(key, d.get("args"))?;
    let mut buttons = Vec::new();
    for act in d["allowed_actions"].as_array().into_iter().flatten() {
        let id = act["id"].as_str().unwrap_or("");
        // "wait" is not an action button (the message is already waiting).
        if id.is_empty() || id == "wait" {
            continue;
        }
        let lk = act["label_key"].as_str().unwrap_or("");
        if let Some(label) = keyed_line(lk, None) {
            buttons.push(DeliveryButton {
                id: id.to_string(),
                label,
            });
        }
    }
    Some(DeliveryRowState {
        message_id: d["message_id"].as_str().unwrap_or("").to_string(),
        state: d["state"].as_str().unwrap_or("").to_string(),
        text,
        attention: d["tone"].as_str() == Some("attention"),
        buttons,
    })
}

/// Render a delivery ladder status line + action chips inside the GPUI queue strip.
pub fn row_el(
    cx: &mut Context<Backplane>,
    light: bool,
    idx: usize,
    delivery: &Value,
    edit_value: String,
    remove_value: String,
) -> Option<AnyElement> {
    let st = decode(delivery)?;
    let c = |n: &str| theme::color(light, n);
    let mut row = div()
        .id(("delivery-ladder", idx))
        .flex()
        .flex_wrap()
        .items_center()
        .gap_2()
        .px_2()
        .pb(px(4.))
        .pt(px(0.))
        .bg(c("panel"))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(crate::scale::tpx(11.))
                .text_color(c(if st.attention { "bad" } else { "dim" }))
                .child(st.text),
        );

    // Queue rows already provide Edit and Remove; only show non-duplicate actions (e.g. "Choose another machine").
    for b in st.buttons.into_iter().filter(|b| !matches!(b.id.as_str(), "edit" | "remove" | "cancel")) {
        let bid = b.id.clone();
        let ev = edit_value.clone();
        let rv = remove_value.clone();
        row = row.child(
            div()
                .id(SharedString::from(format!("dl-{idx}-{}", b.id)))
                .flex_shrink_0()
                .px_2()
                .py(px(1.))
                .border_1()
                .border_color(c("line"))
                .bg(c("raise"))
                .text_size(crate::scale::tpx(11.))
                .text_color(c("text"))
                .cursor_pointer()
                .hover(|s| s.bg(c("line")))
                .child(b.label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    match bid.as_str() {
                        "edit" => {
                            let _ = this.tx.try_send(Command::Action("o-edit".into(), ev.clone()));
                        }
                        "remove" | "cancel" => {
                            let _ = this.tx.try_send(Command::Action("o-remove".into(), rv.clone()));
                        }
                        _ => {}
                    }
                    cx.notify();
                })),
        );
    }

    Some(row.into_any_element())
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    use serde_json::json;

    #[test]
    fn money_formatter_preserves_sub_cent_hourly_rates_and_whole_cents() {
        assert_eq!(format_money_cents(1.8, "USD"), "$0.018");
        assert_eq!(format_money_cents(1314.0, "USD"), "$13.14");
        assert_eq!(format_money_cents(123456.0, "USD"), "$1,234.56");
    }

    #[test]
    fn delivery_ladder_decodes_all_states_and_suppresses_unknown_keys() {
        let queued = json!({
            "message_id": "m1",
            "state": "queued_on_device",
            "label_key": "delivery.queued.computer",
            "args": [{"k": "bot", "v": "Bub"}],
            "tone": "neutral",
            "allowed_actions": [
                {"id": "edit", "label_key": "delivery.action.edit"},
                {"id": "remove", "label_key": "delivery.action.remove"}
            ]
        });
        let st = decode(&queued).unwrap();
        /* i18n-ok: test */
        assert_eq!(st.text, "Queued on this computer \u{b7} not sent to Bub yet");
        assert_eq!(st.buttons.len(), 2);

        let asleep = json!({
            "message_id": "m2",
            "state": "home_asleep",
            "label_key": "delivery.home.asleep",
            "args": [{"k": "bot", "v": "Bub"}, {"k": "machine", "v": "Desktop"}],
            "tone": "neutral",
            "allowed_actions": [
                {"id": "wait", "label_key": "delivery.action.wait"},
                {"id": "cancel", "label_key": "delivery.action.cancel"}
            ]
        });
        let st2 = decode(&asleep).unwrap();
        /* i18n-ok: test */
        assert_eq!(st2.text, "Waiting for Desktop \u{b7} Bub gets this when it answers");
        assert_eq!(st2.buttons.iter().map(|b| b.id.as_str()).collect::<Vec<_>>(), vec!["cancel"]);
        assert!(!st2.buttons.iter().any(|b| b.id.contains("takeover")));

        let unknown = json!({"label_key": "delivery.future.unknown", "args": []});
        assert!(decode(&unknown).is_none());
    }
}
