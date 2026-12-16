//! One shelf per browser owner, above the native child so it also works with windowed CEF.
use super::downloads;
use crate::{hub::Command, i18n::trs, input::TextInput, scale::tpx, screens::settings::Secret, theme};
use gpui::{prelude::*, *};
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Instant,
};

#[derive(Clone, Debug, PartialEq)]
pub enum Phase {
    Running,
    Paused,
    Saved(PathBuf),
    Failed(String),
    Canceled,
}
impl Phase {
    fn live(&self) -> bool {
        matches!(self, Self::Running | Self::Paused)
    }
}
#[derive(Clone, Copy)]
pub enum Control {
    Pause,
    Resume,
    Cancel,
}
pub struct Transfer {
    pub key: String,
    pub name: String,
    pub url: String,
    pub got: u64,
    pub total: u64,
    pub speed: u64,
    pub phase: Phase,
    pub control: Option<Rc<dyn Fn(Control)>>,
}
impl Transfer {
    fn progress(&self) -> f32 {
        if matches!(self.phase, Phase::Saved(_)) {
            1.
        } else if self.total == 0 {
            0.
        } else {
            (self.got as f32 / self.total as f32).min(1.)
        }
    }
    fn detail(&self) -> String {
        let mut size = bytes(self.got);
        if self.total > 0 && self.phase.live() {
            size.push_str(&format!(" / {}", bytes(self.total)));
        }
        match &self.phase {
            Phase::Running => format!("{size}   ·   {}/s", bytes(self.speed)), // i18n-ok: units and separators between localized or user-supplied values
            Phase::Paused => format!("{size}   ·   {}", trs("Paused")), // i18n-ok: units and separators between localized or user-supplied values
            Phase::Saved(_) => size,
            Phase::Canceled => trs("Canceled"),
            Phase::Failed(why) => trs(why),
        }
    }
}

fn bytes(n: u64) -> String {
    let mut v = n as f64;
    for unit in ["B", "KB", "MB", "GB", "TB"] {
        if v < 1024. {
            return if unit == "B" {
                format!("{n} B")
            } else {
                format!("{v:.1} {unit}") // i18n-ok: units and separators between localized or user-supplied values
            };
        }
        v /= 1024.;
    }
    format!("{n} B")
}

#[derive(Default)]
struct Downloads(Vec<Transfer>);
impl Downloads {
    fn put(&mut self, mut item: Transfer) {
        if !item.phase.live() {
            item.control = None;
        }
        if let Some(old) = self.0.iter_mut().find(|i| i.key == item.key) {
            if old.phase.live() {
                *old = item;
            }
        } else {
            self.0.insert(0, item);
            if self.0.len() > 100 {
                if let Some(i) = self.0.iter().rposition(|d| !d.phase.live()) {
                    self.0.remove(i);
                }
            }
        }
    }
    fn clear(&mut self) {
        self.0.retain(|d| d.phase.live());
    }
}

fn step_label(s: &Value) -> String {
    let t = &s["target"];
    let target = ["name", "label", "placeholder", "text", "role", "css"]
        .into_iter()
        .find_map(|k| t[k].as_str().filter(|v| !v.is_empty()))
        .unwrap_or("");
    let value = s["value"].as_str().unwrap_or("");
    let action = s["do"].as_str().unwrap_or("");
    let verb = match action {
        "navigate" => trs("Go to"),
        "click" => trs("Click"),
        "press" => trs("Press"),
        "type" => trs("Type"),
        "select" => trs("Select"),
        "check" => trs("Ask for confirmation"),
        "wait" => trs("Wait for"),
        "download" => trs("Download"),
        "note" => trs("Note"),
        _ => action.to_owned(),
    };
    let subject = match action {
        "navigate" => s["url"].as_str().unwrap_or("").to_string(),
        "type" | "select" if s["value"].is_object() => format!("••••   ·   {target}"), // i18n-ok: units and separators between localized or user-supplied values
        "type" | "select" => format!("{value}   ·   {target}"), // i18n-ok: units and separators between localized or user-supplied values
        "press" | "download" => value.to_string(),
        _ => target.to_string(),
    };
    let note = s["note"].as_str().unwrap_or("");
    let mut line = format!("{verb} {subject}").trim_end().to_string(); // i18n-ok: units and separators between localized or user-supplied values
    if !note.is_empty() {
        line.push_str("   ·   ");
        line.push_str(note);
    }
    line.replace(['\r', '\n'], " ")
}

