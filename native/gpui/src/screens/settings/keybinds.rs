//! Shared registry, rendered with the same keycaps and parser as the command sheet.
use super::*;
use crate::keys;
use serde_json::json;

#[derive(Default)]
pub struct Panel {
    data: Value,
    scope: String,
    query: String,
    search: Option<Entity<Composer>>,
    note: String,
    owner: String,
    taken: String,
    can_replace: bool,
    selected: Option<usize>,
    confirm: bool,
    modified: bool,
    conflicts: bool,
    pub(crate) held: String,
}
pub fn fetch(this: &Backplane) {
    load(this, "keybinds.list")
}
fn load(this: &Backplane, method: &'static str) {
    let _ = this.tx.try_send(Command::Rpc(
        method.into(),
        Secret(json!({"mac":keys::mac(),"compact":!this.screens.settings_ui.keys})),
        "keybinds",
    ));
}
pub(crate) fn save(this: &mut Backplane, mut p: Value) {
    p["mac"] = json!(keys::mac());
    this.screens.settings_ui.binds.note.clear();
    this.screens.settings_ui.binds.owner.clear();
    let queued = this
        .tx
        .try_send(Command::Rpc(
            "keybinds.set".into(),
            Secret(p),
            "keybinds-save",
        ))
        .is_ok();
    finish_recording(&mut this.screens.settings_ui, queued);
}

// The next key belongs to the next recording even if this save is still in flight.
fn finish_recording(ui: &mut SettingsUi, queued: bool) {
    if queued {
        ui.rec = None;
    } else {
        ui.binds.note = trs("Connection busy. Try again.");
    }
}

