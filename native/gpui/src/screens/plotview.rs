//! The board / schematic canvas: the hub's plot chunks (screens::plot) painted as paths with pan (drag) and zoom (wheel).
//! One path per chunk (strokes as line subpaths of the chunk's stroke width, fills as closed polygons), coloured and faded
//! as the hub says, culled to the viewport. Which chunks, their order and colours are the hub's; the view is only a camera.
use super::plot::{Chunk, Frame, View};
use crate::{hub::Command, theme, Backplane};
use gpui::{prelude::*, *};
use crate::mouse::{Action, Scroll};

/// Deferred right-click context menu waiting on the hub's `kicad.info` card (~10 ms) for an unselected board/schematic piece.
#[derive(Clone, Debug)]
pub struct PendingCtx {
    pub at: Point<Pixels>,
    pub is_schematic: bool,
    pub file: String,
    /// the plot's key (`0|root|path`): what an Optimize tracks names to the hub
    pub key: String,
    pub click_mm: (f32, f32),
    pub view_mm: [f32; 4],
    pub pick: super::plot::Pick,
}

#[derive(Default)]
pub struct PlotView {
    pub markup: super::redline::State,
    pub presented: u64,
    pub view: Option<View>, pub fitted: f32, pub key: String, pub drag: Option<(f32, f32)>, /** what the drag now held does (the table's), and the button that holds it */ pub drag_act: Option<Action>, pub drag_btn: Option<MouseButton>,
    /// The canvas size the camera was fitted to, and whether the person has moved it since: an untouched camera is fitted again when the canvas turns out bigger or smaller than first assumed.
    pub fit_wh: (f32, f32), pub touched: bool,
    /// The canvas's last painted bounds (window pixels), for the pointer.
    pub bounds: Option<Bounds<Pixels>>,
    /// The Layers menu is open; the focus key as the person reads it, for its tooltip.
    pub layers_open: bool, pub layers_key: String,
    /// The layers the plot on show has, a bit each, for the hub (viewers::layers::present_bits).
    pub present: u32,
    /// CPU ms of the last canvas paints (bounded), for the e2e `plot_paint` metric.
    pub paint_ms: Vec<f32>,
    /// Where those paints go (ms per paint): the segment/polygon loop (culling + path building), lyon's tessellation (`PathBuilder::build`), and `paint_path` (submission).
    pub split: Vec<[f32; 3]>,
    /// Timing is on only when a script drives the client (the e2e metrics); a production paint takes no timestamps.
    pub measure: bool,
    /// The Layers panel's scroll state and, for the e2e `layers` step, a smaller height cap (px) so a short list scrolls too.
    pub layers_scroll: ScrollHandle, pub layers_cap: Option<f32>,
    /// Where the left button went down (a click is a press and release within 4 px); the piece last tapped (drawn lit) and the card the hub's info made of it.
    /// The Sheets menu is open (a schematic with more than one sheet).
    pub sheets_open: bool,
    /// Its search, highlighted row and scroll (screens::sheets).
    pub sheets: super::sheets::SheetsUi,
    /// Compare / History: the menu is open (1 compare, 2 history); the comparison on show (screens::histbar).
    pub menu: u8, pub compare: Option<super::histbar::Cmp>, pub hist: super::histbar::Hist,
    /// Pieces a cross-probe lights (chunk index, piece info index), and the canvas's focus for the keys.
    pub lit: Vec<(usize, usize)>, pub focus: Option<FocusHandle>,
    pub down: Option<(f32, f32)>, pub rdown: Option<(f32, f32)>, pub picked: Option<super::plot::Pick>, pub card: Option<super::plot::Card>,
    pub pending_ctx: Option<PendingCtx>,
    /// The plot as last tessellated, per chunk, and what it was made from: a paint of the same chunks at the same zoom and canvas size
    /// composites these again in the layers' order (a layer toggle) instead of tessellating every chunk (tens of ms on a real board) for a
    /// frame that only turned layers on or off, moved the plot (a drag) or dimmed one. `tess_ahead`: the plot is being tessellated around
    /// the camera off the window's thread.
    pub tess: Option<Geo>, pub tess_ahead: std::rc::Rc<std::cell::Cell<bool>>,
    /// The paint list last composited from `tess`, and the order it was composited for: a paint of the same layers submits these again,
    /// moved to where the camera is now, instead of walking the chunks once more.
    pub flat: Option<(Vec<(usize, u32)>, std::rc::Rc<Vec<(std::sync::Arc<Vec<Path<Pixels>>>, Hsla)>>)>,
    /// What the probe lights, tessellated for that exact camera and those lit pieces (a hash of `lit`), and the chunk membership of the order it was lit under.
    pub lit_tess: Option<(TessKey, u64, u64, std::rc::Rc<Vec<(Path<Pixels>, Hsla)>>)>,
    /// The search field while the Mech part picker is open.
    pub part_search: Option<Entity<super::composer::Composer>>,
    /// The Mech picker's folded groups (Exports, Build outputs) opened this session, by heading.
    pub shelf_owner: String,
    pub shelf: std::collections::BTreeMap<String,bool>,
    pub mech_all: bool,
    pub mech_opened: std::collections::HashSet<String>,
    /// The Mech file's "In this assembly / Used in" list is open.
    pub mech_refs_open: bool,
    /// The file the list was opened on: another file on show closes it.
    pub mech_refs_rel: String,
    /// The Boards menu (viewers::boards), held on the Board/Schematic page's camera for every page that shows it.
    pub boards: crate::viewers::boards::BoardsUi,
    /// The hub's probe this canvas last lit, with the source it was lit on ("<key>\u{1}<info>"): another source or another probe lights it again.
    pub probe_at: String,
    /// Follow agent: how many times a person's hand moved this canvas (screens::follow), and the focus the camera takes once its plot is drawn.
    pub hands: u32, pub follow_to: Option<([f32; 4], serde_json::Value)>,
    /// Per-window loading elapsed-time clock (scoped to this Backplane entity, never thread-local).
    pub loading: super::panestate::LoadingClock,
    /// Last Retry press time on this window (enforces the 1 s client cooldown).
    pub last_retry: Option<std::time::Instant>,
}

/// What the plot's geometry depends on: the frame's chunks (by identity), the zoom and the canvas's size; and where it was made: the
/// camera's centre and the canvas's corner (`at`), and how far past the canvas its paths reach (`pad`, px). Not the layers: which chunks
/// show, in which order, at which fade is the paint's business (`flat`), so a layer toggle re-composites and tessellates nothing.
#[derive(Clone, PartialEq, Debug)]
pub struct TessKey { chunks: Vec<usize>, scale: u32, size: [u32; 2], at: [f32; 4], pad: f32 }
impl TessKey {
    pub fn of(chunks: &[std::sync::Arc<Chunk>], v: &View, b: Bounds<Pixels>, pad: f32) -> TessKey {
        TessKey { chunks: chunks.iter().map(|c| std::sync::Arc::as_ptr(c) as usize).collect(), scale: v.scale.to_bits(),
            size: [f32::from(b.size.width).to_bits(), f32::from(b.size.height).to_bits()], at: [v.cx, v.cy, f32::from(b.origin.x), f32::from(b.origin.y)], pad }
    }
    /// The same plot drawn the same way (chunks, zoom, canvas size): only where the camera and the canvas are may differ.
    pub fn same_plot(&self, o: &TessKey) -> bool { self.chunks == o.chunks && self.scale == o.scale && self.size == o.size }
    /// The same zoom and canvas size (the plot's chunks may have changed since: a re-plot): what a kept chunk's paths still serve.
    pub fn same_view(&self, o: &TessKey) -> bool { self.scale == o.scale && self.size == o.size }
    /// How far (px) the paths made for `self` are moved to be the paint `now` asks for, or None when they cannot be: another zoom or canvas
    /// size, or the camera has gone further than they reach past the canvas. Says nothing about the chunks: a re-plot keeps the ones it did
    /// not change (`Geo::renew`).
    pub fn shifted(&self, now: &TessKey) -> Option<(f32, f32)> {
        if !self.same_view(now) { return None }
        let s = f32::from_bits(self.scale);
        let d = ((self.at[0] - now.at[0]) * s + now.at[2] - self.at[2], (self.at[1] - now.at[1]) * s + now.at[3] - self.at[3]);
        (d.0.abs() <= self.pad && d.1.abs() <= self.pad).then_some(d)
    }
    /// How far the paths made for this exact plot are moved to be the paint `now` asks for, or None when they cannot be.
    pub fn moved(&self, now: &TessKey) -> Option<(f32, f32)> { if self.same_plot(now) { self.shifted(now) } else { None } }
}
/// The plot's geometry at one camera, one chunk at a time: chunk `i`'s paths (its colour unfaded; the fade is applied when the paint list is
/// composited) and whether any of it was culled for lying outside the canvas and the `pad`. A chunk with nothing to draw is `None`.
/// `_src` keeps the source `Arc<Chunk>` allocations alive while `Geo` is held so `TessKey.chunks` pointer identities cannot be reused (ABA).
/// (`Arc`: the background tessellation hands the geometry to the window's thread.)
#[derive(Clone)]
pub struct Geo { pub key: TessKey, pub chunks: Vec<Option<(std::sync::Arc<Vec<Path<Pixels>>>, Hsla, bool)>>, pub culled: bool, _src: Vec<std::sync::Arc<Chunk>> }
/// Persistent worker pool for parallel chunk tessellation: spawns threads once for the lifetime of the
/// process (zero per-frame OS thread creation overhead during rapid wheel/pinch zoom).
struct TessPool {
    tx: std::sync::mpsc::Sender<Box<dyn FnOnce() + Send>>,
    workers: usize,
}
impl TessPool {
    fn get() -> &'static TessPool {
        static POOL: std::sync::OnceLock<TessPool> = std::sync::OnceLock::new();
        POOL.get_or_init(|| {
            let workers = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1).clamp(1, 6);
            let (tx, rx) = std::sync::mpsc::channel::<Box<dyn FnOnce() + Send>>();
            let rx = std::sync::Arc::new(std::sync::Mutex::new(rx));
            for i in 0..workers {
                let rx = rx.clone();
                let _ = std::thread::Builder::new().name(format!("plot-tess-{i}")).spawn(move || {
                    while let Ok(job) = rx.lock().unwrap().recv() {
                        job();
                    }
                });
            }
            TessPool { tx, workers }
        })
    }
}

impl Geo {
    /// Every chunk of the plot as paths, in the frame's chunk order (the paint walks them in the layers' order), culled to the canvas and
    /// `pad` px around it. Decoded stroke chunks sharing `(layer, color, alpha, own, r)` (the 16 `plotgen` hash buckets) are chained
    /// across buckets so connected KiCad track bends and silkscreen corners form single `lyon` `LineJoin::Round` subpaths with zero
    /// double-alpha cap overlap and up to 16x fewer draw calls.
    fn tessellate(chunks: &[std::sync::Arc<Chunk>], v: &View, o: Point<Pixels>, w: f32, h: f32, pad: f32, mut sp: Option<&mut [f32; 3]>) -> Geo {
        let key = TessKey::of(chunks, v, Bounds::new(o, size(px(w), px(h))), pad);
        // Group decoded stroke-only chunks by (layer, color, alpha, own, r) to chain segments across plotgen's 16 hash buckets,
        // and decoded fill-only chunks by (layer, color, alpha, own) so overlapping pads, teardrops, and pours on the same
        // translucent copper layer tessellate as one non-overlapping union with zero double-alpha seams.
        type StrokeKey = (u32, u32, u32, bool, u32);
        type FillKey = (u32, u32, u32, bool);
        let mut stroke_groups: std::collections::HashMap<StrokeKey, Vec<usize>> = std::collections::HashMap::new();
        let mut fill_groups: std::collections::HashMap<FillKey, Vec<usize>> = std::collections::HashMap::new();
        for (i, c) in chunks.iter().enumerate() {
            if !c.caps.is_empty() && c.polys.is_empty() && !c.pieces.is_empty() {
                stroke_groups.entry((c.layer, c.color, c.alpha.to_bits(), c.own, c.r.to_bits())).or_default().push(i);
            } else if c.caps.is_empty() && !c.polys.is_empty() && !c.pieces.is_empty() {
                fill_groups.entry((c.layer, c.color, c.alpha.to_bits(), c.own)).or_default().push(i);
            }
        }
        // Build work items: each item outputs into `slot_idx` (and marks sibling buckets as merged/None).
        let mut merged_skip = vec![false; chunks.len()];
        let mut jobs: Vec<(usize, Vec<usize>)> = Vec::with_capacity(chunks.len());
        for (i, c) in chunks.iter().enumerate() {
            if merged_skip[i] { continue; }
            if !c.caps.is_empty() && c.polys.is_empty() && !c.pieces.is_empty() {
                let bk = (c.layer, c.color, c.alpha.to_bits(), c.own, c.r.to_bits());
                if let Some(idxs) = stroke_groups.get(&bk) {
                    if idxs.len() > 1 && idxs[0] == i {
                        for &sib in &idxs[1..] { merged_skip[sib] = true; }
                        jobs.push((i, idxs.clone()));
                        continue;
                    }
                }
            } else if c.caps.is_empty() && !c.polys.is_empty() && !c.pieces.is_empty() {
                let fk = (c.layer, c.color, c.alpha.to_bits(), c.own);
                if let Some(idxs) = fill_groups.get(&fk) {
                    if idxs.len() > 1 && idxs[0] == i {
                        for &sib in &idxs[1..] { merged_skip[sib] = true; }
                        jobs.push((i, idxs.clone()));
                        continue;
                    }
                }
            }
            jobs.push((i, vec![i]));
        }

        let run_job = |idxs: &[usize], v_c: &View, sp_local: Option<&mut [f32; 3]>| -> (Option<(std::sync::Arc<Vec<Path<Pixels>>>, Hsla, bool)>, bool) {
            if idxs.len() == 1 {
                let c = &chunks[idxs[0]];
                let (paths, out) = chunk_paths(c, v_c, o, w, h, pad, sp_local);
                ((!paths.is_empty()).then(|| (std::sync::Arc::new(paths), color(c, 1.0), out)), out)
            } else {
                let group_cs: Vec<&Chunk> = idxs.iter().map(|&idx| chunks[idx].as_ref()).collect();
                let (paths, out) = if group_cs[0].caps.is_empty() {
                    merged_fill_paths(&group_cs, v_c, o, w, h, pad, sp_local)
                } else {
                    merged_stroke_paths(&group_cs, v_c, o, w, h, pad, sp_local)
                };
                ((!paths.is_empty()).then(|| (std::sync::Arc::new(paths), color(group_cs[0], 1.0), out)), out)
            }
        };

        let mut per: Vec<Option<(std::sync::Arc<Vec<Path<Pixels>>>, Hsla, bool)>> = vec![None; chunks.len()];
        let mut culled = false;
        let pool = TessPool::get();
        if pool.workers > 1 && jobs.len() >= 8 {
            let n_jobs = pool.workers.min(jobs.len());
            let step = (jobs.len() + n_jobs - 1) / n_jobs;
            let measure = sp.is_some();
            let (done_tx, done_rx) = std::sync::mpsc::channel::<(Vec<(usize, Option<(std::sync::Arc<Vec<Path<Pixels>>>, Hsla, bool)>, bool)>, [f32; 3])>();
            let mut dispatched = 0usize;
            let v_copy = *v;
            for slice in jobs.chunks(step) {
                let batch: Vec<(usize, Vec<std::sync::Arc<Chunk>>)> = slice.iter().map(|(slot, idxs)| (*slot, idxs.iter().map(|&k| chunks[k].clone()).collect())).collect();
                let dtx = done_tx.clone();
                let job = Box::new(move || {
                    let mut local_sp = [0f32; 3];
                    let res = batch.into_iter().map(|(slot, cs)| {
                        let (paths, out) = if cs.len() == 1 {
                            chunk_paths(&cs[0], &v_copy, o, w, h, pad, measure.then_some(&mut local_sp))
                        } else {
                            let refs: Vec<&Chunk> = cs.iter().map(|c| c.as_ref()).collect();
                            if refs[0].caps.is_empty() {
                                merged_fill_paths(&refs, &v_copy, o, w, h, pad, measure.then_some(&mut local_sp))
                            } else {
                                merged_stroke_paths(&refs, &v_copy, o, w, h, pad, measure.then_some(&mut local_sp))
                            }
                        };
                        (slot, (!paths.is_empty()).then(|| (std::sync::Arc::new(paths), color(&cs[0], 1.0), out)), out)
                    }).collect::<Vec<_>>();
                    let _ = dtx.send((res, local_sp));
                });
                if pool.tx.send(job).is_ok() { dispatched += 1; }
            }
            drop(done_tx);
            for _ in 0..dispatched {
                if let Ok((res, lsp)) = done_rx.recv() {
                    if let Some(sp) = sp.as_deref_mut() { sp[0] += lsp[0]; sp[1] += lsp[1]; sp[2] += lsp[2]; }
                    for (slot, entry, out) in res {
                        culled |= out;
                        per[slot] = entry;
                    }
                }
            }
            return Geo { key, chunks: per, culled, _src: chunks.to_vec() };
        }
        for (slot, idxs) in &jobs {
            let (entry, out) = run_job(idxs, v, sp.as_deref_mut());
            culled |= out;
            per[*slot] = entry;
        }
        Geo { key, chunks: per, culled, _src: chunks.to_vec() }
    }
    /// The plot's geometry for the camera `now` asks for, keeping what `prev` made for the chunks the frame did not change: a re-plot after a
    /// save changes one or two of them, and only those are made again. The kept paths are of `prev`'s camera, so the made ones are too, and the
    /// paint still moves the whole plot by one offset. A zoom, a resize, or a camera past what the kept paths reach makes the whole plot again.
    /// Answers the geometry and how many chunks were made.
    fn renew(prev: Option<&Geo>, chunks: &[std::sync::Arc<Chunk>], v: &View, o: Point<Pixels>, w: f32, h: f32, pad: f32, mut sp: Option<&mut [f32; 3]>) -> (Geo, usize) {
        let now = TessKey::of(chunks, v, Bounds::new(o, size(px(w), px(h))), pad);
        let Some((prev, shift)) = prev.and_then(|p| p.key.shifted(&now).map(|d| (p, d.0.abs().max(d.1.abs())))) else { return (Self::tessellate(chunks, v, o, w, h, pad, sp), chunks.len()) };
        // where the kept paths were made: a chunk made again is made there, so the whole plot moves together; its culling pad around `v0`
        // reaches past the shift to cover `v` and `pad`, so a re-plot while panned neither clips the new chunk nor loses its offset
        let v0 = View { cx: prev.key.at[0], cy: prev.key.at[1], scale: f32::from_bits(prev.key.scale) };
        let o0 = point(px(prev.key.at[2]), px(prev.key.at[3]));
        let (w0, h0) = (f32::from_bits(prev.key.size[0]), f32::from_bits(prev.key.size[1]));
        let eff_pad = pad + shift;
        let ids: std::collections::HashMap<usize, usize> = prev.key.chunks.iter().enumerate().map(|(j, id)| (*id, j)).collect();
        // Mirror `tessellate`'s bucket grouping so merged stroke/fill groups stay merged across live replots.
        type StrokeKey = (u32, u32, u32, bool, u32);
        type FillKey = (u32, u32, u32, bool);
        let mut stroke_groups: std::collections::HashMap<StrokeKey, Vec<usize>> = std::collections::HashMap::new();
        let mut fill_groups: std::collections::HashMap<FillKey, Vec<usize>> = std::collections::HashMap::new();
        for (i, c) in chunks.iter().enumerate() {
            if !c.caps.is_empty() && c.polys.is_empty() && !c.pieces.is_empty() {
                stroke_groups.entry((c.layer, c.color, c.alpha.to_bits(), c.own, c.r.to_bits())).or_default().push(i);
            } else if c.caps.is_empty() && !c.polys.is_empty() && !c.pieces.is_empty() {
                fill_groups.entry((c.layer, c.color, c.alpha.to_bits(), c.own)).or_default().push(i);
            }
        }
        let mut per: Vec<Option<(std::sync::Arc<Vec<Path<Pixels>>>, Hsla, bool)>> = vec![None; chunks.len()];
        let mut merged_skip = vec![false; chunks.len()];
        let mut culled = false; let mut made = 0;
        for (i, c) in chunks.iter().enumerate() {
            if merged_skip[i] { continue; }
            let group_idxs: Option<&Vec<usize>> = if !c.caps.is_empty() && c.polys.is_empty() && !c.pieces.is_empty() {
                stroke_groups.get(&(c.layer, c.color, c.alpha.to_bits(), c.own, c.r.to_bits())).filter(|v| v.len() > 1 && v[0] == i)
            } else if c.caps.is_empty() && !c.polys.is_empty() && !c.pieces.is_empty() {
                fill_groups.get(&(c.layer, c.color, c.alpha.to_bits(), c.own)).filter(|v| v.len() > 1 && v[0] == i)
            } else { None };
            if let Some(idxs) = group_idxs {
                for &sib in &idxs[1..] { merged_skip[sib] = true; }
                let all_kept = idxs.iter().all(|&k| ids.contains_key(&(std::sync::Arc::as_ptr(&chunks[k]) as usize)));
                let keep = if all_kept {
                    ids.get(&(std::sync::Arc::as_ptr(c) as usize)).and_then(|j| prev.chunks.get(*j)).and_then(|e| e.as_ref()).filter(|e| !e.2)
                } else { None };
                match keep {
                    Some((paths, col, _)) => per[i] = Some((paths.clone(), *col, false)),
                    None => {
                        made += idxs.len();
                        let refs: Vec<&Chunk> = idxs.iter().map(|&k| chunks[k].as_ref()).collect();
                        let (paths, out) = if c.caps.is_empty() {
                            merged_fill_paths(&refs, &v0, o0, w0, h0, eff_pad, sp.as_deref_mut())
                        } else {
                            merged_stroke_paths(&refs, &v0, o0, w0, h0, eff_pad, sp.as_deref_mut())
                        };
                        culled |= out;
                        per[i] = (!paths.is_empty()).then(|| (std::sync::Arc::new(paths), color(c, 1.0), out));
                    }
                }
                continue;
            }
            // a kept chunk must be whole: one that was culled has paths only of what the old canvas and pad covered
            let keep = ids.get(&(std::sync::Arc::as_ptr(c) as usize)).and_then(|j| prev.chunks.get(*j)).and_then(|e| e.as_ref()).filter(|e| !e.2);
            match keep {
                Some((paths, col, _)) => per[i] = Some((paths.clone(), *col, false)),
                None => {
                    made += 1;
                    let (paths, out) = chunk_paths(c, &v0, o0, w0, h0, eff_pad, sp.as_deref_mut());
                    culled |= out;
                    per[i] = (!paths.is_empty()).then(|| (std::sync::Arc::new(paths), color(c, 1.0), out));
                }
            }
        }
        (Geo { key: TessKey { chunks: now.chunks, scale: prev.key.scale, size: prev.key.size, at: prev.key.at, pad: eff_pad }, chunks: per, culled, _src: chunks.to_vec() }, made)
    }
}
/// The paint list for one layers' order: each shown chunk's paths with its fade applied, in the order (and last the lifted layer) the hub
/// decided. Shares the geometry (`Arc`), so compositing a layer toggle copies no paths.
#[cfg_attr(not(test), allow(dead_code))]
fn composite(geo: &Geo, order: &[(usize, f32)]) -> Vec<(std::sync::Arc<Vec<Path<Pixels>>>, Hsla)> {
    order.iter().filter_map(|&(i, factor)| {
        let (paths, base, _) = geo.chunks.get(i).cloned().flatten()?;
        Some((paths, Hsla { a: base.a * factor, ..base }))
    }).collect()
}
fn composite_themed(geo: &Geo, order: &[(usize, f32)], chunks: &[std::sync::Arc<Chunk>], frame_key: &str, light: bool) -> Vec<(std::sync::Arc<Vec<Path<Pixels>>>, Hsla)> {
    order.iter().filter_map(|&(i, factor)| {
        let (paths, base, _) = geo.chunks.get(i).cloned().flatten()?;
        let col = chunks.get(i).map_or(Hsla { a: base.a * factor, ..base }, |c| {
            crate::viewers::ae_theme::chunk_color(light, frame_key, c.layer, c.color, c.alpha, c.own, factor)
        });
        Some((paths, col))
    }).collect()
}
/// How far past the canvas (px, each side) the plot is tessellated off the window's thread: a drag moves those paths until the camera has
/// gone half of it, then the plot around the camera is made again, off the thread too.
pub fn tess_pad(w: f32, h: f32) -> f32 { (w.max(h) * 0.5).clamp(200., 1200.) }
/// The plot tessellated around where the camera is now, off the window's thread (one at a time): the paints that follow move its paths
/// (`TessKey::moved`) instead of making them, so a drag costs the window's thread no tessellation. The chunks the plot on show already has
/// are kept, not made again: a re-plot costs only what it changed.
fn tess_ahead(this: &Entity<Backplane>, cx: &mut App, slot: usize, chunks: &[std::sync::Arc<Chunk>], v: View, b: Bounds<Pixels>) {
    this.update(cx, |app, cx| {
        let pv = app.screens.pv(slot);
        let running = pv.tess_ahead.clone();
        if running.replace(true) { return }
        let source = pv.key.clone();
        let (w, h) = (f32::from(b.size.width), f32::from(b.size.height));
        let pad = tess_pad(w, h);
        let chunks = chunks.to_vec();
        // the plot on show is kept only if it was made at this very camera: a drag further must re-centre (that is what this pass is for),
        // while a re-plot, whose camera did not move, has only the chunks it changed made again
        let here = TessKey::of(&chunks, &v, b, pad);
        let kept = pv.tess.clone().filter(|g| g.key.shifted(&here) == Some((0.0, 0.0)));
        let owner = app.screens.plots.owner.clone();
        cx.spawn(async move |weak, cx| {
            let (geo, _) = cx.background_executor().spawn(async move { Geo::renew(kept.as_ref(), &chunks, &v, b.origin, w, h, pad, None) }).await;
            let mut geo = geo; if !geo.culled { geo.key.pad = f32::INFINITY; }
            let _ = weak.update(cx, |app, cx| {
                if !finish_tess(&running, app.screens.plots.owner == owner && app.screens.plots[slot].key == source) { return }
                let pv = app.screens.pv(slot);
                // (a zoom, canvas or re-plot that changed meanwhile: this geometry is of the old one, and the paint on show keeps its own)
                if pv.tess.as_ref().map_or(true, |t| t.key.same_plot(&geo.key)) { pv.tess = Some(geo); pv.flat = None; cx.notify(); }
            });
        }).detach();
    });
}