#[derive(PartialEq, Clone, Copy)]
enum Panel {
    Closed,
    Downloads,
    Teach,
}
pub struct BrowserTools {
    hub: tokio::sync::mpsc::Sender<Command>,
    owner: String,
    panel: Panel,
    downloads: Downloads,
    mode: String,
    draft: Vec<Value>,
    note: Entity<TextInput>,
    name: Entity<TextInput>,
    edit: Option<u64>,
    message: String,
    light: bool,
}
impl BrowserTools {
    pub fn new(cx: &mut Context<Self>, owner: String, hub: tokio::sync::mpsc::Sender<Command>) -> Self {
        Self {
            hub,
            owner,
            panel: Panel::Closed,
            downloads: Downloads::default(),
            mode: String::new(),
            draft: vec![],
            note: cx.new(|cx| {
                TextInput::new(cx)
                    .field()
                    .hint(trs("Note, confirmation or text to wait for").into())
            }),
            name: cx.new(|cx| TextInput::new(cx).field().hint(trs("Task name").into())),
            edit: None,
            message: String::new(),
            light: false,
        }
    }
    pub fn info(&mut self, draft: bool, text: &str, cx: &mut Context<Self>) {
        if draft {
            self.draft = serde_json::from_str(text).unwrap_or_default();
        } else {
            let mode = text.split_whitespace().next().unwrap_or("");
            if mode != self.mode {
                self.mode = mode.into();
                if mode.is_empty() {
                    self.edit = None;
                    self.note.update(cx, |i, cx| i.set(String::new(), cx));
                    self.name.update(cx, |i, cx| i.set(String::new(), cx));
                    if self.panel == Panel::Teach {
                        self.panel = Panel::Closed;
                    }
                } else {
                    self.panel = Panel::Teach;
                }
            }
        }
        cx.notify();
    }
    pub fn error(&mut self, message: String, cx: &mut Context<Self>) {
        self.message = message;
        cx.notify();
    }
    fn send(&mut self, op: &str, cx: &mut Context<Self>) {
        let text = self.note.read(cx).content.trim().to_string();
        let name = self.name.read(cx).content.trim().to_string();
        let annotation = matches!(op, "note" | "edit" | "checkpoint" | "wait");
        if annotation && text.is_empty() {
            return self.error(trs("Enter a note or condition"), cx);
        }
        if op == "save" && name.is_empty() {
            return self.error(trs("Enter a task name"), cx);
        }
        let mut request = json!({"bot":self.owner,"op":op});
        if annotation {
            request["text"] = text.into();
            request["step"] = json!(self.edit);
        }
        if op == "save" {
            request["name"] = name.into();
        }
        if self
            .hub
            .try_send(Command::Rpc("bots.teach".into(), Secret(request), "browser-teach"))
            .is_err()
        {
            return self.error(trs("Browser is offline"), cx);
        }
        self.message.clear();
        if annotation {
            self.edit = None;
            self.note.update(cx, |i, cx| i.set(String::new(), cx));
        }
        cx.notify();
    }
    pub fn put(&mut self, item: Transfer, cx: &mut Context<Self>) {
        self.downloads.put(item);
        cx.notify();
    }
    pub fn receive(&mut self, base: &str, token: &str, event: &Value, cx: &mut Context<Self>) {
        let get = |k: &str| event[k].as_str().unwrap_or("").to_string();
        let (key, name, url, error) = (get("id"), get("name"), get("url"), get("error"));
        let total = event["bytes"].as_u64().unwrap_or(0);
        let mut row = Transfer {
            key: key.clone(),
            name: name.clone(),
            url,
            got: 0,
            total,
            speed: 0,
            phase: Phase::Running,
            control: None,
        };
        if !error.is_empty() || key.is_empty() {
            row.key = format!("failed-{:?}", Instant::now());
            row.phase = Phase::Failed(error);
            return self.put(row, cx);
        }
        if self.downloads.0.iter().any(|r| r.key == key) {
            return;
        }
        let stop = Arc::new(AtomicBool::new(false));
        let pause = Arc::new(AtomicBool::new(false));
        let (cancel, paused) = (stop.clone(), pause.clone());
        row.control = Some(Rc::new(move |action| match action {
            Control::Cancel => cancel.store(true, Ordering::Relaxed),
            _ => paused.store(matches!(action, Control::Pause), Ordering::Relaxed),
        }));
        self.put(row, cx);
        let (addr, tls) = crate::pairing::host_port(base.trim_end_matches('/'));
        let src = downloads::Source {
            addr,
            tls,
            token: token.into(),
        };
        let path = format!("/browser-download?id={}", downloads::pct(&key));
        let (tx, rx) = async_channel::unbounded();
        cx.background_executor()
            .spawn(async move {
                downloads::fetch(
                    &src,
                    &path,
                    &downloads::downloads_folder(),
                    &name,
                    Default::default(),
                    &stop,
                    |e| {
                        if let downloads::Event::Failed { part: Some(p), .. } = &e {
                            let _ = std::fs::remove_file(p);
                        }
                        let _ = tx.try_send(e);
                        while pause.load(Ordering::Relaxed) && !stop.load(Ordering::Relaxed) && !tx.is_closed() {
                            std::thread::sleep(std::time::Duration::from_millis(100));
                        }
                    },
                );
            })
            .detach();
        cx.spawn(async move |this, cx| {
            let mut last = Instant::now();
            while let Ok(event) = rx.recv().await {
                if this
                    .update(cx, |this, cx| {
                        let Some(r) = this.downloads.0.iter_mut().find(|r| r.key == key) else {
                            return;
                        };
                        match event {
                            downloads::Event::Progress { got, total } => {
                                r.speed = (got.saturating_sub(r.got) as f64
                                    / last.elapsed().as_secs_f64().max(0.2))
                                    as u64;
                                last = Instant::now();
                                r.got = got;
                                r.total = total.unwrap_or(r.total);
                            }
                            downloads::Event::Done { path, bytes } => {
                                r.got = bytes;
                                r.phase = Phase::Saved(path);
                            }
                            downloads::Event::Failed { why, .. } => r.phase = Phase::Failed(why),
                        }
                        if !r.phase.live() {
                            r.control = None;
                        }
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
    }
    pub fn teaching(&self) -> bool {
        !self.mode.is_empty()
    }
    pub fn buttons(&mut self, light: bool, cx: &mut Context<Self>) -> AnyElement {
        self.light = light;
        let active = self.downloads.0.iter().filter(|r| r.phase.live()).count();
        let badge = if active > 0 { active } else { self.downloads.0.len() };
        let count = self.draft.last().and_then(|s| s["n"].as_u64()).unwrap_or(0);
        let teach = match self.mode.as_str() {
            "rec" => format!("● {} {count}", trs("Recording")), // i18n-ok: units and separators between localized or user-supplied values
            "review" => format!("{} {count}", trs("Review")), // i18n-ok: units and separators between localized or user-supplied values
            _ => trs("Teach robot"),
        };
        let mut bar = div().flex().flex_none().items_center().gap_px().text_size(tpx(12.));
        if !self.owner.contains('~') {
            bar = bar.child(
                button("br-teach", teach, light)
                    .text_color(theme::color(light, if self.mode == "rec" { "bad" } else { "accent" }))
                    .on_click(cx.listener(|this, _, _, cx| {
                        if this.mode.is_empty() {
                            this.send("start", cx);
                        } else {
                            this.toggle(Panel::Teach, cx);
                        }
                    })),
            );
        }
        bar.child(
            button(
                "br-downloads",
                if badge == 0 {
                    "↓".into()
                } else {
                    format!("↓ {badge}") // i18n-ok: units and separators between localized or user-supplied values
                },
                light,
            )
            .tooltip(crate::keys::tip(&trs("Downloads"), "", light))
            .when(active > 0, |d| d.text_color(theme::color(light, "accent")))
            .on_click(cx.listener(|this, _, _, cx| this.toggle(Panel::Downloads, cx))),
        )
        .into_any_element()
    }
    fn toggle(&mut self, panel: Panel, cx: &mut Context<Self>) {
        self.panel = if self.panel == panel { Panel::Closed } else { panel };
        cx.notify();
    }
}

fn button(id: impl Into<ElementId>, label: String, light: bool) -> Stateful<Div> {
    div()
        .id(id)
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .h(tpx(26.))
        .px_2()
        .text_color(theme::color(light, "text"))
        .cursor_pointer()
        .whitespace_nowrap()
        .hover(move |s| s.bg(theme::color(light, "raise")))
        .child(label)
}

impl Render for BrowserTools {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let light = self.light;
        let c = |name| theme::color(light, name);
        let mut shelf = div()
            .min_w_0()
            .flex_none()
            .flex()
            .flex_col()
            .text_size(tpx(12.))
            .text_color(c("text"));
        if crate::streamer::is_on() {
            return shelf;
        }
        if !self.message.is_empty() {
            shelf = shelf.child(
                div()
                    .flex()
                    .items_center()
                    .bg(c("panel"))
                    .pl_2()
                    .text_color(c("bad"))
                    .child(div().flex_1().child(self.message.clone()))
                    .child(
                        button("br-dismiss", "×".into(), light).on_click(cx.listener(|this, _, _, cx| {
                            this.message.clear();
                            cx.notify();
                        })),
                    ),
            );
        }
        if self.panel == Panel::Closed {
            return shelf;
        }
        shelf = shelf
            .bg(c("panel"))
            .px_2()
            .py_1()
            .border_b_1()
            .border_color(c("line"))
            .gap_1();
        let row = || div().flex().min_w_0().items_center().gap_1();
        let close = button("br-hide", "×".into(), light).on_click(cx.listener(|this, _, _, cx| {
            this.panel = Panel::Closed;
            cx.notify();
        }));
        if self.panel == Panel::Downloads {
            let mut list = div().id("br-files").max_h(tpx(170.)).overflow_y_scroll();
            for (idx, item) in self.downloads.0.iter().enumerate() {
                let key = item.key.clone();
                let mut actions = row();
                if let Phase::Saved(path) = &item.phase {
                    let (a, b) = (path.clone(), path.clone());
                    actions = actions
                        .child(
                            button(("br-open", idx), trs("Open"), light)
                                .on_click(move |_, _, cx| cx.open_with_system(&a)),
                        )
                        .child(
                            button(("br-show", idx), trs("Show in folder"), light)
                                .on_click(move |_, _, cx| cx.reveal_path(&b)),
                        );
                }
                if item.control.is_some() {
                    let paused = item.phase == Phase::Paused;
                    for (id, label, action) in [
                        if paused {
                            ("br-pause", trs("Resume"), Control::Resume)
                        } else {
                            ("br-pause", trs("Pause"), Control::Pause)
                        },
                        ("br-cancel", trs("Cancel"), Control::Cancel),
                    ] {
                        let k = key.clone();
                        actions = actions.child(button((id, idx), label, light).on_click(cx.listener(
                            move |this, _, _, cx| {
                                if let Some(r) = this.downloads.0.iter_mut().find(|i| i.key == k && i.phase.live())
                                {
                                    if let Some(cb) = &r.control {
                                        cb(action);
                                    }
                                    r.phase = match action {
                                        Control::Resume => Phase::Running,
                                        Control::Pause => Phase::Paused,
                                        Control::Cancel => {
                                            r.control = None;
                                            Phase::Canceled
                                        }
                                    };
                                    cx.notify();
                                }
                            },
                        )));
                    }
                }
                if !item.url.is_empty() {
                    let url = item.url.clone();
                    actions =
                        actions.child(button(("br-copy", idx), trs("Copy URL"), light).on_click(
                            move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(url.clone())),
                        ));
                }
                let title = match &item.phase {
                    Phase::Saved(path) => path.file_name().unwrap_or_default().to_string_lossy().to_string(),
                    _ => item.name.clone(),
                };
                let info = div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .child(div().truncate().child(title))
                    .child(
                        div()
                            .truncate()
                            .text_color(c(if matches!(item.phase, Phase::Failed(_)) {
                                "bad"
                            } else {
                                "dim"
                            }))
                            .child(item.detail()),
                    )
                    .when(item.phase.live(), |d| {
                        d.child(
                            div()
                                .mt_1()
                                .h(px(2.))
                                .bg(c("line"))
                                .child(div().h_full().w(relative(item.progress())).bg(c("accent"))),
                        )
                    });
                list = list.child(
                    row()
                        .py_1()
                        .border_t_1()
                        .border_color(c("line"))
                        .child(info)
                        .child(actions),
                );
            }
            return shelf
                .child(
                    row()
                        .child(div().flex_1().child(trs("Downloads")))
                        .when(self.downloads.0.iter().any(|r| !r.phase.live()), |d| {
                            d.child(button("br-clear", trs("Clear completed"), light).on_click(cx.listener(
                                |this, _, _, cx| {
                                    this.downloads.clear();
                                    cx.notify();
                                },
                            )))
                        })
                        .child(close),
                )
                .when(self.downloads.0.is_empty(), |d| {
                    d.child(div().pb_2().text_color(c("dim")).child(trs("No downloads yet")))
                })
                .child(list);
        }
        let command = |id: &'static str, label: String| {
            button(id, label, light).on_click(cx.listener(move |this, _, _, cx| this.send(id, cx)))
        };
        let field = |input: &Entity<TextInput>| {
            div()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .px_2()
                .bg(c("bg"))
                .border_1()
                .border_color(c("line"))
                .child(input.clone())
        };
        let mut header = row();
        if self.mode == "rec" {
            header = header
                .child(
                    div()
                        .flex_1()
                        .truncate()
                        .text_color(c("dim"))
                        .child(trs("Show the steps in this browser")),
                )
                .child(command("stop", trs("Stop & review")).text_color(c("accent")));
        } else {
            header = header
                .child(field(&self.name))
                .child(command("save", trs("Save task")).text_color(c("accent")));
        }
        shelf = shelf.child(header.child(command("discard", trs("Discard"))).child(close));
        let mut list = div().id("br-steps").h(tpx(100.)).overflow_y_scroll();
        for step in self.draft.iter().rev() {
            let n = step["n"].as_u64().unwrap_or(0);
            let label = step_label(step);
            let text = step["note"].as_str().unwrap_or("").to_string();
            list = list.child(
                row()
                    .id(("br-step", n as usize))
                    .cursor_pointer()
                    .h(tpx(25.))
                    .hover(move |s| s.bg(theme::color(light, "raise")))
                    .tooltip(crate::keys::tip_raw(&label, "", light))
                    .child(div().w(tpx(28.)).text_color(c("dim")).child(n.to_string()))
                    .child(
                        div()
                            .flex_1()
                            .truncate()
                            .text_color(c(if step["risk"] == "confirm" { "accent" } else { "text" }))
                            .child(label),
                    )
                    .child(div().text_color(c("dim")).child(trs("Edit note")))
                    .on_click(cx.listener(move |this, _, w, cx| {
                        this.edit = Some(n);
                        this.note.update(cx, |i, cx| i.set(text.clone(), cx));
                        w.focus(&this.note.focus_handle(cx));
                        cx.notify();
                    })),
            );
        }
        let mut footer = row().child(field(&self.note));
        if let Some(n) = self.edit {
            footer = footer.child(command("edit", trs("Update")).child(format!(" #{n}"))).child(
                button("br-reset", trs("Cancel"), light).on_click(cx.listener(|this, _, _, cx| {
                    this.edit = None;
                    this.note.update(cx, |i, cx| i.set(String::new(), cx));
                    cx.notify();
                })),
            );
        } else {
            footer = footer
                .child(command("note", trs("Note")))
                .child(command("wait", trs("Wait for text")))
                .child(command("checkpoint", trs("Checkpoint")));
        }
        shelf.child(list).child(footer)
    }
}

#[cfg(test)]
mod tests {
    use super::{Downloads, Phase, Transfer, step_label};
    use serde_json::json;
    fn file(id: &str, phase: Phase) -> Transfer {
        Transfer {
            key: id.into(),
            name: "file".into(),
            url: String::new(),
            got: 4,
            total: 8,
            speed: 2,
            phase,
            control: None,
        }
    }
    #[test]
    fn transfers_keep_identity_and_terminal_state() {
        let mut d = Downloads::default();
        d.put(file("one", Phase::Running));
        d.put(file("two", Phase::Running));
        d.put(file("one", Phase::Paused));
        assert_eq!(d.0.len(), 2);
        assert_eq!(d.0[1].progress(), 0.5);
        d.put(file("two", Phase::Canceled));
        d.put(file("two", Phase::Running));
        d.clear();
        assert_eq!(d.0.len(), 1);
        assert_eq!(d.0[0].phase, Phase::Paused);
        d.put(file("one", Phase::Saved("done".into())));
        assert_eq!(d.0[0].progress(), 1.);
    }
    #[test]
    fn timeline_does_not_show_secret_values() {
        let label = step_label(&json!({"do":"type","value":{"secret":"hidden"},"target":{"label":"PIN"}}));
        assert!(label.contains("PIN") && !label.contains("hidden"));
    }
}
