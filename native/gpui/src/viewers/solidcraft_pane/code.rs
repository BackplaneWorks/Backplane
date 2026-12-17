//! Code Mode lives beside the native child, outside its hitbox. The Files editor already
//! owns Enter, Tab, undo, clipboard and IME input in the CodeInput key context.
use super::*;
use crate::screens::{composer::Composer, syntax};

#[derive(Default)]
pub(super) struct Code {
    editor: Option<Entity<Composer>>,
    file: String,
    visible: bool,
    busy: bool,
    painted: Option<(SharedString, bool)>,
    result: Option<(bool, String)>,
}

pub(super) fn available(info: &Value, file: &str, remote: bool) -> bool {
    let lower = file.to_ascii_lowercase();
    !remote && info["state"] == "ready" && opening_file(info, file).is_none()
        && (lower.ends_with(".sc") || lower.ends_with(".solidcraft"))
        && info["runtime"]["code_mode"] != false
        && info["runtime"]["cli"].as_str().is_some_and(|s| !s.is_empty())
}

impl SolidCraftPane {
    fn toggle_code(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.lend_focus_to(top_of(window), cx);
        if self.code.visible {
            self.code.visible = false;
            window.focus(&self.focus);
        } else {
            if self.code.editor.is_none() {
                let ed = cx.new(|cx| {
                    let mut c = Composer::with_context(cx, "CodeInput");
                    c.gutter = 38.;
                    c.max_lines = 10.;
                    c.set_placeholder("inspect.measure({})");
                    c
                });
                cx.observe(&ed, |_, _, cx| cx.notify()).detach();
                self.code.editor = Some(ed);
            }
            self.code.file = self.file.clone();
            self.code.visible = true;
            window.focus(&self.code.editor.as_ref().unwrap().focus_handle(cx));
        }
        cx.notify();
    }

    fn run_code(&mut self, dry_run: bool, cx: &mut Context<Self>) {
        if self.code.busy || self.code.file != self.file || !self.code.visible { return }
        let Some(ed) = &self.code.editor else { return };
        let source = ed.read(cx).content.to_string();
        if source.trim().is_empty() { return }
        let args = json!({"project":self.root,"file":self.file,"source":source,"dry_run":dry_run});
        self.code.busy = self.hub.try_send(Command::Rpc("editor.solidcraft.run_script".into(), Secret(args), "solidcraft")).is_ok();
        self.code.result = if self.code.busy { None } else { Some((false, trs("Disconnected"))) };
        cx.notify();
    }

    pub(super) fn code_reply(&mut self, reply: &Value, cx: &mut Context<Self>) {
        if !self.code.busy { return }
        let result = if reply["ok"] != true {
            (false, crate::hub::rpc_error(reply))
        } else {
            if !self.matches(reply) || norm_path(reply["file"].as_str().unwrap_or("")) != norm_path(&self.code.file) { return }
            let script = &reply["script"];
            let ok = script["success"] == true;
            let mut text = script["output"].as_str().unwrap_or("").to_owned();
            if ok {
                let label = if reply["dry_run"] == true { t("gpui.mech.code.dry") } else if script["saved"] == true { trs("Saved") } else { trs("Done") };
                text = if text.is_empty() { label } else { tf("gpui.mech.code.result", &[("label", label.into()), ("text", text.into())]) };
            }
            (ok, text)
        };
        self.code.busy = false;
        self.code.result = Some(result);
        cx.notify();
    }

    pub(super) fn code_button(&self, cx: &Context<Self>) -> impl IntoElement {
        let light = self.light;
        let c = |n: &str| crate::theme::color(light, n);
        crate::ui::with_rect(div().id("solidcraft-code"), || "solidcraft:code".into())
            .cursor_pointer().px_2().py(px(2.)).border_1().border_color(c("line"))
            .text_color(if self.code.visible { c("accent") } else { c("text") })
            .hover(|s| s.bg(c("raise")))
            .child(if self.code.visible { t("gpui.mech.code.close") } else { t("gpui.mech.code.open") })
            .on_click(cx.listener(|this, _, window, cx| this.toggle_code(window, cx)))
    }

    pub(super) fn code_panel(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.code.file != self.file {
            self.code.visible = false;
            self.code.result = None;
        }
        if !self.code.visible { return None }
        let ed = self.code.editor.clone()?;
        let light = self.light;
        let c = |n: &str| crate::theme::color(light, n);
        let text = ed.read(cx).content.clone();
        let key = (text.clone(), light);
        if self.code.painted.as_ref() != Some(&key) {
            self.code.painted = Some(key);
            let spans = syntax::spans(&text, syntax::lang_of("script.ts")).into_iter()
                .map(|(r, t)| (r, syntax::color(t, light))).collect();
            ed.update(cx, |e, _| { e.syntax = spans; e.light = light; });
        }
        let disabled = self.code.busy || text.trim().is_empty() || coedit_banner(&self.info).is_some();
        let button = |id: &'static str, label: String, dry: bool| {
            crate::ui::with_rect(div().id(id), || format!("solidcraft:{id}"))
                .flex_shrink_0().px_2().py_1().border_1().border_color(c("line"))
                .text_color(c(if disabled { "dim" } else if dry { "text" } else { "accent" }))
                .child(label).when(!disabled, |b| b.cursor_pointer().hover(|s| s.bg(c("raise")))
                    .on_click(cx.listener(move |this, _, _, cx| this.run_code(dry, cx))))
        };
        Some(div().w_full().flex().flex_col().h(px(214.)).max_h(relative(0.5))
            .bg(c("view")).text_color(c("text")).text_size(crate::scale::tpx(12.))
            .child(div().flex_1().min_h_0().overflow_hidden().pl(px(38. * crate::scale::s())).pr_2().py_1()
                .font_family(crate::art::MONO).child(ed))
            .child(div().flex().items_center().px_2().py_1().gap_2().bg(c("panel"))
                .child(div().flex_1().min_w_0().child(if self.code.busy { t("gpui.mech.code.running") } else { "TypeScript".to_owned() })) // i18n-ok: programming language name
                .child(button("dry-run", t("gpui.mech.code.dry"), true))
                .child(button("run", trs("Run"), false)))
            .when_some(self.code.result.as_ref(), |p, (ok, output)| p.child(
                crate::ui::with_rect(div().id("solidcraft-result"), || "solidcraft:result".into())
                    .max_h(px(60.)).overflow_y_scroll().px_2().py_1().font_family(crate::art::MONO)
                    .text_color(if *ok { c("text") } else { c("bad") }).child(output.clone())))
            .into_any_element())
    }
}

#[cfg(test)]
use core::prelude::v1::test;

#[cfg(test)]
#[test]
fn only_show_code_for_an_open_local_design() {
    let info = json!({"state":"ready","file":"part.sc","runtime":{"cli":"cli"}});
    assert!(available(&info, "part.sc", false));
    assert!(!available(&info, "other.sc", false));
    let mut older = info.clone();
    older["runtime"]["code_mode"] = json!(false);
    assert!(!available(&older, "part.sc", false));
    assert!(!available(&info, "part.sc", true));
    assert!(!available(&json!({"state":"ready","file":"a.step","runtime":{"cli":"cli"}}), "a.step", false));
    assert!(!available(&json!({"state":"ready","file":"part.sc"}), "part.sc", false));
}