fn finish_tess(running: &std::cell::Cell<bool>, current: bool) -> bool {
    running.set(false);
    current
}

fn color(c: &Chunk, factor: f32) -> Hsla { let mut r = rgb(c.color); r.a = c.alpha * factor; r.into() }

/// Adaptive circle segment count for screen-space radius `rpx` (chord error <= 0.2 px, 10..=128 segments)
/// so round pads, vias, and drill holes stay razor-smooth even at extreme deep zoom.
pub fn circle_segments(rpx: f32) -> usize {
    if rpx <= 1.0 { return 10; }
    let cos_a = (1.0 - (0.2 / rpx).min(0.5)).clamp(-1.0, 1.0);
    ((std::f32::consts::PI / cos_a.acos()).ceil() as usize).clamp(12, 128)
}

/// Liang-Barsky 2D segment clip against `[x0, x1] x [y0, y1]` in f64 precision. Keeps off-screen coordinates
/// bounded at extreme deep zoom (zero f32 cancellation on 10^6 px spans) and rejects diagonal misses.
pub fn clip_segment(a: (f32, f32), b: (f32, f32), x0: f32, y0: f32, x1: f32, y1: f32) -> Option<((f32, f32), (f32, f32))> {
    let (ax, ay, bx, by) = (a.0 as f64, a.1 as f64, b.0 as f64, b.1 as f64);
    let (dx, dy) = (bx - ax, by - ay);
    let mut t0 = 0.0f64;
    let mut t1 = 1.0f64;
    for (p, q) in [(-dx, ax - x0 as f64), (dx, x1 as f64 - ax), (-dy, ay - y0 as f64), (dy, y1 as f64 - ay)] {
        if p == 0.0 {
            if q < 0.0 { return None; }
        } else {
            let r = q / p;
            if p < 0.0 {
                if r > t1 { return None; }
                if r > t0 { t0 = r; }
            } else {
                if r < t0 { return None; }
                if r < t1 { t1 = r; }
            }
        }
    }
    Some((((ax + t0 * dx) as f32, (ay + t0 * dy) as f32), ((ax + t1 * dx) as f32, (ay + t1 * dy) as f32)))
}

/// Chain unordered stroke polylines (both 2-point KiCad `(segment ...)` / `(fp_line ...)` and multi-point `(arc ...)`
/// pieces, sorted across `plotgen`'s 16 UUID hash buckets) by matching shared start/end endpoints (in micrometres,
/// reversing polylines when needed) into maximal continuous polylines. Feeding chained polylines to `lyon::StrokeTessellator`
/// with `LineJoin::Round` eliminates overlapping round-cap double-alpha discs at segment-to-segment AND segment-to-arc bends.
pub fn chain_stroke_polylines(polys: &[Vec<(f32, f32)>]) -> Vec<Vec<(f32, f32)>> {
    if polys.is_empty() { return Vec::new(); }
    let key = |p: (f32, f32)| -> (i32, i32) { (p.0.round() as i32, p.1.round() as i32) };
    let mut adj: std::collections::HashMap<(i32, i32), Vec<(usize, bool)>> = std::collections::HashMap::with_capacity(polys.len() * 2);
    for (i, pl) in polys.iter().enumerate() {
        if pl.len() < 2 { continue; }
        adj.entry(key(*pl.first().unwrap())).or_default().push((i, false)); // false => forward
        adj.entry(key(*pl.last().unwrap())).or_default().push((i, true));   // true  => reversed
    }
    let mut used = vec![false; polys.len()];
    let mut chains = Vec::new();
    for start in 0..polys.len() {
        if used[start] || polys[start].len() < 2 { continue; }
        used[start] = true;
        let mut chain: std::collections::VecDeque<(f32, f32)> = polys[start].iter().copied().collect();
        // Extend forward from back
        loop {
            let k = key(*chain.back().unwrap());
            let next = adj.get(&k).and_then(|list| list.iter().copied().find(|&(idx, _)| !used[idx]));
            let Some((idx, rev)) = next else { break; };
            used[idx] = true;
            let pl = &polys[idx];
            if rev {
                for &pt in pl.iter().rev().skip(1) { chain.push_back(pt); }
            } else {
                for &pt in pl.iter().skip(1) { chain.push_back(pt); }
            }
        }
        // Extend backward from front
        loop {
            let k = key(*chain.front().unwrap());
            let next = adj.get(&k).and_then(|list| list.iter().copied().find(|&(idx, _)| !used[idx]));
            let Some((idx, rev)) = next else { break; };
            used[idx] = true;
            let pl = &polys[idx];
            if rev {
                // pl ends at chain.front(), so prepend pl[0..len-1] in reverse order
                for &pt in pl.iter().rev().skip(1) { chain.push_front(pt); }
            } else {
                // pl starts at chain.front(), so prepend pl[1..len]
                for &pt in pl.iter().skip(1) { chain.push_front(pt); }
            }
        }
        chains.push(chain.into_iter().collect());
    }
    chains
}

/// Sutherland-Hodgman 2D polygon clip against `[x0, x1] x [y0, y1]` in f64 precision.
/// Keeps oversized copper pours bounded at 200x deep zoom so `lyon` fill tessellation never sees ±200,000 px coordinates.
pub fn clip_polygon(pts: &[(f32, f32)], x0: f32, y0: f32, x1: f32, y1: f32, out: &mut Vec<(f32, f32)>) {
    let mut cur: Vec<(f64, f64)> = pts.iter().map(|&(x, y)| (x as f64, y as f64)).collect();
    let mut next: Vec<(f64, f64)> = Vec::with_capacity(cur.len() + 8);
    let (bx0, by0, bx1, by1) = (x0 as f64, y0 as f64, x1 as f64, y1 as f64);
    for edge in 0..4u8 {
        next.clear();
        if cur.len() < 3 { break; }
        let inside = |p: (f64, f64)| -> bool {
            match edge { 0 => p.0 >= bx0, 1 => p.0 <= bx1, 2 => p.1 >= by0, _ => p.1 <= by1 }
        };
        let intersect = |a: (f64, f64), b: (f64, f64)| -> (f64, f64) {
            match edge {
                0 => { let t = (bx0 - a.0) / (b.0 - a.0); (bx0, a.1 + t * (b.1 - a.1)) }
                1 => { let t = (bx1 - a.0) / (b.0 - a.0); (bx1, a.1 + t * (b.1 - a.1)) }
                2 => { let t = (by0 - a.1) / (b.1 - a.1); (a.0 + t * (b.0 - a.0), by0) }
                _ => { let t = (by1 - a.1) / (b.1 - a.1); (a.0 + t * (b.0 - a.0), by1) }
            }
        };
        let mut s = *cur.last().unwrap();
        let mut s_in = inside(s);
        for &e in &cur {
            let e_in = inside(e);
            if e_in {
                if !s_in { next.push(intersect(s, e)); }
                next.push(e);
            } else if s_in {
                next.push(intersect(s, e));
            }
            s = e;
            s_in = e_in;
        }
        std::mem::swap(&mut cur, &mut next);
    }
    out.clear();
    out.extend(cur.into_iter().map(|(x, y)| (x as f32, y as f32)));
}

/// Tessellate a group of stroke chunks sharing `(layer, color, alpha, own, r)` (plotgen's 16 hash buckets)
/// by chaining connected 2-point segments across ALL buckets into continuous `lyon` `LineJoin::Round` polylines.
fn merged_stroke_paths(cs: &[&Chunk], v: &View, o: Point<Pixels>, w: f32, h: f32, pad: f32, mut sp: Option<&mut [f32; 3]>) -> (Vec<Path<Pixels>>, bool) {
    let mut out = Vec::new();
    let mut culled = false;
    let Some(first) = cs.first() else { return (out, false); };
    let mut t = sp.as_ref().map(|_| std::time::Instant::now());
    let mut lap = |k: usize, sp: &mut Option<&mut [f32; 3]>| { if let (Some(t), Some(sp)) = (t.as_mut(), sp.as_mut()) { let n = std::time::Instant::now(); sp[k] += n.duration_since(*t).as_secs_f32() * 1000.0; *t = n; } };

    let cap_width = (first.caps[4] * 2. * v.scale).max(1.0);
    let rpx = cap_width * 0.5;
    let margin = 50. + rpx + pad;
    let (vx0, vy0) = v.to_plot(-margin, -margin, w, h);
    let (vx1, vy1) = v.to_plot(w + margin, h + margin, w, h);
    let (cx0, cy0, cx1, cy1) = (-margin, -margin, w + margin, h + margin);
    let near = |x: f32, y: f32| x >= -margin && x <= w + margin && y >= -margin && y <= h + margin;
    let n = circle_segments(rpx);
    let circle = |pb: &mut PathBuilder, x: f32, y: f32| {
        for k in 0..n { let t = std::f32::consts::TAU * k as f32 / n as f32; let q = point(o.x + px(x + rpx * t.cos()), o.y + px(y + rpx * t.sin())); if k == 0 { pb.move_to(q) } else { pb.line_to(q) } }
        pb.close();
    };
    let stroke_opts = lyon::tessellation::StrokeOptions::default()
        .with_line_width(cap_width)
        .with_line_cap(lyon::tessellation::LineCap::Round)
        .with_line_join(lyon::tessellation::LineJoin::Round)
        .with_tolerance(0.25);
    let mut pb = PathBuilder::stroke(px(cap_width)).with_style(PathStyle::Stroke(stroke_opts));
    let mut any = false;
    let mut dots = PathBuilder::fill().with_style(PathStyle::Fill(gpui::FillOptions::non_zero()));
    let mut any_dot = false;
    let mut loose_polys: Vec<Vec<(f32, f32)>> = Vec::new();
    let mut tmp_px: Vec<(f32, f32)> = Vec::new();
    let mut emit_poly = |pb: &mut PathBuilder, pts_px: &[(f32, f32)], culled: &mut bool, any: &mut bool| {
        if pts_px.len() < 2 { return; }
        let mut prev_drawn = pts_px[0];
        let mut pen: Option<(f32, f32)> = None;
        for (idx, &b_px) in pts_px.iter().enumerate().skip(1) {
            if idx + 1 < pts_px.len() && (b_px.0 - prev_drawn.0).abs() < FINE && (b_px.1 - prev_drawn.1).abs() < FINE { continue; }
            let a_px = prev_drawn;
            prev_drawn = b_px;
            match clip_segment(a_px, b_px, cx0, cy0, cx1, cy1) {
                Some((ca, cb)) => {
                    let same_pen = pen.is_some_and(|q| (q.0 - ca.0).abs() < 0.05 && (q.1 - ca.1).abs() < 0.05);
                    if !same_pen { pb.move_to(point(o.x + px(ca.0), o.y + px(ca.1))); }
                    pb.line_to(point(o.x + px(cb.0), o.y + px(cb.1)));
                    pen = Some(cb);
                    *any = true;
                }
                None => { *culled = true; pen = None; }
            }
        }
    };

    for &c in cs {
        if c.has_bbox && (c.bbox[2] < vx0 || c.bbox[0] > vx1 || c.bbox[3] < vy0 || c.bbox[1] > vy1) {
            culled = true;
            continue;
        }
        for p in &c.pieces {
            if p.kind == 0 { continue; }
            let b = p.bbox;
            if b[2] < vx0 || b[0] > vx1 || b[3] < vy0 || b[1] > vy1 { culled = true; continue; }
            let pts = &c.pts[p.at as usize..p.at as usize + p.n as usize * 2];
            if p.kind == 2 || p.n == 1 || (p.n == 2 && pts[0] == pts[2] && pts[1] == pts[3]) {
                let a = v.to_px(pts[0], pts[1], w, h);
                if near(a.0, a.1) { circle(&mut dots, a.0, a.1); any_dot = true; } else { culled = true; }
                continue;
            }
            loose_polys.push(pts.chunks_exact(2).map(|q| (q[0], q[1])).collect());
        }
    }
    if !loose_polys.is_empty() {
        for chain in chain_stroke_polylines(&loose_polys) {
            tmp_px.clear();
            for &(wx, wy) in &chain { tmp_px.push(v.to_px(wx, wy, w, h)); }
            emit_poly(&mut pb, &tmp_px, &mut culled, &mut any);
        }
    }
    lap(0, &mut sp);
    if any { if let Ok(path) = pb.build() { lap(1, &mut sp); out.push(path); } }
    if any_dot { if let Ok(path) = dots.build() { lap(1, &mut sp); out.push(path); } }
    (out, culled)
}

/// Tessellate a group of fill-only chunks sharing `(layer, color, alpha, own)` (plotgen's 16 hash buckets)
/// into a single `PathBuilder::fill()` (`FillRule::NonZero`) with every polygon normalized to positive
/// signed area. Overlapping pads, teardrops, and copper pours on the same translucent copper layer
/// therefore tessellate into one non-overlapping union with zero missing wedges and zero double-alpha seams.
fn merged_fill_paths(cs: &[&Chunk], v: &View, o: Point<Pixels>, w: f32, h: f32, pad: f32, mut sp: Option<&mut [f32; 3]>) -> (Vec<Path<Pixels>>, bool) {
    let mut out = Vec::new();
    let mut culled = false;
    let mut t = sp.as_ref().map(|_| std::time::Instant::now());
    let mut lap = |k: usize, sp: &mut Option<&mut [f32; 3]>| { if let (Some(t), Some(sp)) = (t.as_mut(), sp.as_mut()) { let n = std::time::Instant::now(); sp[k] += n.duration_since(*t).as_secs_f32() * 1000.0; *t = n; } };

    let poly_margin = 50. + pad;
    let (pvx0, pvy0) = v.to_plot(-poly_margin, -poly_margin, w, h);
    let (pvx1, pvy1) = v.to_plot(w + poly_margin, h + poly_margin, w, h);
    let (pcx0, pcy0, pcx1, pcy1) = (-poly_margin, -poly_margin, w + poly_margin, h + poly_margin);

    let mut pb = PathBuilder::fill().with_style(PathStyle::Fill(gpui::FillOptions::non_zero()));
    let mut any = false;
    let mut pts: Vec<(f32, f32)> = Vec::new();
    let mut clipped: Vec<(f32, f32)> = Vec::new();

    for &c in cs {
        if c.has_bbox && (c.bbox[2] < pvx0 || c.bbox[0] > pvx1 || c.bbox[3] < pvy0 || c.bbox[1] > pvy1) {
            culled = true;
            continue;
        }
        let has_pb = c.poly_bboxes.len() == c.polys.len();
        for (idx, poly) in c.polys.iter().enumerate() {
            let needs_clip;
            if has_pb {
                let b = c.poly_bboxes[idx];
                if b[2] < pvx0 || b[0] > pvx1 || b[3] < pvy0 || b[1] > pvy1 { culled = true; continue; }
                needs_clip = b[0] < pvx0 || b[2] > pvx1 || b[1] < pvy0 || b[3] > pvy1;
            } else {
                let (mut minx, mut maxx, mut miny, mut maxy) = (f32::MAX, f32::MIN, f32::MAX, f32::MIN);
                for p in poly.chunks_exact(2) { let q = v.to_px(p[0], p[1], w, h); minx = minx.min(q.0); maxx = maxx.max(q.0); miny = miny.min(q.1); maxy = maxy.max(q.1); }
                if maxx < pcx0 || minx > pcx1 || maxy < pcy0 || miny > pcy1 { culled = true; continue; }
                needs_clip = minx < pcx0 || maxx > pcx1 || miny < pcy0 || maxy > pcy1;
            }
            outline(poly, v, w, h, &mut pts);
            if pts.len() < 3 { continue; }
            normalize_screen_winding(&mut pts);
            let draw_pts: &[(f32, f32)] = if needs_clip {
                clip_polygon(&pts, pcx0, pcy0, pcx1, pcy1, &mut clipped);
                if clipped.len() < 3 { culled = true; continue; }
                culled = true;
                &clipped
            } else {
                &pts
            };
            for (i, p) in draw_pts.iter().enumerate() { let q = point(o.x + px(p.0), o.y + px(p.1)); if i == 0 { pb.move_to(q) } else { pb.line_to(q) } }
            pb.close(); any = true;
        }
    }
    lap(0, &mut sp);
    if any { if let Ok(path) = pb.build() { lap(1, &mut sp); out.push(path); } }
    (out, culled)
}

/// A chunk's geometry as paths in canvas pixels (its colour is the caller's: one chunk, one colour), and whether anything of it was culled
/// for lying outside the canvas and `pad`. The chunk's stroke width is in micrometres on the capsule (radius = width / 2).
fn chunk_paths(c: &Chunk, v: &View, o: Point<Pixels>, w: f32, h: f32, pad: f32, mut sp: Option<&mut [f32; 3]>) -> (Vec<Path<Pixels>>, bool) {
    let mut out = Vec::new();
    let mut culled = false;
    // (script mode only) ms since the last lap, added to the culling/tessellation/submission split
    let mut t = sp.as_ref().map(|_| std::time::Instant::now());
    let mut lap = |k: usize, sp: &mut Option<&mut [f32; 3]>| { if let (Some(t), Some(sp)) = (t.as_mut(), sp.as_mut()) { let n = std::time::Instant::now(); sp[k] += n.duration_since(*t).as_secs_f32() * 1000.0; *t = n; } };

    let cap_width = if !c.caps.is_empty() { (c.caps[4] * 2. * v.scale).max(1.0) } else { 1.0 };
    let rpx = cap_width * 0.5;
    let margin = 50. + rpx + pad;
    // World-space viewport + margin box for O(1) chunk / piece / polygon AABB rejection
    let (vx0, vy0) = v.to_plot(-margin, -margin, w, h);
    let (vx1, vy1) = v.to_plot(w + margin, h + margin, w, h);
    if c.has_bbox && (c.bbox[2] < vx0 || c.bbox[0] > vx1 || c.bbox[3] < vy0 || c.bbox[1] > vy1) {
        lap(0, &mut sp);
        return (out, true);
    }

    if !c.caps.is_empty() {
        let n = circle_segments(rpx);
        let circle = |pb: &mut PathBuilder, x: f32, y: f32| {
            for k in 0..n { let t = std::f32::consts::TAU * k as f32 / n as f32; let q = point(o.x + px(x + rpx * t.cos()), o.y + px(y + rpx * t.sin())); if k == 0 { pb.move_to(q) } else { pb.line_to(q) } }
            pb.close();
        };
        // Native lyon Round caps & Round joins: eliminates double-alpha bullseyes at trace bends/endpoints
        // and notched corners on thin silkscreen/schematic strokes.
        let stroke_opts = lyon::tessellation::StrokeOptions::default()
            .with_line_width(cap_width)
            .with_line_cap(lyon::tessellation::LineCap::Round)
            .with_line_join(lyon::tessellation::LineJoin::Round)
            .with_tolerance(0.25);
        let mut pb = PathBuilder::stroke(px(cap_width)).with_style(PathStyle::Stroke(stroke_opts));
        let mut any = false;
        let mut dots = PathBuilder::fill().with_style(PathStyle::Fill(gpui::FillOptions::non_zero()));
        let mut any_dot = false;
        let near = |x: f32, y: f32| x >= -margin && x <= w + margin && y >= -margin && y <= h + margin;
        let (cx0, cy0, cx1, cy1) = (-margin, -margin, w + margin, h + margin);

        if !c.pieces.is_empty() {
            // Fast path for decoded chunks: O(1) piece-bbox culling + endpoint-chaining of segments & arcs
            let mut loose_polys: Vec<Vec<(f32, f32)>> = Vec::new();
            let mut emit_poly = |pb: &mut PathBuilder, pts_px: &[(f32, f32)], culled: &mut bool, any: &mut bool| {
                if pts_px.len() < 2 { return; }
                let mut prev_drawn = pts_px[0];
                let mut pen: Option<(f32, f32)> = None;
                for (idx, &b_px) in pts_px.iter().enumerate().skip(1) {
                    if idx + 1 < pts_px.len() && (b_px.0 - prev_drawn.0).abs() < FINE && (b_px.1 - prev_drawn.1).abs() < FINE {
                        continue;
                    }
                    let a_px = prev_drawn;
                    prev_drawn = b_px;
                    match clip_segment(a_px, b_px, cx0, cy0, cx1, cy1) {
                        Some((ca, cb)) => {
                            let same_pen = pen.is_some_and(|q| (q.0 - ca.0).abs() < 0.05 && (q.1 - ca.1).abs() < 0.05);
                            if !same_pen {
                                pb.move_to(point(o.x + px(ca.0), o.y + px(ca.1)));
                            }
                            pb.line_to(point(o.x + px(cb.0), o.y + px(cb.1)));
                            pen = Some(cb);
                            *any = true;
                        }
                        None => { *culled = true; pen = None; }
                    }
                }
            };
            let mut tmp_px: Vec<(f32, f32)> = Vec::new();
            for p in &c.pieces {
                if p.kind == 0 { continue; }
                let b = p.bbox;
                if b[2] < vx0 || b[0] > vx1 || b[3] < vy0 || b[1] > vy1 { culled = true; continue; }
                let pts = &c.pts[p.at as usize..p.at as usize + p.n as usize * 2];
                if p.kind == 2 || p.n == 1 || (p.n == 2 && pts[0] == pts[2] && pts[1] == pts[3]) {
                    let a = v.to_px(pts[0], pts[1], w, h);
                    if near(a.0, a.1) { circle(&mut dots, a.0, a.1); any_dot = true; } else { culled = true; }
                    continue;
                }
                loose_polys.push(pts.chunks_exact(2).map(|q| (q[0], q[1])).collect());
            }
            if !loose_polys.is_empty() {
                for chain in chain_stroke_polylines(&loose_polys) {
                    tmp_px.clear();
                    for &(wx, wy) in &chain { tmp_px.push(v.to_px(wx, wy, w, h)); }
                    emit_poly(&mut pb, &tmp_px, &mut culled, &mut any);
                }
            }
        } else {
            // Fallback for manually constructed chunks without `pieces` (unit tests / lit_chunks).
            let mut last: Option<((f32, f32), (f32, f32))> = None;
            let mut pen: Option<(f32, f32)> = None;
            for s in c.caps.chunks_exact(5) {
                let (a, b) = (v.to_px(s[0], s[1], w, h), v.to_px(s[2], s[3], w, h));
                if s[0] == s[2] && s[1] == s[3] {
                    last = None; pen = None;
                    if near(a.0, a.1) { circle(&mut dots, a.0, a.1); any_dot = true; } else { culled = true; }
                    continue;
                }
                let Some(a) = step(last, (s[0], s[1]), a, b) else { last = last.map(|l| ((s[2], s[3]), l.1)); continue };
                last = Some(((s[2], s[3]), b));
                match clip_segment(a, b, cx0, cy0, cx1, cy1) {
                    Some((ca, cb)) => {
                        if pen != Some(ca) {
                            pb.move_to(point(o.x + px(ca.0), o.y + px(ca.1)));
                        }
                        pb.line_to(point(o.x + px(cb.0), o.y + px(cb.1)));
                        pen = Some(cb);
                        any = true;
                    }
                    None => { culled = true; pen = None; }
                }
            }
        }
        lap(0, &mut sp);
        if any { if let Ok(path) = pb.build() { lap(1, &mut sp); out.push(path); } }
        if any_dot { if let Ok(path) = dots.build() { lap(1, &mut sp); out.push(path); } }
    }
    if !c.polys.is_empty() {
        let mut pb = PathBuilder::fill().with_style(PathStyle::Fill(gpui::FillOptions::non_zero())); let mut any = false;
        let mut pts: Vec<(f32, f32)> = Vec::new();
        let mut clipped: Vec<(f32, f32)> = Vec::new();
        let has_pb = c.poly_bboxes.len() == c.polys.len();
        let poly_margin = 50. + pad;
        let (pvx0, pvy0) = v.to_plot(-poly_margin, -poly_margin, w, h);
        let (pvx1, pvy1) = v.to_plot(w + poly_margin, h + poly_margin, w, h);
        let (pcx0, pcy0, pcx1, pcy1) = (-poly_margin, -poly_margin, w + poly_margin, h + poly_margin);
        for (idx, poly) in c.polys.iter().enumerate() {
            let needs_clip;
            if has_pb {
                let b = c.poly_bboxes[idx];
                if b[2] < pvx0 || b[0] > pvx1 || b[3] < pvy0 || b[1] > pvy1 { culled = true; continue; }
                needs_clip = b[0] < pvx0 || b[2] > pvx1 || b[1] < pvy0 || b[3] > pvy1;
            } else {
                let (mut minx, mut maxx, mut miny, mut maxy) = (f32::MAX, f32::MIN, f32::MAX, f32::MIN);
                for p in poly.chunks_exact(2) { let q = v.to_px(p[0], p[1], w, h); minx = minx.min(q.0); maxx = maxx.max(q.0); miny = miny.min(q.1); maxy = maxy.max(q.1); }
                if maxx < pcx0 || minx > pcx1 || maxy < pcy0 || miny > pcy1 { culled = true; continue; }
                needs_clip = minx < pcx0 || maxx > pcx1 || miny < pcy0 || maxy > pcy1;
            }
            outline(poly, v, w, h, &mut pts);
            if pts.len() < 3 { continue; }
            normalize_screen_winding(&mut pts);
            let draw_pts: &[(f32, f32)] = if needs_clip {
                clip_polygon(&pts, pcx0, pcy0, pcx1, pcy1, &mut clipped);
                if clipped.len() < 3 { culled = true; continue; }
                culled = true;
                &clipped
            } else {
                &pts
            };
            for (i, p) in draw_pts.iter().enumerate() { let q = point(o.x + px(p.0), o.y + px(p.1)); if i == 0 { pb.move_to(q) } else { pb.line_to(q) } }
            pb.close(); any = true;
        }
        lap(0, &mut sp);
        if any { if let Ok(path) = pb.build() { lap(1, &mut sp); out.push(path); } }
    }
    (out, culled)
}
/// Whether the segment a-b may show on a canvas of w x h with `margin` px around it: not when both ends lie beyond the same side. (Each end
/// alone was tested before: a long track across the canvas with both ends outside it was not drawn.)
pub fn crosses(a: (f32, f32), b: (f32, f32), w: f32, h: f32, margin: f32) -> bool {
    !(a.0.max(b.0) < -margin || a.0.min(b.0) > w + margin || a.1.max(b.1) < -margin || a.1.min(b.1) > h + margin)
}
/// Where a stroke's piece is drawn from, or None when it is left out. `last`: where the piece before ended (plot units) and the pixel last
/// drawn to; `start`: this piece's start (plot units); `a`, `b`: its ends in pixels. A piece that goes on from the one before is drawn from
/// the pixel last drawn to, and left out while its end is still within `FINE` of it; any other piece is drawn whole, however short.
pub fn step(last: Option<((f32, f32), (f32, f32))>, start: (f32, f32), a: (f32, f32), b: (f32, f32)) -> Option<(f32, f32)> {
    match last {
        Some((end, drawn)) if end == start => if (b.0 - drawn.0).abs() < FINE && (b.1 - drawn.1).abs() < FINE { None } else { Some(drawn) },
        _ => Some(a),
    }
}
/// A point of an outline closer than this (px, on both axes) to the last one kept is left out: a quarter of a pixel is under what four
/// samples a pixel can show, and a board fitted to the pane has most of its outline points (a zone's arcs around every pad) that close.
pub const FINE: f32 = 0.25;
/// A polygon's outline in canvas pixels, without the points that add nothing at this zoom (`FINE`), into `out` (emptied first). An outline
/// that comes to fewer than three points is smaller than can be seen.
pub fn outline(poly: &[f32], v: &View, w: f32, h: f32, out: &mut Vec<(f32, f32)>) {
    out.clear();
    for p in poly.chunks_exact(2) {
        let q = v.to_px(p[0], p[1], w, h);
        if let Some(l) = out.last() { if (q.0 - l.0).abs() < FINE && (q.1 - l.1).abs() < FINE { continue } }
        out.push(q);
    }
    // the last point kept may sit on the first: the outline closes there anyway
    while out.len() > 1 { let (f, l) = (out[0], out[out.len() - 1]); if (f.0 - l.0).abs() < FINE && (f.1 - l.1).abs() < FINE { out.pop(); } else { break } }
}
/// Ensure a screen-space polygon ring has positive signed area (CW in Y-down screen coordinates)
/// using origin-shifted f64 shoelace accumulation so overlapping fills (pads, teardrops, pours)
/// always have matching winding under `FillRule::NonZero` and never cancel each other out.
pub fn normalize_screen_winding(pts: &mut [(f32, f32)]) {
    if pts.len() < 3 { return; }
    let (x0, y0) = (pts[0].0 as f64, pts[0].1 as f64);
    let mut area2 = 0.0f64;
    for i in 0..pts.len() {
        let j = (i + 1) % pts.len();
        area2 += (pts[i].0 as f64 - x0) * (pts[j].1 as f64 - y0)
            - (pts[j].0 as f64 - x0) * (pts[i].1 as f64 - y0);
    }
    if area2 < 0.0 { pts.reverse(); }
}