pub fn receive(this: &mut Backplane, v: Value, cx: &mut Context<Backplane>) {
    let ui = &mut this.screens.settings_ui;
    if v["ok"] != true {
        ui.binds.note = reply_error(&v);
        cx.notify();
        return;
    }
    if v["result"]["saved"] == true {
        fetch(this);
        cx.notify();
        return;
    }
    let data = &v["result"];
    if data["initial"] == true && !this.local.shortcuts.is_empty() {
        let edits = json!({"import":this.local.shortcuts});
        save(this, edits);
        return;
    }

    if let Ok(map) = serde_json::from_value::<std::collections::BTreeMap<String, String>>(
        data["overrides"].clone(),
    ) {
        if map != this.local.shortcuts {
            this.local.shortcuts = map;
            let local = this.local.clone();
            cx.defer(move |cx| keys::bind_all(cx, &local));
            cx.notify();
        }
    }
    if data["rows"].is_null()
        || ui.binds.data["rows"] == data["rows"] && ui.binds.data["status"] == data["status"]
    {
        return;
    }
    ui.binds.data = data.clone();
    cx.notify()
}
fn matches_row(row: &Value, scope: &str, modified: bool, q: &str) -> bool {
    if modified && row["modified"] != true || !scope.is_empty() && row["scope"] != scope {
        return false;
    }
    let key = string(row, "key");
    let words = format!(
        "{} {} {} {} {} {} {} {}",
        string(row, "title"),
        string(row, "detail"),
        string(row, "keywords"),
        string(row, "id"),
        string(row, "category"),
        string(row, "scope"),
        keys::show(&key, false),
        keys::show(&key.replace("secondary", "super"), false).replace("Super", "Cmd") // i18n-ok: modifier search aliases
    )
    .to_lowercase();
    q.split_whitespace()
        .all(|w| words.contains(&w.to_lowercase()))
}
fn shown(p: &Panel) -> impl Iterator<Item = &Value> {
    p.data["rows"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|r| !p.conflicts || r["conflict"].is_string())
        .filter(|r| matches_row(r, &p.scope, p.modified, &p.query))
}
pub(super) fn setup(this: &mut Backplane, cx: &mut Context<Backplane>) {
    let input = cx.new(|cx| Composer::one_row(cx, "AskInput"));
    input.update(cx, |i, _| {
        i.popup_open = true;
        i.set_placeholder(&trs(
            "Search actions or keys", // i18n-ok: registry scope or label drawn through trs
        ))
    });
    cx.observe(&input, |this, input, cx| {
        let ui = &mut this.screens.settings_ui;
        let q = input.read(cx).content.to_string();
        if ui.binds.query != q {
            ui.binds.query = q;
            reset_view(ui);
            cx.notify();
        }
    })
    .detach();
    cx.subscribe(&input, |this, _, e: &ComposerEvent, cx| {
        let ui = &mut this.screens.settings_ui;
        let rows = ordered(&ui.binds);
        if rows.is_empty() {
            return;
        }
        let n = rows.len();
        if let ComposerEvent::PopupMove(d) = e {
            let ix = ui
                .binds
                .selected
                .map_or(0, |i| (i as i32 + d).clamp(0, n as i32 - 1) as usize);
            ui.scroll.scroll_to_item(row_index(&rows, ix));
            ui.binds.selected = Some(ix);
            cx.notify();
        } else if matches!(e, ComposerEvent::Submit) {
            if let Some(row) = ui.binds.selected.and_then(|i| rows.get(i)) {
                if row["fixed"] != true {
                    let id = string(row, "id");
                    start(ui, id)
                }
            } else {
                ui.binds.selected = Some(0)
            }
            cx.notify()
        }
    })
    .detach();
    this.screens.settings_ui.binds.search = Some(input);
}
pub(super) fn record(this: &mut Backplane, id: String, k: &Keystroke, cx: &mut Context<Backplane>) {
    let ui = &mut this.screens.settings_ui;
    if k.key == "escape" {
        ui.rec = None;
        ui.binds.note.clear();
        cx.notify();
        return;
    }
    if matches!(
        k.key.as_str(),
        "shift" | "control" | "alt" | "platform" | "function" | "capslock"
    ) {
        return;
    }
    let chord = if k.key == "backspace" && !k.modifiers.modified() {
        String::new()
    } else {
        k.unparse()
    };
    let rows = ui.binds.data["rows"].as_array().into_iter().flatten();
    let Some(row) = rows.clone().find(|r| r["id"] == id) else {
        return;
    };
    let conflict = rows.clone().find(|r| {
        r["id"] != id
            && !chord.is_empty()
            && keys::norm(&string(r, "key")).as_deref() == Some(&chord)
            && (row["editor"] != true && r["editor"] != true
                || row["scope"] == r["scope"]
                    && (row["category"] == r["category"]
                        || row["category"] == "KiCad"
                        || r["category"] == "KiCad"))
    });
    if let Some(r) = conflict {
        ui.binds.note = format!(
            "{} · {} {}",
            keys::show(&chord, keys::mac()),
            trs("Already used by"),
            string(r, "title")
        );
        ui.binds.owner = string(r, "id");
        ui.binds.taken = chord;
        ui.binds.can_replace = r["fixed"] != true;
    } else {
        ui.binds.owner.clear();
        save(this, json!({"id":id,"key":chord}));
    }
    cx.notify();
}
const SCOPES: &[&str] = &[
    "Global",           // i18n-ok: scope or label rendered through trs
    "Chat",             // i18n-ok: scope or label rendered through trs
    "Viewer",           // i18n-ok: scope or label rendered through trs
    "Files & Terminal", // i18n-ok: scope or label rendered through trs
    "KiCad",            // i18n-ok: scope or label rendered through trs
    "SolidCraft",       // i18n-ok: scope or label rendered through trs
]; // i18n-ok: registry scope ids
fn scope_name(s: &str) -> &str {
    match s {
        "Chat" => "Chat & Composer",   // i18n-ok: drawn through trs
        "Viewer" => "Viewer & Review", // i18n-ok: drawn through trs
        s => s,
    }
}
fn heading(r: &Value) -> String {
    let scope = trs(scope_name(&string(r, "scope")));
    if let Some(section) = r["section"].as_str() {
        format!("{}  /  {}", scope, trs(section))
    } else {
        scope
    }
}
fn row_index(rows: &[&Value], ix: usize) -> usize {
    ix + 2
        + rows
            .iter()
            .take(ix + 1)
            .map(|r| heading(r))
            .collect::<HashSet<_>>()
            .len()
}
fn ordered(p: &Panel) -> Vec<&Value> {
    let mut rows = shown(p).collect::<Vec<_>>();
    rows.sort_by_key(|r| {
        (
            SCOPES.iter().position(|s| r["scope"] == *s),
            match r["id"].as_str() {
                Some("new") => 0,
                Some("palette") => 1,
                _ => 2,
            },
        )
    });
    rows
}
/// Show the shortcut a Settings search result names (`<action> · <where>`, as `device_rows` labels it): its action typed into this page's own search.
pub(super) fn find(this: &mut Backplane, label: &str, cx: &mut Context<Backplane>) {
    let words = keys::TABLE
        .iter()
        .find(|x| format!("{} · {}", trs(x.label), trs(x.scope)) == label)
        .map_or("", |x| x.label);
    let p = &mut this.screens.settings_ui.binds;
    p.scope.clear();
    p.modified = false;
    p.conflicts = false;
    if let Some(i) = p.search.clone() {
        i.update(cx, |i, cx| i.set(words.to_string(), cx));
    }
    cx.notify();
}
fn start(ui: &mut SettingsUi, id: String) {
    ui.rec = Some(id);
    ui.binds.held.clear();
    ui.binds.note.clear();
    ui.binds.owner.clear();
    ui.binds.confirm = false;
}
fn jump(this: &mut Backplane, id: &str, cx: &mut Context<Backplane>) {
    let ui = &mut this.screens.settings_ui;
    let p = &mut ui.binds;
    p.modified = false;
    p.conflicts = false;
    p.note.clear();
    p.owner.clear();
    p.confirm = false;
    if let Some(r) = p.data["rows"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|r| r["id"] == id)
    {
        p.scope = string(r, "scope");
        p.query.clear();
        if let Some(i) = p.search.clone() {
            i.update(cx, |i, cx| i.set(String::new(), cx));
        }
        p.selected = ordered(p).iter().position(|r| r["id"] == id);
        ui.scroll
            .scroll_to_item(row_index(&ordered(p), p.selected.unwrap_or(0)));
    }
    cx.notify();
}
/// `avail`: the width the rows are laid out in.
pub(super) fn view(cx: &mut Context<Backplane>, light: bool, ui: &SettingsUi, avail: f32) -> Vec<AnyElement> {
    let p = &ui.binds;
    let c = |name: &str| theme::color(light, name);
    let rows = ordered(p);
    let chip = |id: &str, title: &str, on: bool| {
        div()
            .id(SharedString::from(format!("kb-{id}")))
            .px(px(6.))
            .py_1()
            .flex()
            .items_center()
            .gap_1()
            .cursor_pointer()
            .text_size(crate::scale::tpx(12.))
            .bg(c(if on { "raise" } else { "panel" }))
            .border_1()
            .border_color(c(if on { "accent" } else { "line" }))
            .text_color(c(if on { "accent" } else { "dim" }))
            .hover(|s| s.text_color(c("text")).border_color(c("accent")))
            .child(trs(title))
    };
    let mut tabs = div().flex().flex_wrap().items_center().gap_1();
    let all = p.data["rows"].as_array().into_iter().flatten();
    for scope in std::iter::once("").chain(SCOPES.iter().copied()) {
        let count = all
            .clone()
            .filter(|r| {
                (!p.conflicts || r["conflict"].is_string())
                    && matches_row(r, scope, p.modified, &p.query)
            })
            .count();
        if count == 0 && !scope.is_empty() && scope != p.scope {
            continue; // a scope with nothing in it is not offered
        }
        tabs = tabs.child(
            chip(
                scope,
                if scope.is_empty() {
                    "All" // i18n-ok: drawn via chip
                } else {
                    scope_name(scope)
                }, // i18n-ok: scope or label rendered through trs
                scope == p.scope,
            )
            .child(
                div()
                    .text_size(crate::scale::tpx(10.))
                    .text_color(c("dim"))
                    .child(count.to_string()),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                let ui = &mut this.screens.settings_ui;
                ui.binds.scope = scope.into();
                reset_view(ui);
                cx.notify();
            })),
        );
    }
    let count = |modified: bool| {
        all.clone()
            .filter(|r| {
                matches_row(r, &p.scope, false, &p.query)
                    && if modified {
                        r["modified"] == true
                    } else {
                        r["conflict"].is_string()
                    }
            })
            .count()
    };
    // the search gives up its line to the filters, and a row's title to its keys, where they do not fit side by side
    let mut tools = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_2()
        .child(
            div()
                .flex_grow()
                .flex_shrink()
                .flex_basis(crate::scale::tpx(200.))
                .min_w_0()
                .h(crate::scale::tpx(34.))
                .flex()
                .items_center()
                .px_2()
                .gap_2()
                .bg(c("panel"))
                .border_1()
                .border_color(c("line"))
                .child(crate::art::icon("search", 14., c("dim")))
                .children(p.search.clone()),
        )
        .child(
            chip("mod", "Modified", p.modified) // i18n-ok: drawn via chip
                .child(count(true).to_string())
                .on_click(cx.listener(|this, _, _, cx| { // i18n-ok: scope or label rendered through trs
                    let ui = &mut this.screens.settings_ui;
                    ui.binds.modified = !ui.binds.modified;
                    reset_view(ui);
                    cx.notify()
                })),
        );
    if p.conflicts || count(false) > 0 {
        tools = tools.child(
            chip("conflicts", "Conflicts", p.conflicts) // i18n-ok: drawn via chip
                .child(count(false).to_string())
                .on_click(cx.listener(|this, _, _, cx| { // i18n-ok: scope or label rendered through trs
                    let ui = &mut this.screens.settings_ui;
                    ui.binds.conflicts = !ui.binds.conflicts;
                    reset_view(ui);
                    cx.notify();
                })),
        );
    }
    tools = tools.child(
        chip(
            "reset",
            if p.scope.is_empty() {
                "Reset all" // i18n-ok: scope or label rendered through trs
            } else {
                "Reset scope" // i18n-ok: scope or label rendered through trs
            },
            false,
        )
        .on_click(cx.listener(|this, _, _, cx| {
            let panel = &mut this.screens.settings_ui.binds;
            this.screens.settings_ui.rec = None;
            panel.confirm = true;
            panel.note.clear();
            cx.notify()
        })),
    );
    let mut quiet = false; // nothing to say over the list
    let mut info = div()
        .flex()
        .items_center()
        .flex_wrap()
        .gap_2()
        .text_size(crate::scale::tpx(12.))
        .text_color(c("dim"));
    if p.confirm {
        let scope = if p.scope.is_empty() {
            "All".to_owned() // i18n-ok: scope or label rendered through trs
        } else {
            p.scope.clone()
        };
        info = info
            .child(
                div()
                    .text_color(c("warn"))
                    .child(trs("Restore default shortcuts?")),
            )
            .child(
                chip("restore", "Restore defaults", true).on_click(cx.listener( // i18n-ok: scope or label rendered through trs
                    move |this, _, _, cx| {
                        this.screens.settings_ui.binds.confirm = false;
                        save(this, json!({"reset":scope}));
                        cx.notify();
                    },
                )),
            )
            .child(
                chip("cancel", "Cancel", false).on_click(cx.listener(|this, _, _, cx| { // i18n-ok: scope or label rendered through trs
                    this.screens.settings_ui.binds.confirm = false;
                    cx.notify()
                })),
            );
    } else if !p.note.is_empty() && ui.rec.is_none() && p.owner.is_empty() {
        info = info.text_color(c("warn")).child(p.note.clone());
    } else if let Some(status) = p.data["status"][&p.scope].as_str() {
        let receipt = &p.data["sync"][&p.scope];
        let local = |ms: i64| {
            let (h, m) = crate::plat::local_hm(ms);
            format!("{h:02}:{m:02}")
        };
        let at = receipt["last_synced_ms"]
            .as_i64()
            .or_else(|| p.data["at"].as_i64())
            .unwrap_or(0);
        let mut times = format!("{} {}", trs("Checked"), local(at));
        if let Some(t) = receipt["file_modified_ms"]
            .as_i64()
            .filter(|t| t / 60000 != at / 60000)
        {
            times.push_str(&format!("   {} {}", trs("File changed"), local(t)));
        }
        let ok = receipt["state"] != "error" && receipt["live_blocked"] != true;
        info = info
            .child(
                div()
                    .px_2()
                    .py_1()
                    .bg(c("raise"))
                    .text_color(c(if ok { "ok" } else { "warn" }))
                    .child(format!("●  {}", trs(status))),
            )
            .child(string(&p.data["paths"], &p.scope))
            .child(times)
            .child(
                chip("refresh", "Refresh", false).on_click(cx.listener(|this, _, _, cx| { // i18n-ok: scope or label rendered through trs
                    this.screens.settings_ui.binds.data["status"] = Value::Null;
                    load(this, "keybinds.sync");
                    cx.notify()
                })),
            )
            .child(if ok {
                trs("Reopen to apply")
            } else {
                String::new()
            });
    } else if let Some(id) = &ui.rec {
        if let Some(r) = rows.iter().find(|r| r["id"] == id.as_str()) {
            info = info.text_color(c("accent")).child(format!(
                "{}   /   {}", heading(r), trs(&string(r, "title"))
            ));
        }
    } else {
        quiet = true;
    }
    let head = div()
        .flex()
        .flex_col()
        .gap_2()
        .child(tools)
        .child(tabs)
        .children((!quiet).then_some(info));
    let mut out = vec![head.into_any_element()];
    let mut last = String::new();
    for (index, r) in rows.iter().enumerate() {
        let group = heading(r);
        if last != group {
            last = group.clone();
            out.push(
                div()
                    .pt_3()
                    .pb_2()
                    .text_size(crate::scale::tpx(11.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(c("dim"))
                    .child(group.to_uppercase())
                    .into_any_element(),
            );
        }
        let id = string(r, "id");
        let active = ui.rec.as_ref() == Some(&id);
        let fixed = r["fixed"] == true;
        let selected = p.selected == Some(index);
        let key = string(r, "key");
        // a narrow window: the keys take their own width, and an empty Reset none, so the words get the rest
        let narrow = avail < 460. * crate::scale::s();
        let mut caps = div()
            .id(SharedString::from(format!("bind-{id}")))
            .map(|d| if narrow { d.flex_none().max_w(crate::scale::tpx(168.)) } else { d.w(crate::scale::tpx(168.)) })
            .flex()
            .justify_end()
            .flex_wrap()
            .gap_1()
            .py_1()
            .text_size(crate::scale::tpx(12.));
        if !fixed {
            let id = id.clone();
            caps = caps
                .cursor_pointer()
                .hover(|s| s.text_color(c("accent")))
                .on_click(cx.listener(move |this, _, _, cx| {
                    start(&mut this.screens.settings_ui, id.clone());
                    cx.notify()
                }))
        }
        let shown_key = if active {
            if !p.owner.is_empty() {
                keys::show(&p.taken, keys::mac())
            } else if p.held.is_empty() {
                trs("Press keys…")
            } else {
                p.held.clone()
            }
        } else if key.is_empty() {
            trs("Add key")
        } else {
            keys::show(&key, keys::mac())
        };
        if active {
            caps = caps
                .bg(gpui::Hsla::from(c("accent")).opacity(0.14))
                .px_2()
                .justify_center();
        }
        if !active && key.is_empty() {
            caps = caps.text_color(c("dim")).child(format!("—  {}", shown_key));
        } else {
            for cap in keys::caps(&shown_key) {
                let changed = r["modified"] == true;
                caps = caps.child(
                    div()
                        .min_w(crate::scale::tpx(25.))
                        .text_center()
                        .px_1()
                        .py(px(2.))
                        .bg(c(if key.is_empty() && !active {
                            "panel"
                        } else {
                            "raise"
                        }))
                        .border_1()
                        .border_b_2()
                        .border_color(c(if active { "accent" } else { "rule" }))
                        .text_color(c(if active || changed {
                            "accent"
                        } else if key.is_empty() {
                            "dim"
                        } else {
                            "text"
                        }))
                        .child(cap),
                )
            }
        }
        let mut reset = div()
            .id(SharedString::from(format!("reset-{id}")))
            .when(!narrow || fixed || r["modified"] == true, |d| d.flex_none().w(crate::scale::tpx(45.)))
            .text_size(crate::scale::tpx(11.))
            .text_color(c("accent"));
        if fixed {
            reset = reset.text_color(c("dim")).child(trs("Fixed"))
        } else if r["modified"] == true {
            let id = id.clone();
            reset = reset
                .text_center()
                .border_1()
                .border_color(c("line"))
                .py_1()
                .hover(|s| s.border_color(c("accent")))
                .cursor_pointer()
                .child(trs("Reset"))
                .on_click(cx.listener(move |this, _, _, cx| {
                    save(this, json!({"id":id}));
                    cx.notify()
                }))
        }
        let query = p.query.trim().to_ascii_lowercase();
        let highlight = |text: String| {
            let hit = (!query.is_empty())
                .then(|| text.to_ascii_lowercase().find(&query))
                .flatten();
            let mut styled = StyledText::new(text);
            if let Some(pos) = hit {
                styled = styled.with_highlights([(
                    pos..pos + query.len(),
                    HighlightStyle {
                        color: Some(c("accent").into()),
                        ..Default::default()
                    },
                )]);
            }
            styled
        };
        let title = trs(&string(r, "title"));
        let detail = trs(&string(r, "detail"));
        let indirect = !query.is_empty()
            && !title.to_ascii_lowercase().contains(&query)
            && !detail.to_ascii_lowercase().contains(&query)
            && string(r, "keywords").to_ascii_lowercase().contains(&query);
        // the detail is said only where it is asked for: on the row the arrows or a press picked, while its key is set, and when it is what the search found; else on hover
        let told = selected || active || !query.is_empty() && !title.to_ascii_lowercase().contains(&query) && detail.to_ascii_lowercase().contains(&query);
        // beside its action while both have the room, else under it
        let beside = title.chars().chain(detail.chars()).map(|c| if (c as u32) < 0x1100 { 7.4 } else { 13. }).sum::<f32>() * crate::scale::s() + 8. < avail - 270. * crate::scale::s();
        let label = div()
            .id(SharedString::from(format!("bind-words-{id}")))
            .when(!told && !detail.is_empty(), |d| d.tooltip(crate::keys::tip_raw(&detail, "", light)))
            .on_click(cx.listener(move |this, _, _, cx| {
                let at = &mut this.screens.settings_ui.binds.selected;
                *at = if *at == Some(index) { None } else { Some(index) };
                cx.notify()
            }))
            .flex_grow()
            .flex_shrink()
            .flex_basis(crate::scale::tpx(170.))
            .min_w_0()
            .flex()
            .map(|d| if beside { d.items_baseline().gap_2() } else { d.flex_col() })
            .child(
                div()
                    .text_size(crate::scale::tpx(13.))
                    .font_weight(FontWeight::MEDIUM)
                    .child(highlight(title)),
            )
            .when(told, |d| {
                d.child(
                    div()
                        .text_size(crate::scale::tpx(12.))
                        .text_color(c("dim"))
                        .child(highlight(detail)),
                )
            });
        let dot = div()
            .w(crate::scale::tpx(9.))
            .text_color(c("accent"))
            .child(if r["modified"] == true { "●" } else { "" });
        let badge = indirect.then(|| {
            div()
                .text_size(crate::scale::tpx(11.))
                .text_color(c("accent"))
                .child(format!(
                    "{} “{}”",
                    trs("Matches"),
                    query.chars().take(18).collect::<String>()
                ))
        });
        let mut item = div()
            .flex()
            .flex_col()
            .px_3()
            .py(px(2.))
            .bg(c(if selected || active { "raise" } else { "panel" }))
            .border_l_2()
            .border_color(c(if selected || active {
                "accent"
            } else {
                "panel"
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(dot)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_x_2()
                            .child(label)
                            .children(badge)
                            .child(div().ml_auto().max_w_full().flex().flex_wrap().justify_end().items_center().gap_2().child(caps).child(reset)),
                    ),
            );
        let mut note = div()
            .mt_1()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .px_2()
            .py_1()
            .bg(gpui::Hsla::from(c("warn")).opacity(0.09))
            .text_size(crate::scale::tpx(12.))
            .text_color(c("warn"));
        if active {
            if p.note.is_empty() {
                note = note
                    .bg(gpui::Hsla::from(c("accent")).opacity(0.09))
                    .text_color(c("accent"))
                    .child(trs(
                        "Press keys…   ·   Esc to cancel   ·   Backspace to clear", // i18n-ok: scope or label rendered through trs
                    ))
            } else {
                note = note.child(p.note.clone())
            }
            if !p.owner.is_empty() {
                if p.can_replace {
                    for swap in [false, true] {
                        if swap && key.is_empty() {
                            continue;
                        }
                        let params = json!({"id":id,"replace":p.owner,"key":p.taken,"swap":swap});
                        note = note.child(
                            chip(
                                if swap { "swap" } else { "replace" },
                                if swap { "Swap" } else { "Replace" }, // i18n-ok: scope or label rendered through trs
                                !swap,
                            )
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    save(this, params.clone());
                                    cx.notify()
                                },
                            )),
                        );
                    }
                }
                let other = p.owner.clone();
                note = note.child(
                    chip("go", "Show action", false) // i18n-ok: scope or label rendered through trs
                        .on_click(cx.listener(move |this, _, _, cx| jump(this, &other, cx))),
                );
            }
            item = item.child(note);
            if !p.note.is_empty() {
                item = item.child(
                    div()
                        .mt_1()
                        .text_size(crate::scale::tpx(12.))
                        .text_color(c("dim"))
                        .child(trs("Esc to cancel   ·   Backspace to clear")),
                )
            }
        } else if let Some(other) = r["conflict"].as_str() {
            let target = string(r, "other");
            note = note
                .child(format!("⚠  {} {}", trs("Also used in"), other))
                .child(
                    chip(&format!("go-{id}"), "Show action", false) // i18n-ok: scope or label rendered through trs
                        .on_click(cx.listener(move |this, _, _, cx| jump(this, &target, cx))),
                );
            if !fixed {
                note = note.child(chip(&format!("change-{id}"), "Change", false).on_click( // i18n-ok: scope or label rendered through trs
                    cx.listener(move |this, _, _, cx| {
                        start(&mut this.screens.settings_ui, id.clone());
                        cx.notify()
                    }),
                ))
            }
            item = item.child(note)
        }
        out.push(
            div()
                .border_b_1()
                .border_color(c("line"))
                .child(item)
                .into_any_element(),
        );
    }
    if out.len() == 1 && p.data["sync"][&p.scope]["state"] != "error" {
        out.push(
            div()
                .p_4()
                .child(trs("No matching shortcuts"))
                .into_any_element(),
        )
    }
    out
}
fn reset_view(ui: &mut SettingsUi) {
    ui.rec = None;
    ui.binds.held.clear();
    ui.binds.confirm = false;
    ui.binds.note.clear();
    ui.binds.owner.clear();
    ui.binds.selected = None;
    to_top(ui);
}

