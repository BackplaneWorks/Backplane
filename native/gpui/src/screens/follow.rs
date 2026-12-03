//! "Follow agent" (issue 1229): the viewer's toggle and the line that says what it follows. The hub decides (kicad/follow.rs: `viewer.follow` =
//! `{on, paused, seq, focus}`, the thread's own setting, so the phones see the same); this only brings Backplane's viewer to a new focus (the
//! page the hub's `view` push opened, the sheet, the box, the route's net) and tells the hub when a person's hand moved the view (pause).
use super::plotview::PlotView;
use crate::{hub::Command, i18n::{t, tf, trs}, Backplane};
use serde_json::Value;
use std::sync::Mutex;

/// How "Follow agent" drives the viewer:
/// - `Zoom`: switch active layer AND frame the bounding box of each edit / playback step (time-lapse).
/// - `Layer`: lock the user's camera zoom/pan (never pauses on pan/zoom) and only switch the active layer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode { Zoom, Layer }

/// The focus not yet shown (its page or sheet or frame is on its way) and the last `seq` of a thread seen: what is old news is never replayed.
struct Seen {
    thread: String,
    seq: u64,
    pending: Option<(Value, std::time::Instant)>,
    pause_sent: bool,
    switch_sent_seq: u64,
    mode: Mode,
    last_step_frame: Option<super::plot::Frame>,
}
static SEEN: Mutex<Seen> = Mutex::new(Seen {
    thread: String::new(),
    seq: 0,
    pending: None,
    pause_sent: false,
    switch_sent_seq: 0,
    mode: Mode::Zoom,
    last_step_frame: None,
});
const PENDING_FOR: std::time::Duration = std::time::Duration::from_secs(15);

pub fn mode() -> Mode { SEEN.lock().unwrap().mode }
pub fn toggle_mode() -> Mode {
    let mut s = SEEN.lock().unwrap();
    s.mode = match s.mode { Mode::Zoom => Mode::Layer, Mode::Layer => Mode::Zoom };
    s.pause_sent = false;
    s.mode
}

/// Whether a person's hand on the view pauses following: only in `Zoom` mode while following and not already paused.
/// In `Layer` mode, camera zoom/pan stays locked to the user and never pauses layer-following.
pub fn pause_wanted(f: &Value) -> bool { mode() == Mode::Zoom && f["on"] == true && f["paused"] != true }
/// A person panned, zoomed, keyed or clicked this canvas: counted, and the pause to send (once) while it follows.
pub fn hand(pv: &mut PlotView, f: &Value) -> Option<Command> {
    pv.hands = pv.hands.wrapping_add(1);
    if !pause_wanted(f) { return None }
    let mut s = SEEN.lock().unwrap();
    if s.pause_sent { return None }
    s.pause_sent = true; s.pending = None;
    Some(Command::Action("follow".into(), "pause".into()))
}
/// The viewer's follow object of the app, for the handlers.
pub fn of(app: &Backplane) -> Value { app.data["thread"]["viewer"]["follow"].clone() }
/// A person's input on canvas `slot` (pan, zoom, key, click): follow pauses.
pub fn person_input(app: &mut Backplane, slot: usize) {
    let f = of(app);
    if let Some(c) = hand(app.screens.pv(slot), &f) { let _ = app.tx.try_send(c); }
}