/// Resolve what a tap should select given the currently picked piece, whether a probe is active, and the hit under the cursor.
/// Re-clicking the exact same piece (matching geometry, not just shared net/layer info index) toggles it off, clicking a different
/// segment of the same trace switches selection to that segment, and clicking open copper-pour space while something is already
/// selected clears the selection instead of trapping the user on a full-board GND/power plane.
pub fn resolve_tap(prev_picked: Option<&super::plot::Pick>, prev_has_probe: bool, found: Option<super::plot::Pick>) -> Option<super::plot::Pick> {
    let p = found?;
    if prev_picked == Some(&p) { return None }
    if (prev_picked.is_some() || prev_has_probe) && p.is_zone() { return None }
    Some(p)
}

/// Best human/agent-readable board or schematic file label from a viewer key (`<kind>|<root>|<file>`) and viewer metadata.
pub fn plot_file_label(key: &str, viewer: &serde_json::Value) -> String {
    let mut parts = key.splitn(3, '|');
    let (_, root, file) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""), parts.next().unwrap_or(""));
    let clean = |s: &str| {
        let s = s.trim();
        let r = root.trim_end_matches(['/', '\\']);
        if !r.is_empty() {
            if let Some(rel) = s.strip_prefix(r).and_then(|rest| rest.strip_prefix(['/', '\\'])) {
                return rel.to_string();
            }
        }
        s.to_string()
    };
    if !file.is_empty() && !file.contains('\n') {
        return clean(file);
    }
    for k in ["board", "file", "title", "name"] {
        if let Some(v) = viewer[k].as_str().filter(|s| !s.trim().is_empty()) {
            return clean(v);
        }
    }
    String::new()
}

/// Format structured PCB / Schematic selection or visible-region context for the chat composer ("Send to chat…").
pub fn format_plot_chat_context(
    is_schematic: bool,
    file: &str,
    card: Option<&super::plot::Card>,
    pick: Option<&super::plot::Pick>,
    click_mm: (f32, f32),
    view_mm: [f32; 4],
    region_only: bool,
) -> String {
    let kind_name = if is_schematic { "Schematic" } else { "PCB" }; // i18n-ok: structured agent prompt context
    let subject = if region_only || card.is_none() { "Region" } else { "Selection" }; // i18n-ok: structured agent prompt context
    let head = if file.is_empty() {
        format!("{kind_name} {subject}:") // i18n-ok: structured agent prompt context
    } else {
        format!("{kind_name} {subject} ({file}):") // i18n-ok: structured agent prompt context
    };
    let mut lines = vec![head];
    if !region_only {
        if let Some(c) = card {
            if !c.title.trim().is_empty() {
                lines.push(format!("- Item: {}", c.title.trim())); // i18n-ok: structured agent prompt context
            }
            for (k, v) in &c.rows {
                let (k, v) = (k.trim(), v.trim());
                if k.is_empty() || v.is_empty() { continue }
                let label = match k {
                    "net" => "Net", // i18n-ok: structured agent prompt context
                    "layer" => "Layer", // i18n-ok: structured agent prompt context
                    "width" => "Width", // i18n-ok: structured agent prompt context
                    "size" => "Size", // i18n-ok: structured agent prompt context
                    "drill" => "Drill", // i18n-ok: structured agent prompt context
                    "ref" => "Ref", // i18n-ok: structured agent prompt context
                    "symbol" => "Symbol", // i18n-ok: structured agent prompt context
                    "pin" => "Pin", // i18n-ok: structured agent prompt context
                    "value" => "Value", // i18n-ok: structured agent prompt context
                    "footprint" => "Footprint", // i18n-ok: structured agent prompt context
                    "type" => "Type", // i18n-ok: structured agent prompt context
                    _ => k,
                };
                let needs_mm = matches!(k, "width" | "size" | "drill") && v.parse::<f64>().is_ok();
                lines.push(if needs_mm { format!("- {label}: {v} mm") } else { format!("- {label}: {v}") }); // i18n-ok: structured agent prompt context
            }
        }
        if let Some(p) = pick {
            if p.kind == 1 && p.pts.len() >= 4 {
                let (x0, y0) = (p.pts[0] / 1000.0, p.pts[1] / 1000.0);
                let (x1, y1) = (p.pts[p.pts.len() - 2] / 1000.0, p.pts[p.pts.len() - 1] / 1000.0);
                lines.push(format!("- Segment: ({x0:.2}, {y0:.2}) -> ({x1:.2}, {y1:.2}) mm (clicked {:.2}, {:.2} mm)", click_mm.0, click_mm.1)); // i18n-ok: structured agent prompt context
            } else if p.kind == 2 && p.pts.len() >= 2 {
                lines.push(format!("- Position: ({:.2}, {:.2}) mm", p.pts[0] / 1000.0, p.pts[1] / 1000.0)); // i18n-ok: structured agent prompt context
            } else {
                lines.push(format!("- Clicked: ({:.2}, {:.2}) mm", click_mm.0, click_mm.1)); // i18n-ok: structured agent prompt context
            }
        } else {
            lines.push(format!("- Clicked: ({:.2}, {:.2}) mm", click_mm.0, click_mm.1)); // i18n-ok: structured agent prompt context
        }
    } else {
        if let Some(c) = card {
            if let Some(net) = c.rows.iter().find(|r| r.0 == "net").map(|r| r.1.as_str()).filter(|s| !s.is_empty()) {
                lines.push(format!("- Selected net: {net}")); // i18n-ok: structured agent prompt context
            }
            if let Some(r) = c.rows.iter().find(|r| r.0 == "ref" || r.0 == "symbol").map(|r| r.1.as_str()).filter(|s| !s.is_empty()) {
                lines.push(format!("- Selected ref: {r}")); // i18n-ok: structured agent prompt context
            }
        }
        lines.push(format!("- Clicked: ({:.2}, {:.2}) mm", click_mm.0, click_mm.1)); // i18n-ok: structured agent prompt context
    }
    let (vx0, vx1) = (view_mm[0].min(view_mm[2]), view_mm[0].max(view_mm[2]));
    let (vy0, vy1) = (view_mm[1].min(view_mm[3]), view_mm[1].max(view_mm[3]));
    lines.push(format!("- View region: x=[{vx0:.2}, {vx1:.2}] mm, y=[{vy0:.2}, {vy1:.2}] mm")); // i18n-ok: structured agent prompt context
    lines.join("\n")
}

/// Right-click context menu items on the PCB / Schematic canvas: send the clicked trace/pad/via or visible region into the chat composer.
pub fn plot_ctx_menu_items(
    is_schematic: bool,
    file: &str,
    key: &str,
    card: Option<&super::plot::Card>,
    pick: Option<&super::plot::Pick>,
    click_mm: (f32, f32),
    view_mm: [f32; 4],
) -> Vec<super::ctxmenu::Item> {
    let mut items = Vec::new();
    let full_ctx = format_plot_chat_context(is_schematic, file, card, pick, click_mm, view_mm, false);
    if let Some(c) = card {
        let net = c.rows.iter().find(|r| r.0 == "net").map(|r| r.1.trim()).filter(|s| !s.is_empty());
        let rref = c.rows.iter().find(|r| r.0 == "ref" || r.0 == "symbol").map(|r| r.1.trim()).filter(|s| !s.is_empty());
        let target = match (c.title.trim(), net, rref) {
            (t, Some(n), Some(r)) if !t.is_empty() => format!("{t} ({r} · {n})"), // i18n-ok: technical designator/net identifier
            (t, Some(n), None) if !t.is_empty() => format!("{t} ({n})"),
            (t, None, Some(r)) if !t.is_empty() => format!("{t} ({r})"),
            (t, _, _) if !t.is_empty() => t.to_string(),
            _ => "selection".into(),
        };
        items.push(super::ctxmenu::item(&crate::i18n::tf("gpui.plot.ctx.send.item", &[("target", target.as_str().into())]), super::ctxmenu::LOCAL_ASK_AI, &full_ctx, false));
        if !is_schematic {
            if let Some(n) = net {
                let prompt = format!("{full_ctx}\nPlease rip up and cleanly reroute net {n} around this area:"); // i18n-ok: prompt sent to agent
                items.push(super::ctxmenu::item(&crate::i18n::tf("gpui.plot.ctx.reroute.net", &[("net", n.into())]), super::ctxmenu::LOCAL_ASK_AI, &prompt, false));
                // #2016 KiCad's Optimize Selected Tracks on the picked track's line, or on its whole net; the hub refills the pours and saves
                if let Some(at) = optimize_point(key, c, pick, click_mm) {
                    let layer = c.rows.iter().find(|r| r.0 == "layer").map(|r| r.1.trim()).unwrap_or("");
                    let call = |scope: &str| serde_json::json!({"m": "kicad.optimize", "p": {"key": key, "kind": "track", "net": n, "layer": layer, "at": [at.0, at.1], "scope": scope}}).to_string();
                    items.push(super::ctxmenu::item(&crate::i18n::t("gpui.plot.ctx.optimize.track"), super::ctxmenu::LOCAL_RPC, &call("line"), false));
                    items.push(super::ctxmenu::item(&crate::i18n::tf("gpui.plot.ctx.optimize.net", &[("net", n.into())]), super::ctxmenu::LOCAL_RPC, &call("net"), false));
                }
            }
        }
    }
    let region_ctx = format_plot_chat_context(is_schematic, file, card, pick, click_mm, view_mm, true);
    items.push(super::ctxmenu::item(&crate::i18n::t("gpui.plot.ctx.send.region"), super::ctxmenu::LOCAL_ASK_AI, &region_ctx, false));
    items.push(super::ctxmenu::item(&crate::i18n::t("gpui.plot.ctx.copy.info"), super::ctxmenu::LOCAL_COPY, &full_ctx, false));
    items
}

/// Where on a picked track an Optimize tracks names it (mm): on the stroke's segment nearest the click, the point nearest it kept off the
/// segment's ends (its middle half), on a live board's track; None for
/// anything else (a schematic, a version from history or a comparison, a pad, a via, a pour).
pub fn optimize_point(key: &str, card: &super::plot::Card, pick: Option<&super::plot::Pick>, click_mm: (f32, f32)) -> Option<(f64, f64)> {
    let mut k = key.splitn(3, '|'); let (kind, _root, path) = (k.next()?, k.next()?, k.next().unwrap_or(""));
    if kind != "0" || path.starts_with("git\t") || path.starts_with("diff\n") || card.title.trim() != "track" { return None }
    let p = pick.filter(|p| p.kind == 1 && p.pts.len() >= 4)?;
    let (cx, cy) = (click_mm.0 as f64, click_mm.1 as f64);
    let pts: Vec<(f64, f64)> = p.pts.chunks_exact(2).map(|q| (q[0] as f64 / 1000.0, q[1] as f64 / 1000.0)).collect();
    pts.windows(2).map(|w| { let ((ax, ay), (bx, by)) = (w[0], w[1]); let (dx, dy) = (bx - ax, by - ay); let l2 = dx * dx + dy * dy;
        let t = if l2 == 0.0 { 0.0 } else { (((cx - ax) * dx + (cy - ay) * dy) / l2).clamp(0.0, 1.0) }; let near = (ax + t * dx, ay + t * dy);
        // (named away from the segment's ends: at a junction the other branches' tracks touch it there)
        let t = t.clamp(0.25, 0.75); (near, (ax + t * dx, ay + t * dy)) })
        .min_by(|a, b| ((a.0 .0 - cx).hypot(a.0 .1 - cy)).total_cmp(&(b.0 .0 - cx).hypot(b.0 .1 - cy)))
        .map(|(_, (x, y))| ((x * 1e4).round() / 1e4, (y * 1e4).round() / 1e4))
}

/// Open a deferred right-click context menu once the hub's `kicad.info` card arrives for the right-clicked piece.
pub fn flush_pending_ctx(app: &mut Backplane, slot: usize, cx: &mut Context<Backplane>) {
    let pending = app.screens.pv(slot).pending_ctx.take();
    let Some(p) = pending else { return };
    let card = app.screens.pv(slot).card.clone();
    let items = plot_ctx_menu_items(p.is_schematic, &p.file, &p.key, card.as_ref(), Some(&p.pick), p.click_mm, p.view_mm);
    if !items.is_empty() {
        app.ctx_open(p.at, items, cx);
    }
}

/// Open the PCB / Schematic right-click menu at `pos` on canvas `slot`, fetching `kicad.info` first if right-clicking an unselected piece.
fn right_click_at(app: &mut Backplane, slot: usize, key: &str, off: u32, pos: Point<Pixels>, view: Option<View>, bounds: Option<Bounds<Pixels>>, cx: &mut Context<Backplane>) {
    let (Some(v), Some(b)) = (view, bounds) else { return };
    let (w, h) = (f32::from(b.size.width), f32::from(b.size.height));
    let (x, y) = v.to_plot(f32::from(pos.x) - f32::from(b.origin.x), f32::from(pos.y) - f32::from(b.origin.y), w, h);
    let (vx0, vy0) = v.to_plot(0.0, 0.0, w, h);
    let (vx1, vy1) = v.to_plot(w, h, w, h);
    let click_mm = (x / 1000.0, y / 1000.0);
    let view_mm = [vx0 / 1000.0, vy0 / 1000.0, vx1 / 1000.0, vy1 / 1000.0];
    let is_schematic = key.starts_with("1|");
    let file = plot_file_label(key, &app.data["thread"]["viewer"]);
    let found = app.screens.plot.frame_for(key).and_then(|f| super::plot::hit(f, x, y, 14. / v.scale, off));
    match found {
        Some(p) => {
            let already = app.screens.pv(slot).picked.as_ref() == Some(&p);
            let existing_card = if already { app.screens.pv(slot).card.clone() } else { None };
            if let Some(card) = existing_card {
                let items = plot_ctx_menu_items(is_schematic, &file, key, Some(&card), Some(&p), click_mm, view_mm);
                app.ctx_open(pos, items, cx);
                return;
            }
            // Select the right-clicked piece so it lights up, then open the menu as soon as `kicad.info` replies (~10 ms).
            for pv in app.screens.plots.mounted() { pv.lit.clear(); }
            let pv = app.screens.pv(slot);
            pv.card = None;
            pv.picked = Some(p.clone());
            pv.pending_ctx = Some(PendingCtx { at: pos, is_schematic, file, key: key.to_string(), click_mm, view_mm, pick: p.clone() });
            app.screens.pick_slot = Some(slot);
            let req = serde_json::json!({"key": key, "at": p.chunk, "idx": p.info});
            if slot >= 3 { dock_request(app, slot, "pick", req); }
            else { let _ = app.tx.try_send(Command::Rpc("kicad.info".into(), crate::screens::settings::Secret(req), "pick")); }
        }
        None => {
            let card = app.screens.pv(slot).card.clone();
            let items = plot_ctx_menu_items(is_schematic, &file, key, card.as_ref(), None, click_mm, view_mm);
            app.ctx_open(pos, items, cx);
        }
    }
}

/// A tap at window position `at` on canvas `slot`: the piece under it is lit and its info asked of the hub (the answer is the card), or, on nothing
/// (or a toggle-off / empty-plane click while selected), the selection and probe clear.
pub fn tap_at(app: &mut Backplane, slot: usize, key: &str, off: u32, at: (f32, f32), view: Option<View>, bounds: Option<Bounds<Pixels>>) {
    let (Some(v), Some(b)) = (view, bounds) else { return };
    let (w, h) = (f32::from(b.size.width), f32::from(b.size.height));
    let (x, y) = v.to_plot(at.0 - f32::from(b.origin.x), at.1 - f32::from(b.origin.y), w, h);
    let found = app.screens.plot.frame_for(key).and_then(|f| super::plot::hit(f, x, y, 14. / v.scale, off));
    let prev_picked = app.screens.pv(slot).picked.clone();
    let has_hub_probe = app.data["thread"]["viewer"]["probe"].as_str().map_or(false, |p| !p.is_empty());
    let prev_has_probe = has_hub_probe || !app.screens.pv(slot).lit.is_empty();
    let next = resolve_tap(prev_picked.as_ref(), prev_has_probe, found);
    let pv = app.screens.pv(slot); pv.card = None;
    for pv in app.screens.plots.mounted() { pv.lit.clear(); }
    let pv = app.screens.pv(slot);
    match next {
        Some(p) => { let req = serde_json::json!({"key": key, "at": p.chunk, "idx": p.info}); pv.picked = Some(p); app.screens.pick_slot = Some(slot);
            if slot >= 3 { dock_request(app, slot, "pick", req); }
            else { let _ = app.tx.try_send(Command::Rpc("kicad.info".into(), crate::screens::settings::Secret(req), "pick")); } }
        None => {
            pv.picked = None;
            for p in app.screens.plots.mounted() { p.probe_at = format!("{key}\u{1}"); }
            if prev_has_probe || prev_picked.is_some() { keep_probe(app, None); }
        }
    }
}

