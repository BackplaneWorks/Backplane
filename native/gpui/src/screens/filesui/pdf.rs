//! State-of-the-art continuous scrollable PDF viewer for the GPUI Files pane.
//!
//! Renders pages continuously in a virtualized vertical canvas backed by `pdf_engine`
//! (in-process multi-threaded poppler-glib on Linux, CoreGraphics on macOS) with seamless
//! concurrent hub `pdf.page` fallback on other platforms or oversized documents.
//! Features:
//! - Smooth 60+ FPS vertical & horizontal scrolling (mouse wheel, trackpad, drag-pan, scrollbar scrub)
//! - Crisp HiDPI progressive rasterization with zero blank flashes while zooming or scrolling
//! - Bounded LRU GPU texture cache with clean `cx.drop_image` retirement
//! - Cursor-anchored zoom (`Ctrl+Wheel`, `Pinch`, `Ctrl+=/-/0`, Fit Width / Fit Page)
//! - Interactive Table of Contents / Outline drawer
//! - Live full-text search (`Ctrl+F`) with exact highlight rectangles painted over pages
//! - Click-to-jump page number input (`Ctrl+G`) and full keyboard navigation
use super::pdf_engine::{
    DEFAULT_PAGE_PT, DocInfo, EngineEvent, LoadOutcome, MAX_RASTER_SIDE, OutlineItem, PageSize,
    PdfEngine, RenderJob, RenderedPage, SearchHit,
};
use crate::{
    Backplane,
    hub::Command,
    i18n::{t, trs},
    screens::{
        attach::Target,
        composer::{Composer, ComposerEvent},
        images::{self, Images, Slot},
        scrollbar,
        settings::Secret,
        viewer,
    },
    theme,
};
use gpui::{prelude::*, *};
use serde_json::{Value, json};
use std::{
    cell::{Cell, OnceCell, RefCell},
    collections::{HashMap, HashSet},
    ops::Range,
    rc::Rc,
    sync::Arc,
    time::Duration,
};

/// 100% zoom = 96 logical pixels per inch (standard CSS px per 72 PDF points).
pub const PT_TO_PX: f32 = 96.0 / 72.0;
pub const PAD_X: f32 = 20.0;
pub const PAD_Y: f32 = 16.0;
pub const PAGE_GAP: f32 = 14.0;
pub const MIN_ZOOM: f32 = 0.25;
pub const MAX_ZOOM: f32 = 6.0;
/// Maximum decoded BGRA texture memory retained for rendered PDF pages (64 MiB).
pub const PDF_CACHE_BYTES: usize = 64 << 20;
/// Maximum concurrent hub `pdf.page` fallback requests in flight.
const MAX_HUB_IN_FLIGHT: usize = 4;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ZoomMode {
    FitWidth,
    FitPage,
    Custom(f32),
}

impl Default for ZoomMode {
    fn default() -> Self {
        Self::FitWidth
    }
}

/// Pure virtual document layout for a vertical stack of PDF pages.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DocLayout {
    pub zoom: f32,
    pub viewport: (f32, f32),
    pub tops: Vec<f32>,
    pub sizes: Vec<(f32, f32)>,
    pub total_height: f32,
    pub max_page_w: f32,
}

impl DocLayout {
    /// Compute page positions and dimensions for `pages` inside `viewport` at `mode`.
    pub fn compute(pages: &[PageSize], viewport: (f32, f32), mode: ZoomMode, anchor_page: usize) -> Self {
        let vw = viewport.0.max(1.0);
        let vh = viewport.1.max(1.0);
        if pages.is_empty() {
            return Self { zoom: 1.0, viewport: (vw, vh), ..Default::default() };
        }
        let ref_w = reference_page_width(pages);
        let zoom = match mode {
            ZoomMode::FitWidth => ((vw - 2.0 * PAD_X).max(64.0) / (ref_w * PT_TO_PX)).clamp(MIN_ZOOM, MAX_ZOOM),
            ZoomMode::FitPage => {
                let cur = pages[anchor_page.min(pages.len() - 1)];
                let zw = (vw - 2.0 * PAD_X).max(64.0) / (cur.w * PT_TO_PX);
                let zh = (vh - 2.0 * PAD_Y).max(64.0) / (cur.h * PT_TO_PX);
                zw.min(zh).clamp(MIN_ZOOM, MAX_ZOOM)
            }
            ZoomMode::Custom(z) => {
                if z.is_finite() { z.clamp(MIN_ZOOM, MAX_ZOOM) } else { 1.0 }
            }
        };
        let scale = PT_TO_PX * zoom;
        let mut tops = Vec::with_capacity(pages.len());
        let mut sizes = Vec::with_capacity(pages.len());
        let mut y = PAD_Y;
        let mut max_page_w = 0.0f32;
        for (i, p) in pages.iter().enumerate() {
            let w = (p.w * scale).max(16.0);
            let h = (p.h * scale).max(16.0);
            tops.push(y);
            sizes.push((w, h));
            if w > max_page_w { max_page_w = w; }
            y += h;
            if i + 1 < pages.len() {
                y += PAGE_GAP;
            }
        }
        let total_height = y + PAD_Y;
        Self { zoom, viewport: (vw, vh), tops, sizes, total_height, max_page_w }
    }

    pub fn content_width(&self) -> f32 {
        (self.max_page_w + 2.0 * PAD_X).max(self.viewport.0)
    }

    pub fn max_scroll_y(&self) -> f32 {
        (self.total_height - self.viewport.1).max(0.0)
    }

    pub fn max_scroll_x(&self) -> f32 {
        (self.content_width() - self.viewport.0).max(0.0)
    }

    pub fn clamp_scroll(&self, sx: f32, sy: f32) -> (f32, f32) {
        let sx = if sx.is_finite() { sx.clamp(0.0, self.max_scroll_x()) } else { 0.0 };
        let sy = if sy.is_finite() { sy.clamp(0.0, self.max_scroll_y()) } else { 0.0 };
        (sx, sy)
    }

    /// 0-based range of pages intersecting the visible vertical span `[scroll_y, scroll_y + viewport_h]`.
    pub fn visible_range(&self, scroll_y: f32) -> Range<usize> {
        let n = self.tops.len();
        if n == 0 { return 0..0; }
        let top = scroll_y;
        let bottom = scroll_y + self.viewport.1;
        // First page whose bottom >= top
        let first = self.tops.partition_point(|&t| t < top);
        let start = if first > 0 && self.tops[first - 1] + self.sizes[first - 1].1 >= top {
            first - 1
        } else {
            first.min(n)
        };
        // First page whose top > bottom
        let end = self.tops.partition_point(|&t| t <= bottom);
        start..end.max(start).min(n)
    }

    /// 0-based current page covering the upper-middle reading line (`scroll_y + viewport_h * 0.35`).
    pub fn current_page(&self, scroll_y: f32) -> usize {
        let n = self.tops.len();
        if n == 0 { return 0; }
        let anchor = (scroll_y + self.viewport.1 * 0.35).clamp(0.0, self.total_height);
        let idx = self.tops.partition_point(|&t| t <= anchor);
        idx.saturating_sub(1).min(n - 1)
    }

    /// Screen rectangle `(x, y, w, h)` of page `idx` relative to viewport origin.
    pub fn page_rect(&self, idx: usize, scroll_x: f32, scroll_y: f32) -> (f32, f32, f32, f32) {
        let (w, h) = self.sizes[idx];
        let cw = self.content_width();
        let x = (cw - w) * 0.5 - scroll_x;
        let y = self.tops[idx] - scroll_y;
        (x, y, w, h)
    }

    /// Scroll offset that keeps the document point under viewport cursor `(cx, cy)` fixed across a zoom change.
    pub fn scroll_after_zoom(&self, old: &DocLayout, scroll_x: f32, scroll_y: f32, cursor: (f32, f32)) -> (f32, f32) {
        if old.tops.is_empty() || self.tops.is_empty() || old.tops.len() != self.tops.len() {
            return self.clamp_scroll(scroll_x, scroll_y);
        }
        let (cx, cy) = cursor;
        let doc_y = scroll_y + cy;
        let page = old.tops.partition_point(|&t| t <= doc_y).saturating_sub(1).min(old.tops.len() - 1);
        let (old_w, old_h) = old.sizes[page];
        let (new_w, new_h) = self.sizes[page];
        let frac_y = ((doc_y - old.tops[page]) / old_h.max(1.0)).clamp(-0.5, 1.5);
        let new_sy = self.tops[page] + frac_y * new_h - cy;

        let old_left = (old.content_width() - old_w) * 0.5;
        let frac_x = (scroll_x + cx - old_left) / old_w.max(1.0);
        let new_left = (self.content_width() - new_w) * 0.5;
        let new_sx = new_left + frac_x * new_w - cx;
        self.clamp_scroll(new_sx, new_sy)
    }

    pub fn percent(&self) -> u32 {
        (self.zoom * 100.0).round().max(1.0) as u32
    }

    /// Quantized target physical pixel width for rendering page `idx` sharply on a display with `scale_factor`.
    pub fn target_raster_width(&self, idx: usize, scale_factor: f32) -> u32 {
        let w = self.sizes[idx].0 * scale_factor.max(1.0);
        let q = (((w + 15.0) / 32.0).floor() as u32) * 32;
        q.clamp(64, MAX_RASTER_SIDE)
    }
}

/// Representative page width (median of up to the first 16 pages) so a single wide landscape schematic
/// appendix doesn't shrink every portrait datasheet page in Fit Width mode.
fn reference_page_width(pages: &[PageSize]) -> f32 {
    let mut widths: Vec<f32> = pages.iter().take(16).map(|p| p.w).collect();
    widths.sort_by(|a, b| a.total_cmp(b));
    widths.get(widths.len() / 2).copied().unwrap_or(DEFAULT_PAGE_PT.w)
}

