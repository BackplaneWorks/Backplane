//! Preparation progress modal shown while SexyRendr exports PCB geometry, synthesizes PBR maps,
//! and launches the native studio window (`info` key `sexcrandr.launch`).
use crate::{i18n::{tf, trs}, theme, Backplane};
use gpui::{prelude::*, *};
use serde_json::Value;
use std::time::{Duration, Instant};

#[derive(Default, Clone, Debug)]
pub struct LaunchState {
    pub open: bool,
    pub state: String, // "running" | "done" | "failed"
    pub board: String,
    pub stage: String,
    pub step: u32,
    pub total: u32,
    pub error: String,
    pub started: Option<Instant>,
    pub tick_armed: bool,
}

fn board_from_key(key: &str) -> String {
    let file = key.splitn(3, '|').nth(2).unwrap_or("");
    std::path::Path::new(file)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("")
        .to_string()
}

/// Immediately open the loader modal on click (0 ms latency before hub round-trip).
pub fn start(app: &mut Backplane, key: &str, cx: &mut Context<Backplane>) {
    let st = &mut app.screens.sexcrandr_launch;
    st.open = true;
    st.state = "running".into();
    st.board = board_from_key(key);
    st.stage = trs("Starting SexyRendr scene preparation...");
    st.step = 1;
    st.total = 5;
    st.error.clear();
    st.started = Some(Instant::now());
    arm_elapsed_tick(app, cx);
    cx.notify();
}

fn arm_elapsed_tick(app: &mut Backplane, cx: &mut Context<Backplane>) {
    if app.screens.sexcrandr_launch.tick_armed {
        return;
    }
    app.screens.sexcrandr_launch.tick_armed = true;
    cx.spawn(async move |this, cx| {
        loop {
            cx.background_executor().timer(Duration::from_millis(250)).await;
            let keep = this
                .update(cx, |this, cx| {
                    let st = &mut this.screens.sexcrandr_launch;
                    if !st.open || st.state != "running" {
                        st.tick_armed = false;
                        return false;
                    }
                    cx.notify();
                    true
                })
                .unwrap_or(false);
            if !keep {
                break;
            }
        }
    })
    .detach();
}

/// Receive live `sexcrandr.launch` info updates published by the hub.
pub fn seen(app: &mut Backplane, payload: &str, cx: &mut Context<Backplane>) {
    // Info frames are hub-wide and can be replayed after reconnect. Only a local
    // click opens this sheet. Hide must survive later stages and completion.
    let launch = &app.screens.sexcrandr_launch;
    if !launch.open || launch.state != "running" || payload.is_empty() {
        return;
    }
    let Ok(v) = serde_json::from_str::<Value>(payload) else {
        return;
    };
    let state = v["state"].as_str().unwrap_or("");
    let st = &mut app.screens.sexcrandr_launch;
    if let Some(b) = v["board"].as_str().filter(|s| !s.is_empty()) {
        if !st.board.is_empty() && st.board != b {
            return;
        }
        st.board = b.to_string();
    }
    if let Some(s) = v["stage"].as_str().filter(|s| !s.is_empty()) {
        st.stage = trs(s);
    }
    if let Some(step) = v["step"].as_u64() {
        st.step = step as u32;
    }
    if let Some(total) = v["total"].as_u64() {
        st.total = (total as u32).max(1);
    }
    st.error = v["error"].as_str().unwrap_or("").to_string();
    st.state = state.to_string();
    match state {
        "running" => {
            st.open = true;
            if st.started.is_none() {
                st.started = Some(Instant::now());
            }
            arm_elapsed_tick(app, cx);
        }
        "done" => {
            st.open = true;
            st.step = st.total.max(1);
            // Brief confirmation flash, then auto-close cleanly
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(Duration::from_millis(550)).await;
                let _ = this.update(cx, |this, cx| {
                    if this.screens.sexcrandr_launch.state == "done" {
                        this.screens.sexcrandr_launch.open = false;
                        cx.notify();
                    }
                });
            })
            .detach();
        }
        "failed" => {
            st.open = true;
        }
        _ => {
            st.open = false;
        }
    }
    cx.notify();
}