/// How far the rest of the plot dims under a probe (0.14's plot2d.js DIM: the rest at 0.28), and the fills small enough to get the light edge (25 mm²).
pub const PROBE_DIM: f32 = 0.72;
const EDGED: f32 = 25e6;
/// What a probe lights, as the pieces themselves (0.14's plot2d.js): for each drawn chunk with lit pieces, a chunk of only those pieces in the
/// chunk's own colour at full strength, its strokes and dots never thinner than `least` micrometres across, and the outlines the light edge goes
/// round (fills under 25 mm² and dots, as x y pairs; a dot as its centre and radius). Comparison tints get boxes. File-colored strokes highlight like other strokes.
pub fn lit_chunks(chunks: &[std::sync::Arc<Chunk>], order: &[(usize, f32)], lit: &[(usize, usize)], least: f32) -> (Vec<Chunk>, Vec<Vec<f32>>, Vec<[f32; 3]>) {
    let mut by: std::collections::HashMap<usize, std::collections::HashSet<u32>> = Default::default();
    for (c, i) in lit { by.entry(*c).or_default().insert(*i as u32); }
    let (mut out, mut edges, mut dots) = (vec![], vec![], vec![]);
    for &(ci, _) in order {
        let (Some(c), Some(want)) = (chunks.get(ci), by.get(&ci)) else { continue };
        if c.own && !c.authored { continue }
        let r = c.r.max(least / 2.);
        let mut l = Chunk { layer: c.layer, color: c.color, alpha: c.alpha, own: c.own, authored: c.authored, r, ..Default::default() };
        for p in c.pieces.iter().filter(|p| want.contains(&p.info)) {
            let pts = &c.pts[p.at as usize..p.at as usize + p.n as usize * 2];
            match p.kind {
                2 => { l.caps.extend([pts[0], pts[1], pts[0], pts[1], r]); dots.push([pts[0], pts[1], r]); }
                1 => { let mut k = 2; while k + 1 < pts.len() { l.caps.extend([pts[k - 2], pts[k - 1], pts[k], pts[k + 1], r]); k += 2; } }
                _ => { if pts.len() >= 6 { l.polys.push(pts.to_vec()); if (p.bbox[2] - p.bbox[0]) * (p.bbox[3] - p.bbox[1]) < EDGED { edges.push(pts.to_vec()); } } }
            }
        }
        if !l.caps.is_empty() || !l.polys.is_empty() { out.push(l); }
    }
    (out, edges, dots)
}
/// The probe's light as paths: the lit pieces over the dimmed plot, then the light edge (`edge`) round the small fills and the dots, so a part or a
/// net reads at any zoom.
fn lit_paths(chunks: &[std::sync::Arc<Chunk>], order: &[(usize, f32)], lit: &[(usize, usize)], v: &View, o: Point<Pixels>, w: f32, h: f32, edge: Hsla, frame_key: &str, light: bool) -> Vec<(Path<Pixels>, Hsla)> {
    let (ls, edges, dots) = lit_chunks(chunks, order, lit, 2.5 / v.scale);
    let mut out = Vec::new();
    for l in &ls { let (ps, _) = chunk_paths(l, v, o, w, h, 0.0, None); let col = crate::viewers::ae_theme::chunk_color(light, frame_key, l.layer, l.color, l.alpha, l.own, 1.0); out.extend(ps.into_iter().map(|p| (p, col))); }
    let mut pb = PathBuilder::stroke(px(1.5)); let mut any = false;
    let seen = |x: f32, y: f32, m: f32| x >= -m && x <= w + m && y >= -m && y <= h + m;
    for e in &edges {
        let pts: Vec<(f32, f32)> = e.chunks_exact(2).map(|q| v.to_px(q[0], q[1], w, h)).collect();
        if !pts.iter().any(|p| seen(p.0, p.1, 20.)) { continue }
        for (i, q) in pts.iter().chain(pts.first()).enumerate() { let q = point(o.x + px(q.0), o.y + px(q.1)); if i == 0 { pb.move_to(q) } else { pb.line_to(q) } }
        any = true;
    }
    for d in &dots {
        let (c, r) = (v.to_px(d[0], d[1], w, h), d[2] * v.scale);
        if !seen(c.0, c.1, r + 20.) { continue }
        let n = circle_segments(r);
        for k in 0..=n { let t = std::f32::consts::TAU * k as f32 / n as f32; let q = point(o.x + px(c.0 + r * t.cos()), o.y + px(c.1 + r * t.sin())); if k == 0 { pb.move_to(q) } else { pb.line_to(q) } }
        any = true;
    }
    if any { if let Ok(path) = pb.build() { out.push((path, edge)); } }
    out
}
/// A comparison's marks a probe lights (tints: many cells of one difference): one cyan box round all of each.
fn paint_marks(window: &mut Window, chunks: &[std::sync::Arc<super::plot::Chunk>], lit: &[(usize, usize)], v: &View, o: Point<Pixels>, w: f32, h: f32) {
    let col: Hsla = rgb(0x4cc9f0).into();
    let mut by: std::collections::BTreeMap<usize, std::collections::HashSet<u32>> = Default::default();
    for (c, i) in lit { by.entry(*c).or_default().insert(*i as u32); }
    let mut pb = PathBuilder::stroke(px(2.0)); let mut any = false;
    let mut marks: std::collections::BTreeMap<u32, [f32; 4]> = Default::default();
    for (ci, want) in by {
        let Some(c) = chunks.get(ci).filter(|c| c.own && !c.authored) else { continue };
        for p in c.pieces.iter().filter(|p| want.contains(&p.info)) {
            let m = marks.entry(p.info).or_insert([f32::MAX, f32::MAX, f32::MIN, f32::MIN]); *m = [m[0].min(p.bbox[0]), m[1].min(p.bbox[1]), m[2].max(p.bbox[2]), m[3].max(p.bbox[3])];
        }
    }
    for bb in marks.into_values() {
        let a = v.to_px(bb[0], bb[1], w, h); let b = v.to_px(bb[2], bb[3], w, h);
        if b.0.max(a.0) < -20. || a.0.min(b.0) > w + 20. || b.1.max(a.1) < -20. || a.1.min(b.1) > h + 20. { continue }
        // a mark hugged (3 px out), never smaller than can be seen
        let (cx, cy) = ((a.0 + b.0) / 2., (a.1 + b.1) / 2.);
        let (hw, hh) = (((a.0 - b.0).abs() / 2. + 3.).max(6.), ((a.1 - b.1).abs() / 2. + 3.).max(6.));
        let (x0, y0, x1, y1) = (cx - hw, cy - hh, cx + hw, cy + hh);
        for (k, (x, y)) in [(x0, y0), (x1, y0), (x1, y1), (x0, y1), (x0, y0)].into_iter().enumerate() { let q = point(o.x + px(x), o.y + px(y)); if k == 0 { pb.move_to(q) } else { pb.line_to(q) } }
        any = true;
    }
    if any { if let Ok(path) = pb.build() { window.paint_path(path, col); } }
}

/// A plan item's fill and outline alpha (0..255) by its state, in the floorplanner's language: proposed translucent, approved solid,
/// routed fading so the copper shows, rejected faint; blocked outlined red (`true`).
pub fn plan_alpha(state: &str) -> (u32, u32, bool) {
    match state { "approved" | "routing" => (0x70, 0xe0, false), "edited" => (0x55, 0xff, false), "routed" | "verified" => (0x22, 0x80, false), "rejected" => (0x14, 0x40, false), "blocked" => (0x55, 0xff, true), _ => (0x38, 0xa0, false) }
}
/// Whether the plan is drawn over the board: only while the Plan panel is the one open beside it (closing the panel takes it away).
pub fn plan_shown(mgmt_state: &serde_json::Value) -> bool { mgmt_state["open"] == "plan" }
/// The plan over the board: plane regions as filled outlines, corridors as bands along their path at their width (millimetres, board
/// coordinates: the plot's micrometres), each in its group's colour, its look by state; vias as small diamonds.
fn paint_plan(window: &mut Window, d: &serde_json::Value, v: &View, o: Point<Pixels>, w: f32, h: f32) {
    let at = |p: &serde_json::Value| { let (x, y) = (p[0].as_f64().unwrap_or(0.) as f32 * 1000., p[1].as_f64().unwrap_or(0.) as f32 * 1000.); let q = v.to_px(x, y, w, h); point(o.x + px(q.0), o.y + px(q.1)) };
    let colour = |c: &serde_json::Value, a: u32| -> Hsla { let n = u32::from_str_radix(c.as_str().unwrap_or("#8a8a8a").trim_start_matches('#'), 16).unwrap_or(0x8a8a8a); rgba((n << 8) | a).into() };
    for r in d["regions"].as_array().into_iter().flatten() {
        let pts: Vec<&serde_json::Value> = r["outline"].as_array().into_iter().flatten().collect(); if pts.len() < 3 { continue }
        let (fa, oa, bad) = plan_alpha(r["state"].as_str().unwrap_or(""));
        let mut f = PathBuilder::fill(); for (i, p) in pts.iter().enumerate() { if i == 0 { f.move_to(at(p)) } else { f.line_to(at(p)) } } f.close();
        if let Ok(p) = f.build() { window.paint_path(p, colour(&r["color"], fa)) }
        let mut s = PathBuilder::stroke(px(if bad { 2.0 } else { 1.0 })); for (i, p) in pts.iter().chain(pts.first()).enumerate() { if i == 0 { s.move_to(at(p)) } else { s.line_to(at(p)) } }
        if let Ok(p) = s.build() { window.paint_path(p, if bad { rgb(0xe05252).into() } else { colour(&r["color"], oa) }) }
    }
    for b in d["bands"].as_array().into_iter().flatten() {
        let pts: Vec<&serde_json::Value> = b["path"].as_array().into_iter().flatten().collect(); if pts.len() < 2 { continue }
        let (fa, oa, bad) = plan_alpha(b["state"].as_str().unwrap_or(""));
        let wpx = (b["width"].as_f64().unwrap_or(1.0) as f32 * 1000. * v.scale).max(2.0);
        let line = |width: f32| { let mut s = PathBuilder::stroke(px(width)); for (i, p) in pts.iter().enumerate() { if i == 0 { s.move_to(at(p)) } else { s.line_to(at(p)) } } s.build().ok() };
        // the band's edge first (a little wider), then its body over it: a band with an outline, as the editor draws it
        if let Some(p) = line(wpx + 2.0) { window.paint_path(p, if bad { rgb(0xe05252).into() } else { colour(&b["color"], oa) }) }
        if let Some(p) = line(wpx) { window.paint_path(p, colour(&b["color"], fa)) }
        for via in b["vias"].as_array().into_iter().flatten() {
            let c = at(via); let r = 4.0;
            let mut s = PathBuilder::fill(); s.move_to(point(c.x, c.y - px(r))); s.line_to(point(c.x + px(r), c.y)); s.line_to(point(c.x, c.y + px(r))); s.line_to(point(c.x - px(r), c.y)); s.close();
            if let Ok(p) = s.build() { window.paint_path(p, colour(&b["color"], 0xff)) }
        }
    }
}

/// The tapped piece over everything: a stroke in a bright colour, a small fill or dot outlined in it, or a large copper pour / zone as a clean
/// translucent fill (stroking a keyhole-bridged copper pour outline would illuminate every internal anti-pad slit edge across the board).
fn paint_lit(window: &mut Window, p: &super::plot::Pick, v: &View, o: Point<Pixels>, w: f32, h: f32) {
    let pts: Vec<(f32, f32)> = p.pts.chunks_exact(2).map(|q| v.to_px(q[0], q[1], w, h)).collect();
    if pts.is_empty() { return }
    let col: Hsla = rgb(0xffe066).into();
    if pts.len() == 1 || p.kind == 2 {
        let r = (p.r * v.scale).max(4.0) + 3.0; let mut pb = PathBuilder::stroke(px(2.0)); let n = circle_segments(r);
        for k in 0..=n { let t = std::f32::consts::TAU * k as f32 / n as f32; let q = point(o.x + px(pts[0].0 + r * t.cos()), o.y + px(pts[0].1 + r * t.sin())); if k == 0 { pb.move_to(q) } else { pb.line_to(q) } }
        if let Ok(path) = pb.build() { window.paint_path(path, col); }
        return
    }
    if p.kind == 1 {
        // a stroke (a track, a wire) is lit as itself, at its own width (never thinner than 2.5 px), round ended: no line down its middle
        let c = Chunk { color: 0xffe066, alpha: 1.0, r: p.r.max(1.25 / v.scale), caps: p.pts.windows(4).step_by(2).flat_map(|q| [q[0], q[1], q[2], q[3], p.r.max(1.25 / v.scale)]).collect(), ..Default::default() };
        let (ps, _) = chunk_paths(&c, v, o, w, h, 0.0, None);
        let col = color(&c, 1.0);
        for path in ps { window.paint_path(path, col); }
        return
    }
    if p.is_zone() {
        let mut simp = Vec::new();
        outline(&p.pts, v, w, h, &mut simp);
        if simp.len() >= 3 {
            let mut pb = PathBuilder::fill();
            for (i, q) in simp.iter().enumerate() { let q = point(o.x + px(q.0), o.y + px(q.1)); if i == 0 { pb.move_to(q) } else { pb.line_to(q) } }
            pb.close();
            if let Ok(path) = pb.build() { let zcol: Hsla = rgba(0xffe06644).into(); window.paint_path(path, zcol); }
        }
        return
    }
    let mut pb = PathBuilder::stroke(px(2.5));
    for (i, q) in pts.iter().enumerate() { let q = point(o.x + px(q.0), o.y + px(q.1)); if i == 0 { pb.move_to(q) } else { pb.line_to(q) } }
    if p.kind == 0 { if let Some(f) = pts.first() { pb.line_to(point(o.x + px(f.0), o.y + px(f.1))); } }
    if let Ok(path) = pb.build() { window.paint_path(path, col); }
}

/// The canvas for a frame; its size comes from the layout, the camera from `Screens.plotview`.
/// `slot` is the camera this canvas drives: 0 the Board/Schematic page, 1 and 2 a Split's schematic and board panes (`Screens::pv`).
pub fn canvas_el(cx: &mut Context<Backplane>, slot: usize, focus: Option<FocusHandle>, light: bool, gerbers: bool, frame: &Frame, view: Option<View>, masks: crate::viewers::layers::Masks) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    let chunks = frame.chunks.clone(); let fkey = frame.key.clone();
    let net_color = crate::viewers::layers::is_net_color(&fkey);
    // the hub's masks decide which chunks are drawn, dimmed, and which one is painted last
    let order = crate::viewers::layers::plan(&chunks.iter().map(|c| c.layer).collect::<Vec<_>>(), &masks);
    let this = cx.entity();
    let (key, off) = (frame.key.clone(), masks.off); let (key2, key3, key_kbd) = (key.clone(), key.clone(), key.clone());
    let bg = crate::viewers::ae_theme::canvas_bg(light, &fkey);
    // a probe: the rest dims towards the canvas's ground, and what it lights gets an edge in the text's colour (light on the dark ground, dark on the light)
    let (dim, edge): (Hsla, Hsla) = if net_color {
        ({ let mut d = rgb(0x000000); d.a = PROBE_DIM; d.into() }, { let mut e = rgb(0x00ffff); e.a = 0.92; e.into() })
    } else {
        ({ let mut d = bg; d.a = PROBE_DIM; d.into() }, { let mut e = c("text"); e.a = 0.77; e.into() })
    };
    let el = canvas(|b, _, _| b, move |_, b, window, cx| {
        let (w, h) = (f32::from(b.size.width), f32::from(b.size.height));
        this.update(cx, |app, _| { app.screens.pv(slot).bounds = Some(b); });
        let Some(v) = view else { return };
        let measure = this.update(cx, |app, _| { let pv = app.screens.pv(slot); if crate::art::rects_on() { pv.presented += 1; } pv.measure });
        let t0 = measure.then(std::time::Instant::now); let mut sp = [0f32; 3];
        let (lit, probe) = this.update(cx, |app, _| { let pv = app.screens.pv(slot); if pv.markup.open {(None,vec![])}else{(pv.picked.clone(), pv.lit.clone())} });
        // the paths kept from an earlier paint are drawn again, moved by what the camera moved since (a drag tessellates nothing here);
        // none that fit (the first paint, a zoom, another plot or size): the canvas alone is tessellated now, as little as shows it, and
        // the plot around it off this thread, for the paints that follow
        // The geometry kept from an earlier paint serves this one if the chunks, zoom and canvas are the same (a layer toggle, a dim or a
        // drag re-composite or move it, and tessellate nothing); none that fit (the first paint, a zoom, another plot or size): the canvas
        // alone is tessellated now, as little as shows it, and the plot around it off this thread, for the paints that follow.
        let key = TessKey::of(&chunks, &v, b, 0.0);
        let exact = key.clone(); // this very camera: what the probe's light is kept for
        let mut order_sig: Vec<(usize, u32)> = order.iter().map(|&(i, f)| (i, f.to_bits())).collect();
        order_sig.push((usize::MAX, light as u32));
        let (flat, moved) = match this.update(cx, |app, _| {
            let pv = app.screens.pv(slot);
            let geo = pv.tess.as_ref()?;
            let d = geo.key.moved(&key)?;
            let sig = order_sig.clone();
            let cached = match pv.flat.as_ref() { Some((s, l)) if *s == sig => Some(l.clone()), _ => None };
            let list = match cached {
                Some(l) => l,
                None => { let list = std::rc::Rc::new(composite_themed(geo, &order, &chunks, &fkey, light)); pv.flat = Some((sig, list.clone())); list }
            };
            Some((list, d, geo.key.pad))
        }) {
            Some((flat, d, pad)) => { if d.0.abs().max(d.1.abs()) > pad * 0.5 || pad == 0.0 { tess_ahead(&this, cx, slot, &chunks, v, b); } (flat, d) }
            None => {
                // the plot on show is kept chunk by chunk: a re-plot (a save while it is watched) makes only the chunks it changed, and the
                // paints that follow move the whole plot by the one offset that takes its kept paths to where this camera wants them
                let kept = this.update(cx, |app, _| app.screens.pv(slot).tess.take());
                let (mut geo, _made) = Geo::renew(kept.as_ref(), &chunks, &v, b.origin, w, h, 0.0, measure.then_some(&mut sp));
                // (the whole plot is on the canvas: this geometry serves wherever the camera goes, and none is made ahead)
                let was_culled = geo.culled;
                if !was_culled { geo.key.pad = f32::INFINITY; }
                let now = geo.key.shifted(&key).unwrap_or((0.0, 0.0));
                let flat = { let f = std::rc::Rc::new(composite_themed(&geo, &order, &chunks, &fkey, light)); this.update(cx, |app, _| { let pv = app.screens.pv(slot); pv.tess = Some(geo); pv.flat = Some((order_sig.clone(), f.clone())); f }) };
                if was_culled { tess_ahead(&this, cx, slot, &chunks, v, b); }
                (flat, now)
            }
        };
        let moved = point(px(moved.0), px(moved.1));
        window.with_content_mask(Some(ContentMask { bounds: b }), |window| {
            let t2 = measure.then(std::time::Instant::now);
            for (paths, color) in flat.iter() { for path in paths.iter() { window.paint_path_at(path, moved, *color); } }
            if let Some(t2) = t2 { sp[2] += t2.elapsed().as_secs_f32() * 1000.0; }
            if !probe.is_empty() {
                // the probed net or part itself, over the rest dimmed (tessellated once a camera, as the plot is)
                let stamp = { use std::hash::{Hash, Hasher}; let mut hs = std::collections::hash_map::DefaultHasher::new(); probe.hash(&mut hs); hs.finish() };
                // (the lit pieces are of the chunks the order shows: a layer hidden since they were made lights them no more)
                let lit_sig = { use std::hash::{Hash, Hasher}; let mut hs = std::collections::hash_map::DefaultHasher::new(); order.iter().for_each(|&(i, _)| i.hash(&mut hs)); light.hash(&mut hs); hs.finish() };
                let lp = match this.update(cx, |app, _| app.screens.pv(slot).lit_tess.as_ref().filter(|t| t.0 == exact && t.1 == stamp && t.2 == lit_sig).map(|t| t.3.clone())) {
                    Some(p) => p,
                    None => { let p = std::rc::Rc::new(lit_paths(&chunks, &order, &probe, &v, b.origin, w, h, edge, &fkey, light)); this.update(cx, |app, _| app.screens.pv(slot).lit_tess = Some((exact.clone(), stamp, lit_sig, p.clone()))); p }
                };
                if !lp.is_empty() { window.paint_quad(fill(b, dim)); for (path, color) in lp.iter() { window.paint_path(path.clone(), *color); } }
                paint_marks(window, &chunks, &probe, &v, b.origin, w, h);
            }
            if let Some(p) = &lit { paint_lit(window, p, &v, b.origin, w, h); }
            // the routing plan's bands and regions over the board, read-only (the hub's mgmt.plan data; steering is in KiCad), only while the Plan panel is
            // open: drawn always, a proposed plan's grey corridors covered the board with nothing saying what they were or how to hide them (Nov 16)
            if fkey.starts_with("0|") || fkey.starts_with("5|") { let draw = this.update(cx, |app, _| if plan_shown(&app.screens.mgmt.peek()) { app.screens.mgmt.data("plan")["draw"].clone() } else { serde_json::Value::Null }); if !draw.is_null() { paint_plan(window, &draw, &v, b.origin, w, h); } }
            this.update(cx,|app,cx| app.screens.pv(slot).markup.paint(window,v,b,cx));
        });
        if let Some(t0) = t0 {
            let ms = t0.elapsed().as_secs_f32() * 1000.0;
            this.update(cx, |app, _| { let pv = &mut app.screens.pv(slot); if pv.paint_ms.len() >= 4096 { pv.paint_ms.remove(0); } pv.paint_ms.push(ms); if pv.split.len() >= 4096 { pv.split.remove(0); } pv.split.push(sp); });
        }
        // click to the first painted plot: what the person feels (the metric the gate asks for)
        // (a paint of the plot that was on show at the press is not it: the press asked for another)
        this.update(cx, |app, _| { if app.screens.plot_click.as_ref().map_or(false, |c| c.1 != fkey) { let (t, _) = app.screens.plot_click.take().unwrap(); app.m("plot_painted", serde_json::json!({"ms": (t.elapsed().as_secs_f64() * 1e6).round() / 1e3, "key": fkey.clone(), "chunks": chunks.len()})); } });
    }).size_full();
    div().id(SharedString::from(format!("plot-{slot}"))).flex_1().min_h_0().bg(if net_color { rgb(0x000000) } else { bg }).child(el)
        .when_some(focus, |d, f| d.track_focus(&f).key_context("Viewer Plot").on_key_down(cx.listener(move |this, e: &KeyDownEvent, _, cx| {
            // keys on the plot: arrows move the view, + and - zoom at the centre, 0 or Home fits again, N toggles Net-Color / PDN on Boards, Escape puts the tapped piece away
            if this.screens.pv(slot).markup.shortcut(e) {cx.stop_propagation();cx.notify();return}
            let km = crate::mousecfg::mods(&e.keystroke.modifiers);
            if e.keystroke.key.as_str() == "n" && !km.ctrl && !km.alt && !e.keystroke.modifiers.platform && crate::viewers::layers::supports_net_color(&key_kbd, gerbers) {
                let _ = this.tx.try_send(Command::Action("view-net-color".into(), String::new()));
                cx.notify(); return
            }
            let pv = this.screens.pv(slot);
            let (Some(v), Some(b)) = (pv.view, pv.bounds) else { return };
            let (w, h) = (f32::from(b.size.width), f32::from(b.size.height));
            let nv = match e.keystroke.key.as_str() {
                "left" => Some(v.pan(60., 0.)), "right" => Some(v.pan(-60., 0.)), "up" => Some(v.pan(0., 60.)), "down" => Some(v.pan(0., -60.)),
                "+" | "=" | "plus" => Some(v.zoom(1.25, w / 2., h / 2., w, h, pv.fitted)), "-" | "minus" => Some(v.zoom(0.8, w / 2., h / 2., w, h, pv.fitted)),
                "0" | "home" => { pv.view = None; cx.notify(); return }
                // (a Split's probe is lit in both its panes: Escape clears it in both)
                "escape" => { for p in this.screens.plots.mounted() { p.picked = None; p.card = None; p.lit.clear(); } keep_probe(this, None); cx.notify(); return }
                _ => None,
            };
            if let Some(nv) = nv { pv.touched = true; pv.view = Some(nv); super::follow::person_input(this, slot); cx.notify(); }
        })))
        .on_mouse_down(MouseButton::Left, cx.listener(move |this, e: &MouseDownEvent, window, cx| { plot_down(this, slot, e, window, cx) }))
        .on_mouse_down(crate::mousecfg::BUTTONS[1], cx.listener(move |this, e: &MouseDownEvent, window, cx| { plot_down(this, slot, e, window, cx) }))
        .on_mouse_down(crate::mousecfg::BUTTONS[2], cx.listener(move |this, e: &MouseDownEvent, window, cx| { plot_down(this, slot, e, window, cx) }))
        .on_mouse_move(cx.listener(move |this, e: &MouseMoveEvent, _, cx| {
            if super::redline::pointer(this.screens.pv(slot),e.position,1){cx.notify();return}
            if plot_drag(this.screens.pv(slot), e) {
                person_moved(this, slot);
                cx.notify();
            }
        }))
        .on_mouse_up(MouseButton::Left, cx.listener(move |this, e: &MouseUpEvent, _, cx| { plot_up(this, slot, &key, off, e, cx) }))
        .on_mouse_up(crate::mousecfg::BUTTONS[1], cx.listener({ let key = key2; move |this, e: &MouseUpEvent, _, cx| { plot_up(this, slot, &key, off, e, cx) } }))
        .on_mouse_up(crate::mousecfg::BUTTONS[2], cx.listener({ let key = key3; move |this, e: &MouseUpEvent, _, cx| { plot_up(this, slot, &key, off, e, cx) } }))
        .on_mouse_up_out(MouseButton::Left, cx.listener(move |this, e: &MouseUpEvent, _, cx| { let pv = this.screens.pv(slot); super::redline::pointer(pv,e.position,2); pv.drag = None; pv.drag_act = None; pv.rdown = None; cx.notify(); }))
        .on_mouse_up_out(crate::mousecfg::BUTTONS[1], cx.listener(move |this, _, _, cx| { let pv = this.screens.pv(slot); pv.drag = None; pv.drag_act = None; pv.rdown = None; cx.notify(); }))
        .on_mouse_up_out(crate::mousecfg::BUTTONS[2], cx.listener(move |this, _, _, cx| { let pv = this.screens.pv(slot); pv.drag = None; pv.drag_act = None; pv.rdown = None; cx.notify(); }))
        .on_scroll_wheel(cx.listener(move |this, e: &ScrollWheelEvent, _, cx| {
            let pv = this.screens.pv(slot);
            let (Some(v), Some(b)) = (pv.view, pv.bounds) else { return };
            // what a wheel or two-finger scroll means is the table's (mouse.rs): a mouse's lines and a trackpad's pixels are told apart there
            let (lines, x, y) = crate::mousecfg::delta(&e.delta);
            match crate::mousecfg::plot().scroll(crate::mousecfg::mods(&e.modifiers), lines, x, y, crate::mousecfg::invert()) {
                Scroll::Pan { dx, dy } => { pv.view = Some(v.pan(dx, dy)); person_moved(this, slot); cx.notify(); }
                Scroll::Zoom { lines, y, .. } => {
                    let d = if lines { y * 16. } else { y };
                    let factor = (1.0 + d * 0.0015).clamp(0.5, 2.0);
                    pv.view = Some(v.zoom(factor, f32::from(e.position.x - b.origin.x), f32::from(e.position.y - b.origin.y), f32::from(b.size.width), f32::from(b.size.height), pv.fitted));
                    person_moved(this, slot); cx.notify();
                }
                Scroll::None => {}
            }
        }))
        // a trackpad pinch: macOS sends it as a magnify gesture (gpui's PinchEvent), never as a wheel, so it zooms here at the pointer
        .on_pinch(cx.listener(move |this, e: &PinchEvent, _, cx| {
            let pv = this.screens.pv(slot);
            let (Some(v), Some(b)) = (pv.view, pv.bounds) else { return };
            let factor = crate::mousecfg::plot().pinch_factor(crate::viewers::solid::pinch_zoom(e.delta), crate::mousecfg::invert()); if factor == 1.0 { return }
            pv.view = Some(v.zoom(factor, f32::from(e.position.x - b.origin.x), f32::from(e.position.y - b.origin.y), f32::from(b.size.width), f32::from(b.size.height), pv.fitted));
            person_moved(this, slot); cx.notify();
        })).into_any_element()
}