/// Build the prioritized list of pages to render (visible pages first, then forward prefetch, then backward).
pub fn render_plan(layout: &DocLayout, scroll_y: f32, scale_factor: f32) -> Vec<RenderJob> {
    let n = layout.tops.len();
    if n == 0 { return Vec::new(); }
    let vis = layout.visible_range(scroll_y);
    let mid = (vis.start + vis.end) / 2;
    let mut jobs = Vec::with_capacity(vis.len() + 8);
    let mut seen = HashSet::new();

    // Priority 0: visible pages, ordered closest to viewport center first
    let mut vis_pages: Vec<usize> = vis.clone().collect();
    vis_pages.sort_by_key(|&p| p.abs_diff(mid));
    for p in vis_pages {
        if seen.insert(p) {
            jobs.push(RenderJob { priority: 0, page: p, width_px: layout.target_raster_width(p, scale_factor) });
        }
    }
    // Priority 1: next 3 pages below viewport + 1 page above (typical reading direction)
    for delta in 0..3 {
        let p = vis.end + delta;
        if p < n && seen.insert(p) {
            jobs.push(RenderJob { priority: 1, page: p, width_px: layout.target_raster_width(p, scale_factor) });
        }
    }
    if vis.start > 0 {
        let p = vis.start - 1;
        if seen.insert(p) {
            jobs.push(RenderJob { priority: 1, page: p, width_px: layout.target_raster_width(p, scale_factor) });
        }
    }
    // Priority 2: wider prefetch window (+4..+5, -2)
    for delta in 3..5 {
        let p = vis.end + delta;
        if p < n && seen.insert(p) {
            jobs.push(RenderJob { priority: 2, page: p, width_px: layout.target_raster_width(p, scale_factor) });
        }
    }
    if vis.start >= 2 {
        let p = vis.start - 2;
        if seen.insert(p) {
            jobs.push(RenderJob { priority: 2, page: p, width_px: layout.target_raster_width(p, scale_factor) });
        }
    }
    jobs
}

// ------------------------------------------------------------------ Bounded GPU texture cache

struct CachedPage {
    width_px: u32,
    image: Arc<RenderImage>,
    bytes: usize,
    last_used: u64,
}

#[derive(Default)]
struct PageCache {
    pages: HashMap<usize, CachedPage>,
    total_bytes: usize,
    clock: u64,
    retired: Vec<Arc<RenderImage>>,
}

impl PageCache {
    fn clear(&mut self) {
        for (_, p) in self.pages.drain() {
            self.retired.push(p.image);
        }
        self.total_bytes = 0;
    }

    fn get(&mut self, page: usize) -> Option<(u32, Arc<RenderImage>)> {
        self.clock += 1;
        let p = self.pages.get_mut(&page)?;
        p.last_used = self.clock;
        Some((p.width_px, p.image.clone()))
    }

    fn peek(&self, page: usize) -> Option<(u32, Arc<RenderImage>)> {
        self.pages.get(&page).map(|p| (p.width_px, p.image.clone()))
    }

    fn is_sharp(&self, page: usize, target_w: u32) -> bool {
        self.pages.get(&page).is_some_and(|p| p.width_px.abs_diff(target_w) <= 48)
    }

    fn insert(&mut self, page: usize, width_px: u32, image: Arc<RenderImage>, bytes: usize, protected: Range<usize>) {
        self.clock += 1;
        if let Some(old) = self.pages.insert(page, CachedPage { width_px, image, bytes, last_used: self.clock }) {
            self.total_bytes = self.total_bytes.saturating_sub(old.bytes);
            self.retired.push(old.image);
        }
        self.total_bytes = self.total_bytes.saturating_add(bytes);
        self.evict(protected);
    }

    fn evict(&mut self, protected: Range<usize>) {
        if self.total_bytes <= PDF_CACHE_BYTES {
            return;
        }
        let mut victims: Vec<(u64, usize)> = self
            .pages
            .iter()
            .filter(|&(&page, _)| !protected.contains(&page))
            .map(|(&page, p)| (p.last_used, page))
            .collect();
        victims.sort_unstable();
        for (_, page) in victims {
            if self.total_bytes <= PDF_CACHE_BYTES {
                break;
            }
            if let Some(old) = self.pages.remove(&page) {
                self.total_bytes = self.total_bytes.saturating_sub(old.bytes);
                self.retired.push(old.image);
            }
        }
    }

    fn take_retired(&mut self) -> Vec<Arc<RenderImage>> {
        std::mem::take(&mut self.retired)
    }
}

// ------------------------------------------------------------------ Session & Viewer State

#[derive(Default)]
pub(super) struct PdfSession {
    pub(super) hub: String,
    pub(super) generation: u64,
    pub(super) target: Option<Target>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
enum BackendMode {
    #[default]
    Loading,
    Native,
    HubFallback,
}

#[derive(Clone, Copy, Debug)]
struct ViewportInfo {
    bounds: Bounds<Pixels>,
    scale: f32,
}

pub struct Pdf {
    pub path: String,
    /// Current 1-based page number (kept synced with scroll position & toolbar).
    pub page: u32,
    pub pages: u32,
    /// Last hub fallback PNG path for `page` (kept for compatibility with `settled()` and unit tests).
    pub png: String,
    pub err: String,
    pub asked: bool,
    pub(super) session: PdfSession,
    owner: String,
    /// Legacy single-page pending id (for fallback mode compatibility) + concurrent fallback map.
    pending: Option<u64>,
    pending_hub: HashMap<u64, u32>,
    fallback_pngs: HashMap<u32, String>,
    cache_id: u64,
    /// Active native document id (0 = none).
    doc_id: u64,
    mode: BackendMode,
    engine: PdfEngine,
    wake_armed: bool,
    /// Exact page sizes in PDF points (0-based).
    page_sizes: Vec<PageSize>,
    outline: Vec<OutlineItem>,
    byte_len: usize,
    can_search: bool,
    /// Scroll & zoom state.
    zoom_mode: ZoomMode,
    scroll_x: f32,
    scroll_y: f32,
    layout: DocLayout,
    viewport: Rc<Cell<Option<ViewportInfo>>>,
    drag: Option<Point<Pixels>>,
    sb_drag: Option<f32>,
    /// Rendered page bitmap cache (RefCell so paint can touch LRU timestamps cleanly).
    cache: RefCell<PageCache>,
    /// UI widgets & drawers.
    focus: OnceCell<FocusHandle>,
    outline_open: bool,
    outline_scroll: ScrollHandle,
    search_open: bool,
    search_input: Option<Entity<Composer>>,
    search_query: String,
    search_id: u64,
    search_done: bool,
    search_hits: Vec<SearchHit>,
    search_active: usize,
    jump_editing: bool,
    jump_input: Option<Entity<Composer>>,
}

impl Default for Pdf {
    fn default() -> Self {
        Self {
            path: String::new(),
            page: 0,
            pages: 0,
            png: String::new(),
            err: String::new(),
            asked: false,
            session: PdfSession::default(),
            owner: String::new(),
            pending: None,
            pending_hub: HashMap::new(),
            fallback_pngs: HashMap::new(),
            cache_id: 0,
            doc_id: 0,
            mode: BackendMode::Loading,
            engine: PdfEngine::new(),
            wake_armed: false,
            page_sizes: Vec::new(),
            outline: Vec::new(),
            byte_len: 0,
            can_search: false,
            zoom_mode: ZoomMode::FitWidth,
            scroll_x: 0.0,
            scroll_y: 0.0,
            layout: DocLayout::default(),
            viewport: Rc::new(Cell::new(None)),
            drag: None,
            sb_drag: None,
            cache: RefCell::new(PageCache::default()),
            focus: OnceCell::new(),
            outline_open: false,
            outline_scroll: ScrollHandle::default(),
            search_open: false,
            search_input: None,
            search_query: String::new(),
            search_id: 0,
            search_done: true,
            search_hits: Vec::new(),
            search_active: 0,
            jump_editing: false,
            jump_input: None,
        }
    }
}

impl Pdf {
    pub(super) fn adjacent(&self, delta: i32) -> Option<u32> {
        let page = self.page.checked_add_signed(delta)?;
        // pdf.page accepts at most six digits.
        (1..=self.pages.min(999_999)).contains(&page).then_some(page)
    }

    pub(crate) fn disconnect(&mut self) {
        self.engine.clear();
        let retired = self.cache.borrow_mut().take_retired();
        let mut cache = PageCache::default();
        cache.retired = retired;
        for (_, p) in self.cache.borrow_mut().pages.drain() {
            cache.retired.push(p.image);
        }
        let engine = self.engine.clone();
        let wake_armed = self.wake_armed;
        let search_input = self.search_input.take();
        let jump_input = self.jump_input.take();
        let focus = std::mem::take(&mut self.focus);
        *self = Self {
            engine,
            wake_armed,
            cache: RefCell::new(cache),
            search_input,
            jump_input,
            focus,
            ..Self::default()
        };
    }

    pub(super) fn connect(&mut self, hub: &str, generation: u64, target: Option<Target>) {
        let (addr, tls) = crate::pairing::host_port(hub);
        let target = target.filter(|t| t.addr == addr && t.tls == tls);
        // A reconnect to the same hub keeps the reader's place. Even a completed
        // PNG belongs to the old socket, so ask again on the next picture.
        if self.session.hub != hub {
            self.disconnect();
        }
        self.pending = None;
        self.pending_hub.clear();
        self.asked = false;
        self.png.clear();
        self.fallback_pngs.clear();
        self.err.clear();
        self.mode = BackendMode::Loading;
        self.doc_id = 0;
        // Even the same path can be a new document. Keep the reading position and the
        // words in Find, but no page references from the previous connection.
        self.outline.clear();
        self.can_search = false;
        self.search_open = false;
        self.search_hits.clear();
        self.search_active = 0;
        self.search_id = 0;
        self.search_done = true;
        self.engine.clear();
        self.cache.borrow_mut().clear();
        self.session = PdfSession { hub: hub.into(), generation, target };
    }

    pub(super) fn show(&mut self, thread: &Value) {
        let owner = thread["id"].as_str().unwrap_or("");
        let viewer = &thread["viewer"];
        let path = if viewer["open"] == "pdf" {
            super::path_of_url(viewer["file"]["url"].as_str().unwrap_or(""))
        } else {
            String::new()
        };
        if self.owner != owner || (viewer["open"] == "pdf" && path != self.path) {
            self.engine.clear();
            self.cache.borrow_mut().clear();
            let retired = self.cache.borrow_mut().take_retired();
            let mut cache = PageCache::default();
            cache.retired = retired;
            let session = std::mem::take(&mut self.session);
            let engine = self.engine.clone();
            let wake_armed = self.wake_armed;
            let search_input = self.search_input.take();
            let jump_input = self.jump_input.take();
            let focus = std::mem::take(&mut self.focus);
            *self = Self {
                session,
                owner: owner.into(),
                path,
                page: 1,
                engine,
                wake_armed,
                cache: RefCell::new(cache),
                search_input,
                jump_input,
                focus,
                ..Default::default()
            };
        } else if path.is_empty() && (self.pending.take().is_some() || !self.pending_hub.is_empty()) {
            // Keep the last scroll position when returning to the same file, but retire outstanding requests.
            self.pending_hub.clear();
            if self.mode == BackendMode::Loading {
                self.asked = false;
            }
        }
    }

    pub(super) fn current(&self, thread: &Value) -> bool {
        let viewer = &thread["viewer"];
        self.session.target.is_some()
            && self.owner.rsplit_once('|').is_some_and(|(hub, id)| hub == self.session.hub && !id.is_empty())
            && thread["id"] == self.owner
            && viewer["open"] == "pdf"
            && !self.path.is_empty()
            && super::path_of_url(viewer["file"]["url"].as_str().unwrap_or("")) == self.path
    }