pub fn dismiss(app: &mut Backplane, cx: &mut Context<Backplane>) -> bool {
    if !app.screens.sexcrandr_launch.open {
        return false;
    }
    app.screens.sexcrandr_launch.open = false;
    cx.notify();
    true
}

pub fn view(cx: &mut Context<Backplane>, light: bool, st: &LaunchState) -> Option<AnyElement> {
    if !st.open {
        return None;
    }
    let c = |n: &str| theme::color(light, n);
    let failed = st.state == "failed";
    let done = st.state == "done";
    let frac = if st.total > 0 {
        (st.step.min(st.total) as f32) / (st.total as f32)
    } else {
        0.2
    };
    let elapsed_s = st.started.map(|t| t.elapsed().as_secs()).unwrap_or(0);

    let bar_color = if failed {
        c("bad")
    } else if done {
        c("good")
    } else {
        c("accent")
    };

    let card = div()
        .id("sexcrandr-launch-card")
        .w(px(420.))
        .bg(c("panel"))
        .border_1()
        .border_color(if failed { c("bad") } else { c("line") })
        .shadow_lg()
        .p_4()
        .flex()
        .flex_col()
        .gap_3()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    div()
                        .flex()
                        .items_baseline()
                        .gap_2()
                        .min_w_0()
                        .child(
                            div()
                                .text_size(crate::scale::tpx(14.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(c("text"))
                                .child("SexyRendr"), // i18n-ok: product name
                        )
                        .when(!st.board.is_empty(), |d| {
                            d.child(
                                div()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .text_ellipsis()
                                    .whitespace_nowrap()
                                    .text_size(crate::scale::tpx(12.))
                                    .text_color(c("dim"))
                                    .child(st.board.clone()),
                            )
                        }),
                )
                .child(
                    div()
                        .id("sexcrandr-launch-x")
                        .size(px(22.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .hover(|s| s.bg(c("raise")))
                        .child(crate::art::icon("x", 13., c("dim")))
                        .on_click(cx.listener(|this, _, _, cx| {
                            dismiss(this, cx);
                        })),
                ),
        )
        .child(
            div()
                .text_size(crate::scale::tpx(12.5))
                .text_color(if failed { c("bad") } else { c("text") })
                .child(if failed && !st.error.is_empty() {
                    trs(&st.error)
                } else {
                    st.stage.clone()
                }),
        )
        .when(!failed, |d| {
            d.child(
                div()
                    .w_full()
                    .h(px(4.))
                    .bg(c("raise"))
                    .overflow_hidden()
                    .child(div().h_full().w(relative(frac.clamp(0.08, 1.0))).bg(bar_color)),
            )
        })
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_size(crate::scale::tpx(11.5))
                        .text_color(c("dim"))
                        .child(if failed {
                            trs("Could not start SexyRendr")
                        } else if done {
                            trs("Studio window ready")
                        } else {
                            tf("sexcrandr.step", &[("step", st.step.max(1).into()), ("total", st.total.max(1).into()), ("seconds", elapsed_s.into())])
                        }),
                )
                .child(
                    div()
                        .id("sexcrandr-launch-dismiss")
                        .px_2()
                        .py(px(3.))
                        .border_1()
                        .border_color(c("line"))
                        .text_size(crate::scale::tpx(11.5))
                        .text_color(c("dim"))
                        .cursor_pointer()
                        .hover(|s| s.bg(c("raise")).text_color(c("text")))
                        .child(if failed || done {
                            trs("Dismiss")
                        } else {
                            trs("Hide")
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            dismiss(this, cx);
                        })),
                ),
        );

    Some(
        div()
            .id("sexcrandr-launch-backdrop")
            .absolute()
            .inset_0()
            .bg(rgba(0x00000066))
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    dismiss(this, cx);
                    cx.stop_propagation();
                }),
            )
            .child(card)
            .into_any_element(),
    )
}