/// The person moved or zoomed the view: the one place every plot input ends, so a camera that follows something lets go here (follow pauses).
fn person_moved(app: &mut Backplane, slot: usize) { app.screens.pv(slot).touched = true; super::follow::person_input(app, slot); }

/// Apply motion only for the button that began this gesture.
fn plot_drag(pv: &mut PlotView, event: &MouseMoveEvent) -> bool {
    if event.pressed_button.is_none() || event.pressed_button != pv.drag_btn {
        return false;
    }
    let (Some((x, y)), Some(view), Some(action), Some(bounds)) =
        (pv.drag, pv.view, pv.drag_act, pv.bounds)
    else {
        return false;
    };
    let (nx, ny) = (f32::from(event.position.x), f32::from(event.position.y));
    pv.drag = Some((nx, ny));
    pv.view = Some(match action {
        Action::Pan => view.pan(nx - x, ny - y),
        Action::Zoom => view.zoom(
            crate::mousecfg::drag_zoom_factor(ny - y, crate::mousecfg::invert()),
            f32::from(px(x) - bounds.origin.x),
            f32::from(px(y) - bounds.origin.y),
            f32::from(bounds.size.width),
            f32::from(bounds.size.height),
            pv.fitted,
        ),
        _ => return false,
    });
    true
}

/// A button went down on the plot: the table says whether it drags (and what the drag does) and whether a click of it selects.
fn plot_down(this: &mut Backplane, slot: usize, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Backplane>) {
    if let Some(f) = this.screens.pv(slot).focus.clone() { window.focus(&f); }
    if e.button==MouseButton::Left && super::redline::pointer(this.screens.pv(slot),e.position,0){ person_moved(this,slot); cx.notify();return }
    let Some(b) = crate::mousecfg::button(e.button) else { return };
    let (scheme, m) = (crate::mousecfg::plot(), crate::mousecfg::mods(&e.modifiers));
    let at = (f32::from(e.position.x), f32::from(e.position.y));
    let pv = this.screens.pv(slot);
    let act = scheme.drag(b, m);
    pv.drag = Some(at); pv.drag_act = Some(act); pv.drag_btn = Some(e.button);
    pv.down = scheme.selects(b, m).then_some(at);
    pv.rdown = (b == crate::mouse::Button::Right).then_some(at);
    pv.pending_ctx = None;
    super::follow::person_input(this, slot); cx.notify();
}
/// Only double-clicking empty off-board background resets the camera to fit; double-clicking a trace, pad, via, or zone on the board
/// must never yank the zoom all the way out.
pub fn should_double_click_fit(selecting: bool, click_count: usize, is_tap: bool, hit_anything: bool) -> bool {
    selecting && click_count >= 2 && is_tap && !hit_anything
}

/// A button came up: a press and release within 4 px of a selecting button is a tap; double-clicking empty off-board background fits the plot again;
/// a press and release within 4 px of the secondary button opens the PCB/Schematic right-click menu ("Send to chat…").
fn plot_up(this: &mut Backplane, slot: usize, key: &str, off: u32, e: &MouseUpEvent, cx: &mut Context<Backplane>) {
    if e.button==MouseButton::Left && super::redline::pointer(this.screens.pv(slot),e.position,2){cx.notify();return}
    if this.screens.pv(slot).drag_btn != Some(e.button) { return }
    let up = (f32::from(e.position.x), f32::from(e.position.y));
    let selecting = crate::mousecfg::plot().selects(crate::mousecfg::button(e.button).unwrap_or(crate::mouse::Button::Left), crate::mouse::Mods::NONE);
    let (tap, rtap, view, bounds) = {
        let pv = this.screens.pv(slot);
        pv.drag = None; pv.drag_act = None; pv.drag_btn = None;
        let tap = pv.down.take().filter(|d| (d.0 - up.0).abs() < 4. && (d.1 - up.1).abs() < 4.);
        let rtap = pv.rdown.take().filter(|d| (d.0 - up.0).abs() < 4. && (d.1 - up.1).abs() < 4.);
        (tap, rtap, pv.view, pv.bounds)
    };
    if rtap.is_some() {
        right_click_at(this, slot, key, off, e.position, view, bounds, cx);
    } else if tap.is_some() {
        let hit_anything = if selecting && e.click_count >= 2 {
            match (view, bounds) {
                (Some(v), Some(b)) => {
                    let (w, h) = (f32::from(b.size.width), f32::from(b.size.height));
                    let (x, y) = v.to_plot(up.0 - f32::from(b.origin.x), up.1 - f32::from(b.origin.y), w, h);
                    this.screens.plot.frame_for(key).and_then(|f| super::plot::hit(f, x, y, 14. / v.scale, off)).is_some()
                }
                _ => false,
            }
        } else { false };
        if should_double_click_fit(selecting, e.click_count, true, hit_anything) {
            this.screens.pv(slot).view = None;
            cx.notify();
            return;
        }
        tap_at(this, slot, key, off, up, view, bounds);
    }
    cx.notify();
}

/// Whether an untouched camera must be fitted again: the canvas is not the size it was fitted to (the first paint's size was a guess).
pub fn refit_needed(touched: bool, fit_wh: (f32, f32), w: f32, h: f32) -> bool { !touched && ((fit_wh.0 - w).abs() > 2. || (fit_wh.1 - h).abs() > 2.) }

/// Fit the camera to the frame at this canvas size, and forget any pan or zoom.
pub fn fit_now(pv: &mut PlotView, frame: &Frame, w: f32, h: f32) {
    let v = View::fit(frame.bbox, w.max(10.), h.max(10.));
    pv.fitted = v.scale; pv.view = Some(v); pv.fit_wh = (w, h); pv.touched = false;
}

/// Keep the camera fitted to a new frame (a different file): called with the frame and the canvas size.
pub fn ensure_view(pv: &mut PlotView, frame: &Frame, w: f32, h: f32) -> Option<View> {
    if frame.none.is_empty() && (pv.key != frame.fam || pv.view.is_none()) {
        pv.key = frame.fam.clone(); fit_now(pv, frame, w, h); pv.picked = None; pv.card = None; pv.lit.clear(); // another file: what was tapped in the last is not in this
    } else if frame.none.is_empty() && refit_needed(pv.touched, pv.fit_wh, w, h) { fit_now(pv, frame, w, h); }
    // Follow agent: an edit's box, once the plot of its page and sheet is the one drawn
    if frame.none.is_empty() && pv.follow_to.is_some() { super::follow::take(pv, &frame.key, w, h); }
    pv.view
}

/// A card as the hub's info text again ("title;k=v;..."), what the hub keeps as the probe.
pub fn card_text(card: &super::plot::Card) -> String {
    std::iter::once(card.title.replace(';', ",")).chain(card.rows.iter().map(|(k, v)| if v.is_empty() { k.replace(';', ",") } else { format!("{}={}", k.replace(';', ","), v.replace(';', ",")) }))
        .chain((!card.src.is_empty()).then(|| format!("g={}\u{1}{}", card.src.replace(';', ","), card.g))).collect::<Vec<_>>().join(";")
}
/// The probe the person made or cleared, kept by the hub for this project's board (0.14's probe:<root>|<board> setting): every page and every opening shows it again.
pub fn keep_probe(app: &mut Backplane, card: Option<&super::plot::Card>) {
    let text = card.map(card_text).unwrap_or_default();
    *PROBE_SENT.lock().unwrap() = Some((text.clone(), std::time::Instant::now()));
    let _ = app.tx.try_send(Command::Action("view-probe".into(), text));
}
/// A part clicked on the 3D model (`r` its reference; "" the board or nothing, which clears): the board's probe as the hub writes a part's
/// (kicad/xprobe.rs `probe_text`), so the schematic and the board light it wherever they are on show, now or later, and the open KiCad selects it.
pub fn probe_part(app: &mut Backplane, r: &str) {
    let r = r.replace([';', '\n', '\u{1}'], ",");
    if r.is_empty() { if app.data["thread"]["viewer"]["probe"].as_str().map_or(false, |p| !p.is_empty()) { keep_probe(app, None); } return }
    let Some(card) = super::plot::card(&format!("footprint {r};ref={r}")) else { return }; // i18n-ok: a probe's text, not drawn
    // (what a canvas had tapped is no longer the probe: its own mark goes, the hub's copy lights the part there)
    for pv in app.screens.plots.mounted() { pv.picked = None; }
    keep_probe(app, Some(&card));
    super::xprobe::tapped(app, &card);
}
/// The active probe card (preferring the window's just-sent probe within 3 s over the hub's older copy).
pub fn probed_card(viewer: &serde_json::Value) -> Option<super::plot::Card> {
    let sent = PROBE_SENT.lock().unwrap().clone().filter(|s| s.1.elapsed() < std::time::Duration::from_secs(3)).map(|s| s.0);
    let text = sent.unwrap_or_else(|| viewer["probe"].as_str().unwrap_or("").to_string());
    if text.is_empty() { return None }
    super::plot::card(&text)
}
/// The part the probe names, for the 3D model to light ("" none): the one this window just told the hub while the hub's copy is on its way, else the hub's.
pub fn probed_part(app: &Backplane) -> String {
    probed_card(&app.data["thread"]["viewer"])
        .and_then(|c| c.rows.iter().find(|x| x.0 == "ref" || x.0 == "symbol").map(|x| x.1.clone()))
        .unwrap_or_default()
}
/// The probe this window just told the hub (and when): until the hub's copy says the same (or 3 s pass), the hub's older probe is not drawn over it.
static PROBE_SENT: std::sync::Mutex<Option<(String, std::time::Instant)>> = std::sync::Mutex::new(None);
fn slot_key(app: &Backplane, slot: usize) -> Option<String> {
    match slot {
        0 => app.screens.plot.frame.as_ref().map(|f| f.key.clone()),
        1 | 2 => app.data["thread"]["viewer"]["panes"][slot-1]["key"].as_str().map(str::to_owned),
        _ => app.screens.tile_frame(app.screens.plots.tile_for_slot(slot)?).map(|f| f.key.clone()),
    }
}

pub fn dock_plot_targets(app: &Backplane) -> Vec<(usize, String)> {
    let viewer = &app.data["thread"]["viewer"];
    let maximized = viewer["layout"]["maximized"].as_str();
    viewer["tiles"].as_object().into_iter().flatten().filter_map(|(id, tile)| {
        if maximized.is_some_and(|shown| shown != id)
            || !matches!(tile["kind"].as_str(), Some("board" | "gerbers" | "schematic")) { return None; }
        let slot = app.screens.plots.tile_slot(id)?;
        Some((slot, slot_key(app, slot)?))
    }).collect()
}

fn dock_request(app: &Backplane, slot: usize, action: &str, params: serde_json::Value) {
    let Some(tile) = app.screens.plots.tile_for_slot(slot) else { return };
    let target = serde_json::json!({"thread":app.screens.plots.owner, "tile":tile, "slot":slot,
        "key":params["key"], "action":action, "probe":app.screens.plots[slot].probe_at,
        "chunk":params["at"], "piece":params["idx"]});
    let method = if action == "pick" { "kicad.info" } else { "kicad.probe" };
    let _ = app.tx.try_send(Command::DockProbe { method, params, target });
}

fn probe_target_matches(reply: &serde_json::Value, owner: &str, slot: usize, key: Option<&str>) -> bool {
    key.is_some() && reply["thread"].as_str() == Some(owner)
        && reply["slot"].as_u64() == Some(slot as u64) && reply["key"].as_str() == key
}

#[cfg(test)]
mod dock_probe_tests {
    #[test]
    fn replies_follow_the_exact_mount_and_source() {
        let reply = serde_json::json!({"thread":"thread","slot":7,"key":"board"});
        let matches = |owner, slot, key| super::probe_target_matches(&reply, owner, slot, Some(key));
        assert!(matches("thread",7,"board"));
        assert!(!matches("other",7,"board"));
        assert!(!matches("thread",8,"board"));
        assert!(!matches("thread",7,"new-board"));
    }
}

pub fn dock_probe_reply(app: &mut Backplane, reply: &serde_json::Value, cx: &mut Context<Backplane>) {
    let Some(tile) = reply["tile"].as_str() else { return };
    let Some(slot) = app.screens.plots.tile_slot(tile) else { return };
    if !probe_target_matches(reply, &app.screens.plots.owner, slot, slot_key(app, slot).as_deref()) { return; }
    if reply["action"] == "pick" && app.screens.pick_slot != Some(slot) { return; }
    let pv = app.screens.pv(slot);
    if reply["action"] == "pick" {
        let Some(p) = pv.picked.as_ref() else { return };
        if reply["chunk"].as_u64() != Some(p.chunk as u64) || reply["piece"].as_u64() != Some(p.info as u64) { return; }
        let Some(card) = reply["result"]["info"].as_str().and_then(super::plot::card) else { return };
        pv.card = Some(card.clone());
        cross_probe(app, slot, &card);
        flush_pending_ctx(app, slot, cx);
        report_state(app);
    } else if reply["probe"].as_str() == Some(pv.probe_at.as_str()) {
        let pieces = reply["result"]["matches"].as_array().into_iter().flatten().filter_map(|p|
            Some((p[0].as_u64()? as usize, p[1].as_u64()? as usize)));
        if reply["action"] == "frame" {
            frame_on(app, slot, &pieces.collect::<Vec<_>>());
        } else {
            let room = 20000usize.saturating_sub(pv.lit.len());
            pv.lit.extend(pieces.take(room));
        }
    }
}

/// The pieces of the probed part or connection on the plot `key` on canvas `slot`: a part by its `ref` on the schematic and the board (every unit of it);
/// a board net by its name on the board, and on a schematic the groups its pads' pins are in; a schematic wire, label or junction by its group on its own
/// sheet, and on the board the nets of the pins in it (the hub finds those through the other drawing, `card.src`). The hub answers with the pieces of the
/// chunks this client holds (`kicad.probe`); they arrive as `Event::Probe`.
pub fn probe_one(app: &mut Backplane, slot: usize, key: &str, card: &super::plot::Card) {
    if key.is_empty() { return }
    let get = |k: &str| card.rows.iter().find(|r| r.0 == k).map(|r| r.1.clone()).filter(|v| !v.is_empty());

    let board = |k: &str| k.starts_with("0|") || k.starts_with("5|");
    // (a schematic pin names its part as `symbol`: the part is probed)
    let net = get("net").and_then(|n| if board(key) { Some(n) } else if board(&card.src) { Some(format!("{}\u{1}{n}", card.src)) } else { None });
    // (a pin or a symbol is its part; a wire, label or junction is its connection)
    let group = (!card.g.is_empty() && !card.src.is_empty() && !card.title.starts_with("pin") && !card.title.starts_with("symbol")).then(|| format!("{}\u{1}{}", card.src, card.g));
    // (a difference of Gerbers vs board is lit by its place: kicad/gerber/compare.rs)
    for (name, value) in [("ref", get("ref").or_else(|| get("symbol"))), ("net", net), ("g", group), ("at", get("at"))] {
        let Some(value) = value else { continue };
        let params = serde_json::json!({"key":key,"name":name,"value":value});
        if slot >= 3 { dock_request(app, slot, "light", params); }
        else { let _ = app.tx.try_send(Command::Rpc("kicad.probe".into(), crate::screens::settings::Secret(params), ["probe0","probe1","probe2"][slot])); }
    }
}
/// A tapped piece's net and part, lit on every plot the page shows (the web's cross-probe), and kept by the hub.
pub fn cross_probe(app: &mut Backplane, slot: usize, card: &super::plot::Card) {
    let panes = app.data["thread"]["viewer"]["panes"].as_array().cloned().unwrap_or_default();
    let targets: Vec<(usize, String)> = if slot >= 3 {
        dock_plot_targets(app)
    } else if panes.len() >= 3 { vec![(1, panes[0]["key"].as_str().unwrap_or("").to_string()), (2, panes[1]["key"].as_str().unwrap_or("").to_string())] }
        else { vec![(slot, app.screens.plot.frame.as_ref().map(|f| f.key.clone()).unwrap_or_default())] };
    // the source it was picked on goes with it: a connection is found on the other drawing through it
    let mut card = card.clone();
    if card.src.is_empty() { card.src = slot_key(app, slot).unwrap_or_default(); }
    let (card, text) = (&card, card_text(&card));
    // (lit here at once: the hub's copy of this probe, when it comes back, finds it already lit)
    for (s, key) in targets {
        let pv = app.screens.pv(s); pv.probe_at = format!("{key}\u{1}{text}");
        // (a Split's other pane: what it had tapped or was told before is not the probe any more; its bar names this one)
        if s != slot { pv.picked = None; pv.card = Some(card.clone()); }
        probe_one(app, s, &key, card);
    }
    keep_probe(app, Some(card));
    super::xprobe::tapped(app, card);
}
/// The hub's probe on a canvas showing source `key`: lit again (and its card set) when the source or the probe changed since it was last lit; cleared when the
/// hub has none. Called while the page is drawn; the requests go out right after.
pub fn probe_sync(cx: &mut Context<Backplane>, slot: usize, pv: &mut PlotView, key: &str, probe: &str) {
    let tag = format!("{key}\u{1}{probe}");
    if pv.probe_at == tag || key.is_empty() { return }
    // a tap (or a clear) on its way to the hub: what this canvas shows is already that; the hub's older copy waits
    if let Some((sent, at)) = PROBE_SENT.lock().unwrap().clone() {
        if at.elapsed() < std::time::Duration::from_secs(3) {
            if sent != probe { return }
            if pv.probe_at.ends_with(&format!("\u{1}{sent}")) && pv.probe_at.starts_with(&format!("{key}\u{1}")) { pv.probe_at = tag; return }
        }
    }
    let first = pv.probe_at.is_empty();
    pv.probe_at = tag;
    if probe.is_empty() { if !first { pv.card = None; pv.picked = None; pv.lit.clear(); } return }
    let Some(card) = super::plot::card(probe) else { return };
    eprintln!("GPUI_LOG {}", serde_json::json!({"event": "probe_sync", "slot": slot, "key": key, "probe": probe}));
    // the same probe on the same source is already lit (the tap that made it); otherwise light it here
    pv.card = Some(card.clone()); pv.lit.clear();
    let key = key.to_string();
    let expected = pv.probe_at.clone();
    cx.spawn(async move |this, cx| { let _ = this.update(cx, |app, _| {
        if app.screens.plots[slot].probe_at == expected { probe_one(app, slot, &key, &card); }
    }); }).detach();
}

