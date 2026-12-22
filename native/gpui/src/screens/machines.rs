//! The sidebar's machine switcher: one control over the list that says which machines' work is shown and, open, changes it, moves this app to
//! another hub, or adds one. The machines are the hub's (`machines`, sent only while some are linked: present/screen.rs `machine_switch`), and a
//! press on one sends `side-machine` with its value; the hubs are this device's own (`crate::hubs`, `screens::hubpick`). A script reaches the
//! control as `hub:menu` and, while it is open, its rows as `machine:<label>`, `hub:use:<key>`, `hub:forget:<key>` and `hub:add`.
use super::{hubpick::{self, Act}, popover};
use crate::{hub::Command, hubs, i18n::{t, tf, trs}, script::{Ctl, CtlEntry}, theme, ui::with_rect, Backplane};
use gpui::{prelude::*, *};
use serde_json::Value;

const POPOVER_ID: &str = "machines";
/// `side-machine`'s value for the hub's own machine.
const HERE: &str = "@here";

#[derive(Debug, PartialEq, Clone)]
pub struct Chip { pub value: String, pub label: String, pub on: bool, pub away: bool, pub hint: String }
/// The machines as the hub gives them; none when no machine is linked.
pub fn chips(machines: &Value) -> Vec<Chip> {
    let s = |v: &Value, k: &str| v[k].as_str().unwrap_or("").to_string();
    let v: Vec<Chip> = machines.as_array().into_iter().flatten().map(|m| Chip { value: s(m, "value"), label: s(m, "label"), on: m["on"].as_bool().unwrap_or(false), away: m["away"].as_bool().unwrap_or(false), hint: s(m, "hint") }).filter(|c| !c.label.is_empty()).collect();
    if v.len() < 2 { vec![] } else { v }
}
/// What the closed control says: the machine shown, all of them, or with none linked the hub this app is on. `away`: that machine does not answer.
pub fn shown(chips: &[Chip], hub: &str) -> (String, bool) {
    match chips.iter().find(|c| c.on) {
        Some(c) if !c.value.is_empty() => (c.label.clone(), c.away),
        _ if chips.is_empty() => (trs(hub), false),
        _ => (t("machines.switch.all"), false),
    }
}

/// Whether the sidebar's first row has no room for its words (at `text` times the normal size): the switcher then drops its picture and New its
/// name, so the machine shown can still be read whole ("cloud-hub-2", never "cloud-h…" for two of them).
pub fn narrow(sidebar_px: u32, text: f32) -> bool { (sidebar_px as f32) < 252. * text }

/// Whether the closed control has room for "Offline" after a machine's whole name, beside New (the sizes `switcher` and `create_button` draw at).
fn word_fits(label: &str, word: &str, sidebar_px: u32, text: f32) -> bool { label.chars().count() as f32 * 7.2 + word.chars().count() as f32 * 6.6 + 49. <= sidebar_px as f32 / text - 116. }

/// A machine that does not answer: a hollow square, so it is not told by colour alone.
fn off_mark(light: bool) -> Div { div().flex_none().size(px(7.)).border_1().border_color(theme::color(light, "warn")) }

/// Escape shuts the open switcher.
pub fn escape(this: &mut Backplane, cx: &mut Context<Backplane>) -> bool {
    let was = std::mem::take(&mut this.hub_menu);
    if was { this.screens.offers.forget_arm = None; cx.notify(); }
    was
}