    pub(super) fn request(&mut self, page: u32) -> Command {
        let id = crate::hub::rpc_id();
        if !self.asked {
            self.cache_id = id;
        }
        self.pending = Some(id);
        self.pending_hub.insert(id, page);
        self.asked = true;
        self.page = page;
        self.png.clear();
        self.err.clear();
        Command::PdfPage {
            id,
            generation: self.session.generation,
            hub: self.session.hub.clone(),
            params: Secret(json!({"path": self.path, "page": page})),
        }
    }

    fn request_fallback_page(&mut self, page: u32) -> Command {
        let id = crate::hub::rpc_id();
        if self.cache_id == 0 {
            self.cache_id = id;
        }
        self.pending_hub.insert(id, page);
        Command::PdfPage {
            id,
            generation: self.session.generation,
            hub: self.session.hub.clone(),
            params: Secret(json!({"path": self.path, "page": page})),
        }
    }

    pub(super) fn show_navigation(&self) -> bool {
        self.pages > 1
    }

    pub(super) fn image_key(&self) -> String {
        format!("pdf:{}:{}", self.cache_id, self.png)
    }

    fn fallback_image_key(&self, png: &str) -> String {
        format!("pdf:{}:{}", self.cache_id, png)
    }

    pub(super) fn image(&self, images: &Images, key: &str) -> Slot {
        images.get_as(
            self.session.target.as_ref(),
            key,
            &format!("/img?path={}", crate::screens::attach::enc(&self.png)),
        )
    }

    fn fallback_image(&self, images: &Images, png: &str) -> Slot {
        let key = self.fallback_image_key(png);
        images.get_as(
            self.session.target.as_ref(),
            &key,
            &format!("/img?path={}", crate::screens::attach::enc(png)),
        )
    }

    pub(super) fn prefetch(&self, images: &Images) -> bool {
        if self.png.is_empty() || !self.err.is_empty() {
            return false;
        }
        matches!(self.image(images, &self.image_key()), Slot::Loading)
    }

    /// True when the PDF viewer has painted content ready to inspect (for `tile_pages::settled`).
    pub(crate) fn is_settled_ready(&self, images: &Images) -> bool {
        match self.mode {
            BackendMode::Native => {
                self.pages > 0 && !self.cache.borrow().pages.is_empty()
            }
            BackendMode::HubFallback => {
                if !self.png.is_empty() {
                    if let Some(Slot::Ready(_)) = images.peek(&self.image_key()) {
                        return true;
                    }
                }
                self.fallback_pngs.values().any(|png| {
                    matches!(images.peek(&self.fallback_image_key(png)), Some(Slot::Ready(_)))
                })
            }
            BackendMode::Loading => {
                !self.png.is_empty() && matches!(images.peek(&self.image_key()), Some(Slot::Ready(_)))
            }
        }
    }

    /// True when the PDF viewer failed to load.
    pub(crate) fn is_settled_error(&self, images: &Images) -> bool {
        if !self.err.is_empty() {
            return true;
        }
        if !self.png.is_empty() && matches!(images.peek(&self.image_key()), Some(Slot::Failed)) {
            return true;
        }
        false
    }

    /// Release GPU textures evicted from the page cache. Must be called outside paint (e.g. async wakeup or poll).
    pub(crate) fn release_textures(&self, window: &mut Window, cx: &mut App) -> bool {
        let gone = self.cache.borrow_mut().take_retired();
        if gone.is_empty() {
            return false;
        }
        for r in gone {
            cx.drop_image(r, Some(window));
        }
        true
    }

    /// None for stale events. A current reply starts the fetch before the cached viewer draws.
    pub(super) fn load_reply(&mut self, x: &Value, thread: &Value, images: &Images) -> Option<bool> {
        let rid = x["id"].as_u64()?;
        let is_primary = self.pending == Some(rid);
        let req_page = self.pending_hub.remove(&rid).or_else(|| is_primary.then_some(self.page))?;
        if x["generation"] != self.session.generation || x["hub"] != self.session.hub || !self.current(thread) {
            return None;
        }
        if is_primary {
            self.pending = None;
        }
        if x["ok"] != true {
            if is_primary || self.pages == 0 {
                self.err = trs(&crate::screens::settings::reply_error(x));
            }
            return Some(false);
        }
        if !self.reply_for(req_page, &x["result"]) {
            return None;
        }
        if let Some(png) = self.fallback_pngs.get(&req_page).cloned() {
            return Some(matches!(self.fallback_image(images, &png), Slot::Loading));
        }
        Some(self.prefetch(images))
    }

    #[cfg(test)]
    pub(super) fn reply(&mut self, v: &Value) -> bool {
        self.reply_for(self.page, v)
    }

    fn reply_for(&mut self, expected_page: u32, v: &Value) -> bool {
        let number = |v: &Value| match v {
            Value::String(s) => s.parse::<u32>().ok(),
            _ => u32::try_from(v.as_u64()?).ok(),
        };
        if v["pdfPath"].as_str() != Some(self.path.as_str()) || number(&v["pdfPage"]) != Some(expected_page) {
            return false;
        }
        let png = v["pdfPng"].as_str().unwrap_or("").to_string();
        let err = v["pdfErr"].as_str().unwrap_or("").to_string();
        if let Some(n) = number(&v["pdfPages"]).filter(|&n| n >= expected_page) {
            self.pages = n;
            if self.page_sizes.len() != n as usize {
                let base = self.page_sizes.first().copied().unwrap_or(DEFAULT_PAGE_PT);
                self.page_sizes = vec![base; n as usize];
            }
        }
        if !png.is_empty() {
            self.fallback_pngs.insert(expected_page, png.clone());
        }
        if expected_page == self.page {
            self.png = png;
            self.err = err;
        } else if !err.is_empty() && self.pages == 0 {
            self.err = err;
        }
        if self.mode == BackendMode::Loading && (self.pages > 0 || !self.png.is_empty()) {
            self.mode = BackendMode::HubFallback;
        }
        if !self.page_sizes.is_empty() && self.layout.tops.len() != self.page_sizes.len() {
            self.recompute_layout();
        }
        true
    }

    fn recompute_layout(&mut self) {
        let vp = self
            .viewport
            .get()
            .map(|v| (f32::from(v.bounds.size.width), f32::from(v.bounds.size.height)))
            .unwrap_or((800.0, 900.0));
        let anchor = (self.page.saturating_sub(1) as usize).min(self.page_sizes.len().saturating_sub(1));
        self.layout = DocLayout::compute(&self.page_sizes, vp, self.zoom_mode, anchor);
        let (sx, sy) = self.layout.clamp_scroll(self.scroll_x, self.scroll_y);
        self.scroll_x = sx;
        self.scroll_y = sy;
        if !self.layout.tops.is_empty() {
            self.page = (self.layout.current_page(self.scroll_y) + 1) as u32;
        }
    }

    fn scroll_by(&mut self, dx: f32, dy: f32) -> bool {
        let before = (self.scroll_x, self.scroll_y, self.page);
        let (sx, sy) = self.layout.clamp_scroll(self.scroll_x - dx, self.scroll_y - dy);
        self.scroll_x = sx;
        self.scroll_y = sy;
        if !self.layout.tops.is_empty() {
            self.page = (self.layout.current_page(self.scroll_y) + 1) as u32;
        }
        before != (self.scroll_x, self.scroll_y, self.page)
    }

    fn set_scroll_y(&mut self, y: f32) -> bool {
        let before = (self.scroll_y, self.page);
        let (_, sy) = self.layout.clamp_scroll(self.scroll_x, y);
        self.scroll_y = sy;
        if !self.layout.tops.is_empty() {
            self.page = (self.layout.current_page(self.scroll_y) + 1) as u32;
        }
        before != (self.scroll_y, self.page)
    }

    fn jump_to_page(&mut self, page_1based: u32) -> bool {
        if self.layout.tops.is_empty() {
            self.page = page_1based.max(1);
            return true;
        }
        let idx = (page_1based.saturating_sub(1) as usize).min(self.layout.tops.len() - 1);
        let target_y = (self.layout.tops[idx] - PAD_Y).max(0.0);
        let changed = self.set_scroll_y(target_y);
        self.page = (idx + 1) as u32;
        changed || true
    }

    fn jump_to_hit(&mut self, hit_idx: usize) {
        let Some(&hit) = self.search_hits.get(hit_idx) else { return };
        self.search_active = hit_idx;
        if hit.page >= self.layout.tops.len() {
            return;
        }
        let scale = PT_TO_PX * self.layout.zoom;
        let hit_y = self.layout.tops[hit.page] + hit.rect.y * scale;
        let target_y = (hit_y - self.layout.viewport.1 * 0.4).max(0.0);
        let _ = self.set_scroll_y(target_y);
        // Also bring hit horizontally into view if zoomed wide
        if self.layout.max_scroll_x() > 0.0 {
            let w = self.layout.sizes[hit.page].0;
            let page_left = (self.layout.content_width() - w) * 0.5;
            let hit_x = page_left + hit.rect.x * scale;
            let target_x = (hit_x - self.layout.viewport.0 * 0.4).max(0.0);
            let (sx, _) = self.layout.clamp_scroll(target_x, self.scroll_y);
            self.scroll_x = sx;
        }
    }

    fn set_zoom(&mut self, next_mode: ZoomMode, pointer: Option<Point<Pixels>>) -> bool {
        if self.page_sizes.is_empty() {
            self.zoom_mode = next_mode;
            return true;
        }
        let old = self.layout.clone();
        let vp_info = self.viewport.get();
        let vp = vp_info
            .map(|v| (f32::from(v.bounds.size.width), f32::from(v.bounds.size.height)))
            .unwrap_or(old.viewport);
        let cursor = match (pointer, vp_info) {
            (Some(p), Some(v)) => (f32::from(p.x - v.bounds.origin.x), f32::from(p.y - v.bounds.origin.y)),
            _ => (vp.0 * 0.5, vp.1 * 0.5),
        };
        self.zoom_mode = next_mode;
        let anchor = (self.page.saturating_sub(1) as usize).min(self.page_sizes.len().saturating_sub(1));
        self.layout = DocLayout::compute(&self.page_sizes, vp, self.zoom_mode, anchor);
        let (sx, sy) = self.layout.scroll_after_zoom(&old, self.scroll_x, self.scroll_y, cursor);
        self.scroll_x = sx;
        self.scroll_y = sy;
        if !self.layout.tops.is_empty() {
            self.page = (self.layout.current_page(self.scroll_y) + 1) as u32;
        }
        old.zoom != self.layout.zoom || true
    }