/// The box (plot micrometres) around the lit pieces on these chunks, padded so the part sits in some of its surroundings; None with nothing lit.
pub fn lit_box(chunks: &[std::sync::Arc<super::plot::Chunk>], lit: &[(usize, usize)]) -> Option<[f32; 4]> {
    let mut b = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
    for (ci, i) in lit { let Some(c) = chunks.get(*ci) else { continue }; for p in c.pieces.iter().filter(|p| p.info as usize == *i) { b = [b[0].min(p.bbox[0]), b[1].min(p.bbox[1]), b[2].max(p.bbox[2]), b[3].max(p.bbox[3])]; } }
    if b[0] > b[2] { return None }
    // the piece and its neighbourhood: at least 3 mm round it (a difference of a tenth of a mm is seen among the copper it is in)
    let pad = (b[2] - b[0]).max(b[3] - b[1]) * 0.6 + 3000.;
    Some([b[0] - pad, b[1] - pad, b[2] + pad, b[3] + pad])
}
/// "Bring it into view" (0.14's probe chip): canvas `slot`'s camera on the probed part (its pieces asked of the hub by its ref; the answer comes as
/// `Event::Probe(3 + slot, ..)`, `frame_on`), or on the lit net or piece when there is no part.
pub fn bring_into_view(app: &mut Backplane, slot: usize) {
    let key = slot_key(app, slot).unwrap_or_default();
    let card = app.screens.pv(slot).card.clone().or_else(|| app.data["thread"]["viewer"]["probe"].as_str().and_then(super::plot::card));
    // a part by its reference; a place (Gerbers vs board's difference) by its `at`: asked again, framed when the answer comes
    let r = card.and_then(|c| c.rows.iter().find(|x| x.0 == "ref" || x.0 == "symbol").map(|x| ("ref", x.1.clone())).or_else(|| c.rows.iter().find(|x| x.0 == "at").map(|x| ("at", x.1.clone())))).filter(|r| !r.1.is_empty());
    if let (Some((name, r)), false) = (r, key.is_empty()) {
        let params = serde_json::json!({"key":key,"name":name,"value":r});
        if slot >= 3 { dock_request(app, slot, "frame", params); }
        else { let _ = app.tx.try_send(Command::Rpc("kicad.probe".into(), crate::screens::settings::Secret(params), ["probe3","probe4","probe5"][slot])); }
        return
    }
    let lit = app.screens.pv(slot).lit.clone();
    frame_on(app, slot, &lit);
}
/// The camera of canvas `slot` on these pieces, no closer than 12 times the whole drawing's fit.
pub fn frame_on(app: &mut Backplane, slot: usize, pieces: &[(usize, usize)]) {
    let key = slot_key(app, slot).unwrap_or_default();
    let Some(f) = app.screens.plot.frame_for(&key) else { return };
    let chunks = f.chunks.clone();
    let pv = app.screens.pv(slot);
    let (Some(b), Some(bounds)) = (lit_box(&chunks, pieces), pv.bounds) else { return };
    let (w, h) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
    let mut v = View::fit(b, w.max(10.), h.max(10.));
    if pv.fitted > 0. { v.scale = v.scale.min(pv.fitted * 40.); }
    pv.view = Some(v); pv.touched = true;
}
/// What the viewer shows now, for the hub's `viewer.state` (an agent's viewer_show answers with it): the page, its source, the part (Mech), the sheet (schematic), the active layer and the tapped piece. Sent only on change.
/// Pure viewer state snapshot reported to the hub for `viewer_show` read-back (includes `gerbers` and any `empty` reason).
pub fn state_json(v: &serde_json::Value, card: Option<&super::plot::Card>, lit: usize) -> serde_json::Value {
    let open = v["open"].as_str().unwrap_or("");
    let key = v["key"].as_str().unwrap_or("");
    let layer = v["layerHead"].as_str().filter(|h| h.starts_with("Layer")).map(|h| h.trim_start_matches("Layer: ").to_string());
    let empty = v["empty"].as_str().filter(|s| !s.is_empty());
    let mut state = serde_json::json!({"open": open, "key": key,
        "part": if open == "mech" { v["mech"]["rel"].clone() } else { serde_json::Value::Null },
        "sheet": if open == "schematic" { serde_json::json!(key.splitn(3, '|').nth(2).unwrap_or("")) } else { serde_json::Value::Null },
        "layer": layer, "layerMode": v["layerMode"],
        "selection": card.map(|c| serde_json::json!({"title": c.title, "rows": c.rows.iter().map(|r| serde_json::json!([r.0, r.1])).collect::<Vec<_>>()})),
        "lit": lit});
    // what an agent's show is read back against: Split's panes' keys (the board it draws is the pane keyed `0|`), Files' folder and a preview's file
    // this client reports the fields an agent's show is read back from: a hub that finds none reads it back as it always did
    state["report"] = serde_json::json!(2);
    // a stored layout of several tiles: what it holds ("kind\tsource"), since the page is only the focused tile's
    // (only the tiles on screen: a maximized tile hides the rest)
    if super::viewer::is_tiled(v) {
        let visible = v["layout"]["maximized"].as_str().filter(|m| !m.is_empty());
        if let Some(ts) = v["tiles"].as_object() {
            state["tiles"] = serde_json::json!(ts.iter().filter(|(id, _)| visible.map_or(true, |m| m == id.as_str())).map(|(_, t)| format!("{}\t{}", t["kind"].as_str().unwrap_or(""), t["source"].as_str().unwrap_or(""))).collect::<Vec<_>>());
        }
    }
    if open == "split" { state["panes"] = serde_json::json!(v["panes"].as_array().map(|ps| ps.iter().filter_map(|p| p["key"].as_str()).collect::<Vec<_>>()).unwrap_or_default()); }
    if open == "files" { state["dir"] = serde_json::json!(v["files"]["trail"].as_array().and_then(|t| t.last()).and_then(|c| c["value"].as_str()).unwrap_or("")); }
    if matches!(open, "image" | "pdf" | "text") { state["file"] = v["file"]["url"].clone(); }
    if v["gerbers"] == true { state["gerbers"] = serde_json::json!(true); }
    if let Some(e) = empty { state["empty"] = serde_json::json!(e); }
    state
}
pub fn report_state(app: &mut Backplane) {
    let v = app.data["thread"]["viewer"].clone();
    let (card, lit) = if let Some(slot) = v["layout"]["focus"].as_str().and_then(|id| app.screens.plots.tile_slot(id)) {
        let pv = &app.screens.plots[slot];
        (pv.card.clone(), pv.lit.len())
    } else {
        let card = (0..3).find_map(|i| app.screens.plots[i].card.clone());
        (card, (0..3).map(|i| app.screens.plots[i].lit.len()).sum())
    };
    let mut state = state_json(&v, card.as_ref(), lit);
    // the embedded KiCad in this window's pane (Follow agent follows into it: host kicad/follow.rs); a window that cannot hold KiCad says false
    state["kicad"] = serde_json::json!(app.screens.kicad_shown.0); state["kicadFrame"] = serde_json::json!(app.screens.kicad_shown.1);
    // the thread too: the same page of another thread is news to the hub (whose page holds KiCad)
    let text = format!("{}\t{state}", app.selected);
    if text == app.screens.last_state || app.selected.is_empty() { return }
    app.screens.last_state = text;
    let _ = app.tx.try_send(Command::Rpc("viewer.state".into(), crate::screens::settings::Secret(serde_json::json!({"thread": app.selected, "state": state})), "vstate"));
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::viewers::layers::Masks;
    use core::prelude::v1::test;

    #[test]
    fn plot_pan_moves_the_camera_with_the_button_that_started_it() {
        let motion = |pressed_button| MouseMoveEvent {
            position: point(px(30.), px(50.)),
            pressed_button,
            modifiers: Modifiers::default(),
        };
        for button in [MouseButton::Left, MouseButton::Middle, MouseButton::Right] {
            let mut plot = PlotView {
                drag: Some((10., 10.)),
                drag_act: Some(Action::Pan),
                drag_btn: Some(button),
                view: Some(View { cx: 0., cy: 0., scale: 2. }),
                bounds: Some(Bounds::new(point(px(0.), px(0.)), size(px(300.), px(200.)))),
                ..PlotView::default()
            };
            assert!(!plot_drag(&mut plot, &motion(None)));
            let other = if button == MouseButton::Left { MouseButton::Right } else { MouseButton::Left };
            assert!(!plot_drag(&mut plot, &motion(Some(other))));
            assert!(plot_drag(&mut plot, &motion(Some(button))));
            let camera = plot.view.unwrap();
            assert_eq!((camera.cx, camera.cy), (-10., -20.));
            assert_eq!(plot.drag, Some((30., 50.)));
        }
    }

    #[test]
    fn stale_tessellation_releases_its_originating_slot() {
        let slot = PlotView::default();
        let job = slot.tess_ahead.clone();
        assert!(!job.replace(true));
        assert!(!finish_tess(&job, false));
        assert!(!slot.tess_ahead.replace(true));
    }
    #[test] fn the_plan_is_drawn_on_the_board_only_while_its_panel_is_open() {
        assert!(plan_shown(&serde_json::json!({"open": "plan"})));
        for st in [serde_json::json!({"open": ""}), serde_json::json!({"open": "bom"}), serde_json::Value::Null] { assert!(!plan_shown(&st), "{st}"); }
    }
    #[test] fn the_geometry_survives_a_layer_change_and_is_remade_only_for_another_plot_zoom_or_canvas() {
        let a = std::sync::Arc::new(Chunk::default()); let b = std::sync::Arc::new(Chunk::default());
        let v = View { cx: 1., cy: 2., scale: 0.5 }; let bx = Bounds::new(point(px(10.), px(20.)), size(px(300.), px(200.)));
        let k = TessKey::of(&[a.clone(), b.clone()], &v, bx, 0.0);
        let of = |cs: &[std::sync::Arc<Chunk>], v: &View, bx: Bounds<Pixels>| k.moved(&TessKey::of(cs, v, bx, 0.0));
        // a layer toggle changes only the paint's order and fades: the geometry is the same plot at the same camera
        assert_eq!(of(&[a.clone(), b.clone()], &v, bx), Some((0.0, 0.0)));
        assert_eq!(of(&[a.clone(), b.clone()], &v, bx), Some((0.0, 0.0)), "another order or fade: still the same geometry");
        assert_eq!(of(&[a.clone(), std::sync::Arc::new(Chunk::default())], &v, bx), None, "a chunk replaced");
        assert_eq!(of(&[a.clone(), b.clone()], &View { scale: 0.6, ..v }, bx), None, "zoomed");
        assert_eq!(of(&[a.clone(), b.clone()], &v, Bounds::new(point(px(10.), px(20.)), size(px(301.), px(200.)))), None, "resized");
        assert_eq!(of(&[a, b], &View { cx: 3., ..v }, bx), None, "moved, and these paths reach no further than the canvas");
    }
    #[test] fn a_layer_toggle_recomposites_the_fade_and_order_and_copies_no_paths() {
        let mk = |layer: u32, color: u32, alpha: f32| std::sync::Arc::new(Chunk { layer, color, alpha, caps: vec![0., 0., 100., 0., 0.5], ..Default::default() });
        let copper = mk(0, 0xc83434, 1.0); let silk = mk(26, 0xb0b0b0, 0.9);
        let chunks = [copper.clone(), silk.clone()];
        let v = View { cx: 0., cy: 0., scale: 1.0 }; let b = Bounds::new(point(px(0.), px(0.)), size(px(500.), px(400.)));
        let geo = Geo::tessellate(&chunks, &v, b.origin, 500., 400., 0.0, None);
        // the masks as the hub sends them: silk dimmed, copper lifted
        let order_all = crate::viewers::layers::plan(&[0, 26], &Masks::default());
        let order_dim = crate::viewers::layers::plan(&[0, 26], &Masks { off: 0, dim: 1 << 26, lift: 0 });
        let order_hidden = crate::viewers::layers::plan(&[0, 26], &Masks { off: 1 << 26, dim: 0, lift: crate::viewers::layers::NO_LIFT });
        // a toggle keeps the geometry: the same key answers the same camera
        assert!(geo.key.same_plot(&TessKey::of(&chunks, &v, b, 0.0)));
        // everything shows, unfaded in the geometry
        assert_eq!(geo.chunks.len(), 2);
        let (paths, col, _) = geo.chunks[0].clone().unwrap();
        assert_eq!(col.a, 1.0); assert_eq!(paths.len(), 1, "one stroke path for the chunk's capsules");
        // the composite applies the fades: the dimmed silk at a quarter of its own alpha, the lifted copper last at full strength
        let flat_all = composite(&geo, &order_all);
        let flat_dim = composite(&geo, &order_dim);
        assert_eq!(flat_all.len(), 2); assert_eq!(flat_dim.len(), 2);
        assert_eq!(flat_all[0].1.a, 1.0);
        assert!((flat_dim[0].1.a - 0.9 * 0.25).abs() < 1e-6, "the dimmed layer at a quarter of its own alpha");
        assert!(std::sync::Arc::ptr_eq(&flat_dim[0].0, &flat_all[1].0), "the dimmed silk is the same allocation");
        assert!((flat_dim[1].1.a - 1.0).abs() < 1e-6, "the lifted copper full, and last");
        assert!(std::sync::Arc::ptr_eq(&flat_dim[1].0, &flat_all[0].0), "compositing copies no paths");
        // a hidden layer is left out of the paint list
        let flat_hidden = composite(&geo, &order_hidden);
        assert_eq!(flat_hidden.len(), 1); assert_eq!(flat_hidden[0].0.as_ptr(), geo.chunks[0].as_ref().unwrap().0.as_ptr());
        // a chunk with nothing to draw is None, and composites to nothing
        let empty = [std::sync::Arc::new(Chunk { layer: 3, ..Default::default() })];
        let geo_empty = Geo::tessellate(&empty, &v, b.origin, 500., 400., 0.0, None);
        assert!(geo_empty.chunks[0].is_none());
        assert!(composite(&geo_empty, &[(0, 1.0)]).is_empty());
    }
    #[test] fn the_geometry_of_the_whole_plot_is_remade_only_past_its_reach() {
        // a chunk entirely outside the canvas culls: the geometry then serves only the cameras its pad covers
        let far = std::sync::Arc::new(Chunk { layer: 0, caps: vec![1e7, 1e7, 1.1e7, 1e7, 10.], ..Default::default() });
        let v = View { cx: 0., cy: 0., scale: 1.0 }; let b = Bounds::new(point(px(0.), px(0.)), size(px(500.), px(400.)));
        let geo = Geo::tessellate(&[far], &v, b.origin, 500., 400., 0.0, None);
        assert!(geo.culled, "something lay outside");
        let near = std::sync::Arc::new(Chunk { layer: 0, caps: vec![10., 10., 100., 10., 10.], ..Default::default() });
        let geo = Geo::tessellate(&[near], &v, b.origin, 500., 400., 0.0, None);
        assert!(!geo.culled, "the whole plot is on the canvas");
    }
    #[test] fn a_replot_makes_only_the_chunks_it_changed() {
        let mk = |color: u32, x: f32| std::sync::Arc::new(Chunk { layer: 0, color, alpha: 1.0, caps: vec![x, 0., x + 100., 0., 2.], ..Default::default() });
        let (a, b, c) = (mk(0xc83434, -200.), mk(0x00cc00, -50.), mk(0x3366ff, 100.));
        let v = View { cx: 0., cy: 0., scale: 1.0 }; let bd = Bounds::new(point(px(0.), px(0.)), size(px(500.), px(400.)));
        let first = Geo::tessellate(&[a.clone(), b.clone(), c.clone()], &v, bd.origin, 500., 400., 400., None);
        // a save while the board is watched: one chunk of the plot comes back new, the rest are the allocations the plot on show has
        let b2 = mk(0x00cc00, -50.);
        let (next, made) = Geo::renew(Some(&first), &[a.clone(), b2.clone(), c.clone()], &v, bd.origin, 500., 400., 400., None);
        assert_eq!(made, 1, "only the chunk that changed is made again");
        assert!(std::sync::Arc::ptr_eq(&next.chunks[0].as_ref().unwrap().0, &first.chunks[0].as_ref().unwrap().0), "an unchanged chunk keeps its paths");
        assert!(std::sync::Arc::ptr_eq(&next.chunks[2].as_ref().unwrap().0, &first.chunks[2].as_ref().unwrap().0));
        assert!(!std::sync::Arc::ptr_eq(&next.chunks[1].as_ref().unwrap().0, &first.chunks[1].as_ref().unwrap().0), "the changed one is new");
        // and the geometry is of the plot now on show, where this camera wants it
        assert_eq!(next.key.moved(&TessKey::of(&[a, b2, c], &v, bd, 0.0)), Some((0.0, 0.0)));
        assert_eq!(composite(&next, &[(0, 1.0), (1, 1.0), (2, 1.0)]).len(), 3);
    }
    #[test] fn a_replot_at_a_moved_camera_keeps_the_paths_where_they_were_made_and_moves_them() {
        let mk = |x: f32| std::sync::Arc::new(Chunk { layer: 0, color: 0xc83434, alpha: 1.0, caps: vec![x, 0., x + 100., 0., 2.], ..Default::default() });
        let chunks = [mk(-200.), mk(0.), mk(100.)];
        let v = View { cx: 0., cy: 0., scale: 1.0 }; let bd = Bounds::new(point(px(0.), px(0.)), size(px(500.), px(400.)));
        let first = Geo::tessellate(&chunks, &v, bd.origin, 500., 400., 400., None);
        // the camera moved (the person dragged, then the file was saved): nothing changed, so nothing is made again
        let dragged = v.pan(30., 10.);
        let (next, made) = Geo::renew(Some(&first), &chunks, &dragged, bd.origin, 500., 400., 400., None);
        assert_eq!(made, 0);
        assert_eq!(next.key.at, first.key.at, "the kept paths stay where they were made, and one offset moves them all");
        assert_eq!(next.key.shifted(&TessKey::of(&chunks, &dragged, bd, 0.0)), Some((30.0, 10.0)));
    }
    #[test] fn a_zoom_resize_or_a_camera_past_the_kept_paths_makes_the_whole_plot_again() {
        let mk = |x: f32| std::sync::Arc::new(Chunk { layer: 0, color: 0xc83434, alpha: 1.0, caps: vec![x, 0., x + 100., 0., 2.], ..Default::default() });
        let chunks = [mk(-200.), mk(0.), mk(100.)];
        let v = View { cx: 0., cy: 0., scale: 1.0 }; let bd = Bounds::new(point(px(0.), px(0.)), size(px(500.), px(400.)));
        let first = Geo::tessellate(&chunks, &v, bd.origin, 500., 400., 400., None);
        assert_eq!(Geo::renew(Some(&first), &chunks, &View { scale: 2.0, ..v }, bd.origin, 500., 400., 400., None).1, 3, "zoomed");
        assert_eq!(Geo::renew(Some(&first), &chunks, &v, bd.origin, 800., 640., 400., None).1, 3, "resized");
        assert_eq!(Geo::renew(Some(&first), &chunks, &v.pan(-401., 0.), bd.origin, 500., 400., 400., None).1, 3, "further than the kept paths reach");
        assert_eq!(Geo::renew(None, &chunks, &v, bd.origin, 500., 400., 400., None).1, 3, "nothing kept");
    }
    #[test] fn a_chunk_culled_at_the_old_camera_is_made_again_not_kept_part_whole() {
        let near = std::sync::Arc::new(Chunk { layer: 0, color: 0xc83434, alpha: 1.0, caps: vec![0., 0., 100., 0., 2.], ..Default::default() });
        let far = std::sync::Arc::new(Chunk { layer: 0, color: 0x00cc00, alpha: 1.0, caps: vec![1e7, 1e7, 1.1e7, 1e7, 2.], ..Default::default() });
        let v = View { cx: 0., cy: 0., scale: 1.0 }; let bd = Bounds::new(point(px(0.), px(0.)), size(px(500.), px(400.)));
        let first = Geo::tessellate(&[near.clone(), far.clone()], &v, bd.origin, 500., 400., 400., None);
        assert!(first.culled, "the far chunk lay outside"); assert!(first.chunks[1].is_none(), "it has nothing on this canvas");
        let (next, made) = Geo::renew(Some(&first), &[near.clone(), far.clone()], &v.pan(-30., 0.), bd.origin, 500., 400., 400., None);
        assert_eq!(made, 1, "a chunk that was culled has only part of its paths: it is made again");
        assert!(std::sync::Arc::ptr_eq(&next.chunks[0].as_ref().unwrap().0, &first.chunks[0].as_ref().unwrap().0), "the whole one is kept");
        assert!(next.culled, "it is still outside this canvas");
    }
    #[test] fn a_replot_while_panned_with_zero_pad_keeps_its_offset_and_covers_the_shifted_viewport() {
        let near = std::sync::Arc::new(Chunk { layer: 0, color: 0xc83434, alpha: 1.0, caps: vec![0., 0., 100., 0., 2.], ..Default::default() });
        let far = std::sync::Arc::new(Chunk { layer: 0, color: 0x00cc00, alpha: 1.0, caps: vec![1e7, 1e7, 1.1e7, 1e7, 2.], ..Default::default() });
        let v = View { cx: 0., cy: 0., scale: 1.0 }; let bd = Bounds::new(point(px(0.), px(0.)), size(px(500.), px(400.)));
        let first = Geo::tessellate(&[near.clone(), far.clone()], &v, bd.origin, 500., 400., 400., None);
        // pan 200 px right so the viewport now covers x in [-450, 50]; a new chunk at x = -400 is visible on the panned canvas
        // but outside `first`'s unpadded canvas ([-250, 250])
        let panned = v.pan(200., 0.);
        let edge_chunk = std::sync::Arc::new(Chunk { layer: 1, color: 0x0000cc, alpha: 1.0, caps: vec![-400., 0., -380., 0., 2.], ..Default::default() });
        let chunks = [near.clone(), far.clone(), edge_chunk];
        let (next, made) = Geo::renew(Some(&first), &chunks, &panned, bd.origin, 500., 400., 0.0, None);
        assert_eq!(made, 2, "only the culled and new chunks are tessellated");
        assert!(next.chunks[2].is_some(), "the new chunk at the panned viewport edge must not be clipped");
        let now = TessKey::of(&chunks, &panned, bd, 0.0);
        assert_eq!(next.key.shifted(&now), Some((200.0, 0.0)), "the renewed geometry still shifts to the panned camera");
    }
    #[test] fn a_replot_of_a_board_costs_the_chunks_it_changed() {
        // the same board-sized stand-in as the layer-toggle test: 24 chunks, then a save that changed one of them
        let mut chunks: Vec<std::sync::Arc<Chunk>> = Vec::new();
        for layer in [0u32, 1, 2, 26] {
            for k in 0..6 {
                let mut caps = Vec::new();
                for t in 0..400 { let x = (t * 731 + k * 97 + layer * 13) % 300_000; let y = (t * 617 + k * 211) % 250_000; caps.extend([x as f32, y as f32, (x + 900) as f32, y as f32, 60.]); }
                chunks.push(std::sync::Arc::new(Chunk { layer, color: 0xc83434, alpha: 1.0, r: 60., caps, ..Default::default() }));
            }
        }
        let v = View { cx: 150_000., cy: 125_000., scale: 0.004 }; let b = Bounds::new(point(px(0.), px(0.)), size(px(1400.), px(1000.)));
        let t0 = std::time::Instant::now();
        let first = Geo::tessellate(&chunks, &v, b.origin, 1400., 1000., 600., None);
        let whole_ms = t0.elapsed().as_secs_f64() * 1e3;
        assert!(!first.culled, "the whole board is on the canvas here, as the fit view has it");
        let mut changed = chunks.clone();
        changed[7] = std::sync::Arc::new(Chunk { layer: 1, color: 0xc83434, alpha: 1.0, r: 60., caps: vec![150_000., 125_000., 160_000., 125_000., 60.], ..Default::default() });
        let t1 = std::time::Instant::now();
        let (next, made) = Geo::renew(Some(&first), &changed, &v, b.origin, 1400., 1000., 600., None);
        let one_ms = t1.elapsed().as_secs_f64() * 1e3;
        eprintln!("a save on a 24-chunk board: {made} chunk made in {one_ms:.2} ms against {whole_ms:.1} ms for the whole plot");
        assert_eq!(made, 1);
        assert!(one_ms < whole_ms / 4.0, "one chunk of twenty-four should be far under the whole plot ({one_ms:.2} vs {whole_ms:.1} ms)");
        assert_eq!(composite(&next, &(0..24).map(|i| (i, 1.0)).collect::<Vec<_>>()).len(), 24);
    }
    #[test] fn tessellating_a_board_once_then_toggling_layers_costs_only_the_composite() {
        // a board-sized stand-in: 24 chunks of tracks, vias and zone fills over 300 x 250 mm
        let mut chunks: Vec<std::sync::Arc<Chunk>> = Vec::new();
        for layer in [0u32, 1, 2, 26] {
            for k in 0..6 {
                let mut caps = Vec::new(); let mut polys = Vec::new();
                for t in 0..400 { let x = (t * 731 + k * 97 + layer * 13) % 300_000; let y = (t * 617 + k * 211) % 250_000; caps.extend([x as f32, y as f32, (x + 900) as f32, y as f32, 60.]); }
                polys.push(vec![0., 0., 290_000., 0., 290_000., 240_000., 0., 240_000.]);
                chunks.push(std::sync::Arc::new(Chunk { layer, color: 0xc83434, alpha: 1.0, r: 60., caps, polys, ..Default::default() }));
            }
        }
        let v = View { cx: 150_000., cy: 125_000., scale: 2.0 }; let b = Bounds::new(point(px(0.), px(0.)), size(px(1200.), px(900.)));
        let t0 = std::time::Instant::now();
        let geo = Geo::tessellate(&chunks, &v, b.origin, 1200., 900., 0.0, None);
        let tess_ms = t0.elapsed().as_secs_f64() * 1e3;
        let layers = [0u32, 1, 2, 26];
        let toggles = [Masks::default(), Masks { off: 1, dim: 0, lift: 255 }, Masks { off: 1 | 2, dim: 0, lift: 0 }, Masks { off: 0, dim: 1 << 26, lift: 2 }];
        let t1 = std::time::Instant::now();
        let mut n = 0;
        for m in toggles.iter().cycle().take(64) { let order = crate::viewers::layers::plan(&layers, m); n += composite(&geo, &order).len(); }
        let comp_ms = t1.elapsed().as_secs_f64() * 1e3 / 64.;
        eprintln!("layer toggle on a 24-chunk board: tessellate {tess_ms:.1} ms once, composite {comp_ms:.3} ms a toggle ({n} paths over the runs)");
        assert!(comp_ms < tess_ms / 10.0, "compositing a toggle should be far under tessellating ({comp_ms:.3} vs {tess_ms:.1} ms)");
    }
    #[test] fn a_drag_moves_the_kept_paths_until_the_camera_is_past_what_they_cover() {
        let a = std::sync::Arc::new(Chunk::default());
        let v = View { cx: 100., cy: 200., scale: 0.5 }; let bx = Bounds::new(point(px(10.), px(20.)), size(px(800.), px(600.)));
        assert_eq!(tess_pad(800., 600.), 400.0); assert_eq!(tess_pad(100., 80.), 200.0, "a small canvas still covers a short drag"); assert_eq!(tess_pad(5000., 900.), 1200.0);
        let k = TessKey::of(&[a.clone()], &v, bx, 400.0);
        let at = |v: &View, bx: Bounds<Pixels>| k.moved(&TessKey::of(&[a.clone()], v, bx, 0.0));
        // the plot dragged 30 px right and 10 px down: the camera's centre goes the other way, 60 and 20 plot units at this zoom
        let dragged = v.pan(30., 10.);
        assert_eq!(at(&dragged, bx), Some((30.0, 10.0)), "the paths follow the pointer");
        assert_eq!(at(&v.pan(-400., 0.), bx), Some((-400.0, 0.0)), "as far as they were made");
        assert_eq!(at(&v.pan(-401., 0.), bx), None, "past it they are made again");
        assert_eq!(at(&v.pan(0., 500.), bx), None);
        // paths of the whole plot serve the camera wherever it goes
        let mut whole = k.clone(); whole.pad = f32::INFINITY;
        assert_eq!(whole.moved(&TessKey::of(&[a.clone()], &v.pan(0., 5000.), bx, 0.0)), Some((0.0, 5000.0)));
        // the canvas itself moved in the window (a pane beside it changed width by the same amount on both sides): the paths go with it
        assert_eq!(at(&v, Bounds::new(point(px(25.), px(20.)), size(px(800.), px(600.)))), Some((15.0, 0.0)));
        // and a moved plot is where a tessellation at the new camera would put it: a plot point's pixel is the same either way
        let (w, h) = (800., 600.); let p = (140., 260.);
        let (was, now) = (v.to_px(p.0, p.1, w, h), dragged.to_px(p.0, p.1, w, h));
        assert!((was.0 + 30.0 - now.0).abs() < 1e-3 && (was.1 + 10.0 - now.1).abs() < 1e-3);
    }
    #[test] fn a_track_across_the_canvas_with_both_ends_outside_is_drawn() {
        let (w, h, m) = (800., 600., 50.);
        assert!(crosses((-500., 300.), (1500., 300.), w, h, m), "across, both ends out");
        assert!(crosses((-500., -400.), (900., 900.), w, h, m), "a diagonal across");
        assert!(crosses((10., 10.), (20., 20.), w, h, m) && crosses((-30., 10.), (-20., 20.), w, h, m), "inside, and inside the margin");
        assert!(!crosses((-500., 300.), (-60., 300.), w, h, m) && !crosses((900., 0.), (2000., 600.), w, h, m), "both ends beyond one side");
        assert!(!crosses((0., -300.), (800., -51.), w, h, m) && !crosses((0., 651.), (800., 900.), w, h, m));
    }
    #[test] fn a_polylines_pieces_too_short_to_show_are_left_out_and_the_line_stays_whole() {
        // an arc of 40 pieces a tenth of a pixel long, then a long piece: drawn as the pieces that reach a quarter pixel, each from where the last drawn one ended
        let pt = |k: usize| (k as f32 * 0.1, 0.0f32); let mut last = None; let mut drawn: Vec<((f32, f32), (f32, f32))> = Vec::new();
        let mut pieces: Vec<((f32, f32), (f32, f32))> = (0..40).map(|k| (pt(k), pt(k + 1))).collect(); pieces.push((pt(40), (50.0, 30.0)));
        for (a, b) in &pieces {
            let from = step(last, *a, *a, *b); // (plot units are pixels here)
            last = Some((*b, match from { Some(_) => *b, None => last.map_or(*b, |l: ((f32, f32), (f32, f32))| l.1) }));
            if let Some(f) = from { drawn.push((f, *b)); }
        }
        assert!(drawn.len() >= 12 && drawn.len() <= 16, "{} pieces drawn of 41", drawn.len());
        assert_eq!(drawn[0], (pt(0), pt(1)), "the first piece is drawn whole, however short");
        for w in drawn.windows(2) { assert_eq!(w[0].1, w[1].0, "no gap: each piece starts where the last drawn one ended"); }
        assert_eq!(drawn.last().unwrap().1, (50.0, 30.0)); assert!((drawn.last().unwrap().0 .0 - 4.0).abs() < FINE, "the long piece starts within a quarter pixel of the arc's end");
        // a piece that does not go on from the one before is drawn whole
        assert_eq!(step(Some(((9.0, 9.0), (9.0, 9.0))), (0.0, 0.0), (0.0, 0.0), (0.1, 0.0)), Some((0.0, 0.0)));
        assert_eq!(step(None, (0.0, 0.0), (0.0, 0.0), (0.1, 0.0)), Some((0.0, 0.0)));
    }
    #[test] fn an_outline_loses_only_the_points_too_close_to_show() {
        let v = View { cx: 0., cy: 0., scale: 1.0 }; let (w, h) = (0., 0.); let mut out = Vec::new();
        // a square of 10 px with a run of points a tenth of a pixel apart along one side, and its last point on its first
        let mut p = vec![0., 0.]; for k in 1..=100 { p.extend([k as f32 * 0.1, 0.]); } p.extend([10., 10., 0., 10., 0.05, 0.05]);
        outline(&p, &v, w, h, &mut out);
        assert_eq!(out.first(), Some(&(0., 0.))); assert_eq!(out.last(), Some(&(0., 10.)), "the point on the first is left out");
        assert!(out.len() >= 34 && out.len() <= 38, "{} points: about three a pixel along the fine side", out.len());
        for q in out.windows(2) { assert!((q[1].0 - q[0].0).abs() >= FINE || (q[1].1 - q[0].1).abs() >= FINE); }
        assert!(out.iter().any(|q| (q.0 - 10.).abs() < FINE && q.1 == 0.) && out.contains(&(10., 10.)), "the corners stay within a quarter pixel");
        // zoomed in ten times, every point shows
        outline(&p, &View { scale: 10.0, ..v }, w, h, &mut out); assert_eq!(out.len(), 104);
        // a pad a fifth of a pixel wide is smaller than can be seen
        outline(&[0., 0., 0.2, 0., 0.2, 0.2, 0., 0.2], &v, w, h, &mut out); assert!(out.len() < 3);
        // one of half a pixel still is
        outline(&[0., 0., 0.5, 0., 0.5, 0.5, 0., 0.5], &v, w, h, &mut out); assert_eq!(out.len(), 4);
    }
    #[test] fn the_lit_box_is_the_lit_pieces_padded() {
        let c = super::super::plot::Chunk { pieces: vec![super::super::plot::Piece { info: 7, bbox: [0., 0., 1000., 500.], at: 0, n: 0, kind: 0 }, super::super::plot::Piece { info: 8, bbox: [9e5, 9e5, 9.1e5, 9.1e5], at: 0, n: 0, kind: 0 }], ..Default::default() };
        let b = lit_box(&[std::sync::Arc::new(c)], &[(0, 7)]).unwrap();
        assert_eq!(b, [-3600., -3600., 4600., 4100.], "3 mm round it at least, for its neighbourhood");
        assert!(lit_box(&[], &[(0, 7)]).is_none());
    }
    #[test] fn a_probe_lights_the_pieces_themselves_not_their_boxes() {
        use super::super::plot::Piece;
        // a copper chunk: a two-segment track (info 3), another net's track (info 4), a via dot (info 3); a zone fill and a pad of info 3 on another chunk
        let track = Chunk { own: true, authored: true, layer: 0, color: 0xc83434, alpha: 1.0, r: 100., pts: vec![0., 0., 1000., 0., 1000., 1000.,  5000., 0., 6000., 0.,  2000., 2000.],
            pieces: vec![Piece { info: 3, bbox: [-100., -100., 1100., 1100.], at: 0, n: 3, kind: 1 }, Piece { info: 4, bbox: [4900., -100., 6100., 100.], at: 6, n: 2, kind: 1 }, Piece { info: 3, bbox: [1900., 1900., 2100., 2100.], at: 10, n: 1, kind: 2 }], ..Default::default() };
        let fills = Chunk { layer: 1, color: 0x4d7fc4, alpha: 0.6, pts: vec![0., 0., 9000., 0., 9000., 9000.,  0., 0., 300., 0., 300., 300.],
            pieces: vec![Piece { info: 3, bbox: [0., 0., 9000., 9000.], at: 0, n: 3, kind: 0 }, Piece { info: 3, bbox: [0., 0., 300., 300.], at: 6, n: 3, kind: 0 }], ..Default::default() };
        let mark = Chunk { layer: 40, own: true, pts: vec![0., 0., 10., 0., 10., 10.], pieces: vec![Piece { info: 3, bbox: [0., 0., 10., 10.], at: 0, n: 3, kind: 0 }], ..Default::default() };
        let chunks = [std::sync::Arc::new(track), std::sync::Arc::new(fills), std::sync::Arc::new(mark)];
        let lit = [(0usize, 3usize), (1, 3), (2, 3)];
        let (ls, edges, dots) = lit_chunks(&chunks, &[(0, 0.25), (1, 1.0), (2, 1.0)], &lit, 50.);
        assert_eq!(ls.len(), 2, "the comparison's mark is boxed, not lit here");
        assert_eq!(ls[0].caps, vec![0., 0., 1000., 0., 100.,  1000., 0., 1000., 1000., 100.,  2000., 2000., 2000., 2000., 100.], "the net's track segments and its via; the other net's track is left out");
        assert_eq!((ls[0].own, ls[0].color, ls[0].alpha), (true, 0xc83434, 1.0), "in its own colour");
        assert_eq!(ls[1].polys.len(), 2, "its zone and its pad, as fills");
        assert_eq!(edges, vec![vec![0., 0., 300., 0., 300., 300.]], "the edge goes round the small fill (a pad), not a zone");
        assert_eq!(dots, vec![[2000., 2000., 100.]]);
        // zoomed far out, a lit stroke is never thinner than asked
        let (thin, _, d) = lit_chunks(&chunks, &[(0, 1.0)], &lit, 900.);
        assert!(thin[0].caps.chunks_exact(5).all(|s| s[4] == 450.) && d[0][2] == 450., "{:?}", thin[0].caps);
        // a hidden layer (not in the order) lights nothing
        assert!(lit_chunks(&chunks, &[(1, 1.0)], &[(0, 3)], 50.).0.is_empty());
    }
    #[test] fn an_untouched_camera_is_fitted_again_when_the_canvas_size_changes() {
        assert!(refit_needed(false, (480., 600.), 520., 930.));
        assert!(!refit_needed(false, (520., 930.), 521., 929.), "a pixel of jitter is not a change");
        assert!(!refit_needed(true, (480., 600.), 520., 930.), "a camera the person moved stays where they left it");
    }
    /// What the hub reads an agent's show back against: Split's pane keys, Files' folder, a preview's file.
    #[test] fn state_json_reports_split_panes_files_folder_and_preview_file() {
        use serde_json::json;
        let split = state_json(&json!({"open": "split", "key": "split|/p|", "panes": [{"key": "1|/p|"}, {"key": "0|/p|/p/alt.kicad_pcb"}, {"key": "2|/p|/p/alt.kicad_pcb"}]}), None, 0);
        assert_eq!(split["panes"], json!(["1|/p|", "0|/p|/p/alt.kicad_pcb", "2|/p|/p/alt.kicad_pcb"]));
        let files = state_json(&json!({"open": "files", "files": {"trail": [{"label": "Project", "value": ""}, {"label": "docs", "value": "docs"}]}}), None, 0);
        assert_eq!(files["dir"], "docs");
        let img = state_json(&json!({"open": "image", "file": {"url": "/img?path=%2Fp%2Fa.png", "name": "a.png"}}), None, 0);
        assert_eq!(img["file"], "/img?path=%2Fp%2Fa.png");
        let plain = state_json(&json!({"open": "board", "key": "0|/p|"}), None, 0);
        assert!(plain.get("panes").is_none() && plain.get("dir").is_none() && plain.get("file").is_none() && plain.get("tiles").is_none());
        assert_eq!(plain["report"], 2, "this client says it reports the fields a show is read back from");
        let stored = state_json(&json!({"open":"board","tiled":true, "key": "0|/p|", "tiles": {"t1": {"kind": "board", "source": "a.kicad_pcb"}, "t2": {"kind": "schematic", "source": "a.kicad_sch"}}}), None, 0);
        let mut ts: Vec<String> = stored["tiles"].as_array().unwrap().iter().map(|v| v.as_str().unwrap().to_string()).collect(); ts.sort();
        assert_eq!(ts, ["board\ta.kicad_pcb", "schematic\ta.kicad_sch"]);
        let hidden = state_json(&json!({"open":"board","tiled":true, "key": "0|/p|", "layout": {"maximized": "t1"}, "tiles": {"t1": {"kind": "board", "source": "a.kicad_pcb"}, "t2": {"kind": "schematic", "source": "a.kicad_sch"}}}), None, 0);
        assert_eq!(hidden["tiles"], json!(["board\ta.kicad_pcb"]), "a maximized tile hides the other from the report");
    }
    #[test] fn state_json_reports_gerbers_flag_and_empty_reason() {
        let v = serde_json::json!({"open": "board", "key": "", "gerbers": true, "empty": "No Gerber files in this project yet"});
        let s = state_json(&v, None, 0);
        assert_eq!((s["open"].as_str(), s["gerbers"].as_bool(), s["empty"].as_str()), (Some("board"), Some(true), Some("No Gerber files in this project yet")));
        let plain = state_json(&serde_json::json!({"open": "board", "key": "0|/p|"}), None, 0);
        assert!(plain.get("gerbers").is_none() && plain.get("empty").is_none());
    }
    #[test] fn circle_segments_scales_smoothly_with_deep_zoom_radius() {
        assert_eq!(circle_segments(0.5), 10);
        assert!(circle_segments(3.0) >= 12 && circle_segments(3.0) <= 16);
        assert!(circle_segments(50.0) >= 34);
        assert!(circle_segments(200.0) >= 64);
        assert_eq!(circle_segments(5000.0), 128);
    }
    #[test] fn clip_segment_bounds_long_deep_zoom_tracks_and_rejects_diagonal_misses() {
        // Long horizontal track crossing [0, 800] x [0, 600] from -500_000 to +500_000
        let (a, b) = clip_segment((-500_000., 300.), (500_000., 300.), -50., -50., 850., 650.).unwrap();
        assert!((a.0 - (-50.)).abs() < 1e-2 && (a.1 - 300.).abs() < 1e-2);
        assert!((b.0 - 850.).abs() < 1e-2 && (b.1 - 300.).abs() < 1e-2);
        // Diagonal segment whose AABB overlaps the box, but the line itself misses the top-left corner
        assert!(clip_segment((-100., 40.), (40., -100.), 0., 0., 800., 600.).is_none());
        // Interior segment unchanged
        let (a, b) = clip_segment((10., 20.), (30., 40.), 0., 0., 800., 600.).unwrap();
        assert_eq!((a, b), ((10., 20.), (30., 40.)));
    }
    #[test] fn stroke_chunk_emits_single_round_capped_path_with_no_double_alpha_dot_overlay() {
        // A wide connected polyline (width = 20 px at scale 1.0): previously emitted a stroke path + a separate dots fill path (causing double-alpha bullseyes)
        let c = Chunk {
            layer: 3, color: 0xc83434, alpha: 0.78, r: 10.,
            caps: vec![0., 0., 100., 0., 10., 100., 0., 200., 100., 10.],
            pts: vec![0., 0., 100., 0., 200., 100.],
            pieces: vec![super::super::plot::Piece { info: 1, bbox: [-10., -10., 210., 110.], at: 0, n: 3, kind: 1 }],
            bbox: [-10., -10., 210., 110.], has_bbox: true,
            ..Default::default()
        };
        let v = View { cx: 100., cy: 50., scale: 1.0 };
        let (paths, culled) = chunk_paths(&c, &v, point(px(0.), px(0.)), 800., 600., 0.0, None);
        assert!(!culled);
        assert_eq!(paths.len(), 1, "connected wide stroke must emit one round-capped/joined path, never a separate overlapping dots path");
        // Off-screen chunk is rejected in O(1) via chunk bbox
        let far_v = View { cx: 100_000., cy: 100_000., scale: 1.0 };
        let (far_paths, far_culled) = chunk_paths(&c, &far_v, point(px(0.), px(0.)), 800., 600., 0.0, None);
        assert!(far_paths.is_empty() && far_culled);
    }
    #[test] fn zero_length_stroke_in_pieces_emits_dot_and_clip_polygon_bounds_huge_pours() {
        // Zero-length 2-point stroke in `pieces` fast path emits a dot circle
        let dot_chunk = Chunk {
            layer: 3, color: 0xc83434, alpha: 1.0, r: 20.,
            caps: vec![50., 50., 50., 50., 20.],
            pts: vec![50., 50., 50., 50.],
            pieces: vec![super::super::plot::Piece { info: 1, bbox: [30., 30., 70., 70.], at: 0, n: 2, kind: 1 }],
            bbox: [30., 30., 70., 70.], has_bbox: true,
            ..Default::default()
        };
        let v = View { cx: 50., cy: 50., scale: 1.0 };
        let (paths, culled) = chunk_paths(&dot_chunk, &v, point(px(0.), px(0.)), 400., 300., 0.0, None);
        assert!(!culled && paths.len() == 1, "zero-length 2-pt stroke must emit a dot path");
        // Giant copper pour at ±500_000 px clipped cleanly to [-50, 850] x [-50, 650]
        let huge = [(-500_000., -500_000.), (500_000., -500_000.), (500_000., 500_000.), (-500_000., 500_000.)];
        let mut out = Vec::new();
        clip_polygon(&huge, -50., -50., 850., 650., &mut out);
        assert_eq!(out.len(), 4);
        for &(x, y) in &out {
            assert!(x >= -50.01 && x <= 850.01 && y >= -50.01 && y <= 650.01, "clipped vertex out of bounds: ({x}, {y})");
        }
        // Unordered + reversed 2-point segments & multi-point arcs chain into one continuous polyline
        let chains = chain_stroke_polylines(&[
            vec![(200., 0.), (150., 10.), (100., 0.)],
            vec![(0., 0.), (100., 0.)],
            vec![(200., 0.), (200., 100.)],
        ]);
        assert_eq!(chains.len(), 1, "3 connected unordered/reversed polylines must form 1 chain");
        assert_eq!(chains[0].len(), 5);
    }
    /// Env-driven GPUI 2D visual & tessellation benchmark capture (runs only with `--ignored` and `BP_GPUI_SHOT_DIR`).
    /// Uses the exact `Store::receive`, `View`, `clip_segment`, `clip_polygon`, `circle_segments`, `Geo::tessellate`,
    /// and `lyon` Round-cap/Round-join `StrokeTessellator` + `FillTessellator` pipeline.
    #[test]
    #[ignore]
    fn gpui_capture_deep_zoom_shots() {
        let dir = match std::env::var("BP_GPUI_SHOT_DIR") { Ok(d) if !d.is_empty() => d, _ => return };
        let pcb_bytes = std::fs::read(format!("{dir}/pcb.cbor")).expect("pcb.cbor");
        let sch_bytes = std::fs::read(format!("{dir}/sch.cbor")).expect("sch.cbor");
        let mut st_pcb = super::super::plot::Store::default();
        st_pcb.receive(&pcb_bytes).expect("decode pcb");
        let pcb = st_pcb.frame.unwrap();
        let mut st_sch = super::super::plot::Store::default();
        st_sch.receive(&sch_bytes).expect("decode sch");
        let sch = st_sch.frame.unwrap();

        let render_one = |name: &str, frame: &Frame, v: View, light: bool| {
            let (w, h) = (1200u32, 900u32);
            let (wf, hf) = (w as f32, h as f32);
            // Measure real Geo::tessellate with persistent TessPool (median of 5 runs)
            let mut times = Vec::with_capacity(5);
            for _ in 0..5 {
                let t0 = std::time::Instant::now();
                let _g = Geo::tessellate(&frame.chunks, &v, point(px(0.), px(0.)), wf, hf, 0.0, None);
                times.push(t0.elapsed().as_secs_f64() * 1000.0);
            }
            times.sort_by(|a, b| a.partial_cmp(b).unwrap());
            let med_ms = times[times.len() / 2];

            // Rasterize the exact lyon-tessellated triangles produced by our stroke/fill options + clippers
            let bg: [u8; 3] = if light { [0xf5, 0xf4, 0xef] } else { [0x08, 0x09, 0x0b] };
            let mut img = vec![0u8; (w * h * 4) as usize];
            for p in img.chunks_exact_mut(4) { p[0] = bg[0]; p[1] = bg[1]; p[2] = bg[2]; p[3] = 255; }

            let raster_tris = |img: &mut [u8], verts: &[[f32; 2]], indices: &[u32], rgb_u32: u32, alpha: f32| {
                let cr = ((rgb_u32 >> 16) & 0xff) as f32;
                let cg = ((rgb_u32 >> 8) & 0xff) as f32;
                let cb = (rgb_u32 & 0xff) as f32;
                let a = alpha.clamp(0.0, 1.0);
                let inv_a = 1.0 - a;
                for tri in indices.chunks_exact(3) {
                    let (p0, p1, p2) = (verts[tri[0] as usize], verts[tri[1] as usize], verts[tri[2] as usize]);
                    let min_x = p0[0].min(p1[0]).min(p2[0]).floor().max(0.0) as i32;
                    let max_x = p0[0].max(p1[0]).max(p2[0]).ceil().min(wf - 1.0) as i32;
                    let min_y = p0[1].min(p1[1]).min(p2[1]).floor().max(0.0) as i32;
                    let max_y = p0[1].max(p1[1]).max(p2[1]).ceil().min(hf - 1.0) as i32;
                    if min_x > max_x || min_y > max_y { continue; }
                    let area = (p1[0] - p0[0]) * (p2[1] - p0[1]) - (p1[1] - p0[1]) * (p2[0] - p0[0]);
                    if area.abs() < 1e-6 { continue; }
                    let sign = if area > 0.0 { 1.0 } else { -1.0 };
                    for y in min_y..=max_y {
                        let py = y as f32 + 0.5;
                        for x in min_x..=max_x {
                            let px_f = x as f32 + 0.5;
                            let e0 = ((p1[0] - p0[0]) * (py - p0[1]) - (p1[1] - p0[1]) * (px_f - p0[0])) * sign;
                            let e1 = ((p2[0] - p1[0]) * (py - p1[1]) - (p2[1] - p1[1]) * (px_f - p1[0])) * sign;
                            let e2 = ((p0[0] - p2[0]) * (py - p2[1]) - (p0[1] - p2[1]) * (px_f - p2[0])) * sign;
                            if e0 >= 0.0 && e1 >= 0.0 && e2 >= 0.0 {
                                let idx = ((y as u32 * w + x as u32) * 4) as usize;
                                img[idx] = (cr * a + img[idx] as f32 * inv_a) as u8;
                                img[idx + 1] = (cg * a + img[idx + 1] as f32 * inv_a) as u8;
                                img[idx + 2] = (cb * a + img[idx + 2] as f32 * inv_a) as u8;
                            }
                        }
                    }
                }
            };

            let mut stroke_tess = lyon::tessellation::StrokeTessellator::new();
            let mut fill_tess = lyon::tessellation::FillTessellator::new();
            // Mirror Geo::tessellate's cross-bucket stroke merging so connected tracks/silkscreen
            // across plotgen's 16 hash buckets form single lyon LineJoin::Round subpaths.
            type BK = (u32, u32, u32, bool, u32);
            let mut sgroups: std::collections::HashMap<BK, Vec<usize>> = std::collections::HashMap::new();
            for (i, c) in frame.chunks.iter().enumerate() {
                if !c.caps.is_empty() && c.polys.is_empty() && !c.pieces.is_empty() {
                    sgroups.entry((c.layer, c.color, c.alpha.to_bits(), c.own, c.r.to_bits())).or_default().push(i);
                }
            }
            let mut skip = vec![false; frame.chunks.len()];
            for (ci, c) in frame.chunks.iter().enumerate() {
                if skip[ci] { continue; }
                let group_cs: Vec<&Chunk> = if !c.caps.is_empty() && c.polys.is_empty() && !c.pieces.is_empty() {
                    let bk = (c.layer, c.color, c.alpha.to_bits(), c.own, c.r.to_bits());
                    if let Some(idxs) = sgroups.get(&bk) {
                        if idxs.len() > 1 && idxs[0] == ci {
                            for &sib in &idxs[1..] { skip[sib] = true; }
                            idxs.iter().map(|&k| frame.chunks[k].as_ref()).collect()
                        } else { vec![c.as_ref()] }
                    } else { vec![c.as_ref()] }
                } else { vec![c.as_ref()] };
                let cap_width = if !c.caps.is_empty() { (c.caps[4] * 2. * v.scale).max(1.0) } else { 1.0 };
                let rpx = cap_width * 0.5;
                let margin = 50. + rpx;
                let (vx0, vy0) = v.to_plot(-margin, -margin, wf, hf);
                let (vx1, vy1) = v.to_plot(wf + margin, hf + margin, wf, hf);
                if !c.caps.is_empty() {
                    let mut pb = lyon::path::Path::builder();
                    let mut db = lyon::path::Path::builder();
                    let (mut any_s, mut any_d) = (false, false);
                    let n = circle_segments(rpx);
                    let mut loose_polys: Vec<Vec<(f32, f32)>> = Vec::new();
                    let mut emit_lyon_poly = |pb: &mut lyon::path::Builder, pts_px: &[(f32, f32)], any_s: &mut bool| {
                        if pts_px.len() < 2 { return; }
                        let mut prev_drawn = pts_px[0];
                        let mut open = false;
                        let mut pen: Option<(f32, f32)> = None;
                        for (idx, &b_px) in pts_px.iter().enumerate().skip(1) {
                            if idx + 1 < pts_px.len() && (b_px.0 - prev_drawn.0).abs() < FINE && (b_px.1 - prev_drawn.1).abs() < FINE { continue; }
                            let a_px = prev_drawn; prev_drawn = b_px;
                            if let Some((ca, cb)) = clip_segment(a_px, b_px, -margin, -margin, wf + margin, hf + margin) {
                                let same_pen = pen.is_some_and(|q| (q.0 - ca.0).abs() < 0.05 && (q.1 - ca.1).abs() < 0.05);
                                if !same_pen { if open { pb.end(false); } pb.begin(lyon::math::point(ca.0, ca.1)); open = true; }
                                pb.line_to(lyon::math::point(cb.0, cb.1)); pen = Some(cb); *any_s = true;
                            } else { if open { pb.end(false); open = false; } pen = None; }
                        }
                        if open { pb.end(false); }
                    };
                    let mut tmp_px: Vec<(f32, f32)> = Vec::new();
                    for &gc in &group_cs {
                        if gc.has_bbox && (gc.bbox[2] < vx0 || gc.bbox[0] > vx1 || gc.bbox[3] < vy0 || gc.bbox[1] > vy1) { continue; }
                        for p in &gc.pieces {
                            if p.kind == 0 { continue; }
                            if p.bbox[2] < vx0 || p.bbox[0] > vx1 || p.bbox[3] < vy0 || p.bbox[1] > vy1 { continue; }
                            let pts = &gc.pts[p.at as usize..p.at as usize + p.n as usize * 2];
                            if p.kind == 2 || p.n == 1 || (p.n == 2 && pts[0] == pts[2] && pts[1] == pts[3]) {
                                let a = v.to_px(pts[0], pts[1], wf, hf);
                                for k in 0..n {
                                    let t = std::f32::consts::TAU * k as f32 / n as f32;
                                    let q = lyon::math::point(a.0 + rpx * t.cos(), a.1 + rpx * t.sin());
                                    if k == 0 { db.begin(q); } else { db.line_to(q); }
                                }
                                db.end(true); any_d = true; continue;
                            }
                            loose_polys.push(pts.chunks_exact(2).map(|q| (q[0], q[1])).collect());
                        }
                    }
                    if !loose_polys.is_empty() {
                        for chain in chain_stroke_polylines(&loose_polys) {
                            tmp_px.clear();
                            for &(wx, wy) in &chain { tmp_px.push(v.to_px(wx, wy, wf, hf)); }
                            emit_lyon_poly(&mut pb, &tmp_px, &mut any_s);
                        }
                    }
                    if any_s {
                        let path = pb.build();
                        let mut geom: lyon::tessellation::VertexBuffers<[f32; 2], u32> = lyon::tessellation::VertexBuffers::new();
                        let opts = lyon::tessellation::StrokeOptions::default().with_line_width(cap_width).with_line_cap(lyon::tessellation::LineCap::Round).with_line_join(lyon::tessellation::LineJoin::Round).with_tolerance(0.25);
                        let _ = stroke_tess.tessellate_path(&path, &opts, &mut lyon::tessellation::BuffersBuilder::new(&mut geom, |v: lyon::tessellation::StrokeVertex| [v.position().x, v.position().y]));
                        raster_tris(&mut img, &geom.vertices, &geom.indices, c.color, c.alpha);
                    }
                    if any_d {
                        let path = db.build();
                        let mut geom: lyon::tessellation::VertexBuffers<[f32; 2], u32> = lyon::tessellation::VertexBuffers::new();
                        let _ = fill_tess.tessellate_path(&path, &lyon::tessellation::FillOptions::default(), &mut lyon::tessellation::BuffersBuilder::new(&mut geom, |v: lyon::tessellation::FillVertex| [v.position().x, v.position().y]));
                        raster_tris(&mut img, &geom.vertices, &geom.indices, c.color, c.alpha);
                    }
                }
                if !c.polys.is_empty() {
                    let mut fb = lyon::path::Path::builder();
                    let mut any_f = false;
                    let mut pts = Vec::new();
                    let mut clipped = Vec::new();
                    for (idx, poly) in c.polys.iter().enumerate() {
                        if idx < c.poly_bboxes.len() {
                            let b = c.poly_bboxes[idx];
                            if b[2] < vx0 || b[0] > vx1 || b[3] < vy0 || b[1] > vy1 { continue; }
                        }
                        outline(poly, &v, wf, hf, &mut pts);
                        if pts.len() < 3 { continue; }
                        clip_polygon(&pts, -50., -50., wf + 50., hf + 50., &mut clipped);
                        if clipped.len() < 3 { continue; }
                        for (i, &(x, y)) in clipped.iter().enumerate() {
                            let q = lyon::math::point(x, y);
                            if i == 0 { fb.begin(q); } else { fb.line_to(q); }
                        }
                        fb.end(true); any_f = true;
                    }
                    if any_f {
                        let path = fb.build();
                        let mut geom: lyon::tessellation::VertexBuffers<[f32; 2], u32> = lyon::tessellation::VertexBuffers::new();
                        let _ = fill_tess.tessellate_path(&path, &lyon::tessellation::FillOptions::default(), &mut lyon::tessellation::BuffersBuilder::new(&mut geom, |v: lyon::tessellation::FillVertex| [v.position().x, v.position().y]));
                        raster_tris(&mut img, &geom.vertices, &geom.indices, c.color, c.alpha);
                    }
                }
            }
            let out_path = format!("{dir}/after/{name}.png");
            image::save_buffer(&out_path, &img, w, h, image::ColorType::Rgba8).expect("save png");
            eprintln!("GPUI_SHOT {name}: tess_median_ms={med_ms:.3} -> {out_path}");
        };

        let pb = pcb.bbox;
        let (pw, ph) = (pb[2] - pb[0], pb[3] - pb[1]);
        let (pcx, pcy) = ((pb[0] + pb[2]) * 0.5, (pb[1] + pb[3]) * 0.5);
        let p_fit = (1200.0 / pw).min(900.0 / ph) * 0.92;
        render_one("gpui_pcb_full_dark", &pcb, View { cx: pcx, cy: pcy, scale: p_fit }, false);
        render_one("gpui_pcb_zoom10x_usbc_dark", &pcb, View { cx: pcx + pw * 0.01, cy: pcy - ph * 0.31, scale: p_fit * 10.0 }, false);
        render_one("gpui_pcb_zoom10x_usbc_light", &pcb, View { cx: pcx + pw * 0.01, cy: pcy - ph * 0.31, scale: p_fit * 10.0 }, true);
        render_one("gpui_pcb_zoom35x_macro_dark", &pcb, View { cx: pcx + pw * 0.02, cy: pcy - ph * 0.18, scale: p_fit * 35.0 }, false);
        render_one("gpui_pcb_zoom18x_via_silk_dark", &pcb, View { cx: pcx + pw * 0.17, cy: pcy - ph * 0.22, scale: p_fit * 18.0 }, false);
        render_one("gpui_pcb_zoom12x_via_silk_text_dark", &pcb, View { cx: pcx + pw * 0.26, cy: pcy - ph * 0.20, scale: p_fit * 12.0 }, false);

        let sb = sch.bbox;
        let (sw, sh) = (sb[2] - sb[0], sb[3] - sb[1]);
        let s_fit = (1200.0 / sw).min(900.0 / sh) * 0.92;
        render_one("gpui_sch_zoom6x_u2_dark", &sch, View { cx: sb[0] + sw * 0.695, cy: sb[1] + sh * 0.505, scale: s_fit * 6.0 }, false);
        render_one("gpui_sch_zoom6x_u2_light", &sch, View { cx: sb[0] + sw * 0.695, cy: sb[1] + sh * 0.505, scale: s_fit * 6.0 }, true);
    }
    #[test] fn resolve_tap_toggles_off_same_piece_and_clears_on_background_zone() {
        let trace = super::super::plot::Pick { chunk: 1, info: 7, layer: 12, area: 1_200, kind: 1, pts: vec![0., 0., 1000., 0.], r: 75. };
        let gnd_zone = super::super::plot::Pick { chunk: 0, info: 1, layer: 5, area: 4_000_000, kind: 0, pts: vec![0., 0., 20000., 0., 20000., 20000., 0., 20000.], r: 0. };
        // Fresh board: clicking trace picks trace; clicking zone directly picks zone.
        assert_eq!(resolve_tap(None, false, Some(trace.clone())).map(|p| p.info), Some(7));
        assert_eq!(resolve_tap(None, false, Some(gnd_zone.clone())).map(|p| p.info), Some(1));
        // Re-clicking the exact same trace segment or same zone toggles selection off cleanly.
        assert!(resolve_tap(Some(&trace), true, Some(trace.clone())).is_none());
        assert!(resolve_tap(Some(&gnd_zone), true, Some(gnd_zone.clone())).is_none());
        // Clicking a DIFFERENT segment of the SAME trace (same chunk + same info, different geometry) selects that segment instead of toggling out.
        let trace_next_seg = super::super::plot::Pick { pts: vec![1000., 0., 2000., 1000.], ..trace.clone() };
        assert_eq!(resolve_tap(Some(&trace), true, Some(trace_next_seg.clone())), Some(trace_next_seg));
        // With a trace selected (or any probe active), clicking empty copper-pour space clears instead of getting stuck on GND.
        assert!(resolve_tap(Some(&trace), true, Some(gnd_zone.clone())).is_none());
        assert!(resolve_tap(None, true, Some(gnd_zone)).is_none());
        // Clicking a different trace switches selection straight to the new trace.
        let trace2 = super::super::plot::Pick { chunk: 1, info: 9, ..trace.clone() };
        assert_eq!(resolve_tap(Some(&trace), true, Some(trace2)).map(|p| p.info), Some(9));
    }
    #[test] fn double_click_on_board_piece_never_resets_zoom_while_off_board_does() {
        assert!(!should_double_click_fit(true, 2, true, true), "double-clicking a trace/pad/zone on the board must keep zoom");
        assert!(should_double_click_fit(true, 2, true, false), "double-clicking empty off-board background still fits");
        assert!(!should_double_click_fit(true, 1, true, false), "single click off-board clears selection without fitting");
        assert!(!should_double_click_fit(true, 2, false, false), "drag release never triggers double-click fit");
    }
    #[test] fn overlapping_pad_and_opposite_winding_teardrops_union_without_holes_or_double_alpha() {
        // SMD pad centered at (0, 0), 1400 x 800 um (CW in Y-down)
        let pad = vec![
            -700., -400., 700., -400., 700., 400., -700., 400.,
        ];
        // Right concave curved teardrop entering from x=+1500 into pad center (CCW in Y-down — opposite of pad!)
        let td_right_ccw = vec![
            1500., -80., 1200., -110., 950., -200., 720., -360.,
            0., 0.,
            720., 360., 950., 200., 1200., 110., 1500., 80.,
        ];
        // Left concave curved teardrop entering from x=-1500 into pad center (CW in Y-down)
        let td_left_cw = vec![
            -1500., -80., -1200., -110., -950., -200., -720., -360.,
            0., 0.,
            -720., 360., -950., 200., -1200., 110., -1500., 80.,
        ];
        let mk_fill = |polys: Vec<Vec<f32>>| {
            let mut pieces = Vec::new();
            let mut pts = Vec::new();
            let mut poly_bboxes = Vec::new();
            for poly in &polys {
                let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
                for q in poly.chunks_exact(2) { x0 = x0.min(q[0]); x1 = x1.max(q[0]); y0 = y0.min(q[1]); y1 = y1.max(q[1]); }
                poly_bboxes.push([x0, y0, x1, y1]);
                pieces.push(super::super::plot::Piece { info: 0, bbox: [x0, y0, x1, y1], at: pts.len() as u32, n: (poly.len() / 2) as u32, kind: 0 });
                pts.extend_from_slice(poly);
            }
            std::sync::Arc::new(Chunk { layer: 12, color: 0xc86446, alpha: 0.75, polys, poly_bboxes, bbox: [-1500., -400., 1500., 400.], has_bbox: true, pieces, pts, ..Default::default() })
        };
        // Put pad + right CCW teardrop in bucket 0, left CW teardrop in bucket 1 (simulating plotgen's 16 hash buckets).
        let c0 = mk_fill(vec![pad.clone(), td_right_ccw.clone()]);
        let c1 = mk_fill(vec![td_left_cw.clone()]);
        let v = View { cx: 0., cy: 0., scale: 0.1 };
        let bd = Bounds::new(point(px(0.), px(0.)), size(px(400.), px(200.)));
        let geo = Geo::tessellate(&[c0.clone(), c1.clone()], &v, bd.origin, 400., 200., 0.0, None);
        // Both fill buckets on F.Cu must merge into a single draw call (slot 0 present, slot 1 merged/None) -> zero double-alpha seams!
        assert!(geo.chunks[0].is_some(), "merged fill group emits into first bucket");
        assert!(geo.chunks[1].is_none(), "sibling fill bucket is merged so pad & teardrops never double-alpha");
        // Geo::renew with unchanged chunks must keep the merged group intact (0 re-tessellated).
        let (kept, made) = Geo::renew(Some(&geo), &[c0.clone(), c1.clone()], &v, bd.origin, 400., 200., 0.0, None);
        assert_eq!(made, 0, "unchanged merged fill group must be reused");
        assert!(kept.chunks[0].is_some() && kept.chunks[1].is_none());

        // Verify tessellated geometry covers the pad center, right overlap wedge, and both curved necks with ZERO holes and ZERO overlapping triangles.
        let mut fb = lyon::path::Path::builder();
        for poly in [&pad, &td_right_ccw, &td_left_cw] {
            let mut scr: Vec<(f32, f32)> = poly.chunks_exact(2).map(|q| v.to_px(q[0], q[1], 400., 200.)).collect();
            normalize_screen_winding(&mut scr);
            for (i, &(x, y)) in scr.iter().enumerate() {
                if i == 0 { fb.begin(lyon::math::point(x, y)); } else { fb.line_to(lyon::math::point(x, y)); }
            }
            fb.end(true);
        }
        let path = fb.build();
        let mut geom: lyon::tessellation::VertexBuffers<[f32; 2], u32> = lyon::tessellation::VertexBuffers::new();
        let mut tess = lyon::tessellation::FillTessellator::new();
        tess.tessellate_path(&path, &lyon::tessellation::FillOptions::non_zero(), &mut lyon::tessellation::BuffersBuilder::new(&mut geom, |fv: lyon::tessellation::FillVertex| [fv.position().x, fv.position().y])).expect("tessellate");
        let hits_at = |wx: f32, wy: f32| -> usize {
            let (px0, py0) = v.to_px(wx, wy, 400., 200.);
            geom.indices.chunks_exact(3).filter(|tri| {
                let [a, b, c] = [geom.vertices[tri[0] as usize], geom.vertices[tri[1] as usize], geom.vertices[tri[2] as usize]];
                let s1 = (b[0] - a[0]) * (py0 - a[1]) - (b[1] - a[1]) * (px0 - a[0]);
                let s2 = (c[0] - b[0]) * (py0 - b[1]) - (c[1] - b[1]) * (px0 - b[0]);
                let s3 = (a[0] - c[0]) * (py0 - c[1]) - (a[1] - c[1]) * (px0 - c[0]);
                (s1 >= 0. && s2 >= 0. && s3 >= 0.) || (s1 <= 0. && s2 <= 0. && s3 <= 0.)
            }).count()
        };
        // Every probe point inside the pad, inside the right-teardrop overlap wedge, and inside both curved necks must be covered EXACTLY ONCE.
        for (label, wx, wy) in [
            ("pad center", 0., 100.),
            ("right overlap wedge (formerly missing hole!)", 450., 0.),
            ("left overlap wedge (formerly double-alpha!)", -450., 0.),
            ("right curved neck", 1100., 0.),
            ("left curved neck", -1100., 0.),
        ] {
            assert_eq!(hits_at(wx, wy), 1, "{label} at ({wx}, {wy}) must be covered by exactly 1 triangle");
        }
        // Outside the concave curved flank must NOT be filled (no naive triangle-fan chord spanning the concavity!).
        assert_eq!(hits_at(1150., -260.), 0, "concave exterior above right curved flank must stay empty");
        assert_eq!(hits_at(-1150., 260.), 0, "concave exterior below left curved flank must stay empty");
    }
    /// Visual before/after close-up capture of curved teardrops entering opposite sides of SMD pads.
    /// Run with: `TEARDROP_SHOT_DIR=/path cargo test --offline capture_teardrop_before_after_shots -- --ignored --nocapture`
    #[test] #[ignore] fn capture_teardrop_before_after_shots() {
        let dir = std::env::var("TEARDROP_SHOT_DIR").unwrap_or_else(|_| ".".into());
        let (w, h) = (960u32, 480u32);
        let (wf, hf) = (w as f32, h as f32);
        let bg = [0x64u8, 0x86, 0x9a, 0xff];
        let cu_rgb = 0xd0785au32;
        let cu_a = 0.78f32;
        let roundrect = |cx: f32, cy: f32, rw: f32, rh: f32, r: f32| -> Vec<(f32, f32)> {
            let (hw, hh) = (rw * 0.5, rh * 0.5);
            let (ix, iy) = (hw - r, hh - r);
            let corners = [
                (ix, -iy, -std::f32::consts::FRAC_PI_2, 0.0),
                (ix, iy, 0.0, std::f32::consts::FRAC_PI_2),
                (-ix, iy, std::f32::consts::FRAC_PI_2, std::f32::consts::PI),
                (-ix, -iy, std::f32::consts::PI, std::f32::consts::PI * 1.5),
            ];
            let mut out = Vec::new();
            for (ox, oy, a0, a1) in corners {
                for i in 0..=8 {
                    let a = a0 + (a1 - a0) * (i as f32 / 8.0);
                    out.push((cx + ox + r * a.cos(), cy + oy + r * a.sin()));
                }
            }
            out
        };
        // Curved concave teardrop entering a pad from x_neck toward x_tip inside pad
        let curved_td = |x_neck: f32, y_c: f32, x_pad_edge: f32, x_tip: f32, half_neck: f32, half_flare: f32, ccw: bool| -> Vec<(f32, f32)> {
            let mut pts = Vec::new();
            let steps = 12usize;
            for i in 0..=steps {
                let t = i as f32 / steps as f32;
                let x = x_neck + (x_pad_edge - x_neck) * t;
                let y = y_c - (half_neck + (half_flare - half_neck) * t * t);
                pts.push((x, y));
            }
            pts.push((x_tip, y_c));
            for i in (0..=steps).rev() {
                let t = i as f32 / steps as f32;
                let x = x_neck + (x_pad_edge - x_neck) * t;
                let y = y_c + (half_neck + (half_flare - half_neck) * t * t);
                pts.push((x, y));
            }
            if ccw { pts.reverse(); }
            pts
        };
        let pad_l = roundrect(290., 240., 170., 110., 26.);
        let pad_r = roundrect(620., 240., 170., 110., 26.);
        let td_l_out = curved_td(110., 240., 210., 305., 14., 52., true);
        let td_l_mid = curved_td(455., 240., 370., 275., 14., 52., false);
        let td_r_mid = curved_td(455., 240., 540., 635., 14., 52., false);
        let td_r_out = curved_td(800., 240., 700., 605., 14., 52., true);
        let track_r = vec![(795., 226.), (950., 226.), (950., 254.), (795., 254.)];
        let track_l = vec![(10., 226.), (115., 226.), (115., 254.), (10., 254.)];
        let track_m = vec![(445., 226.), (465., 226.), (465., 254.), (445., 254.)];

        let raster_tris = |img: &mut [u8], verts: &[[f32; 2]], idxs: &[u32], color: u32, alpha: f32| {
            let (sr, sg, sb) = (((color >> 16) & 255) as f32, ((color >> 8) & 255) as f32, (color & 255) as f32);
            let a = alpha.clamp(0.0, 1.0);
            for tri in idxs.chunks_exact(3) {
                let [p0, p1, p2] = [verts[tri[0] as usize], verts[tri[1] as usize], verts[tri[2] as usize]];
                let minx = p0[0].min(p1[0]).min(p2[0]).floor().max(0.0) as i32;
                let maxx = p0[0].max(p1[0]).max(p2[0]).ceil().min(wf - 1.0) as i32;
                let miny = p0[1].min(p1[1]).min(p2[1]).floor().max(0.0) as i32;
                let maxy = p0[1].max(p1[1]).max(p2[1]).ceil().min(hf - 1.0) as i32;
                let edge = |ax: f32, ay: f32, bx: f32, by: f32, px: f32, py: f32| (bx - ax) * (py - ay) - (by - ay) * (px - ax);
                let area = edge(p0[0], p0[1], p1[0], p1[1], p2[0], p2[1]);
                if area.abs() < 1e-6 { continue; }
                let sign = if area > 0.0 { 1.0 } else { -1.0 };
                for y in miny..=maxy {
                    for x in minx..=maxx {
                        let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
                        if edge(p0[0], p0[1], p1[0], p1[1], px, py) * sign >= 0.0
                            && edge(p1[0], p1[1], p2[0], p2[1], px, py) * sign >= 0.0
                            && edge(p2[0], p2[1], p0[0], p0[1], px, py) * sign >= 0.0
                        {
                            let i = ((y as u32 * w + x as u32) * 4) as usize;
                            img[i] = (sr * a + img[i] as f32 * (1.0 - a)).round() as u8;
                            img[i + 1] = (sg * a + img[i + 1] as f32 * (1.0 - a)).round() as u8;
                            img[i + 2] = (sb * a + img[i + 2] as f32 * (1.0 - a)).round() as u8;
                        }
                    }
                }
            }
        };
        let fill_polys = |img: &mut [u8], polys: &[&[(f32, f32)]], opts: lyon::tessellation::FillOptions, norm: bool| {
            let mut fb = lyon::path::Path::builder();
            for &poly in polys {
                let mut pts = poly.to_vec();
                if norm { normalize_screen_winding(&mut pts); }
                for (i, &(x, y)) in pts.iter().enumerate() {
                    if i == 0 { fb.begin(lyon::math::point(x, y)); } else { fb.line_to(lyon::math::point(x, y)); }
                }
                fb.end(true);
            }
            let path = fb.build();
            let mut geom: lyon::tessellation::VertexBuffers<[f32; 2], u32> = lyon::tessellation::VertexBuffers::new();
            let mut tess = lyon::tessellation::FillTessellator::new();
            tess.tessellate_path(&path, &opts, &mut lyon::tessellation::BuffersBuilder::new(&mut geom, |fv: lyon::tessellation::FillVertex| [fv.position().x, fv.position().y])).unwrap();
            raster_tris(img, &geom.vertices, &geom.indices, cu_rgb, cu_a);
        };

        // BEFORE: unmerged buckets + FillOptions::even_odd() (old PathBuilder::fill() default) without winding normalization.
        // Bucket 0 has pads + outer CCW teardrops (EvenOdd punches missing wedges); Bucket 1 has inner teardrops (double-alpha X seams).
        let mut before = vec![0u8; (w * h * 4) as usize];
        for px in before.chunks_exact_mut(4) { px.copy_from_slice(&bg); }
        fill_polys(&mut before, &[&pad_l, &pad_r, &td_l_out, &td_r_out], lyon::tessellation::FillOptions::even_odd(), false);
        fill_polys(&mut before, &[&td_l_mid, &td_r_mid, &track_l, &track_m, &track_r], lyon::tessellation::FillOptions::even_odd(), false);
        image::save_buffer(format!("{dir}/teardrop_before.png"), &before, w, h, image::ColorType::Rgba8).unwrap();

        // AFTER: merged fill group + normalize_screen_winding + FillOptions::non_zero().
        let mut after = vec![0u8; (w * h * 4) as usize];
        for px in after.chunks_exact_mut(4) { px.copy_from_slice(&bg); }
        fill_polys(&mut after, &[&pad_l, &pad_r, &td_l_out, &td_l_mid, &td_r_mid, &td_r_out, &track_l, &track_m, &track_r], lyon::tessellation::FillOptions::non_zero(), true);
        image::save_buffer(format!("{dir}/teardrop_after.png"), &after, w, h, image::ColorType::Rgba8).unwrap();
    }
    #[test] fn pcb_right_click_menu_formats_trace_net_coords_and_view_region() {
        let card = super::super::plot::card("track;net=/DDR_DQ14;layer=In2.Cu;width=0.1").unwrap();
        let pick = super::super::plot::Pick { chunk: 2, info: 5, layer: 6, area: 900, kind: 1, pts: vec![142_350., 68_100., 142_350., 69_400.], r: 50. };
        let key = "0|/proj|/proj/boards/bga-ddr3-tuned/bga-ddr3-tuned.kicad_pcb";
        let all = plot_ctx_menu_items(false, "boards/bga-ddr3-tuned/bga-ddr3-tuned.kicad_pcb", key, Some(&card), Some(&pick), (142.40, 68.75), [139.2, 65.4, 148.9, 71.1]);
        assert_eq!(all.len(), 6);
        // #2016: Optimize tracks on the picked line (the point on its stroke nearest the click) or on its net, both as the hub's kicad.optimize
        assert_eq!((all[2].label.as_str(), all[3].label.as_str()), ("Optimize track", "Optimize all /DDR_DQ14 tracks"));
        let call: serde_json::Value = serde_json::from_str(&all[2].value).unwrap();
        assert_eq!((all[2].action.as_str(), call), (super::super::ctxmenu::LOCAL_RPC, serde_json::json!({"m": "kicad.optimize", "p": {"key": key, "kind": "track", "net": "/DDR_DQ14", "layer": "In2.Cu", "at": [142.35, 68.75], "scope": "line"}})));
        assert_eq!(serde_json::from_str::<serde_json::Value>(&all[3].value).unwrap()["p"]["scope"], "net");
        assert_eq!(optimize_point(key, &card, Some(&pick), (142.35, 68.0)), Some((142.35, 68.425)), "a click at an end names a point a quarter in");
        for (k, c) in [("0|/proj|git\tg\tc\tb\t/proj/b.kicad_pcb", "track;net=A"), ("1|/proj|/proj/a.kicad_sch", "track;net=A"), (key, "via;net=A")] {
            assert_eq!(optimize_point(k, &super::super::plot::card(c).unwrap(), Some(&pick), (142.4, 68.75)), None, "{k} {c}");
        }
        let items: Vec<_> = all.into_iter().filter(|i| i.action != super::super::ctxmenu::LOCAL_RPC).collect();
        assert_eq!(items.len(), 4);
        assert_eq!(items[0].label, "Send track (/DDR_DQ14) to chat\u{2026}");
        assert_eq!(items[0].action, super::super::ctxmenu::LOCAL_ASK_AI);
        assert!(items[0].value.contains("PCB Selection (boards/bga-ddr3-tuned/bga-ddr3-tuned.kicad_pcb):"));
        assert!(items[0].value.contains("- Net: /DDR_DQ14"));
        assert!(items[0].value.contains("- Layer: In2.Cu"));
        assert!(items[0].value.contains("- Width: 0.1 mm"));
        assert!(items[0].value.contains("Segment: (142.35, 68.10) -> (142.35, 69.40) mm"));
        assert!(items[0].value.contains("View region: x=[139.20, 148.90] mm, y=[65.40, 71.10] mm"));
        assert_eq!(items[1].label, "Ask AI to reroute /DDR_DQ14\u{2026}");
        assert_eq!(items[1].action, super::super::ctxmenu::LOCAL_ASK_AI);
        assert!(items[1].value.contains("rip up and cleanly reroute net /DDR_DQ14"));
        assert_eq!(items[2].label, "Send visible area to chat\u{2026}");
        assert!(items[2].value.contains("PCB Region (boards/bga-ddr3-tuned/bga-ddr3-tuned.kicad_pcb):"));
        assert_eq!(items[3].action, super::super::ctxmenu::LOCAL_COPY);

        // Schematic right-click omits PCB-only reroute shortcut and labels context as Schematic Selection
        let sch_card = super::super::plot::card("symbol;ref=U1;value=STM32MP157CAAx").unwrap();
        let sch_items = plot_ctx_menu_items(true, "top.kicad_sch", "1|/proj|/proj/top.kicad_sch", Some(&sch_card), None, (50.0, 25.0), [10.0, 10.0, 90.0, 60.0]);
        assert_eq!(sch_items.len(), 3);
        assert_eq!(sch_items[0].label, "Send symbol (U1) to chat\u{2026}");
        assert!(sch_items[0].value.starts_with("Schematic Selection (top.kicad_sch):"));

        // File label helper strips project root cleanly and falls back to viewer metadata
        assert_eq!(plot_file_label("0|/proj|/proj/boards/a.kicad_pcb", &serde_json::json!({})), "boards/a.kicad_pcb");
        assert_eq!(plot_file_label("0|/proj|", &serde_json::json!({"board": "boards/b.kicad_pcb"})), "boards/b.kicad_pcb");
    }
}