#[cfg(test)]
mod owner_tests {
    use super::*;
    use core::prelude::v1::test;

    #[cfg(target_os = "linux")]
    #[test]
    fn shortcut_ack_keeps_next_recording() {
        let home = crate::tmp::dir("shortcut_ack_keeps_next_recording");
        let out = crate::screens::size_matrix::child("screens::settings::keybinds::owner_tests::shortcut_ack_keeps_next_recording_window", &home).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        assert!(String::from_utf8_lossy(&out.stdout).contains("1 passed"));
    }

    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "launched in an isolated home"]
    fn shortcut_ack_keeps_next_recording_window() {
        gpui::enable_headless_windows();
        gpui::Application::headless().with_assets(crate::art::Assets).run(|cx| {
            let home = std::path::PathBuf::from(std::env::var_os("HOME").unwrap());
            let window = cx.open_window(Default::default(), |w, cx| cx.new(|cx| {
                crate::screens::text_bounds::test_app(w, cx, home.join("token"))
            })).unwrap();
            window.update(cx, |a, _, cx| {
                let (tx, mut rx) = tokio::sync::mpsc::channel(32);
                a.tx = tx;
                start(&mut a.screens.settings_ui, "first".into());
                save(a, json!({"id":"first","key":"ctrl-k"}));
                assert!(rx.try_recv().is_ok());
                start(&mut a.screens.settings_ui, "second".into());
                receive(a, json!({"ok":true,"result":{"saved":true}}), cx);
                assert_eq!(a.screens.settings_ui.rec.as_deref(), Some("second"));
                drop(rx);
                save(a, json!({"id":"second","key":"ctrl-l"}));
                assert_eq!(a.screens.settings_ui.rec.as_deref(), Some("second"));
            }).unwrap();
            cx.spawn(async move |cx| cx.update(|cx| cx.quit())).detach();
        });
    }
}