    fn zoom_by(&mut self, factor: f32, pointer: Option<Point<Pixels>>) -> bool {
        if !factor.is_finite() || factor <= 0.0 || factor == 1.0 {
            return false;
        }
        let cur = if self.layout.zoom > 0.0 { self.layout.zoom } else { 1.0 };
        let next = (cur * factor).clamp(MIN_ZOOM, MAX_ZOOM);
        if (next - cur).abs() < 0.001 {
            return false;
        }
        self.set_zoom(ZoomMode::Custom(next), pointer)
    }

    fn schedule_needed_renders(&self) {
        if self.mode != BackendMode::Native || self.doc_id == 0 || self.layout.tops.is_empty() {
            return;
        }
        let scale = self.viewport.get().map_or(1.0, |v| v.scale);
        let plan = render_plan(&self.layout, self.scroll_y, scale);
        let cache = self.cache.borrow();
        let needed: Vec<RenderJob> = plan
            .into_iter()
            .filter(|j| !cache.is_sharp(j.page, j.width_px))
            .collect();
        drop(cache);
        self.engine.schedule_renders(self.doc_id, needed);
    }

    fn apply_engine_events(&mut self) -> (bool, bool) {
        let mut changed = false;
        let mut need_hub_fallback = false;
        for ev in self.engine.drain_events() {
            match ev {
                EngineEvent::Loaded { doc_id, outcome } => {
                    if doc_id != self.doc_id {
                        continue;
                    }
                    match outcome {
                        LoadOutcome::Ready(DocInfo { pages, outline, byte_len, can_search }) => {
                            self.mode = BackendMode::Native;
                            self.pages = pages.len() as u32;
                            self.page_sizes = pages;
                            self.outline = outline;
                            self.byte_len = byte_len;
                            self.can_search = can_search;
                            self.err.clear();
                            if self.page == 0 || self.page > self.pages {
                                self.page = 1;
                            }
                            self.recompute_layout();
                            self.schedule_needed_renders();
                            changed = true;
                        }
                        LoadOutcome::Fallback => {
                            self.mode = BackendMode::HubFallback;
                            need_hub_fallback = true;
                            changed = true;
                        }
                        LoadOutcome::Error(why) => {
                            self.err = trs(&why);
                            changed = true;
                        }
                    }
                }
                EngineEvent::Rendered(RenderedPage { doc_id, page, width_px, image, bytes, .. }) => {
                    if doc_id != self.doc_id {
                        continue;
                    }
                    let vis = self.layout.visible_range(self.scroll_y);
                    let protected = vis.start.saturating_sub(1)..(vis.end + 2).min(self.page_sizes.len());
                    self.cache.borrow_mut().insert(page, width_px, image, bytes, protected);
                    changed = true;
                }
                EngineEvent::Search { doc_id, search_id, hits, done } => {
                    if doc_id != self.doc_id || search_id != self.search_id {
                        continue;
                    }
                    let was_empty = self.search_hits.is_empty();
                    self.search_hits.extend(hits);
                    self.search_done = done;
                    if was_empty && !self.search_hits.is_empty() {
                        // Jump to the first hit at or after the current page.
                        let cur_page = self.page.saturating_sub(1) as usize;
                        let first = self
                            .search_hits
                            .iter()
                            .position(|h| h.page >= cur_page)
                            .unwrap_or(0);
                        self.jump_to_hit(first);
                        self.schedule_needed_renders();
                    }
                    changed = true;
                }
            }
        }
        (changed, need_hub_fallback)
    }

    fn hits_on_page(&self, page: usize) -> Vec<(usize, &SearchHit)> {
        if !self.search_open || self.search_hits.is_empty() {
            return Vec::new();
        }
        // `search_hits` is ordered by page ascending.
        let start = self.search_hits.partition_point(|h| h.page < page);
        let mut out = Vec::new();
        for (i, h) in self.search_hits[start..].iter().enumerate() {
            if h.page != page {
                break;
            }
            out.push((start + i, h));
        }
        out
    }

    /// Index of the outline item corresponding to the current page (deepest/last item with `item.page <= current`).
    fn active_outline_index(&self) -> Option<usize> {
        let cur = self.page.saturating_sub(1) as usize;
        self.outline.iter().rposition(|item| item.page <= cur)
    }