/// The text of the line under the toggle: what it follows, or that it is paused. "" when it is off.
pub fn line(f: &Value) -> String {
    if f["on"] != true { return String::new() }
    if f["paused"] == true { return t("gpui.follow.paused") }
    let focus = &f["focus"];
    if !focus.is_object() { return t("gpui.follow.wait") }
    let page = if focus["page"] == "schematic" { trs("Schematic") } else { trs("Board") };
    // the embedded KiCad holds the edit while the person has something selected (the hub's `pane`: SelectItems would clear theirs)
    if f["pane"] == "held" { return tf("gpui.follow.held", &[("page", page.into())]) }
    let refs: Vec<&str> = focus["refs"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    if focus["kind"] == "route" {
        let near = refs.first().map(|r| format!(" {}", tf("gpui.follow.near", &[("ref", (*r).into())]))).unwrap_or_default();
        return tf("gpui.follow.route", &[("page", page.into()), ("net", focus["net"].as_str().unwrap_or("").into()), ("near", near.into())])
    }
    let what = if refs.is_empty() { focus["net"].as_str().unwrap_or("").to_string() } else { refs.join(", ") };
    tf("gpui.follow.edit", &[("page", page.into()), ("what", what.into())])
}

/// The focus box in plot micrometres (the hub's box is millimetres).
pub fn box_um(focus: &Value) -> Option<[f32; 4]> {
    let b = focus["box"].as_array().filter(|b| b.len() == 4)?;
    let n: Vec<f32> = b.iter().filter_map(|x| x.as_f64()).map(|x| (x * 1000.0) as f32).collect();
    (n.len() == 4 && n[0] < n[2] && n[1] < n[3]).then(|| [n[0], n[1], n[2], n[3]])
}

/// Whether a plot key shows what the focus is of: board (`0|`), or the schematic (`1|`) on the focus's sheet ("" the root).
pub fn key_fits(key: &str, focus: &Value) -> bool {
    let mut p = key.splitn(3, '|');
    let (kind, _, path) = (p.next().unwrap_or(""), p.next(), p.next().unwrap_or(""));
    match focus["page"].as_str() { Some("board") => kind == "0", Some("schematic") => kind == "1" && path == focus["sheet"].as_str().unwrap_or(""), _ => false }
}

/// Pick `layer_id` as the active/lifted layer if it is listed in `viewer.layerList` and not already active.
fn pick_layer_if_needed(app: &Backplane, layer_id: u32) {
    let list = app.data["thread"]["viewer"]["layerList"].as_array();
    if let Some(row) = list.into_iter().flatten().find(|r| r["layer"].as_u64() == Some(layer_id as u64)) {
        if row["active"].as_bool() != Some(true) {
            let _ = app.tx.try_send(Command::Action("view-layer-pick".into(), layer_id.to_string()));
        }
    }
}

/// Copper layer IDs listed in `viewer.layerList` (e.g. F.Cu, In1.Cu..In4.Cu, B.Cu).
fn copper_layer_ids(viewer: &Value) -> Vec<u32> {
    viewer["layerList"].as_array().into_iter().flatten().filter_map(|r| {
        let name = r["name"].as_str().unwrap_or("");
        if name.ends_with(".Cu") { r["layer"].as_u64().map(|l| l as u32) } else { None }
    }).collect()
}

/// Find a layer ID by KiCad name (`"F.Cu"`, `"In2.Cu"`, `"B.Cu"`, ...) from `viewer.layerList`.
fn layer_id_by_name(viewer: &Value, name: &str) -> Option<u32> {
    viewer["layerList"].as_array().into_iter().flatten().find_map(|r| {
        (r["name"].as_str() == Some(name)).then(|| r["layer"].as_u64().map(|l| l as u32)).flatten()
    })
}

/// Called with each picture: a new focus is brought into view once its page is on show; the camera takes it when the plot of that page and sheet is drawn
/// (`take` in plotview::ensure_view). Also follows history playback steps when Follow agent is active.
pub fn tick(app: &mut Backplane) {
    let f = of(app);
    // the line under the toggle, logged when it changes (what the e2e reads: embed_follow_pane_e2e)
    { static SAID: Mutex<String> = Mutex::new(String::new()); let now = line(&f); let mut s = SAID.lock().unwrap();
      if *s != now { eprintln!("GPUI_LOG {}", serde_json::json!({"follow_line": now, "pane": f["pane"]})); *s = now; } }
    let thread = app.selected.clone();
    let follow_mode = mode();
    let active_follow = f["on"] == true && (follow_mode == Mode::Layer || f["paused"] != true);

    // Live + history playback follow: whenever a new plot frame arrives with Follow agent ON
    // (either during live edits—including script/kicad_edit writes—or during history playback),
    // detect which copper layer & bounding box changed from the previous frame.
    if active_follow {
        if let Some(cur) = app.screens.plot.frame.clone() {
            if cur.none.is_empty() && !cur.key.is_empty() {
                let prev = {
                    let mut s = SEEN.lock().unwrap();
                    let changed = s.last_step_frame.as_ref().map_or(true, |p| {
                        p.key != cur.key
                            || p.chunks.len() != cur.chunks.len()
                            || p.chunks.iter().zip(cur.chunks.iter()).any(|(a, b)| !std::sync::Arc::ptr_eq(a, b))
                    });
                    if changed {
                        let old = s.last_step_frame.replace(cur.clone());
                        Some(old)
                    } else {
                        None
                    }
                };
                if let Some(Some(prev_frame)) = prev {
                    // Only diff frames from the same file family (avoid diffing schematic vs board).
                    let same_fam = prev_frame.key.splitn(3, '|').take(2).eq(cur.key.splitn(3, '|').take(2));
                    if same_fam {
                        let viewer = &app.data["thread"]["viewer"];
                        let copper = copper_layer_ids(viewer);
                        if let Some((dom_layer, bbox)) = super::plot::changed_region(&prev_frame, &cur, &copper) {
                            if let Some(l) = dom_layer {
                                pick_layer_if_needed(app, l);
                            }
                            if follow_mode == Mode::Zoom {
                                let page = viewer["open"].as_str().unwrap_or("board");
                                let synth = serde_json::json!({"page": page, "sheet": ""});
                                app.screens.pv(0).follow_to = Some((bbox, synth));
                            }
                        }
                    }
                }
            }
        }
    } else {
        let mut s = SEEN.lock().unwrap();
        if s.last_step_frame.is_some() { s.last_step_frame = None; }
    }

    let mut s = SEEN.lock().unwrap();
    if !f.is_object() { s.pending = None; return }
    if !active_follow { s.pending = None } else { s.pause_sent = false }
    // another thread, or the first sight of one: what it already has is not replayed
    if s.thread != thread { s.thread = thread; s.seq = f["seq"].as_u64().unwrap_or(0); s.pending = None; s.last_step_frame = None; return }
    let seq = f["seq"].as_u64().unwrap_or(0);
    if seq != s.seq {
        s.seq = seq;
        if active_follow && f["focus"].is_object() { s.pending = Some((f["focus"].clone(), std::time::Instant::now())); }
    }
    let Some((focus, at)) = s.pending.clone() else { return };
    if at.elapsed() > PENDING_FOR { s.pending = None; return }
    drop(s);
    let viewer = &app.data["thread"]["viewer"];
    // If Follow agent is active and the agent edited the other document (e.g. switched from
    // schematic -> board), auto-switch the viewer once for this focus seq instead of waiting forever.
    if viewer["open"].as_str() != focus["page"].as_str() {
        let mut s = SEEN.lock().unwrap();
        if s.switch_sent_seq != s.seq {
            if let Some(page) = focus["page"].as_str().filter(|p| matches!(*p, "board" | "schematic")) {
                s.switch_sent_seq = s.seq;
                let _ = app.tx.try_send(super::viewer::view_kind(page));
            }
        }
        return
    }
    let sheet = focus["sheet"].as_str().unwrap_or("");
    if focus["page"] == "schematic" {
        let cur = viewer["key"].as_str().unwrap_or("").splitn(3, '|').nth(2).unwrap_or("");
        if cur != sheet { let _ = app.tx.try_send(Command::Action("view-sheet".into(), sheet.into())); }
    } else if focus["page"] == "board" {
        // Switch active copper layer when focus names a layer (e.g. "F.Cu", "In2.Cu", "B.Cu").
        let layer_name = focus["layer"].as_str()
            .or_else(|| focus["layers"].as_array().and_then(|a| a.first()).and_then(Value::as_str));
        if let Some(lid) = layer_name.and_then(|n| layer_id_by_name(viewer, n)) {
            pick_layer_if_needed(app, lid);
        }
    }
    if follow_mode == Mode::Zoom {
        if let Some(b) = box_um(&focus) { let pv = app.screens.pv(0); pv.follow_to = Some((b, focus.clone())); }
    }
    if focus["kind"] == "route" {
        if let Some(card) = focus["net"].as_str().filter(|n| !n.is_empty() && !n.contains([';', '\n', '\u{1}'])).and_then(|n| super::plot::card(&format!("track;net={n}"))) { super::plotview::keep_probe(app, Some(&card)); }
    }
    SEEN.lock().unwrap().pending = None;
}

/// The camera takes a waiting focus when the plot drawn is of its page (and sheet):
/// zoomed smoothly onto its box (no closer than 8x fit), with deadband hysteresis so playback
/// doesn't jerk if the changed region is already comfortably inside the current viewport.
pub fn take(pv: &mut PlotView, frame_key: &str, w: f32, h: f32) {
    let Some((b, focus)) = pv.follow_to.clone() else { return };
    if mode() == Mode::Layer { pv.follow_to = None; return }
    if !key_fits(frame_key, &focus) { return }
    pv.follow_to = None;
    let (cw, ch) = (w.max(10.), h.max(10.));
    let mut target = super::plot::View::fit(b, cw, ch);
    if pv.fitted > 0. { target.scale = target.scale.min(pv.fitted * 8.); }
    if let Some(cur) = pv.view {
        // Compute current visible world bounds; if the changed box already sits comfortably
        // inside the viewport and zoom is within 1.8x, keep the camera steady (zero jerk!).
        let inv = 1.0 / cur.scale.max(1e-6);
        let half_w = cw * 0.5 * inv;
        let half_h = ch * 0.5 * inv;
        let vx0 = cur.cx - half_w;
        let vx1 = cur.cx + half_w;
        let vy0 = cur.cy - half_h;
        let vy1 = cur.cy + half_h;
        let mx = half_w * 0.16;
        let my = half_h * 0.16;
        let inside = b[0] >= vx0 + mx && b[2] <= vx1 - mx && b[1] >= vy0 + my && b[3] <= vy1 - my;
        let ratio = (target.scale / cur.scale.max(1e-6)).max(cur.scale / target.scale.max(1e-6));
        if inside && ratio < 1.8 {
            return;
        }
        // Smooth exponential blend toward target center & scale so consecutive steps glide.
        let alpha = 0.45_f32;
        target = super::plot::View {
            cx: cur.cx + (target.cx - cur.cx) * alpha,
            cy: cur.cy + (target.cy - cur.cy) * alpha,
            scale: cur.scale + (target.scale - cur.scale) * alpha,
        };
    }
    pv.view = Some(target); pv.touched = true;
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test] fn a_persons_pan_pauses_following_once_and_only_while_it_follows() {
        let mut pv = PlotView::default();
        let on = json!({"on": true, "paused": false, "seq": 3});
        assert!(hand(&mut pv, &json!({"on": false})).is_none(), "not following: nothing to pause");
        let c = hand(&mut pv, &on);
        assert!(matches!(c, Some(Command::Action(ref a, ref v)) if a == "follow" && v == "pause"), "following: a hand pauses it");
        assert!(hand(&mut pv, &on).is_none(), "the pause is sent once, not at every mouse move");
        assert_eq!(pv.hands, 3);
        SEEN.lock().unwrap().pause_sent = false;
        assert!(hand(&mut pv, &json!({"on": true, "paused": true})).is_none(), "already paused");
        SEEN.lock().unwrap().pause_sent = false;
    }
    #[test] fn the_line_says_what_is_followed_and_when_it_is_paused() {
        assert_eq!(line(&json!({"on": false})), "");
        assert_eq!(line(&json!({"on": true, "paused": true})), t("gpui.follow.paused"));
        let f = json!({"on": true, "paused": false, "focus": {"page": "board", "kind": "route", "net": "+3V3", "refs": ["U5"]}});
        assert_eq!(line(&f), "Following: Board · routed +3V3 near U5");
        let s = json!({"on": true, "focus": {"page": "schematic", "kind": "edit", "refs": ["R1", "C2"]}});
        assert_eq!(line(&s), "Following: Schematic · edited R1, C2");
        let held = json!({"on": true, "pane": "held", "focus": {"page": "board", "kind": "edit", "refs": ["U5"]}});
        assert_eq!(line(&held), "Following: Board · waiting while you have something selected", "the embedded KiCad holds it for the person");
        let elsewhere = json!({"on": true, "pane": "elsewhere", "focus": {"page": "board", "kind": "edit", "refs": ["U5"]}});
        assert_eq!(line(&elsewhere), "Following: Board · edited U5", "an edit in the frame not on show: the line says where");
    }
    #[test] fn a_focus_is_taken_by_the_plot_of_its_page_and_sheet_only() {
        let focus = json!({"page": "schematic", "sheet": "/p/sub.kicad_sch", "box": [0.0, 0.0, 10.0, 10.0]});
        let mut pv = PlotView::default(); pv.follow_to = Some((box_um(&focus).unwrap(), focus.clone()));
        take(&mut pv, "1|/p|", 800., 600.); assert!(pv.view.is_none(), "the root sheet is not that sheet");
        take(&mut pv, "0|/p|", 800., 600.); assert!(pv.view.is_none(), "nor the board");
        take(&mut pv, "1|/p|/p/sub.kicad_sch", 800., 600.);
        let v = pv.view.expect("the sheet's plot"); assert!(pv.touched && pv.follow_to.is_none());
        assert_eq!((v.cx, v.cy), (5000., 5000.));
    }
}