/// The control, and its menu under it while open.
pub fn switcher(this: &Backplane, cx: &mut Context<Backplane>, light: bool, ctl: &mut Vec<CtlEntry>) -> Div {
    let c = |n: &str| theme::color(light, n);
    let machines = chips(&this.data["machines"]);
    let hubs = hubs::entries_on(&this.hubs, this.screens.offers.on_home.as_deref());
    // the hub the window is on, by its address when that is another computer's (a `--url` start too, whatever the list says); its own name for itself when it says one
    let away = this.screens.elsewhere.as_ref().map(|(short, _)| machines.iter().find(|m| m.value == HERE).map_or_else(|| short.clone(), |m| m.label.clone()));
    let hub = hubs.iter().find(|e| e.on && !e.in_use).map(|e| e.label.clone()).or_else(|| away.clone()).or_else(|| hubs.first().map(|e| e.label.clone())).unwrap_or_default();
    let (label, off) = shown(&machines, &hub);
    let via = away.as_ref().filter(|_| !machines.is_empty() && label != hub).map(|h| tf("machines.switch.via", &[("hub", h.as_str().into())]));
    let open = this.hub_menu;
    let narrow = narrow(this.local.sidebar_px, crate::scale::s());
    let offline = t("fleet.offline");
    let said = off && word_fits(&label, &offline, this.local.sidebar_px, crate::scale::s());
    /* i18n-ok: ctl labels are what drivers press */ ctl.push(CtlEntry { id: "hub:menu".into(), label: "Hub".into(), ctl: Ctl::Hub(Act::Menu) });
    let one = || div().min_w_0().overflow_hidden().text_ellipsis().whitespace_nowrap();
    let control = with_rect(div().id("hub-picker"), || /* i18n-ok: a ui: id the drivers read */ "ui:Machines".to_string()).max_w_full().h(crate::scale::tpx(24.)).px(px(6.)).flex().items_center().gap(px(6.)).cursor_pointer()
        .text_size(crate::scale::tpx(12.)).text_color(c("text")).when(open, |d| d.bg(c("raise"))).hover(|s| s.bg(c("raise")))
        .when(!narrow && !off, |d| d.child(div().flex_none().child(crate::art::icon("laptop", 13., c(if away.is_some() { "accent" } else { "dim" })))))
        .when(off, |d| d.child(off_mark(light)))
        .child(one().font_weight(FontWeight::MEDIUM).child(label))
        // offline in a word where there is room for it beside the name, else by the name's colour and the tip (the menu's row says the word)
        .when(said, |d| d.child(div().flex_none().text_size(crate::scale::tpx(11.)).text_color(c("warn")).child(offline.clone())))
        .when(off && !said, |d| d.text_color(c("warn")).tooltip(crate::keys::tip_raw(&offline, "", light)))
        .children(via.map(|v| one().text_color(c("accent")).child(v)))
        .child(div().flex_none().child(crate::art::icon("chevron-down", 12., c("faint"))))
        .on_click(cx.listener(|this, _, _, cx| { if popover::just_shut(POPOVER_ID) { return } hubpick::act(this, Act::Menu, cx) }));
    let mut wrap = div().relative().flex_1().min_w_0().flex().child(control);
    if open {
        let menu = menu(this, cx, light, &machines, &hubs, ctl);
        wrap = wrap.child(div().absolute().left_0().top(crate::scale::tpx(27.)).child(deferred(anchored().snap_to_window_with_margin(px(8.)).child(menu)).with_priority(3)));
    }
    wrap
}

