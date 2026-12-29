//! The crew in the top bar: one pill beside the command bar keeps Bub and whoever asks or works in sight from every page. Its left half is Bub
//! (its cat, which hops gently while Bub needs the person, and its name): a press opens Bub. Its right half is the other bots' faces (whoever
//! asks first, then whoever works), a "+n" for the rest and a chevron: a press drops the switcher, every bot on a line of its own with its cat,
//! its name and how it is in words, a New bot and the sidebar's Crew tab. While there is no uberbot, Create Uberbot stands in its half.
use super::sidetabs::{needs_uber, bot_cat, bot_needs_attention, note_token, CrewBot};
use crate::i18n::trs;
use crate::ui::{bot_tag_tip, bot_tag_tone, ic, tag_label, with_rect, TagTone};
use crate::{hub::Command, theme, Backplane};
use gpui::{prelude::*, *};

/// The switcher's id for `popover::shut` (a press on its own toggle that shut it leaves it shut).
const POPOVER_ID: &str = "crew-switch";
/// How many of the other bots show their faces in the pill.
pub const FACES: usize = 3;

/// The faces the pill shows beside Bub, from the other bots' moods in the hub's order: whoever asks first, then whoever works, then the rest,
/// at most `max`; how many are left for "+n"; and whether any of the bots left out asks (the "+n" says so in the bad colour).
pub fn top_plan(moods: &[&str], max: usize) -> (Vec<usize>, usize, bool) {
    let rank = |m: &str| match bot_tag_tone(m) { TagTone::Wants => 0, TagTone::Busy => 1, _ => 2 };
    let mut order: Vec<usize> = (0..moods.len()).collect();
    order.sort_by_key(|i| (rank(moods[*i]), *i));
    let faces: Vec<usize> = order.iter().copied().take(max).collect();
    let hidden_asks = order.iter().skip(max).any(|i| rank(moods[*i]) == 0);
    (faces, moods.len().saturating_sub(max), hidden_asks)
}