    /// Handle Escape when search bar or page-jump input is open; returns true if consumed.
    pub(super) fn handle_escape(&mut self, window: &mut Window) -> bool {
        if self.jump_editing {
            self.jump_editing = false;
            if let Some(f) = self.focus.get() {
                window.focus(f);
            }
            return true;
        }
        if self.search_open {
            self.search_open = false;
            self.search_hits.clear();
            self.search_query.clear();
            self.engine.cancel_search();
            if let Some(f) = self.focus.get() {
                window.focus(f);
            }
            return true;
        }
        false
    }
}

// ------------------------------------------------------------------ Integration with Backplane

fn ensure_widgets(this: &mut Backplane, cx: &mut Context<Backplane>) {
    if this.screens.files.pdf.search_input.is_none() {
        let s = cx.new(|cx| {
            let mut c = Composer::with_context(cx, "FindInput");
            c.max_lines = 1.0;
            c
        });
        s.update(cx, |i, _| i.set_placeholder(&trs("Search")));
        cx.observe(&s, |this, s, cx| {
            let q = s.read(cx).content.to_string();
            if q == this.screens.files.pdf.search_query {
                return;
            }
            this.screens.files.pdf.search_query = q.clone();
            let doc_id = this.screens.files.pdf.doc_id;
            if q.trim().is_empty() {
                this.screens.files.pdf.engine.cancel_search();
                this.screens.files.pdf.search_hits.clear();
                this.screens.files.pdf.search_done = true;
                this.screens.files.pdf.search_active = 0;
                cx.notify();
                return;
            }
            // Debounce 70ms while typing so fast keystrokes don't trigger redundant full scans.
            cx.spawn(async move |weak, cx| {
                cx.background_executor().timer(Duration::from_millis(70)).await;
                let _ = weak.update(cx, |this, cx| {
                    let pdf = &mut this.screens.files.pdf;
                    if pdf.doc_id != doc_id || pdf.search_query != q {
                        return;
                    }
                    pdf.search_hits.clear();
                    pdf.search_active = 0;
                    pdf.search_done = false;
                    pdf.search_id = pdf.engine.search(doc_id, q);
                    cx.notify();
                });
            })
            .detach();
        })
        .detach();
        cx.subscribe(&s, |this, _, ev: &ComposerEvent, cx| match ev {
            ComposerEvent::Submit => step_search(this, 1, cx),
            ComposerEvent::SubmitBack => step_search(this, -1, cx),
            _ => {}
        })
        .detach();
        this.screens.files.pdf.search_input = Some(s);
    }
    if this.screens.files.pdf.jump_input.is_none() {
        let j = cx.new(|cx| {
            let mut c = Composer::with_context(cx, "AskInput");
            c.max_lines = 1.0;
            c
        });
        cx.subscribe(&j, |this, _, ev: &ComposerEvent, cx| {
            if matches!(ev, ComposerEvent::Submit) {
                commit_jump(this, None, cx);
            }
        })
        .detach();
        this.screens.files.pdf.jump_input = Some(j);
    }
    if !this.screens.files.pdf.wake_armed {
        this.screens.files.pdf.wake_armed = true;
        let rx = this.screens.files.pdf.engine.wake_receiver();
        let main = this.script_window;
        cx.spawn(async move |weak, cx| {
            while rx.recv().await.is_ok() {
                let ok = weak.update(cx, |this, cx| {
                    let (changed, fallback) = this.screens.files.pdf.apply_engine_events();
                    if fallback {
                        let page = this.screens.files.pdf.page.max(1);
                        ask_hub_page(this, page);
                    }
                    if changed {
                        let main_win = main;
                        let me = cx.entity();
                        cx.defer(move |cx| {
                            let _ = main_win.update(cx, |_, window, cx| {
                                me.update(cx, |app, cx| {
                                    app.screens.files.pdf.release_textures(window, cx);
                                });
                            });
                        });
                        if !this.screens.parts.notify(Backplane::viewer_part, cx) {
                            cx.notify();
                        }
                    }
                });
                if ok.is_err() {
                    break;
                }
            }
        })
        .detach();
    }
}

/// Called from `filesui::sync` whenever a PDF is open.
pub(super) fn sync_open(this: &mut Backplane, url: &str, cx: &mut Context<Backplane>) {
    ensure_widgets(this, cx);
    let (changed, fallback) = this.screens.files.pdf.apply_engine_events();
    if fallback {
        let page = this.screens.files.pdf.page.max(1);
        ask_hub_page(this, page);
    }
    if changed {
        cx.notify();
    }
    let pdf = &mut this.screens.files.pdf;
    if !pdf.asked {
        if !pdf.current(&this.data["thread"]) {
            return;
        }
        pdf.asked = true;
        pdf.err.clear();
        let doc_id = crate::hub::rpc_id();
        pdf.doc_id = doc_id;
        pdf.cache_id = doc_id;
        pdf.mode = BackendMode::Loading;
        if let Some(target) = pdf.session.target.clone() {
            pdf.engine.open(doc_id, target, url.to_string());
        } else {
            pdf.mode = BackendMode::HubFallback;
            let page = pdf.page.max(1);
            ask_hub_page(this, page);
        }
    } else if pdf.mode == BackendMode::Native {
        pdf.schedule_needed_renders();
    } else if pdf.mode == BackendMode::HubFallback {
        schedule_hub_fallback_pages(this);
        let _ = this.screens.files.pdf.prefetch(&this.screens.images);
    }
}

fn ask_hub_page(this: &mut Backplane, page: u32) {
    let pdf = &mut this.screens.files.pdf;
    if !pdf.current(&this.data["thread"]) {
        return;
    }
    if this.tx.try_send(pdf.request(page)).is_err() {
        pdf.pending = None;
        pdf.pending_hub.clear();
        pdf.asked = false;
        pdf.err = trs("The hub is not reachable. Try again.");
    }
}

pub(super) fn schedule_hub_fallback_pages(this: &mut Backplane) {
    let pdf = &mut this.screens.files.pdf;
    if pdf.mode != BackendMode::HubFallback || pdf.pages == 0 || !pdf.current(&this.data["thread"]) {
        return;
    }
    if pdf.layout.tops.len() != pdf.pages as usize {
        pdf.recompute_layout();
    }
    let vis = pdf.layout.visible_range(pdf.scroll_y);
    let mut want = Vec::new();
    for p in vis.clone() {
        want.push((p + 1) as u32);
    }
    for delta in 0..2 {
        let p = vis.end + delta;
        if p < pdf.pages as usize {
            want.push((p + 1) as u32);
        }
    }
    if vis.start > 0 {
        want.push(vis.start as u32);
    }
    for page in want {
        if pdf.pending_hub.len() >= MAX_HUB_IN_FLIGHT {
            break;
        }
        if pdf.fallback_pngs.contains_key(&page) || pdf.pending_hub.values().any(|&p| p == page) {
            continue;
        }
        // Only a command that reached the queue can get a reply and free its slot.
        let Ok(slot) = this.tx.try_reserve() else { break };
        slot.send(pdf.request_fallback_page(page));
    }
}

fn notify_viewer(this: &mut Backplane, cx: &mut Context<Backplane>) {
    this.screens.files.pdf.schedule_needed_renders();
    if this.screens.files.pdf.mode == BackendMode::HubFallback {
        schedule_hub_fallback_pages(this);
    }
    if !this.screens.parts.notify(Backplane::viewer_part, cx) {
        cx.notify();
    }
}

fn step_search(this: &mut Backplane, delta: i32, cx: &mut Context<Backplane>) {
    let pdf = &mut this.screens.files.pdf;
    let n = pdf.search_hits.len();
    if n == 0 {
        return;
    }
    let next = if delta >= 0 {
        (pdf.search_active + 1) % n
    } else {
        (pdf.search_active + n - 1) % n
    };
    pdf.jump_to_hit(next);
    notify_viewer(this, cx);
}

fn open_search(this: &mut Backplane, window: &mut Window, cx: &mut Context<Backplane>) {
    ensure_widgets(this, cx);
    let pdf = &mut this.screens.files.pdf;
    pdf.search_open = true;
    if pdf.search_id == 0 && !pdf.search_query.trim().is_empty() {
        pdf.search_done = false;
        pdf.search_id = pdf.engine.search(pdf.doc_id, pdf.search_query.clone());
    }
    if let Some(s) = this.screens.files.pdf.search_input.clone() {
        window.focus(&s.read(cx).focus_handle(cx));
    }
    notify_viewer(this, cx);
}

fn open_jump(this: &mut Backplane, window: &mut Window, cx: &mut Context<Backplane>) {
    ensure_widgets(this, cx);
    let page = this.screens.files.pdf.page.max(1);
    this.screens.files.pdf.jump_editing = true;
    if let Some(j) = this.screens.files.pdf.jump_input.clone() {
        j.update(cx, |c, cx| {
            c.set_placeholder(&page.to_string());
            c.set(String::new(), cx);
        });
        window.focus(&j.read(cx).focus_handle(cx));
    }
    notify_viewer(this, cx);
}

fn commit_jump(this: &mut Backplane, window: Option<&mut Window>, cx: &mut Context<Backplane>) {
    let raw = this
        .screens
        .files
        .pdf
        .jump_input
        .as_ref()
        .map(|j| j.read(cx).content.trim().to_string())
        .unwrap_or_default();
    this.screens.files.pdf.jump_editing = false;
    if let Ok(p) = raw.parse::<u32>() {
        let max = this.screens.files.pdf.pages.max(1);
        let target = p.clamp(1, max);
        this.screens.files.pdf.jump_to_page(target);
    }
    if let (Some(w), Some(f)) = (window, this.screens.files.pdf.focus.get()) {
        w.focus(f);
    }
    notify_viewer(this, cx);
}

pub(super) fn retry(this: &mut Backplane, cx: &mut Context<Backplane>) {
    let pdf = &mut this.screens.files.pdf;
    pdf.asked = false;
    pdf.err.clear();
    pdf.mode = BackendMode::Loading;
    pdf.png.clear();
    pdf.fallback_pngs.clear();
    pdf.pending = None;
    pdf.pending_hub.clear();
    pdf.cache.borrow_mut().clear();
    // A repaint alone does not run filesui::sync, which waits for a hub picture.
    let url = this.data["thread"]["viewer"]["file"]["url"].as_str().unwrap_or("").to_owned();
    sync_open(this, &url, cx);
    cx.notify();
}

// ------------------------------------------------------------------ Toolbar & Body UI

pub(super) fn toolbar_controls(cx: &Context<Backplane>, light: bool, pdf: &Pdf) -> Vec<AnyElement> {
    let c = |n: &str| theme::color(light, n);
    let ready = pdf.pages > 0;
    let focus = pdf.focus.get().cloned();
    let mut out = Vec::new();

    // Outline toggle (only shown when the PDF provides a table of contents)
    if !pdf.outline.is_empty() {
        let active = pdf.outline_open;
        let btn = viewer::tall(div().id("pdf-outline-toggle"))
            .px(px(6.))
            .border_1()
            .when(active, |d| {
                d.bg(viewer::active_tint_bg(light))
                    .border_color(viewer::active_tint_border(light))
            })
            .when(!active, |d| d.border_color(gpui::transparent_black()))
            .cursor_pointer()
            .hover(|s| s.bg(c("raise")))
            .tooltip(crate::keys::tip(&trs("Outline"), "", light))
            .child(crate::art::icon("layout-panel-left", 14., if active { c("accent") } else { c("dim") }))
            .on_click(cx.listener(|this, _, _, cx| {
                this.screens.files.pdf.outline_open = !this.screens.files.pdf.outline_open;
                notify_viewer(this, cx);
            }));
        out.push(btn.into_any_element());
    }

    // Search toggle (when native search is available)
    if pdf.can_search && ready {
        let active = pdf.search_open;
        let btn = viewer::tall(div().id("pdf-search-toggle"))
            .px(px(6.))
            .border_1()
            .when(active, |d| {
                d.bg(viewer::active_tint_bg(light))
                    .border_color(viewer::active_tint_border(light))
            })
            .when(!active, |d| d.border_color(gpui::transparent_black()))
            .cursor_pointer()
            .hover(|s| s.bg(c("raise")))
            .tooltip(crate::keys::tip(&trs("Find"), &crate::keys::show("secondary-f", crate::keys::mac()), light))
            .child(crate::art::icon("search", 13., if active { c("accent") } else { c("dim") }))
            .on_click(cx.listener(|this, _, window, cx| {
                if this.screens.files.pdf.search_open {
                    this.screens.files.pdf.handle_escape(window);
                    notify_viewer(this, cx);
                } else {
                    open_search(this, window, cx);
                }
            }));
        out.push(btn.into_any_element());
    }

    // Zoom controls: −  100%  +  Fit
    let zoom_btn = |id: &'static str, label: String, active: bool, on_press: Box<dyn Fn(&mut Backplane, &mut Context<Backplane>)>| {
        let focus = focus.clone();
        viewer::tall(div().id(id))
            .px_2()
            .border_1()
            .when(active, |d| {
                d.bg(viewer::active_tint_bg(light))
                    .border_color(viewer::active_tint_border(light))
                    .text_color(c("accent"))
                    .font_weight(FontWeight::MEDIUM)
            })
            .when(!active, |d| d.border_color(gpui::transparent_black()).text_color(c("dim")))
            .text_size(crate::scale::tpx(11.5))
            .child(label)
            .when(!ready, |d| d.opacity(0.35))
            .when(ready, |d| {
                d.cursor_pointer()
                    .hover(|s| if active { s.opacity(0.9) } else { s.bg(c("raise")).text_color(c("text")) })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if let Some(f) = &focus { window.focus(f); }
                        on_press(this, cx);
                    }))
            })
    };
    let pct = ready.then(|| format!("{}%", pdf.layout.percent())); // i18n-ok: numeric percentage
    let fit_active = matches!(pdf.zoom_mode, ZoomMode::FitWidth | ZoomMode::FitPage);
    let fit_label = match pdf.zoom_mode {
        ZoomMode::FitPage => trs("Fit"),
        _ => trs("Fit"),
    };
    let zoom_group = div()
        .flex_none()
        .flex()
        .items_center()
        .gap(px(2.))
        .whitespace_nowrap()
        .child(zoom_btn(
            "pdf-zoom-out",
            "−".into(), // i18n-ok: math minus symbol
            false,
            Box::new(|this, cx| {
                this.screens.files.pdf.zoom_by(1.0 / images::STEP, None);
                notify_viewer(this, cx);
            }),
        ))
        .child(
            div()
                .w(crate::scale::tpx(38.))
                .flex()
                .justify_center()
                .text_size(crate::scale::tpx(11.))
                .text_color(c("dim"))
                .children(pct),
        )
        .child(zoom_btn(
            "pdf-zoom-in",
            "+".into(),
            false,
            Box::new(|this, cx| {
                this.screens.files.pdf.zoom_by(images::STEP, None);
                notify_viewer(this, cx);
            }),
        ))
        .child(zoom_btn(
            "pdf-zoom-fit",
            fit_label,
            fit_active,
            Box::new(|this, cx| {
                let next = match this.screens.files.pdf.zoom_mode {
                    ZoomMode::FitWidth => ZoomMode::FitPage,
                    _ => ZoomMode::FitWidth,
                };
                this.screens.files.pdf.set_zoom(next, None);
                notify_viewer(this, cx);
            }),
        ));
    out.push(zoom_group.into_any_element());

    // Page navigation: ‹  [3 / 174]  ›
    if pdf.show_navigation() {
        let (prev, next) = (pdf.adjacent(-1), pdf.adjacent(1));
        let page_indicator: AnyElement = if pdf.jump_editing {
            div()
                .flex()
                .items_center()
                .gap_1()
                .child(
                    div()
                        .w(crate::scale::tpx(42.))
                        .px_1()
                        .border_1()
                        .border_color(c("accent"))
                        .bg(c("view"))
                        .text_size(crate::scale::tpx(11.))
                        .children(pdf.jump_input.clone()),
                )
                .child(
                    div()
                        .text_size(crate::scale::tpx(11.))
                        .text_color(c("dim"))
                        .child(format!("/ {}", pdf.pages)), // i18n-ok: numeric page total
                )
                .into_any_element()
        } else {
            viewer::tall(div().id("pdf-page-jump"))
                .px_1()
                .cursor_pointer()
                .hover(|s| s.bg(c("raise")).text_color(c("text")))
                .text_size(crate::scale::tpx(11.))
                .text_color(c("dim"))
                .tooltip(crate::keys::tip(&trs("Jump to page"), &crate::keys::show("secondary-g", crate::keys::mac()), light))
                .child(format!("{} / {}", pdf.page.max(1), pdf.pages)) // i18n-ok: numeric page counter
                .on_click(cx.listener(|this, _, window, cx| open_jump(this, window, cx)))
                .into_any_element()
        };
        let pages = div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(2.))
            .whitespace_nowrap()
            .child(
                viewer::tall(div().id("pdf-prev"))
                    .px(px(5.))
                    .cursor_pointer()
                    .hover(|s| s.bg(c("raise")))
                    .when(prev.is_none(), |d| d.opacity(0.35))
                    .child(crate::art::icon("chevron-left", 14., c("dim")))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(p) = prev {
                            this.screens.files.pdf.jump_to_page(p);
                            notify_viewer(this, cx);
                        }
                    })),
            )
            .child(page_indicator)
            .child(
                viewer::tall(div().id("pdf-next"))
                    .px(px(5.))
                    .cursor_pointer()
                    .hover(|s| s.bg(c("raise")))
                    .when(next.is_none(), |d| d.opacity(0.35))
                    .child(crate::art::icon("chevron-right", 14., c("dim")))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(p) = next {
                            this.screens.files.pdf.jump_to_page(p);
                            notify_viewer(this, cx);
                        }
                    })),
            );
        out.push(pages.into_any_element());
    }

    out
}