fn menu(this: &Backplane, cx: &mut Context<Backplane>, light: bool, machines: &[Chip], hubs: &[hubs::Entry], ctl: &mut Vec<CtlEntry>) -> impl IntoElement {
    let c = |n: &str| theme::color(light, n);
    let head = |s: String| div().px(px(12.)).pt(px(8.)).pb(px(3.)).text_size(crate::scale::tpx(11.)).text_color(c("faint")).child(s);
    let rule = || div().my(px(4.)).h(px(1.)).bg(c("line"));
    // every row: a column for the check, what it names, and a quiet word on its right
    let row = |id: String, on: bool| div().id(SharedString::from(id)).h(crate::scale::tpx(28.)).px(px(12.)).flex().items_center().gap(px(8.)).cursor_pointer().hover(|s| s.bg(c("raise")))
        .child(div().flex_none().w(px(14.)).when(on, |d| d.child(crate::art::icon("check", 13., c("accent")))));
    let name = |s: String| div().flex_1().min_w_0().overflow_hidden().text_ellipsis().whitespace_nowrap().child(s);
    let word = |s: String| div().flex_none().text_size(crate::scale::tpx(11.)).text_color(c("faint")).child(s);
    let mut list = div().id("machine-menu-list").max_h(px(420.)).overflow_y_scroll().flex().flex_col();
    if !machines.is_empty() {
        list = list.child(head(t("machines.switch.show")));
        for m in machines {
            ctl.push(CtlEntry { id: format!("machine:{}", m.label), label: m.hint.clone(), ctl: Ctl::Node("side-machine".into(), m.value.clone()) });
            let all = m.value.is_empty();
            let v = m.value.clone();
            let label = if all { t("machines.switch.all") } else { m.label.clone() };
            let away = m.away;
            let note = if away { t("fleet.offline") } else if m.value == HERE { t("machines.switch.this") } else { String::new() };
            /* i18n-ok: a ui: id the drivers press */ list = list.child(with_rect(row(format!("machine-{}", m.value), m.on), || format!("ui:machine:{}", m.label))
                .when(m.away, |d| d.text_color(c("dim"))).when(m.on, |d| d.font_weight(FontWeight::MEDIUM))
                .when(!all && m.hint != m.label && m.value != HERE, |d| d.tooltip(crate::keys::tip_raw(&m.value, "", light)))
                .on_click(cx.listener(move |this, _, _, cx| { this.hub_menu = false; let _ = this.tx.try_send(Command::Action("side-machine".into(), v.clone())); cx.notify(); }))
                .child(name(label)).when(away, |d| d.child(off_mark(light))).when(!note.is_empty(), |d| d.child(word(note).when(away, |d| d.text_color(c("warn"))))));
        }
        list = list.child(rule());
    }
    // this device's hubs: only when there is one to go to, or a pairing to forget
    if hubs.len() > 1 || hubs.iter().any(|e| e.can_forget) {
        list = list.child(head(t("machines.switch.hub")));
        for e in hubs {
            let on = e.on;
            let key = e.key.clone();
            let group = SharedString::from(format!("hub-row-{}", e.key));
            let mut r = row(format!("hub-row-{}", e.key), on).group(group.clone()).child(name(trs(&e.label)));
            if !e.in_use {
                ctl.push(CtlEntry { id: format!("hub:use:{}", e.key), label: e.label.clone(), ctl: Ctl::Hub(Act::Use(e.key.clone())) });
                r = r.on_click(cx.listener(move |this, _, _, cx| hubpick::act(this, Act::Use(key.clone()), cx)));
            }
            // under the pointer only, so it is not beside the row a person means to press; pressed once it asks ("Forget it"), again it forgets
            if e.can_forget {
                let ask = this.screens.offers.forget_arm.as_deref() == Some(e.key.as_str());
                let k = e.key.clone();
                /* i18n-ok: drawn through trs */ let label = if ask { "Forget it" } else { "Forget" };
                r = r.child(word(trs(label)).id(SharedString::from(format!("hub-forget-{}", e.key))).when(ask, |d| d.text_color(c("bad"))).hover(|s| s.text_color(c("text"))).when(!ask, |d| d.invisible().group_hover(group, |s| s.visible()))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        if this.screens.offers.forget_arm.as_deref() == Some(k.as_str()) { this.screens.offers.forget_arm = None; this.hub_menu = false; hubpick::act(this, Act::Forget(k.clone()), cx) } else { this.screens.offers.forget_arm = Some(k.clone()); cx.notify() }
                    })));
            }
            list = list.child(r);
        }
        list = list.child(rule());
    }
    /* i18n-ok: ctl labels are what drivers press */ ctl.push(CtlEntry { id: "hub:add".into(), label: "Add a hub".into(), ctl: Ctl::Hub(Act::Add) });
    let action = |id: &str, icon: &'static str, label: String| div().id(SharedString::from(id.to_string())).h(crate::scale::tpx(28.)).px(px(12.)).flex().items_center().gap(px(8.)).cursor_pointer().hover(|s| s.bg(c("raise")))
        .child(div().flex_none().w(px(14.)).child(crate::art::icon(icon, 13., c("dim")))).child(label);
    div().id("machine-menu").occlude().w(crate::scale::tpx(264.)).pb(px(4.)).pt(px(if machines.is_empty() && hubs.len() < 2 { 4. } else { 0. })).flex().flex_col().bg(c("panel")).border_1().border_color(c("line")).text_size(crate::scale::tpx(12.)).text_color(c("text"))
        .on_mouse_down_out(cx.listener(|this, _, _, cx| if escape(this, cx) { popover::shut(POPOVER_ID) }))
        .child(list)
        .child(action("hub-add", "plus", t("machines.switch.add")).on_click(cx.listener(|this, _, _, cx| hubpick::act(this, Act::Add, cx))))
        // versions and updates, pairing, where Bub runs
        .child(action("machine-settings", "settings", t("machines.switch.manage")).on_click(cx.listener(|this, _, _, cx| { this.hub_menu = false; this.screens.settings_ui.left = "machines".into(); this.open_settings(cx); })))
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    fn fleet(on: &str) -> Vec<Chip> {
        let m = |v: &str, l: &str, away: bool| serde_json::json!({"value":v,"label":l,"on":v == on,"away":away,"hint":v});
        chips(&Value::Array(vec![m("", "All", false), m("@here", "desktop", false), m("alex-cloud-hub", "cloud-hub", false), m("alex-cloud-hub-2", "cloud-hub-2", true)]))
    }
    #[test] fn the_machines_are_the_hubs_and_none_without_linked_ones() {
        let c = fleet(""); assert_eq!(c.len(), 4); assert!(c[0].on && !c[1].on); assert!(c[3].away); assert_eq!(c[3].value, "alex-cloud-hub-2", "a press sends the name, not the label");
        assert!(chips(&Value::Null).is_empty()); assert!(chips(&serde_json::json!([{"value":"","label":"All","on":true}])).is_empty());
    }
    #[test] fn a_narrow_sidebar_keeps_the_name_and_drops_the_pictures() {
        assert!(!narrow(crate::local::Local::default().sidebar_px, 1.), "never at the width it starts with");
        assert!(narrow(crate::local::SIDEBAR_PX.0, 1.)); assert!(narrow(264, 1.25), "larger words need the room sooner");
        assert!(word_fits("win01", "Offline", 264, 1.)); assert!(!word_fits("cloud-hub-2", "Offline", 264, 1.), "its end is what tells it from cloud-hub"); assert!(word_fits("cloud-hub-2", "Offline", 300, 1.));
    }
    #[test] fn the_closed_control_says_what_the_list_shows() {
        assert_eq!(shown(&fleet(""), "This computer"), ("All machines".into(), false));
        assert_eq!(shown(&fleet("@here"), "This computer"), ("desktop".into(), false));
        assert_eq!(shown(&fleet("alex-cloud-hub-2"), "This computer"), ("cloud-hub-2".into(), true), "a machine that does not answer says so");
        assert_eq!(shown(&[], "This computer"), ("This computer".into(), false), "no linked machine: the hub");
    }
}
