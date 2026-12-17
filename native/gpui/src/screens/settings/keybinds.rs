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
    target: String,
    modified: bool,
    conflicts: bool,
    pub(crate) held: String,
}
pub fn fetch(this: &Backplane) {
    let _ = this.tx.try_send(Command::Rpc(
        "keybinds.list".into(),
        Secret(json!({"mac":keys::mac(),"compact":!this.screens.settings_ui.keys})),
        "keybinds",
    ));
}
pub(crate) fn save(this: &mut Backplane, mut p: Value) {
    p["mac"] = json!(keys::mac());
    this.screens.settings_ui.binds.note.clear();
    if this
        .tx
        .try_send(Command::Rpc(
            "keybinds.set".into(),
            Secret(p),
            "keybinds-save",
        ))
        .is_err()
    {
        this.screens.settings_ui.binds.note = trs("Connection busy. Try again.");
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
        ui.rec = None;
        fetch(this);
        cx.notify();
        return;
    }
    let data = &v["result"];
    if data["initial"]==true && !this.local.shortcuts.is_empty(){
        let edits=json!({"import":this.local.shortcuts});
        save(this,edits);
        return;
    }

    if let Ok(map) = serde_json::from_value::<std::collections::BTreeMap<String, String>>(
        data["overrides"].clone(),
    ) {
        if map != this.local.shortcuts {
            this.local.shortcuts = map;
            let local = this.local.clone();
            cx.defer(move |cx| keys::bind_all(cx, &local));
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
        key.replace("secondary", "cmd").replace('-', "+")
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
    let input = cx.new(|cx| Composer::with_context(cx, "AskInput"));
    input.update(cx, |i, _| {
        i.set_placeholder(&trs(
            "Search actions or keys   ·   rotate, new thread, Ctrl+K", // i18n-ok: registry scope or label drawn through trs
        ))
    });
    cx.observe(&input, |this, input, cx| {
        let ui = &mut this.screens.settings_ui;
        let q = input.read(cx).content.to_string();
        if ui.binds.query != q {
            ui.binds.query = q;
            to_top(ui);
            cx.notify();
        }
    })
    .detach();
    cx.subscribe(&input, |this, _, e: &ComposerEvent, cx| {
        if matches!(e, ComposerEvent::Submit) {
            let ui = &mut this.screens.settings_ui;
            ui.rec = shown(&ui.binds)
                .find(|r| r["fixed"] != true)
                .map(|r| string(r, "id"));
            cx.notify();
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
        ui.binds.target = string(r, "title");
    } else {
        ui.binds.target.clear();
        save(this, json!({"id":id,"key":chord}));
    }
    cx.notify();
}
pub(super) fn view(cx: &mut Context<Backplane>, light: bool, ui: &SettingsUi) -> Vec<AnyElement> {
    let p = &ui.binds;
    let c = |name: &str| theme::color(light, name);
    let chip = |title: &str, on: bool| {
        div()
            .id(SharedString::from(format!("scope-{title}")))
            .px_2()
            .py_1()
            .cursor_pointer()
            .text_size(px(12.))
            .bg(c(if on { "raise" } else { "panel" }))
            .text_color(c(if on { "accent" } else { "dim" }))
            .hover(|s| s.text_color(c("text")))
            .child(trs(title))
    };
    let mut tabs = div().flex().flex_wrap().items_center().gap_1();
    for scope in [
        "",
        "Global",           // i18n-ok: registry scope or label drawn through trs
        "Chat",             // i18n-ok: registry scope or label drawn through trs
        "Viewer",           // i18n-ok: registry scope or label drawn through trs
        "Files & Terminal", // i18n-ok: registry scope or label drawn through trs
        "KiCad",            // i18n-ok: registry scope or label drawn through trs
        "SolidCraft",       // i18n-ok: registry scope or label drawn through trs
    ] {
        tabs = tabs.child(
            chip(
                if scope.is_empty() { "All" } else { scope }, // i18n-ok: registry scope or label drawn through trs
                scope == p.scope,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                let ui = &mut this.screens.settings_ui;
                ui.binds.scope = scope.into();
                ui.binds.note.clear();
                to_top(ui);
                cx.notify();
            })),
        );
    }
    let mut tools = div()
        .flex()
        .items_center()
        .gap_2()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .h(px(34.))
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
            chip("Modified", p.modified).on_click(cx.listener(|this, _, _, cx| { // i18n-ok: chip translates its label through trs
                // i18n-ok: registry scope or label drawn through trs
                let ui = &mut this.screens.settings_ui;
                ui.binds.modified = !ui.binds.modified;
                to_top(ui);
                cx.notify()
            })),
        );
    let scope = if p.scope.is_empty() {
        "All".to_string() // i18n-ok: registry scope or label drawn through trs
    } else {
        p.scope.clone()
    };
    tools = tools.child(
        chip(
            if p.scope.is_empty() {
                "Reset all" // i18n-ok: registry scope or label drawn through trs
            } else {
                "Reset scope" // i18n-ok: registry scope or label drawn through trs
            },
            false,
        )
        .on_click(cx.listener(move |this, _, _, cx| {
            save(this, json!({"reset":scope}));
            cx.notify()
        })),
    );
    if p.conflicts
        || p.data["rows"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|r| r["conflict"].is_string())
    {
        tabs = tabs.child(chip("Conflicts", p.conflicts).on_click(cx.listener( // i18n-ok: chip translates its label through trs
            |this, _, _, cx| {
                // i18n-ok: chip translates through trs
                let ui = &mut this.screens.settings_ui;
                ui.binds.conflicts = !ui.binds.conflicts;
                to_top(ui);
                cx.notify();
            },
        )));
    }
    let mut head = div()
        .flex()
        .flex_col()
        .gap_2()
        .pb_3()
        .child(tools)
        .child(tabs);
    let info = if ui.rec.is_some() {
        trs("Press keys…   ·   Esc to cancel   ·   Backspace to clear")
    } else if matches!(p.scope.as_str(), "KiCad" | "SolidCraft") { // i18n-ok: registry scope names
        // i18n-ok: registry scope or label drawn through trs
        format!(
            "{}   ·   {}   ·   {}",
            p.scope,
            trs(p.data["status"][&p.scope].as_str().unwrap_or("Unavailable")), // i18n-ok: editor status translated by trs
            trs("Reopen the editor to apply changes")
        )
    } else {
        format!(
            "{} {}   ·   {}",
            shown(p).count(),
            trs("actions"),
            trs("Click a shortcut to change it")
        )
    };
    head = head.child(
        div()
            .text_size(px(12.))
            .text_color(c(if ui.rec.is_some() { "accent" } else { "dim" }))
            .child(info),
    );
    if !p.note.is_empty() {
        let mut note = div()
            .flex()
            .items_center()
            .gap_2()
            .text_color(c("warn"))
            .text_size(px(12.))
            .child(p.note.clone());
        if !p.target.is_empty() {
            note = note.child(
                chip("Show action", true).on_click(cx.listener(|this, _, _, cx| { // i18n-ok: chip translates its label through trs
                    // i18n-ok: registry scope or label drawn through trs
                    let ui = &mut this.screens.settings_ui;
                    ui.binds.scope.clear();
                    ui.binds.modified = false;
                    if let Some(i) = ui.binds.search.clone() {
                        i.update(cx, |i, cx| i.set(ui.binds.target.clone(), cx));
                    }
                    ui.binds.note.clear();
                    cx.notify();
                })),
            )
        }
        head = head.child(note)
    }
    let mut out = vec![head.into_any_element()];
    let mut rows = shown(p).collect::<Vec<_>>();
    let order = [
        "Global",           // i18n-ok: registry scope or label drawn through trs
        "Chat",             // i18n-ok: registry scope or label drawn through trs
        "Viewer",           // i18n-ok: registry scope or label drawn through trs
        "Files & Terminal", // i18n-ok: registry scope or label drawn through trs
        "KiCad",            // i18n-ok: registry scope or label drawn through trs
        "SolidCraft",       // i18n-ok: registry scope or label drawn through trs
    ];
    rows.sort_by_key(|r| {
        (
            order.iter().position(|s| r["scope"] == *s),
            match r["id"].as_str() {
                Some("new") => 0,
                Some("palette") => 1,
                _ => 2,
            },
        )
    });
    for r in rows {
        let id = string(r, "id");
        let active = ui.rec.as_ref() == Some(&id);
        let fixed = r["fixed"] == true;
        let mut caps = div()
            .id(SharedString::from(format!("bind-{id}")))
            .flex()
            .flex_shrink_0()
            .gap_1()
            .py_2()
            .text_size(px(12.));
        if !fixed {
            let id = id.clone();
            caps = caps
                .cursor_pointer()
                .hover(|s| s.text_color(c("accent")))
                .on_click(cx.listener(move |this, _, _, cx| {
                    let ui = &mut this.screens.settings_ui;
                    ui.rec = Some(id.clone());
                    ui.binds.note.clear();
                    ui.binds.target.clear();
                    cx.notify()
                }))
        }
        let key = string(r, "key");
        for cap in if active {
            if p.held.is_empty(){vec![trs("Press keys…")]}else{vec![p.held.clone()]}
        } else if key.is_empty() {
            vec![trs("Add key")]
        } else {
            keys::caps(&keys::show(&key, keys::mac()))
        } {
            caps = caps.child(
                div()
                    .min_w(px(24.))
                    .text_center()
                    .px_1()
                    .py(px(2.))
                    .bg(c("raise"))
                    .border_1()
                    .border_color(c(if active { "accent" } else { "rule" }))
                    .child(cap),
            )
        }
        let mut reset = div()
            .id(SharedString::from(format!("reset-{id}")))
            .w(px(46.))
            .text_size(px(11.))
            .text_color(c("accent"));
        if r["modified"] == true {
            reset = reset
                .cursor_pointer()
                .child(trs("Reset"))
                .on_click(cx.listener(move |this, _, _, cx| {
                    save(this, json!({"id":id}));
                    cx.notify()
                }))
        } else if fixed {
            reset = reset.text_color(c("dim")).child(trs("Fixed"))
        }
        out.push(
            div()
                .flex()
                .items_center()
                .gap_3()
                .px_3()
                .py_2()
                .bg(c(if active { "raise" } else { "panel" }))
                .border_b_1()
                .border_color(c("line"))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(
                            div()
                                .text_size(px(13.))
                                .font_weight(FontWeight::MEDIUM)
                                .child(format!(
                                    "{}{}",
                                    if r["modified"] == true { "•  " } else { "" },
                                    trs(&string(r, "title"))
                                )),
                        )
                        .child(div().text_size(px(12.)).text_color(c("dim")).child(
                            if let Some(other) = r["conflict"].as_str() {
                                format!("{} {}", trs("Also used in"), other)
                            } else {
                                trs(&string(r, "detail"))
                            },
                        )),
                )
                .child(div().text_size(px(11.)).text_color(c("dim")).child(string(
                    r,
                    if r["editor"] == true {
                        "category"
                    } else {
                        "scope"
                    },
                )))
                .child(caps)
                .child(reset)
                .into_any_element(),
        );
    }
    if out.len() == 1 {
        out.push(
            div()
                .p_4()
                .child(trs("No matching shortcuts"))
                .into_any_element(),
        )
    }
    out
}