pub(super) fn body(cx: &Context<Backplane>, light: bool, pdf: &Pdf, images: &Images) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    if pdf.pages == 0 {
        return viewer::main_body(div().id("fm-preview"))
            .flex_1()
            .min_h_0()
            .p_3()
            .text_color(c("dim"))
            .child(trs("Drawing the page…"))
            .into_any_element();
    }

    let focus = pdf.focus.get_or_init(|| cx.focus_handle()).clone();
    let f_left = focus.clone();
    let f_mid = focus.clone();

    let mut root = viewer::main_body(div().id("fm-preview"))
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .overflow_hidden()
        .track_focus(&focus)
        /* i18n-ok: key context */ .key_context("PdfPreview")
        .on_action(cx.listener(|this, _: &images::ZoomIn, _, cx| {
            this.screens.files.pdf.zoom_by(images::STEP, None);
            notify_viewer(this, cx);
        }))
        .on_action(cx.listener(|this, _: &images::ZoomOut, _, cx| {
            this.screens.files.pdf.zoom_by(1.0 / images::STEP, None);
            notify_viewer(this, cx);
        }))
        .on_action(cx.listener(|this, _: &images::ZoomFit, _, cx| {
            this.screens.files.pdf.set_zoom(ZoomMode::FitWidth, None);
            notify_viewer(this, cx);
        }))
        .on_action(cx.listener(|this, _: &crate::FindInThreadKey, window, cx| {
            if this.screens.files.pdf.can_search {
                open_search(this, window, cx);
            }
        }))
        .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
            // Never steal keys while typing in search or page-jump inputs.
            let typing_search = this
                .screens
                .files
                .pdf
                .search_input
                .as_ref()
                .is_some_and(|s| s.read(cx).focus_handle(cx).is_focused(window));
            let typing_jump = this
                .screens
                .files
                .pdf
                .jump_input
                .as_ref()
                .is_some_and(|j| j.read(cx).focus_handle(cx).is_focused(window));
            let k = e.keystroke.key.as_str();
            let m = &e.keystroke.modifiers;
            if typing_search {
                if k == "escape" {
                    this.screens.files.pdf.handle_escape(window);
                    notify_viewer(this, cx);
                    cx.stop_propagation();
                } else if k == "f3" || (k == "enter" && m.shift) {
                    step_search(this, if m.shift { -1 } else { 1 }, cx);
                    cx.stop_propagation();
                }
                return;
            }
            if typing_jump {
                if k == "escape" {
                    this.screens.files.pdf.handle_escape(window);
                    notify_viewer(this, cx);
                    cx.stop_propagation();
                }
                return;
            }
            if (m.control || m.platform) && !m.alt {
                match k {
                    "f" if this.screens.files.pdf.can_search => {
                        open_search(this, window, cx);
                        cx.stop_propagation();
                        return;
                    }
                    "g" if this.screens.files.pdf.show_navigation() => {
                        open_jump(this, window, cx);
                        cx.stop_propagation();
                        return;
                    }
                    _ => return,
                }
            }
            if m.control || m.alt || m.platform {
                return;
            }
            let vh = this.screens.files.pdf.layout.viewport.1.max(200.0);
            let moved = match k {
                "pagedown" => this.screens.files.pdf.scroll_by(0.0, -(vh * 0.9)),
                "pageup" => this.screens.files.pdf.scroll_by(0.0, vh * 0.9),
                "space" => this.screens.files.pdf.scroll_by(0.0, if m.shift { vh * 0.9 } else { -(vh * 0.9) }),
                "down" | "j" => this.screens.files.pdf.scroll_by(0.0, -84.0),
                "up" | "k" => this.screens.files.pdf.scroll_by(0.0, 84.0),
                "right" => {
                    if this.screens.files.pdf.layout.max_scroll_x() > 1.0 {
                        this.screens.files.pdf.scroll_by(-84.0, 0.0)
                    } else if let Some(p) = this.screens.files.pdf.adjacent(1) {
                        this.screens.files.pdf.jump_to_page(p)
                    } else {
                        false
                    }
                }
                "left" => {
                    if this.screens.files.pdf.layout.max_scroll_x() > 1.0 {
                        this.screens.files.pdf.scroll_by(84.0, 0.0)
                    } else if let Some(p) = this.screens.files.pdf.adjacent(-1) {
                        this.screens.files.pdf.jump_to_page(p)
                    } else {
                        false
                    }
                }
                "home" => this.screens.files.pdf.jump_to_page(1),
                "end" => {
                    let last = this.screens.files.pdf.pages.max(1);
                    this.screens.files.pdf.jump_to_page(last)
                }
                "f3" if this.screens.files.pdf.search_open => {
                    step_search(this, if m.shift { -1 } else { 1 }, cx);
                    cx.stop_propagation();
                    return;
                }
                "escape" if this.screens.files.pdf.handle_escape(window) => true,
                _ => false,
            };
            if moved {
                cx.stop_propagation();
                notify_viewer(this, cx);
            }
        }));

    // Optional inline search bar
    if pdf.search_open {
        let count_text = if pdf.search_query.trim().is_empty() {
            String::new()
        } else if pdf.search_hits.is_empty() && pdf.search_done {
            trs("No matches")
        } else if pdf.search_hits.is_empty() {
            trs("Loading…")
        } else {
            let suffix = if pdf.search_done { "" } else { "…" };
            format!("{} / {}{}", pdf.search_active + 1, pdf.search_hits.len(), suffix) // i18n-ok: match counter
        };
        let has_hits = !pdf.search_hits.is_empty();
        let search_bar = div()
            .flex_none()
            .flex()
            .items_center()
            .gap_2()
            .px_3()
            .py_1()
            .border_b_1()
            .border_color(c("line"))
            .bg(c("panel"))
            .child(crate::art::icon("search", 13., c("dim")))
            .child(
                div()
                    .flex_1()
                    .max_w(px(280.))
                    .min_w(px(120.))
                    .px_2()
                    .py(px(2.))
                    .border_1()
                    .border_color(c("line"))
                    .bg(c("view"))
                    .text_size(crate::scale::tpx(12.))
                    .children(pdf.search_input.clone()),
            )
            .child(
                div()
                    .min_w(px(56.))
                    .text_size(crate::scale::tpx(11.))
                    .text_color(c("dim"))
                    .child(count_text),
            )
            .child(
                viewer::tall(div().id("pdf-find-prev"))
                    .px(px(5.))
                    .when(!has_hits, |d| d.opacity(0.35))
                    .when(has_hits, |d| {
                        d.cursor_pointer()
                            .hover(|s| s.bg(c("raise")))
                            .on_click(cx.listener(|this, _, _, cx| step_search(this, -1, cx)))
                    })
                    .tooltip(crate::keys::tip(&trs("Previous"), &crate::keys::show("shift-enter", crate::keys::mac()), light))
                    .child(crate::art::icon("chevron-up", 13., c("dim"))),
            )
            .child(
                viewer::tall(div().id("pdf-find-next"))
                    .px(px(5.))
                    .when(!has_hits, |d| d.opacity(0.35))
                    .when(has_hits, |d| {
                        d.cursor_pointer()
                            .hover(|s| s.bg(c("raise")))
                            .on_click(cx.listener(|this, _, _, cx| step_search(this, 1, cx)))
                    })
                    .tooltip(crate::keys::tip(&trs("Next"), &crate::keys::show("enter", crate::keys::mac()), light))
                    .child(crate::art::icon("chevron-down", 13., c("dim"))),
            )
            .child(
                viewer::tall(div().id("pdf-find-close"))
                    .px(px(5.))
                    .cursor_pointer()
                    .hover(|s| s.bg(c("raise")))
                    .tooltip(crate::keys::tip(&trs("Close"), &crate::keys::show("escape", crate::keys::mac()), light))
                    .child(crate::art::icon("x", 13., c("dim")))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.screens.files.pdf.handle_escape(window);
                        notify_viewer(this, cx);
                    })),
            );
        root = root.child(search_bar);
    }

    // Horizontal split: optional Outline drawer + main virtualized PDF canvas
    let mut main_row = div().flex_1().min_h_0().flex().overflow_hidden();

    if pdf.outline_open && !pdf.outline.is_empty() {
        let active_ix = pdf.active_outline_index();
        let mut list = div()
            .id("pdf-outline-list")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&pdf.outline_scroll)
            .flex()
            .flex_col()
            .py_1();
        for (i, item) in pdf.outline.iter().enumerate() {
            let active = active_ix == Some(i);
            let target_page = (item.page + 1) as u32;
            let indent = (item.depth.min(5) as f32) * 12.0 + 10.0;
            list = list.child(
                div()
                    .id(("pdf-toc", i))
                    .flex()
                    .items_center()
                    .gap_2()
                    .pl(px(indent))
                    .pr_2()
                    .py(px(4.))
                    .cursor_pointer()
                    .border_l_2()
                    .border_color(if active { c("accent") } else { gpui::Rgba { a: 0.0, ..c("accent") } })
                    .when(active, |d| d.bg(c("raise")))
                    .hover(|s| s.bg(c("raise")))
                    .text_size(crate::scale::tpx(11.5))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .text_ellipsis()
                            .whitespace_nowrap()
                            .text_color(c(if active { "text" } else { "dim" }))
                            .child(item.title.clone()),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_size(crate::scale::tpx(10.5))
                            .text_color(c("faint"))
                            .child(target_page.to_string()),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.screens.files.pdf.jump_to_page(target_page);
                        notify_viewer(this, cx);
                    })),
            );
        }
        let sidebar = div()
            .flex_none()
            .w(px(230.))
            .h_full()
            .flex()
            .flex_col()
            .border_r_1()
            .border_color(c("line"))
            .bg(c("panel"))
            .child(
                div()
                    .flex_none()
                    .px_3()
                    .py_1()
                    .border_b_1()
                    .border_color(c("line"))
                    .text_size(crate::scale::tpx(11.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(c("dim"))
                    .child(trs("Outline")),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .relative()
                    .flex()
                    .flex_col()
                    .child(list)
                    .child(scrollbar::bar("pdf-outline", scrollbar::Src::Handle(pdf.outline_scroll.clone()), light)),
            );
        main_row = main_row.child(sidebar);
    }

    // Prepare visible page paint specs
    let layout = pdf.layout.clone();
    let scroll_x = pdf.scroll_x;
    let scroll_y = pdf.scroll_y;
    let vis = layout.visible_range(scroll_y);
    let page_border = c("line");
    let page_placeholder = if light { gpui::rgb(0xffffff) } else { gpui::rgb(0xf4f5f7) };
    let canvas_bg = if light { c("raise") } else { c("panel") };
    let hit_fill = gpui::hsla(0.13, 0.95, 0.55, 0.34);
    let active_hit_fill = gpui::hsla(0.08, 0.98, 0.52, 0.52);
    let active_hit_border = c("accent");

    // Gather renderable elements for visible pages
    struct PaintedPage {
        page_idx: usize,
        rect: (f32, f32, f32, f32),
        image: Option<AnyElement>,
        highlights: Vec<(f32, f32, f32, f32, bool)>,
    }

    let mut painted_pages = Vec::with_capacity(vis.len());
    let scale_pt = PT_TO_PX * layout.zoom;
    for p in vis {
        let rect = layout.page_rect(p, scroll_x, scroll_y);
        let img_el = match pdf.mode {
            BackendMode::Native => pdf.cache.borrow_mut().get(p).map(|(_, render)| {
                gpui::img(ImageSource::Render(render))
                    .id(SharedString::from(format!("pdf-p-{}-{p}", pdf.doc_id)))
                    .size_full()
                    .object_fit(ObjectFit::Fill)
                    .into_any_element()
            }),
            BackendMode::HubFallback | BackendMode::Loading => {
                let p1 = (p + 1) as u32;
                pdf.fallback_pngs.get(&p1).and_then(|png| {
                    let key = pdf.fallback_image_key(png);
                    let slot = pdf.fallback_image(images, png);
                    match slot {
                        Slot::Ready(img) => {
                            let src = images
                                .decoded(&key)
                                .map_or(ImageSource::Image(img), ImageSource::Render);
                            Some(
                                gpui::img(src)
                                    .id(SharedString::from(format!("pdf-fb-{key}")))
                                    .size_full()
                                    .object_fit(ObjectFit::Fill)
                                    .into_any_element(),
                            )
                        }
                        _ => None,
                    }
                })
            }
        };
        let highlights = pdf
            .hits_on_page(p)
            .into_iter()
            .map(|(hi, hit)| {
                let hx = rect.0 + hit.rect.x * scale_pt;
                let hy = rect.1 + hit.rect.y * scale_pt;
                let hw = (hit.rect.w * scale_pt).max(4.0);
                let hh = (hit.rect.h * scale_pt).max(4.0);
                (hx, hy, hw, hh, hi == pdf.search_active)
            })
            .collect();
        painted_pages.push(PaintedPage { page_idx: p, rect, image: img_el, highlights });
    }

    let vp_cell = pdf.viewport.clone();
    let entity = cx.entity();
    let pdf_canvas = canvas(
        move |bounds, window, cx| {
            let clip = bounds.intersect(&window.content_mask().bounds);
            let scale = window.scale_factor();
            let prev = vp_cell.replace(Some(ViewportInfo { bounds: clip, scale }));
            let resized = prev.map_or(true, |p| {
                (f32::from(p.bounds.size.width) - f32::from(clip.size.width)).abs() >= 1.0
                    || (f32::from(p.bounds.size.height) - f32::from(clip.size.height)).abs() >= 1.0
                    || (p.scale - scale).abs() >= 0.01
            });
            if resized {
                let me = entity.clone();
                window.defer(cx, move |_, cx| {
                    me.update(cx, |this, cx| {
                        this.screens.files.pdf.recompute_layout();
                        notify_viewer(this, cx);
                    });
                });
            }
            let mut prepared = Vec::with_capacity(painted_pages.len());
            for mut p in painted_pages {
                let r = Bounds::new(
                    clip.origin + point(px(p.rect.0), px(p.rect.1)),
                    size(px(p.rect.2), px(p.rect.3)),
                );
                if let Some(el) = p.image.as_mut() {
                    el.prepaint_as_root(r.origin, r.size.map(AvailableSpace::Definite), window, cx);
                }
                prepared.push((p.page_idx, r, p.image, p.highlights));
            }
            (clip, prepared)
        },
        move |_, (clip, prepared), window, cx| {
            window.paint_quad(gpui::fill(clip, canvas_bg));
            for (_page_idx, r, image, highlights) in prepared {
                // Crisp page paper card + 1px hairline border
                window.paint_quad(gpui::fill(r, page_placeholder));
                if let Some(mut el) = image {
                    el.paint(window, cx);
                }
                window.paint_quad(gpui::outline(r, page_border, BorderStyle::Solid));
                // Search highlights painted directly over page pixels
                for (hx, hy, hw, hh, is_active) in highlights {
                    let hr = Bounds::new(clip.origin + point(px(hx), px(hy)), size(px(hw), px(hh)));
                    window.paint_quad(gpui::fill(hr, if is_active { active_hit_fill } else { hit_fill }));
                    if is_active {
                        window.paint_quad(gpui::outline(hr, active_hit_border, BorderStyle::Solid));
                    }
                }
            }
        },
    )
    .size_full();

    // Custom virtualized right-edge scrollbar (drag to scrub instantly across 100s of pages)
    let max_y = layout.max_scroll_y();
    let sb_idle = c("line");
    let sb_hot = c("dim");
    let sb_held = c("accent");
    let sb_dragging = pdf.sb_drag.is_some();
    let sb_y = scroll_y;
    let sb_cur_page = pdf.page.max(1);
    let sb_total_pages = pdf.pages;
    let sb_pill_bg = c("view");
    let sb_pill_fg = c("text");
    let sb_pill_border = c("line");

    let sb_strip = (max_y >= 1.0).then(|| {
        let vp_h = layout.viewport.1.max(1.0);
        let thumb_geom = scrollbar::thumb(vp_h, max_y, sb_y);
        div()
            .id("pdf-scrollbar")
            .absolute()
            .top_0()
            .bottom_0()
            .right_0()
            .w(px(scrollbar::STRIP + 2.0))
            .cursor_default()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    let Some(vp) = this.screens.files.pdf.viewport.get() else { return };
                    let track_h = f32::from(vp.bounds.size.height);
                    let max_y = this.screens.files.pdf.layout.max_scroll_y();
                    let cur_y = this.screens.files.pdf.scroll_y;
                    let Some((top, h)) = scrollbar::thumb(track_h, max_y, cur_y) else { return };
                    let y = f32::from(e.position.y - vp.bounds.origin.y);
                    if y >= top && y <= top + h {
                        this.screens.files.pdf.sb_drag = Some(y - top);
                    } else {
                        let next_y = scrollbar::offset_for_thumb_top(track_h, max_y, y - h * 0.5);
                        this.screens.files.pdf.set_scroll_y(next_y);
                        this.screens.files.pdf.sb_drag = Some(h * 0.5);
                    }
                    notify_viewer(this, cx);
                }),
            )
            .child(
                canvas(
                    move |b, window, _| {
                        let hb = window.insert_hitbox(b, HitboxBehavior::BlockMouseExceptScroll);
                        (b, hb)
                    },
                    move |_, (b, hb), window, _| {
                        let track_h = f32::from(b.size.height);
                        let Some((top, h)) = scrollbar::thumb(track_h, max_y, sb_y) else { return };
                        let hovered = hb.is_hovered(window);
                        let fill = if sb_dragging { sb_held } else if hovered { sb_hot } else { sb_idle };
                        let x = b.origin.x + b.size.width - px(scrollbar::WIDTH);
                        window.paint_quad(gpui::fill(
                            Bounds::new(point(x, b.origin.y + px(top)), size(px(scrollbar::WIDTH), px(h))),
                            fill,
                        ));
                    },
                )
                .size_full(),
            )
            .when(sb_dragging && sb_total_pages > 1, |d| {
                let top = thumb_geom.map_or(8.0, |(t, h)| (t + h * 0.5 - 12.0).clamp(4.0, (vp_h - 28.0).max(4.0)));
                d.child(
                    div()
                        .absolute()
                        .right(px(scrollbar::STRIP + 6.0))
                        .top(px(top))
                        .px_2()
                        .py(px(2.))
                        .bg(sb_pill_bg)
                        .border_1()
                        .border_color(sb_pill_border)
                        .text_size(crate::scale::tpx(11.))
                        .text_color(sb_pill_fg)
                        .whitespace_nowrap()
                        .child(format!("{sb_cur_page} / {sb_total_pages}")), // i18n-ok: numeric scrub indicator
                )
            })
    });

    let area = div()
        .id("fm-pdf-viewport")
        .relative()
        .flex_1()
        .min_h_0()
        .min_w_0()
        .overflow_hidden()
        .when(pdf.drag.is_some(), |d| d.cursor(CursorStyle::ClosedHand))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, e: &MouseDownEvent, window, cx| {
                window.focus(&f_left);
                if this.screens.files.pdf.jump_editing {
                    commit_jump(this, Some(window), cx);
                }
                if e.click_count == 2 {
                    let next = match this.screens.files.pdf.zoom_mode {
                        ZoomMode::FitWidth => ZoomMode::FitPage,
                        _ => ZoomMode::FitWidth,
                    };
                    this.screens.files.pdf.set_zoom(next, Some(e.position));
                    notify_viewer(this, cx);
                } else {
                    this.screens.files.pdf.drag = Some(e.position);
                    notify_viewer(this, cx);
                }
            }),
        )
        .on_mouse_down(
            MouseButton::Middle,
            cx.listener(move |this, e: &MouseDownEvent, window, cx| {
                window.focus(&f_mid);
                this.screens.files.pdf.drag = Some(e.position);
                notify_viewer(this, cx);
            }),
        )
        .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| {
            if let Some(grab) = this.screens.files.pdf.sb_drag {
                if e.pressed_button != Some(MouseButton::Left) {
                    this.screens.files.pdf.sb_drag = None;
                    notify_viewer(this, cx);
                    return;
                }
                if let Some(vp) = this.screens.files.pdf.viewport.get() {
                    let track_h = f32::from(vp.bounds.size.height);
                    let max_y = this.screens.files.pdf.layout.max_scroll_y();
                    let y = f32::from(e.position.y - vp.bounds.origin.y) - grab;
                    let next_y = scrollbar::offset_for_thumb_top(track_h, max_y, y);
                    if this.screens.files.pdf.set_scroll_y(next_y) {
                        notify_viewer(this, cx);
                    }
                }
                return;
            }
            if let Some(from) = this.screens.files.pdf.drag {
                if !matches!(e.pressed_button, Some(MouseButton::Left | MouseButton::Middle)) {
                    this.screens.files.pdf.drag = None;
                    notify_viewer(this, cx);
                    return;
                }
                let delta = e.position - from;
                this.screens.files.pdf.drag = Some(e.position);
                if this.screens.files.pdf.scroll_by(f32::from(delta.x), f32::from(delta.y)) {
                    notify_viewer(this, cx);
                }
            }
        }))
        .on_mouse_up(
            MouseButton::Left,
            cx.listener(|this, _, _, cx| {
                if this.screens.files.pdf.drag.take().is_some() || this.screens.files.pdf.sb_drag.take().is_some() {
                    notify_viewer(this, cx);
                }
            }),
        )
        .on_mouse_up_out(
            MouseButton::Left,
            cx.listener(|this, _, _, cx| {
                if this.screens.files.pdf.drag.take().is_some() || this.screens.files.pdf.sb_drag.take().is_some() {
                    notify_viewer(this, cx);
                }
            }),
        )
        .on_mouse_up(
            MouseButton::Middle,
            cx.listener(|this, _, _, cx| {
                if this.screens.files.pdf.drag.take().is_some() {
                    notify_viewer(this, cx);
                }
            }),
        )
        .on_mouse_up_out(
            MouseButton::Middle,
            cx.listener(|this, _, _, cx| {
                if this.screens.files.pdf.drag.take().is_some() {
                    notify_viewer(this, cx);
                }
            }),
        )
        .on_scroll_wheel(cx.listener(|this, e: &ScrollWheelEvent, _, cx| {
            cx.stop_propagation();
            // Ctrl/Cmd + wheel zooms smoothly around the cursor. Plain wheel/trackpad scrolls continuously!
            if e.modifiers.secondary() || e.modifiers.control {
                let d = e.delta.pixel_delta(px(24.0));
                let factor = (f32::from(d.y) * 0.005).exp().clamp(0.5, 2.0);
                if this.screens.files.pdf.zoom_by(factor, Some(e.position)) {
                    notify_viewer(this, cx);
                }
                return;
            }
            let d = match e.delta {
                ScrollDelta::Lines(l) => point(px(l.x * 48.0), px(l.y * 56.0)),
                ScrollDelta::Pixels(p) => p,
            };
            let (dx, dy) = if e.modifiers.shift && d.x == px(0.0) {
                (f32::from(d.y), 0.0)
            } else {
                (f32::from(d.x), f32::from(d.y))
            };
            if this.screens.files.pdf.scroll_by(dx, dy) {
                notify_viewer(this, cx);
            }
        }))
        .on_pinch(cx.listener(|this, e: &PinchEvent, _, cx| {
            cx.stop_propagation();
            let factor = crate::viewers::solid::pinch_zoom(e.delta);
            if this.screens.files.pdf.zoom_by(factor, Some(e.position)) {
                notify_viewer(this, cx);
            }
        }))
        .child(pdf_canvas)
        .children(sb_strip);

    main_row = main_row.child(area);
    root.child(main_row).into_any_element()
}