impl Backplane {
    /// The pill for the top bar's right group; none until the hub has said its bots.
    pub(crate) fn top_crew(&mut self, cx: &mut Context<Self>, light: bool) -> Option<AnyElement> {
        prof!("ui.crew.top");
        let c = |n: &str| theme::color(light, n);
        let started = self.started;
        let bots = self.crew_bots();
        let no_uber = needs_uber(&self.data);
        if bots.is_empty() && !no_uber { self.screens.crew_open = false; self.drop_bounces(&Default::default(), cx); return None }
        // the Crew pane's rows name the same bots for the drivers' rectangles while they are on show; the pill names them otherwise
        let tab_rows = self.screens.side_shown && crate::screens::sidetabs::panes_of(&self.data).iter().any(|p| p.id == "crew" && p.open);
        let rect_cat = |n: &str| if crate::art::rects_on() && !tab_rows { format!("cat:{n}") } else { String::new() };
        let mut keys: std::collections::HashSet<String> = Default::default();
        let names: Vec<String> = bots.iter().filter(|b| !b.uber).map(|b| b.name.clone()).collect();
        let name_refs: Vec<&str> = names.iter().map(String::as_str).collect();
        let open = self.screens.crew_open;

        let mut pill = div().id("crew-pill").flex_shrink_0().h(crate::scale::tpx(24.)).flex().items_center().border_1().border_color(if open { c("faint") } else { c("line") });
        // Bub: its cat and its name; a press opens it
        for b in bots.iter().filter(|b| b.uber) {
            let (bid, name) = (b.id.clone(), b.name.clone());
            let cat = bot_cat(&mut self.screens.top_bounces, &mut keys, cx, "top", b.rig.clone(), &b.id, &b.mood, 20., started, rect_cat(&b.name));
            let mut el = div().id(SharedString::from(format!("crew-pill-bot-{}", b.id))).h_full().flex().items_center().gap(px(5.)).pl(px(4.)).pr(px(7.)).cursor_pointer()
                .when(b.sel, |d| d.bg(c("raise"))).hover(|s| s.bg(c("raise")))
                .tooltip(crate::keys::tip_raw(&bot_tag_tip(&b.name, &trs(&b.note), &b.about), "", light))
                .on_click(cx.listener(move |this, _, _, cx| { this.screens.crew_open = false; this.go("bot", bid.clone(), cx) }))
                .child(cat)
                .child(div().text_size(crate::scale::tpx(12.)).whitespace_nowrap().text_color(if b.sel { c("text") } else { c("dim") }).when(bot_needs_attention(&b.mood), |d| d.text_color(c("bad"))).child(b.name.clone()));
            if !tab_rows { el = with_rect(el, move || format!("bot:{name}")); }
            pill = pill.child(el);
        }
        if no_uber {
            let mut el = div().id("crew-create-uberbot").h_full().flex().items_center().gap(px(4.)).pl(px(5.)).pr(px(8.)).cursor_pointer().hover(|s| s.bg(c("raise")))
                .on_click(cx.listener(|this, _, _, cx| { this.screens.crew_open = false; this.go("bot-new", "uber".into(), cx) }))
                .child(ic(light, "plus", 12., "accent")).child(div().text_size(crate::scale::tpx(12.)).whitespace_nowrap().child(trs("Create Uberbot")));
            /* i18n-ok: a ctl id */ if !tab_rows { el = with_rect(el, || "ui:Create Uberbot".to_string()); }
            pill = pill.child(el);
            if bots.is_empty() { self.screens.crew_open = false; self.drop_bounces(&keys, cx); return Some(pill.into_any_element()) }
        }
        // the others' faces, "+n" and the chevron: a press drops the switcher
        let others: Vec<&CrewBot> = bots.iter().filter(|b| !b.uber).collect();
        let (faces, more, hidden_asks) = top_plan(&others.iter().map(|b| b.mood.as_str()).collect::<Vec<_>>(), FACES);
        let has_uber = no_uber || bots.iter().any(|b| b.uber);
        let tip = if open { trs("Collapse crew") } else { trs("Expand crew") };
        let mut switch = with_rect(div().id("crew-switch"), || "ui:Crew".to_string()).h_full().flex().items_center().gap(px(3.)).pl(px(5.)).pr(px(5.)).cursor_pointer()
            .when(has_uber, |d| d.border_l_1().border_color(c("line"))).when(open, |d| d.bg(c("raise"))).hover(|s| s.bg(c("raise")))
            .tooltip(crate::keys::tip_raw(&tip, "", light))
            .on_click(cx.listener(|this, _, _, cx| {
                if super::popover::just_shut(POPOVER_ID) { return }
                this.screens.crew_open = !this.screens.crew_open; cx.notify();
            }));
        for i in faces {
            let b = others[i];
            switch = switch.child(bot_cat(&mut self.screens.top_bounces, &mut keys, cx, "top", b.rig.clone(), &b.id, &b.mood, 16., started, rect_cat(&b.name)));
        }
        if more > 0 { switch = switch.child(div().text_size(crate::scale::tpx(11.)).text_color(if hidden_asks { c("bad") } else { c("dim") }).child(format!("+{more}"))); }
        switch = switch.child(ic(light, "chevron-down", 11., "dim"));
        pill = pill.child(switch);

        let mut wrap = div().relative().flex_shrink_0().child(pill);
        if open {
            let mut list = div().id("crew-switch-list").max_h(px(300.)).overflow_y_scroll().flex().flex_col().py(px(2.));
            for b in &bots {
                let (bid, menu) = (b.id.clone(), b.menu.clone());
                let label = if b.uber { b.name.clone() } else { tag_label(&b.name, &name_refs) };
                let cat = bot_cat(&mut self.screens.top_bounces, &mut keys, cx, "menu", b.rig.clone(), &b.id, &b.mood, if b.uber { 24. } else { 20. }, started, String::new());
                list = list.child(div().id(SharedString::from(format!("crew-switch-bot-{}", b.id)))
                    .flex().items_center().gap(px(8.)).pl(px(8.)).pr(px(10.)).h(crate::scale::tpx(if b.uber { 34. } else { 30. }))
                    .border_l_2().border_color(if b.sel { c("accent") } else { transparent_black().into() })
                    .cursor_pointer().when(b.sel, |d| d.bg(c("raise"))).hover(|s| s.bg(c("raise")))
                    .tooltip(crate::keys::tip_raw(&bot_tag_tip(&b.name, &trs(&b.note), &b.about), "", light))
                    .on_click(cx.listener(move |this, _, _, cx| { this.screens.crew_open = false; this.go("bot", bid.clone(), cx) }))
                    .when(menu.as_array().map_or(false, |m| !m.is_empty()), |d| d.on_mouse_down(MouseButton::Right, cx.listener(move |this, e: &MouseDownEvent, _, cx| { let items = crate::screens::ctxmenu::section_items(&menu); if !items.is_empty() { this.ctx_open(e.position, items, cx); } })))
                    .child(div().flex_none().w(px(24.)).flex().items_center().justify_center().child(cat))
                    .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().text_size(crate::scale::tpx(12.)).when(b.uber, |d| d.font_weight(FontWeight::SEMIBOLD)).text_color(if b.sel { c("text") } else { c("dim") }).child(label))
                    .child(div().flex_shrink_0().max_w(px(120.)).overflow_hidden().whitespace_nowrap().text_ellipsis().text_size(crate::scale::tpx(11.)).text_color(c(note_token(&b.mood))).child(trs(&b.note)))
                    .children(crate::screens::badge::machine_mark(light, &b.mark, false, &b.id)));
            }
            let head = div().flex_none().flex().items_center().gap(px(4.)).h(px(28.)).pl(px(10.)).pr(px(4.)).border_b_1().border_color(c("line"))
                .child(div().flex_1().text_size(crate::scale::tpx(11.)).font_weight(FontWeight::SEMIBOLD).text_color(c("faint")).child(format!("{} {}", trs("Crew").to_uppercase(), bots.len())))
                .child(div().id("crew-switch-new").whitespace_nowrap().h(px(20.)).px(px(4.)).flex().items_center().gap(px(3.)).cursor_pointer().text_size(crate::scale::tpx(11.)).text_color(c("dim")).hover(|s| s.text_color(c("text")).bg(c("raise")))
                    .child(ic(light, "plus", 11., "dim")).child(trs("New bot"))
                    .on_click(cx.listener(|this, _, _, cx| { this.screens.crew_open = false; let _ = this.tx.try_send(Command::Action("bot-new".into(), String::new())); cx.notify(); })))
                .child(div().id("crew-switch-tab").whitespace_nowrap().h(px(20.)).px(px(4.)).flex().items_center().gap(px(2.)).cursor_pointer().text_size(crate::scale::tpx(11.)).text_color(c("dim")).hover(|s| s.text_color(c("text")).bg(c("raise")))
                    .child(trs("Crew")).child(ic(light, "chevron-right", 11., "dim"))
                    // the sidebar's Crew pane (opened if folded), the sidebar unfolded if it was folded
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.screens.crew_open = false; this.pick_side_tab("crew", cx);
                        if !this.screens.side_shown { this.side_flip(cx); }
                        this.ui_epoch += 1; cx.notify();
                    })));
            let card = div().id("crew-switch-menu").occlude().w(px(300.)).mt(px(3.)).flex().flex_col().bg(c("panel")).border_1().border_color(c("line")).shadow_lg()
                .on_mouse_down_out(cx.listener(|this, _, _, cx| { if this.screens.crew_open { this.screens.crew_open = false; super::popover::shut(POPOVER_ID); cx.notify(); } }))
                .child(head).child(list);
            wrap = wrap.child(div().absolute().top(crate::scale::tpx(24.)).right_0().child(deferred(anchored().anchor(Corner::TopRight).snap_to_window_with_margin(px(8.)).child(card)).with_priority(3)));
        }
        self.drop_bounces(&keys, cx);
        Some(wrap.into_any_element())
    }
    /// Stop and drop the top bar's BounceCat views whose bot no longer needs attention (0% idle CPU, zero timers).
    fn drop_bounces(&mut self, keys: &std::collections::HashSet<String>, cx: &mut Context<Self>) {
        self.screens.top_bounces.retain(|k, ent| if keys.contains(k) { true } else { ent.update(cx, |v, _| v.active = false); false });
    }
}