// Keep unused import check clean when `t` is not directly used
#[allow(dead_code)]
fn _use_i18n() {
    let _ = t;
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[cfg(target_os = "linux")]
    #[test]
    fn a_pdf_retries_without_another_picture_and_only_waits_for_pages_it_sent() {
        let mut run = crate::screens::size_matrix::child("screens::filesui::pdf::tests::pdf_in_a_window", &crate::tmp::dir("pdf-home"));
        if let Some(icds) = std::env::var_os("VK_ICD_FILENAMES") { run.env("VK_ICD_FILENAMES", icds); }
        let out = run.output().unwrap();
        assert!(out.status.success() && String::from_utf8_lossy(&out.stdout).contains("1 passed"), "{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    }

    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "opens a window in its own process under a_pdf_retries_without_another_picture_and_only_waits_for_pages_it_sent"]
    fn pdf_in_a_window() {
        use crate::hub;
        gpui::enable_headless_windows();
        gpui::Application::headless().with_assets(crate::art::Assets).run(|cx| {
            let window = cx.open_window(Default::default(), |w, cx| cx.new(|cx| {
                let config = hub::Config { hub: String::new(), token_file: std::env::var_os("HOME").map(|h| std::path::Path::new(&h).join("token")).unwrap(), unpaired: true, paired: false, pending: false,
                    launched: false, swatches: false, gallery: false, fonts: false, pair_link: None, theme: None, exit_after: None, script: None, solid_demo: None };
                Backplane::new(w, cx, config, std::time::Instant::now())
            })).unwrap();
            window.update(cx, |app, _, cx| {
                let hub = "http://127.0.0.1:0";
                let (addr, tls) = crate::pairing::host_port(hub);
                app.data["thread"] = json!({"id":format!("{hub}|t"),"viewer":{"open":"pdf","file":{"url":"/img?path=%2Fa.pdf"}}});
                let pdf = &mut app.screens.files.pdf;
                pdf.connect(hub, 1, Some(Target { addr, tls, token: String::new() }));
                pdf.show(&app.data["thread"]);
                assert!(pdf.current(&app.data["thread"]));
                pdf.mode = BackendMode::HubFallback;
                pdf.pages = 20;
                pdf.page_sizes = sample_pages(20);
                let (tx, mut rx) = tokio::sync::mpsc::channel(1);
                app.tx = tx;
                schedule_hub_fallback_pages(app);
                let first = app.screens.files.pdf.pending_hub.len();
                assert!(matches!(rx.try_recv(), Ok(Command::PdfPage { .. })));
                schedule_hub_fallback_pages(app);
                let sent_again = matches!(rx.try_recv(), Ok(Command::PdfPage { .. }));
                app.screens.files.pdf.err = "offline".into();
                retry(app, cx);
                assert_eq!((first, sent_again, app.screens.files.pdf.asked), (1, true, true));
            }).unwrap();
            cx.spawn(async move |cx| cx.update(|cx| cx.quit())).detach();
        });
    }

    #[test]
    fn a_reconnected_pdf_keeps_its_place_but_drops_the_old_documents_search_and_outline() {
        let mut pdf = Pdf::default();
        let hub = "http://127.0.0.1:0";
        pdf.connect(hub, 1, None);
        pdf.page = 3;
        pdf.scroll_y = 2034.;
        pdf.search_hits.push(SearchHit { page: 2, rect: super::super::pdf_engine::SearchRect { x: 10., y: 40., w: 10., h: 5. } });
        pdf.search_open = true;
        pdf.search_query = "R3".into();
        pdf.can_search = true;
        pdf.outline.push(OutlineItem { depth: 0, title: "Old document".into(), page: 2 });
        pdf.connect(hub, 2, None);
        assert_eq!((pdf.page, pdf.scroll_y), (3, 2034.));
        assert_eq!(pdf.search_query, "R3");
        assert_eq!((pdf.search_hits.len(), pdf.outline.len(), pdf.can_search), (0, 0, false));
    }

    fn sample_pages(n: usize) -> Vec<PageSize> {
        (0..n)
            .map(|i| {
                if i == 5 {
                    PageSize { w: 842.0, h: 595.0 } // one wide landscape schematic page
                } else {
                    PageSize { w: 595.0, h: 842.0 }
                }
            })
            .collect()
    }

    #[test]
    fn continuous_layout_binary_searches_visible_and_current_pages() {
        let pages = sample_pages(174);
        let layout = DocLayout::compute(&pages, (900.0, 700.0), ZoomMode::FitWidth, 0);
        assert_eq!(layout.tops.len(), 174);
        assert!(layout.total_height > 150_000.0);
        assert_eq!(layout.visible_range(0.0), 0..1);
        assert_eq!(layout.current_page(0.0), 0);

        // Scroll right onto page 50 (0-based 49)
        let y50 = layout.tops[49];
        assert_eq!(layout.current_page(y50), 49);
        let vis = layout.visible_range(y50);
        assert!(vis.contains(&49));
        assert!(vis.len() <= 3);

        // Scroll to the very bottom -> last page visible and current
        let end = layout.max_scroll_y();
        assert_eq!(layout.current_page(end), 173);
        assert!(layout.visible_range(end).contains(&173));
    }

    #[test]
    fn zoom_around_cursor_keeps_document_point_fixed() {
        let pages = sample_pages(20);
        let old = DocLayout::compute(&pages, (800.0, 600.0), ZoomMode::Custom(1.0), 0);
        let scroll_x = 0.0;
        let scroll_y = old.tops[3] + 200.0;
        let cursor = (400.0, 300.0);

        let doc_y_before = scroll_y + cursor.1;
        let p_before = old.tops.partition_point(|&t| t <= doc_y_before).saturating_sub(1);
        let frac_before = (doc_y_before - old.tops[p_before]) / old.sizes[p_before].1;

        let next = DocLayout::compute(&pages, (800.0, 600.0), ZoomMode::Custom(2.0), p_before);
        let (_nx, ny) = next.scroll_after_zoom(&old, scroll_x, scroll_y, cursor);
        let doc_y_after = ny + cursor.1;
        let frac_after = (doc_y_after - next.tops[p_before]) / next.sizes[p_before].1;
        assert!((frac_before - frac_after).abs() < 0.002, "{frac_before} vs {frac_after}");
    }

    #[test]
    fn render_plan_prioritizes_visible_pages_before_prefetch() {
        let pages = sample_pages(30);
        let layout = DocLayout::compute(&pages, (800.0, 600.0), ZoomMode::FitWidth, 0);
        let y = layout.tops[10];
        let plan = render_plan(&layout, y, 2.0);
        assert!(!plan.is_empty());
        assert_eq!(plan[0].priority, 0);
        assert_eq!(plan[0].page, 10);
        // Visible pages precede priority 1 and 2 prefetch pages
        assert!(plan.windows(2).all(|w| w[0].priority <= w[1].priority));
        // Prefetch includes forward pages and previous page
        assert!(plan.iter().any(|j| j.page == 11));
        assert!(plan.iter().any(|j| j.page == 9));
    }

    #[test]
    fn page_cache_evicts_lru_outside_protected_range_and_retires_textures() {
        let mut cache = PageCache::default();
        let make_img = || {
            let buf = image::RgbaImage::from_pixel(4, 4, image::Rgba([255, 255, 255, 255]));
            Arc::new(RenderImage::new(vec![image::Frame::new(buf)]))
        };
        // Insert 4 pages of 25 MiB each (100 MiB > 64 MiB cap), protecting pages 2..4
        for p in 0..4 {
            cache.insert(p, 1000, make_img(), 25 << 20, 2..4);
        }
        assert!(cache.total_bytes <= PDF_CACHE_BYTES);
        assert!(cache.peek(2).is_some());
        assert!(cache.peek(3).is_some());
        assert!(!cache.take_retired().is_empty());
    }

    #[test]
    fn fit_width_ignores_single_wide_landscape_outlier() {
        let pages = sample_pages(16);
        let ref_w = reference_page_width(&pages);
        assert!((ref_w - 595.0).abs() < 1.0);
    }
}
