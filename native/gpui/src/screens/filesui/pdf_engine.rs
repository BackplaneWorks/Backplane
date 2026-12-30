//! Multi-threaded in-process PDF engine for the GPUI desktop client.
//!
//! Renders pages directly into BGRA `RenderImage` buffers (zero PNG encode/decode, zero temp files):
//! - Linux: dynamically loads `libpoppler-glib.so.8` + `libcairo.so.2` (with outline & full-text search).
//! - macOS: native CoreGraphics (`CGPDFDocument` + `CGBitmapContext`).
//! - Other platforms / missing library / PDFs over 64 MiB: signals `LoadOutcome::Fallback` so the
//!   viewer seamlessly uses the hub's concurrent `pdf.page` renderer.
use crate::screens::{attach::Target, images};
use gpui::RenderImage;
use std::{
    collections::{HashSet, VecDeque},
    io::{Read, Write},
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

/// Maximum PDF file size fetched directly into client memory (64 MiB). Larger PDFs fall back to hub pages.
pub const MAX_LOCAL_PDF_BYTES: usize = 64 << 20;
/// Maximum single dimension in physical pixels for a rasterized page (keeps per-page RAM bounded).
pub const MAX_RASTER_SIDE: u32 = 3200;
/// Number of parallel rasterizer threads for the in-process engine.
const RENDER_WORKERS: usize = 4;
/// Default PDF page size in points (A4) used when metadata is unavailable.
pub const DEFAULT_PAGE_PT: PageSize = PageSize { w: 595.28, h: 841.89 };

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PageSize {
    pub w: f32,
    pub h: f32,
}

impl PageSize {
    pub fn sanitized(w: f64, h: f64) -> Self {
        let w = if w.is_finite() && w >= 1.0 { w.min(20_000.0) as f32 } else { DEFAULT_PAGE_PT.w };
        let h = if h.is_finite() && h >= 1.0 { h.min(20_000.0) as f32 } else { DEFAULT_PAGE_PT.h };
        Self { w, h }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutlineItem {
    pub depth: u8,
    pub title: String,
    /// 0-based page index.
    pub page: usize,
}

/// Match rectangle in PDF points, top-left origin (`y` increases downward).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SearchRect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SearchHit {
    /// 0-based page index.
    pub page: usize,
    pub rect: SearchRect,
}

#[derive(Clone, Debug)]
pub struct DocInfo {
    pub pages: Vec<PageSize>,
    pub outline: Vec<OutlineItem>,
    pub byte_len: usize,
    pub can_search: bool,
}

#[derive(Clone, Debug)]
pub enum LoadOutcome {
    Ready(DocInfo),
    /// Native backend unavailable, PDF too large, or direct byte fetch not supported; use hub `pdf.page`.
    Fallback,
    Error(String),
}

pub struct RenderedPage {
    pub doc_id: u64,
    pub page: usize,
    pub width_px: u32,
    pub height_px: u32,
    pub image: Arc<RenderImage>,
    pub bytes: usize,
}

pub enum EngineEvent {
    Loaded { doc_id: u64, outcome: LoadOutcome },
    Rendered(RenderedPage),
    Search { doc_id: u64, search_id: u64, hits: Vec<SearchHit>, done: bool },
}

/// A prioritized page rasterization request. Lower `priority` runs first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RenderJob {
    pub priority: u8,
    pub page: usize,
    pub width_px: u32,
}

/// Whether an in-process native PDF backend is available on this machine.
pub fn native_available() -> bool {
    #[cfg(target_os = "linux")]
    { poppler_linux::available() }
    #[cfg(target_os = "macos")]
    { true }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    { false }
}

/// Build a GPUI `RenderImage` directly from a tightly packed BGRA pixel buffer (no byte swap, no PNG).
fn bgra_to_render_image(w: u32, h: u32, bgra: Vec<u8>) -> Option<Arc<RenderImage>> {
    let frame = image::RgbaImage::from_raw(w, h, bgra)?;
    Some(Arc::new(RenderImage::new(vec![image::Frame::new(frame)])))
}

// ------------------------------------------------------------------ Linux: poppler-glib + cairo via dlopen

#[cfg(target_os = "linux")]
mod poppler_linux {
    use super::{OutlineItem, PageSize, SearchRect};
    use std::{
        ffi::{CStr, CString, c_char, c_double, c_int, c_uchar, c_void},
        ptr,
        sync::{Arc, OnceLock},
    };

    #[repr(C)]
    struct GList {
        data: *mut c_void,
        next: *mut GList,
        prev: *mut GList,
    }

    #[repr(C)]
    struct PopplerRectangle {
        x1: c_double,
        y1: c_double,
        x2: c_double,
        y2: c_double,
    }

    #[repr(C)]
    struct PopplerActionGotoDest {
        kind: c_int,
        title: *const c_char,
        dest: *const PopplerDest,
    }

    #[repr(C)]
    struct PopplerDest {
        kind: c_int,
        page_num: c_int,
        left: c_double,
        bottom: c_double,
        right: c_double,
        top: c_double,
        zoom: c_double,
        named_dest: *const c_char,
    }

    const POPPLER_ACTION_GOTO_DEST: c_int = 2;
    const POPPLER_DEST_NAMED: c_int = 9;
    const CAIRO_FORMAT_ARGB32: c_int = 0;

    struct Lib {
        document_new_from_data: unsafe extern "C" fn(*const c_char, c_int, *const c_char, *mut *mut c_void) -> *mut c_void,
        document_get_n_pages: unsafe extern "C" fn(*mut c_void) -> c_int,
        document_get_page: unsafe extern "C" fn(*mut c_void, c_int) -> *mut c_void,
        document_find_dest: unsafe extern "C" fn(*mut c_void, *const c_char) -> *mut PopplerDest,
        page_get_size: unsafe extern "C" fn(*mut c_void, *mut c_double, *mut c_double),
        page_render: unsafe extern "C" fn(*mut c_void, *mut c_void),
        page_find_text: unsafe extern "C" fn(*mut c_void, *const c_char) -> *mut GList,
        rectangle_free: unsafe extern "C" fn(*mut c_void),
        index_iter_new: unsafe extern "C" fn(*mut c_void) -> *mut c_void,
        index_iter_get_action: unsafe extern "C" fn(*mut c_void) -> *mut c_void,
        index_iter_get_child: unsafe extern "C" fn(*mut c_void) -> *mut c_void,
        index_iter_next: unsafe extern "C" fn(*mut c_void) -> c_int,
        index_iter_free: unsafe extern "C" fn(*mut c_void),
        action_free: unsafe extern "C" fn(*mut c_void),
        dest_free: unsafe extern "C" fn(*mut PopplerDest),
        g_object_unref: unsafe extern "C" fn(*mut c_void),
        g_list_free: unsafe extern "C" fn(*mut GList),
        cairo_image_surface_create_for_data: unsafe extern "C" fn(*mut c_uchar, c_int, c_int, c_int, c_int) -> *mut c_void,
        cairo_create: unsafe extern "C" fn(*mut c_void) -> *mut c_void,
        cairo_set_source_rgb: unsafe extern "C" fn(*mut c_void, c_double, c_double, c_double),
        cairo_paint: unsafe extern "C" fn(*mut c_void),
        cairo_scale: unsafe extern "C" fn(*mut c_void, c_double, c_double),
        cairo_destroy: unsafe extern "C" fn(*mut c_void),
        cairo_surface_flush: unsafe extern "C" fn(*mut c_void),
        cairo_surface_destroy: unsafe extern "C" fn(*mut c_void),
    }

    unsafe impl Send for Lib {}
    unsafe impl Sync for Lib {}

    unsafe fn dlopen_any(names: &[&CStr]) -> *mut c_void {
        for name in names {
            let h = unsafe { libc::dlopen(name.as_ptr(), libc::RTLD_LAZY | libc::RTLD_LOCAL) };
            if !h.is_null() {
                return h;
            }
        }
        ptr::null_mut()
    }

    unsafe fn sym<T: Copy>(lib: *mut c_void, name: &CStr) -> Option<T> {
        let p = unsafe { libc::dlsym(lib, name.as_ptr()) };
        if p.is_null() {
            None
        } else {
            Some(unsafe { std::mem::transmute_copy(&p) })
        }
    }

    fn load_lib() -> Option<Lib> {
        unsafe {
            let poppler = dlopen_any(&[c"libpoppler-glib.so.8", c"libpoppler-glib.so"]);
            let cairo = dlopen_any(&[c"libcairo.so.2", c"libcairo.so"]);
            let gobject = dlopen_any(&[c"libgobject-2.0.so.0", c"libgobject-2.0.so"]);
            let glib = dlopen_any(&[c"libglib-2.0.so.0", c"libglib-2.0.so"]);
            if poppler.is_null() || cairo.is_null() || gobject.is_null() || glib.is_null() {
                return None;
            }
            Some(Lib {
                document_new_from_data: sym(poppler, c"poppler_document_new_from_data")?,
                document_get_n_pages: sym(poppler, c"poppler_document_get_n_pages")?,
                document_get_page: sym(poppler, c"poppler_document_get_page")?,
                document_find_dest: sym(poppler, c"poppler_document_find_dest")?,
                page_get_size: sym(poppler, c"poppler_page_get_size")?,
                page_render: sym(poppler, c"poppler_page_render")?,
                page_find_text: sym(poppler, c"poppler_page_find_text")?,
                rectangle_free: sym(poppler, c"poppler_rectangle_free")?,
                index_iter_new: sym(poppler, c"poppler_index_iter_new")?,
                index_iter_get_action: sym(poppler, c"poppler_index_iter_get_action")?,
                index_iter_get_child: sym(poppler, c"poppler_index_iter_get_child")?,
                index_iter_next: sym(poppler, c"poppler_index_iter_next")?,
                index_iter_free: sym(poppler, c"poppler_index_iter_free")?,
                action_free: sym(poppler, c"poppler_action_free")?,
                dest_free: sym(poppler, c"poppler_dest_free")?,
                g_object_unref: sym(gobject, c"g_object_unref")?,
                g_list_free: sym(glib, c"g_list_free")?,
                cairo_image_surface_create_for_data: sym(cairo, c"cairo_image_surface_create_for_data")?,
                cairo_create: sym(cairo, c"cairo_create")?,
                cairo_set_source_rgb: sym(cairo, c"cairo_set_source_rgb")?,
                cairo_paint: sym(cairo, c"cairo_paint")?,
                cairo_scale: sym(cairo, c"cairo_scale")?,
                cairo_destroy: sym(cairo, c"cairo_destroy")?,
                cairo_surface_flush: sym(cairo, c"cairo_surface_flush")?,
                cairo_surface_destroy: sym(cairo, c"cairo_surface_destroy")?,
            })
        }
    }

    static LIB: OnceLock<Option<Lib>> = OnceLock::new();

    fn lib() -> Option<&'static Lib> {
        LIB.get_or_init(load_lib).as_ref()
    }

    pub fn available() -> bool {
        lib().is_some()
    }

    pub struct NativeDoc {
        // Order matters: `doc` borrows `_bytes`, so `Drop` unrefs `doc` before `_bytes` drops.
        doc: *mut c_void,
        _bytes: Arc<Vec<u8>>,
        lib: &'static Lib,
    }

    impl Drop for NativeDoc {
        fn drop(&mut self) {
            if !self.doc.is_null() {
                unsafe { (self.lib.g_object_unref)(self.doc) };
                self.doc = ptr::null_mut();
            }
        }
    }

    impl NativeDoc {
        pub fn open(bytes: Arc<Vec<u8>>) -> Result<Self, String> {
            let Some(lib) = lib() else {
                return Err("poppler-glib unavailable".into()); // i18n-ok: internal fallback sentinel
            };
            let Ok(len) = c_int::try_from(bytes.len()) else {
                return Err("PDF too large".into()); // i18n-ok: internal fallback sentinel
            };
            let doc = unsafe {
                (lib.document_new_from_data)(
                    bytes.as_ptr() as *const c_char,
                    len,
                    ptr::null(),
                    ptr::null_mut(),
                )
            };
            if doc.is_null() {
                return Err("could not parse PDF".into()); // i18n-ok: internal error
            }
            Ok(Self { doc, _bytes: bytes, lib })
        }

        pub fn page_count(&self) -> usize {
            unsafe { (self.lib.document_get_n_pages)(self.doc).max(0) as usize }
        }

        pub fn read_info(&self) -> (Vec<PageSize>, Vec<OutlineItem>) {
            let n = self.page_count();
            let mut pages = Vec::with_capacity(n);
            for i in 0..n {
                let page = unsafe { (self.lib.document_get_page)(self.doc, i as c_int) };
                if page.is_null() {
                    pages.push(super::DEFAULT_PAGE_PT);
                    continue;
                }
                let (mut w, mut h) = (0.0 as c_double, 0.0 as c_double);
                unsafe {
                    (self.lib.page_get_size)(page, &mut w, &mut h);
                    (self.lib.g_object_unref)(page);
                }
                pages.push(PageSize::sanitized(w, h));
            }
            let mut outline = Vec::new();
            let iter = unsafe { (self.lib.index_iter_new)(self.doc) };
            if !iter.is_null() {
                self.walk_outline(iter, 0, n, &mut outline);
                unsafe { (self.lib.index_iter_free)(iter) };
            }
            (pages, outline)
        }

        fn walk_outline(&self, iter: *mut c_void, depth: u8, page_count: usize, out: &mut Vec<OutlineItem>) {
            const MAX_DEPTH: u8 = 12;
            const MAX_ITEMS: usize = 4096;
            if depth > MAX_DEPTH || out.len() >= MAX_ITEMS {
                return;
            }
            loop {
                if out.len() >= MAX_ITEMS {
                    break;
                }
                let action = unsafe { (self.lib.index_iter_get_action)(iter) };
                if !action.is_null() {
                    unsafe {
                        let goto = &*(action as *const PopplerActionGotoDest);
                        if goto.kind == POPPLER_ACTION_GOTO_DEST && !goto.dest.is_null() {
                            let dest = &*goto.dest;
                            let mut page_num = dest.page_num;
                            if dest.kind == POPPLER_DEST_NAMED && !dest.named_dest.is_null() {
                                let resolved = (self.lib.document_find_dest)(self.doc, dest.named_dest);
                                if !resolved.is_null() {
                                    page_num = (*resolved).page_num;
                                    (self.lib.dest_free)(resolved);
                                }
                            }
                            if page_num >= 1 && (page_num as usize) <= page_count {
                                let title = if goto.title.is_null() {
                                    String::new()
                                } else {
                                    CStr::from_ptr(goto.title).to_string_lossy().trim().to_string()
                                };
                                if !title.is_empty() {
                                    out.push(OutlineItem { depth, title, page: (page_num - 1) as usize });
                                }
                            }
                        }
                        (self.lib.action_free)(action);
                    }
                }
                let child = unsafe { (self.lib.index_iter_get_child)(iter) };
                if !child.is_null() {
                    self.walk_outline(child, depth.saturating_add(1), page_count, out);
                    unsafe { (self.lib.index_iter_free)(child) };
                }
                if unsafe { (self.lib.index_iter_next)(iter) } == 0 {
                    break;
                }
            }
        }

        pub fn render_page(&self, page_idx: usize, target_w_px: u32) -> Option<(u32, u32, Vec<u8>)> {
            let page = unsafe { (self.lib.document_get_page)(self.doc, page_idx as c_int) };
            if page.is_null() {
                return None;
            }
            let (mut pt_w, mut pt_h) = (0.0 as c_double, 0.0 as c_double);
            unsafe { (self.lib.page_get_size)(page, &mut pt_w, &mut pt_h) };
            let sz = PageSize::sanitized(pt_w, pt_h);
            let max_side = super::MAX_RASTER_SIDE as f64;
            let raw_scale = (target_w_px.clamp(32, super::MAX_RASTER_SIDE) as f64) / (sz.w as f64);
            let scale = raw_scale.min(max_side / (sz.h as f64)).max(0.05);
            let pw = ((sz.w as f64 * scale).round() as u32).clamp(16, super::MAX_RASTER_SIDE);
            let ph = ((sz.h as f64 * scale).round() as u32).clamp(16, super::MAX_RASTER_SIDE);
            let byte_len = (pw as usize).checked_mul(ph as usize)?.checked_mul(4)?;
            let mut buf = vec![0u8; byte_len];
            unsafe {
                let surf = (self.lib.cairo_image_surface_create_for_data)(
                    buf.as_mut_ptr(),
                    CAIRO_FORMAT_ARGB32,
                    pw as c_int,
                    ph as c_int,
                    (pw * 4) as c_int,
                );
                if surf.is_null() {
                    (self.lib.g_object_unref)(page);
                    return None;
                }
                let cr = (self.lib.cairo_create)(surf);
                if !cr.is_null() {
                    (self.lib.cairo_set_source_rgb)(cr, 1.0, 1.0, 1.0);
                    (self.lib.cairo_paint)(cr);
                    (self.lib.cairo_scale)(cr, scale, scale);
                    (self.lib.page_render)(page, cr);
                    (self.lib.cairo_destroy)(cr);
                }
                (self.lib.cairo_surface_flush)(surf);
                (self.lib.cairo_surface_destroy)(surf);
                (self.lib.g_object_unref)(page);
            }
            Some((pw, ph, buf))
        }

        pub fn find_on_page(&self, page_idx: usize, query: &CString) -> Vec<SearchRect> {
            let page = unsafe { (self.lib.document_get_page)(self.doc, page_idx as c_int) };
            if page.is_null() {
                return Vec::new();
            }
            let (mut pt_w, mut pt_h) = (0.0 as c_double, 0.0 as c_double);
            unsafe { (self.lib.page_get_size)(page, &mut pt_w, &mut pt_h) };
            let sz = PageSize::sanitized(pt_w, pt_h);
            let list = unsafe { (self.lib.page_find_text)(page, query.as_ptr()) };
            let mut rects = Vec::new();
            let mut cur = list;
            while !cur.is_null() {
                unsafe {
                    let node = &*cur;
                    if !node.data.is_null() {
                        let r = &*(node.data as *const PopplerRectangle);
                        // Poppler returns PDF bottom-left origin coordinates; flip Y to top-left origin.
                        let x = (r.x1 as f32).clamp(0.0, sz.w);
                        let y = (sz.h - r.y2 as f32).clamp(0.0, sz.h);
                        let w = ((r.x2 - r.x1) as f32).max(1.0);
                        let h = ((r.y2 - r.y1) as f32).max(1.0);
                        rects.push(SearchRect { x, y, w, h });
                        (self.lib.rectangle_free)(node.data);
                    }
                    cur = node.next;
                }
            }
            if !list.is_null() {
                unsafe { (self.lib.g_list_free)(list) };
            }
            unsafe { (self.lib.g_object_unref)(page) };
            rects
        }
    }
}

// ------------------------------------------------------------------ macOS: CoreGraphics CGPDFDocument

#[cfg(target_os = "macos")]
mod coregraphics_macos {
    use super::{OutlineItem, PageSize, SearchRect};
    use std::{
        ffi::{CString, c_int, c_void},
        ptr,
        sync::Arc,
    };

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct CGPoint { x: f64, y: f64 }
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct CGSize { width: f64, height: f64 }
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct CGRect { origin: CGPoint, size: CGSize }
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct CGAffineTransform { a: f64, b: f64, c: f64, d: f64, tx: f64, ty: f64 }

    const K_CG_PDF_CROP_BOX: i32 = 1;
    // BGRA little-endian premultiplied alpha (opaque white background => straight == premultiplied).
    const K_CG_BITMAP_BGRA: u32 = (2 << 12) | 2; // kCGBitmapByteOrder32Little | kCGImageAlphaPremultipliedFirst

    /* i18n-ok: macOS system framework */ #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGDataProviderCreateWithData(info: *mut c_void, data: *const c_void, size: usize, release: *const c_void) -> *mut c_void;
        fn CGDataProviderRelease(provider: *mut c_void);
        fn CGPDFDocumentCreateWithProvider(provider: *mut c_void) -> *mut c_void;
        fn CGPDFDocumentRelease(doc: *mut c_void);
        fn CGPDFDocumentGetNumberOfPages(doc: *mut c_void) -> usize;
        fn CGPDFDocumentGetPage(doc: *mut c_void, page_number: usize) -> *mut c_void;
        fn CGPDFPageGetBoxRect(page: *mut c_void, box_kind: i32) -> CGRect;
        fn CGPDFPageGetRotationAngle(page: *mut c_void) -> c_int;
        fn CGPDFPageGetDrawingTransform(page: *mut c_void, box_kind: i32, rect: CGRect, rotate: c_int, preserve_aspect_ratio: bool) -> CGAffineTransform;
        fn CGColorSpaceCreateDeviceRGB() -> *mut c_void;
        fn CGColorSpaceRelease(space: *mut c_void);
        fn CGBitmapContextCreate(data: *mut c_void, width: usize, height: usize, bits: usize, bytes_per_row: usize, space: *mut c_void, bitmap_info: u32) -> *mut c_void;
        fn CGContextRelease(ctx: *mut c_void);
        fn CGContextSetRGBFillColor(ctx: *mut c_void, r: f64, g: f64, b: f64, a: f64);
        fn CGContextFillRect(ctx: *mut c_void, rect: CGRect);
        fn CGContextConcatCTM(ctx: *mut c_void, transform: CGAffineTransform);
        fn CGContextSetInterpolationQuality(ctx: *mut c_void, quality: c_int);
        fn CGContextDrawPDFPage(ctx: *mut c_void, page: *mut c_void);
    }

    pub struct NativeDoc {
        doc: *mut c_void,
        provider: *mut c_void,
        _bytes: Arc<Vec<u8>>,
    }

    impl Drop for NativeDoc {
        fn drop(&mut self) {
            unsafe {
                if !self.doc.is_null() { CGPDFDocumentRelease(self.doc); }
                if !self.provider.is_null() { CGDataProviderRelease(self.provider); }
            }
        }
    }

    impl NativeDoc {
        pub fn open(bytes: Arc<Vec<u8>>) -> Result<Self, String> {
            unsafe {
                let provider = CGDataProviderCreateWithData(ptr::null_mut(), bytes.as_ptr() as *const c_void, bytes.len(), ptr::null());
                if provider.is_null() { return Err("could not create PDF provider".into()); } // i18n-ok: internal error
                let doc = CGPDFDocumentCreateWithProvider(provider);
                if doc.is_null() {
                    CGDataProviderRelease(provider);
                    return Err("could not parse PDF".into()); // i18n-ok: internal error
                }
                Ok(Self { doc, provider, _bytes: bytes })
            }
        }

        pub fn page_count(&self) -> usize {
            unsafe { CGPDFDocumentGetNumberOfPages(self.doc) }
        }

        fn page_size_of(&self, page: *mut c_void) -> PageSize {
            unsafe {
                let rect = CGPDFPageGetBoxRect(page, K_CG_PDF_CROP_BOX);
                let rot = CGPDFPageGetRotationAngle(page).rem_euclid(360);
                let (w, h) = if rot == 90 || rot == 270 { (rect.size.height, rect.size.width) } else { (rect.size.width, rect.size.height) };
                PageSize::sanitized(w, h)
            }
        }

        pub fn read_info(&self) -> (Vec<PageSize>, Vec<OutlineItem>) {
            let n = self.page_count();
            let mut pages = Vec::with_capacity(n);
            for i in 0..n {
                let page = unsafe { CGPDFDocumentGetPage(self.doc, i + 1) };
                if page.is_null() { pages.push(super::DEFAULT_PAGE_PT); }
                else { pages.push(self.page_size_of(page)); }
            }
            (pages, Vec::new())
        }

        pub fn render_page(&self, page_idx: usize, target_w_px: u32) -> Option<(u32, u32, Vec<u8>)> {
            unsafe {
                let page = CGPDFDocumentGetPage(self.doc, page_idx + 1);
                if page.is_null() { return None; }
                let sz = self.page_size_of(page);
                let max_side = super::MAX_RASTER_SIDE as f64;
                let raw_scale = (target_w_px.clamp(32, super::MAX_RASTER_SIDE) as f64) / (sz.w as f64);
                let scale = raw_scale.min(max_side / (sz.h as f64)).max(0.05);
                let pw = ((sz.w as f64 * scale).round() as u32).clamp(16, super::MAX_RASTER_SIDE);
                let ph = ((sz.h as f64 * scale).round() as u32).clamp(16, super::MAX_RASTER_SIDE);
                let byte_len = (pw as usize).checked_mul(ph as usize)?.checked_mul(4)?;
                let mut buf = vec![0u8; byte_len];
                let cs = CGColorSpaceCreateDeviceRGB();
                if cs.is_null() { return None; }
                let ctx = CGBitmapContextCreate(buf.as_mut_ptr() as *mut c_void, pw as usize, ph as usize, 8, (pw * 4) as usize, cs, K_CG_BITMAP_BGRA);
                if ctx.is_null() {
                    CGColorSpaceRelease(cs);
                    return None;
                }
                let bounds = CGRect { origin: CGPoint { x: 0.0, y: 0.0 }, size: CGSize { width: pw as f64, height: ph as f64 } };
                CGContextSetRGBFillColor(ctx, 1.0, 1.0, 1.0, 1.0);
                CGContextFillRect(ctx, bounds);
                CGContextSetInterpolationQuality(ctx, 3); // kCGInterpolationHigh
                let xform = CGPDFPageGetDrawingTransform(page, K_CG_PDF_CROP_BOX, bounds, 0, true);
                CGContextConcatCTM(ctx, xform);
                CGContextDrawPDFPage(ctx, page);
                CGContextRelease(ctx);
                CGColorSpaceRelease(cs);
                Some((pw, ph, buf))
            }
        }

        pub fn find_on_page(&self, _page_idx: usize, _query: &CString) -> Vec<SearchRect> {
            Vec::new()
        }
    }
}

#[cfg(target_os = "linux")]
use poppler_linux::NativeDoc;
#[cfg(target_os = "macos")]
use coregraphics_macos::NativeDoc;

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
struct NativeDoc;
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
impl NativeDoc {
    fn open(_bytes: Arc<Vec<u8>>) -> Result<Self, String> { Err("no native backend".into()) } // i18n-ok: internal
    fn page_count(&self) -> usize { 0 }
    fn read_info(&self) -> (Vec<PageSize>, Vec<OutlineItem>) { (Vec::new(), Vec::new()) }
    fn render_page(&self, _page_idx: usize, _target_w_px: u32) -> Option<(u32, u32, Vec<u8>)> { None }
    fn find_on_page(&self, _page_idx: usize, _query: &std::ffi::CString) -> Vec<SearchRect> { Vec::new() }
}

// ------------------------------------------------------------------ HTTP PDF byte fetcher (handles 200 & 206 ranges)

/// Parse `Content-Range: bytes start-end/total` from an HTTP response header.
fn parse_content_range_total(head: &str) -> Option<usize> {
    let val = head
        .lines()
        .find_map(|l| l.split_once(':').filter(|(k, _)| k.eq_ignore_ascii_case("content-range")).map(|(_, v)| v.trim()))?;
    let (_, total) = val.rsplit_once('/')?;
    total.trim().parse().ok()
}

fn fetch_range(t: &Target, url: &str, start: usize) -> Result<(u16, String, Vec<u8>), String> {
    if !images::safe_url(url) {
        return Err("invalid URL".into()); // i18n-ok: internal error
    }
    let auth = if url.starts_with("/s/") || t.token.is_empty() {
        String::new()
    } else {
        format!("Authorization: Bearer {}\r\n", t.token) // i18n-ok: HTTP header
    };
    let range = if start > 0 {
        format!("Range: bytes={start}-\r\n") // i18n-ok: HTTP header
    } else {
        String::new()
    };
    let req = format!("GET {url} HTTP/1.1\r\nHost: {}\r\n{auth}{range}Connection: close\r\n\r\n", t.addr); // i18n-ok: HTTP request
    let mut s = t.stream().map_err(|e| e.to_string())?;
    s.set_timeouts(Duration::from_secs(30)).map_err(|e| e.to_string())?;
    s.write_all(req.as_bytes()).map_err(|e| e.to_string())?;
    let mut buf = Vec::new();
    // Cap one piece read to slightly over the hub's 32 MiB chunk size.
    s.take(((33usize << 20) + 16384) as u64).read_to_end(&mut buf).map_err(|e| e.to_string())?;
    let split_at = buf.windows(4).position(|w| w == b"\r\n\r\n").ok_or_else(|| "incomplete HTTP response".to_string())?; // i18n-ok: internal error
    let head = String::from_utf8_lossy(&buf[..split_at]).into_owned();
    let status: u16 = head.split_whitespace().nth(1).and_then(|s| s.parse().ok()).ok_or_else(|| "bad HTTP status".to_string())?; // i18n-ok: internal error
    let body = buf[split_at + 4..].to_vec();
    Ok((status, head, body))
}

/// Fetch raw PDF bytes from the hub's `/img?path=...` endpoint (supports multi-chunk 206 responses up to `MAX_LOCAL_PDF_BYTES`).
pub fn fetch_pdf_bytes(t: &Target, url: &str) -> Result<Option<Vec<u8>>, String> {
    let (status, head, mut body) = fetch_range(t, url, 0)?;
    match status {
        200 => {
            if body.len() > MAX_LOCAL_PDF_BYTES {
                return Ok(None);
            }
        }
        206 => {
            let total = parse_content_range_total(&head).unwrap_or(usize::MAX);
            if total > MAX_LOCAL_PDF_BYTES {
                return Ok(None);
            }
            let mut full = Vec::with_capacity(total);
            full.extend_from_slice(&body);
            while full.len() < total {
                let (st2, _, chunk) = fetch_range(t, url, full.len())?;
                if (st2 != 206 && st2 != 200) || chunk.is_empty() {
                    return Ok(None);
                }
                let take = chunk.len().min(total - full.len());
                full.extend_from_slice(&chunk[..take]);
            }
            body = full;
        }
        404 | 403 => return Err("Could not load the file".into()), // i18n-ok: drawn via trs
        _ => return Ok(None),
    }
    let prefix_len = body.len().min(1024);
    if !body[..prefix_len].windows(5).any(|w| w == b"%PDF-") {
        return Ok(None);
    }
    Ok(Some(body))
}

// ------------------------------------------------------------------ Multi-threaded priority engine

struct Shared {
    active_doc_id: u64,
    active_bytes: Option<Arc<Vec<u8>>>,
    /// Desired render queue for `active_doc_id`, sorted by priority.
    desired: Vec<RenderJob>,
    /// `(page, width_px)` currently being rendered for `active_doc_id`.
    in_flight: HashSet<(usize, u32)>,
    workers: usize,
    events: VecDeque<EngineEvent>,
    wake: async_channel::Sender<()>,
}

#[derive(Clone)]
pub struct PdfEngine {
    shared: Arc<(Mutex<Shared>, Condvar)>,
    search_gen: Arc<AtomicU64>,
    wake_rx: async_channel::Receiver<()>,
}

impl Default for PdfEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl PdfEngine {
    pub fn new() -> Self {
        let (wake, wake_rx) = async_channel::bounded(1);
        let shared = Arc::new((
            Mutex::new(Shared {
                active_doc_id: 0,
                active_bytes: None,
                desired: Vec::new(),
                in_flight: HashSet::new(),
                workers: 0,
                events: VecDeque::new(),
                wake,
            }),
            Condvar::new(),
        ));
        Self { shared, search_gen: Arc::new(AtomicU64::new(0)), wake_rx }
    }

    pub fn wake_receiver(&self) -> async_channel::Receiver<()> {
        self.wake_rx.clone()
    }

    pub fn drain_events(&self) -> Vec<EngineEvent> {
        let Ok(mut st) = self.shared.0.lock() else { return Vec::new() };
        st.events.drain(..).collect()
    }

    /// Clear active document state and cancel pending renders/searches.
    pub fn clear(&self) {
        self.search_gen.fetch_add(1, Ordering::SeqCst);
        if let Ok(mut st) = self.shared.0.lock() {
            st.active_doc_id = 0;
            st.active_bytes = None;
            st.desired.clear();
            st.in_flight.clear();
        }
        self.shared.1.notify_all();
    }

    /// Open a PDF asynchronously from `target` + `url` under `doc_id`.
    pub fn open(&self, doc_id: u64, target: Target, url: String) {
        self.search_gen.fetch_add(1, Ordering::SeqCst);
        if let Ok(mut st) = self.shared.0.lock() {
            st.active_doc_id = doc_id;
            st.active_bytes = None;
            st.desired.clear();
            st.in_flight.clear();
        }
        if !native_available() {
            self.push_event(EngineEvent::Loaded { doc_id, outcome: LoadOutcome::Fallback });
            return;
        }
        let me = self.clone();
        std::thread::spawn(move || {
            let outcome = match fetch_pdf_bytes(&target, &url) {
                Ok(Some(raw)) => me.open_bytes_sync(doc_id, Arc::new(raw)),
                Ok(None) => LoadOutcome::Fallback,
                Err(why) => LoadOutcome::Error(why),
            };
            me.push_event(EngineEvent::Loaded { doc_id, outcome });
        });
    }

    /// Open a PDF directly from in-memory bytes (used by tests and after HTTP fetch).
    pub fn open_bytes_sync(&self, doc_id: u64, bytes: Arc<Vec<u8>>) -> LoadOutcome {
        let byte_len = bytes.len();
        let doc = match NativeDoc::open(bytes.clone()) {
            Ok(d) => d,
            Err(_) => return LoadOutcome::Fallback,
        };
        let (pages, outline) = doc.read_info();
        if pages.is_empty() {
            return LoadOutcome::Fallback;
        }
        if let Ok(mut st) = self.shared.0.lock() {
            if st.active_doc_id == doc_id {
                st.active_bytes = Some(bytes);
            }
        }
        self.shared.1.notify_all();
        LoadOutcome::Ready(DocInfo {
            pages,
            outline,
            byte_len,
            can_search: cfg!(target_os = "linux"),
        })
    }

    /// Replace the prioritized desired page render list for `doc_id`.
    /// Stale queued jobs are dropped immediately so rapid scrolling snaps to the new viewport.
    pub fn schedule_renders(&self, doc_id: u64, mut jobs: Vec<RenderJob>) {
        jobs.sort_by_key(|j| (j.priority, j.page));
        let Ok(mut st) = self.shared.0.lock() else { return };
        if st.active_doc_id != doc_id || st.active_bytes.is_none() {
            return;
        }
        st.desired = jobs;
        let need_workers = (!st.desired.is_empty()).then_some(RENDER_WORKERS).unwrap_or(0);
        while st.workers < need_workers {
            st.workers += 1;
            let me = self.clone();
            std::thread::spawn(move || me.render_worker());
        }
        self.shared.1.notify_all();
    }

    /// Start an incremental full-text search across the active document.
    pub fn search(&self, doc_id: u64, query: String) -> u64 {
        let search_id = self.search_gen.fetch_add(1, Ordering::SeqCst) + 1;
        let trimmed = query.trim().to_string();
        if trimmed.is_empty() {
            self.push_event(EngineEvent::Search { doc_id, search_id, hits: Vec::new(), done: true });
            return search_id;
        }
        let bytes = self.shared.0.lock().ok().and_then(|st| (st.active_doc_id == doc_id).then(|| st.active_bytes.clone()).flatten());
        let Some(bytes) = bytes else {
            self.push_event(EngineEvent::Search { doc_id, search_id, hits: Vec::new(), done: true });
            return search_id;
        };
        let Ok(c_query) = std::ffi::CString::new(trimmed) else {
            self.push_event(EngineEvent::Search { doc_id, search_id, hits: Vec::new(), done: true });
            return search_id;
        };
        let me = self.clone();
        std::thread::spawn(move || {
            let Ok(doc) = NativeDoc::open(bytes) else {
                me.push_event(EngineEvent::Search { doc_id, search_id, hits: Vec::new(), done: true });
                return;
            };
            let n = doc.page_count();
            let mut batch = Vec::new();
            let mut last_flush = std::time::Instant::now();
            for page in 0..n {
                if me.search_gen.load(Ordering::Acquire) != search_id {
                    return;
                }
                for rect in doc.find_on_page(page, &c_query) {
                    batch.push(SearchHit { page, rect });
                }
                // Stream hits live every 35 ms or when a batch grows large.
                if !batch.is_empty() && (last_flush.elapsed() >= Duration::from_millis(35) || batch.len() >= 64) {
                    me.push_event(EngineEvent::Search {
                        doc_id,
                        search_id,
                        hits: std::mem::take(&mut batch),
                        done: false,
                    });
                    last_flush = std::time::Instant::now();
                }
            }
            if me.search_gen.load(Ordering::Acquire) == search_id {
                me.push_event(EngineEvent::Search { doc_id, search_id, hits: batch, done: true });
            }
        });
        search_id
    }

    pub fn cancel_search(&self) {
        self.search_gen.fetch_add(1, Ordering::SeqCst);
    }

    fn push_event(&self, ev: EngineEvent) {
        if let Ok(mut st) = self.shared.0.lock() {
            st.events.push_back(ev);
            let _ = st.wake.try_send(());
        }
    }

    fn render_worker(&self) {
        // Each worker keeps one open NativeDoc handle per doc_id for fast (~4-8ms) page renders.
        let mut cached_doc: Option<(u64, NativeDoc)> = None;
        loop {
            let task = {
                let Ok(mut st) = self.shared.0.lock() else { return };
                loop {
                    let pick = st.active_bytes.clone().and_then(|bytes| {
                        let idx = st.desired.iter().position(|j| !st.in_flight.contains(&(j.page, j.width_px)))?;
                        let job = st.desired.remove(idx);
                        st.in_flight.insert((job.page, job.width_px));
                        Some((st.active_doc_id, bytes, job))
                    });
                    if let Some(t) = pick {
                        break t;
                    }
                    // Release cached document if no active document remains.
                    if st.active_doc_id == 0 {
                        cached_doc = None;
                    }
                    st = match self.shared.1.wait_timeout(st, Duration::from_secs(20)) {
                        Ok((mut g, to)) => {
                            if to.timed_out() && g.desired.is_empty() {
                                g.workers = g.workers.saturating_sub(1);
                                return;
                            }
                            g
                        }
                        Err(_) => return,
                    };
                }
            };
            let (doc_id, bytes, job) = task;
            if cached_doc.as_ref().map(|(id, _)| *id) != Some(doc_id) {
                cached_doc = NativeDoc::open(bytes).ok().map(|d| (doc_id, d));
            }
            let rendered = cached_doc
                .as_ref()
                .and_then(|(_, doc)| doc.render_page(job.page, job.width_px))
                .and_then(|(w, h, bgra)| {
                    let byte_len = bgra.len();
                    let image = bgra_to_render_image(w, h, bgra)?;
                    Some(RenderedPage { doc_id, page: job.page, width_px: w, height_px: h, image, bytes: byte_len })
                });
            if let Ok(mut st) = self.shared.0.lock() {
                if st.active_doc_id == doc_id {
                    st.in_flight.remove(&(job.page, job.width_px));
                    if let Some(page) = rendered {
                        st.events.push_back(EngineEvent::Rendered(page));
                        let _ = st.wake.try_send(());
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn content_range_parser_handles_valid_and_invalid_headers() {
        assert_eq!(parse_content_range_total("HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 0-99/500\r\n"), Some(500));
        assert_eq!(parse_content_range_total("HTTP/1.1 206 Partial Content\r\ncontent-range: bytes 0-9/*\r\n"), None);
        assert_eq!(parse_content_range_total("HTTP/1.1 200 OK\r\n"), None);
    }

    #[test]
    fn page_size_sanitizes_bad_dimensions() {
        assert_eq!(PageSize::sanitized(f64::NAN, -5.0), DEFAULT_PAGE_PT);
        assert_eq!(PageSize::sanitized(612.0, 792.0), PageSize { w: 612.0, h: 792.0 });
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_poppler_opens_renders_and_searches_minimal_pdf() {
        if !native_available() {
            return;
        }
        // Minimal valid 2-page PDF containing searchable text "Hello Backplane".
        let pdf = minimal_two_page_pdf();
        let engine = PdfEngine::new();
        {
            let mut st = engine.shared.0.lock().unwrap();
            st.active_doc_id = 42;
        }
        let LoadOutcome::Ready(info) = engine.open_bytes_sync(42, Arc::new(pdf)) else {
            panic!("expected poppler to load minimal PDF");
        };
        assert_eq!(info.pages.len(), 2);
        assert!((info.pages[0].w - 612.0).abs() < 1.0);
        assert!((info.pages[1].w - 792.0).abs() < 1.0); // landscape second page

        engine.schedule_renders(42, vec![
            RenderJob { priority: 0, page: 0, width_px: 300 },
            RenderJob { priority: 1, page: 1, width_px: 300 },
        ]);
        let mut rendered = HashSet::new();
        for _ in 0..200 {
            for ev in engine.drain_events() {
                if let EngineEvent::Rendered(r) = ev {
                    assert_eq!(r.doc_id, 42);
                    assert!(r.width_px >= 290 && r.height_px > 100);
                    rendered.insert(r.page);
                }
            }
            if rendered.len() == 2 { break; }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(rendered.len(), 2);

        let sid = engine.search(42, "Backplane".into());
        let mut hits = Vec::new();
        let mut done = false;
        for _ in 0..200 {
            for ev in engine.drain_events() {
                if let EngineEvent::Search { search_id, hits: h, done: d, .. } = ev {
                    if search_id == sid {
                        hits.extend(h);
                        done = d;
                    }
                }
            }
            if done { break; }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(done);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].page, 0);
        assert!(hits[0].rect.w > 1.0 && hits[0].rect.h > 1.0);
        engine.clear();
    }

    #[cfg(target_os = "linux")]
    fn minimal_two_page_pdf() -> Vec<u8> {
        let objects: Vec<&str> = vec![
            "1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n",
            "2 0 obj\n<< /Type /Pages /Kids [3 0 R 6 0 R] /Count 2 >>\nendobj\n",
            "3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R >>\nendobj\n",
            "4 0 obj\n<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>\nendobj\n",
            "5 0 obj\n<< /Length 49 >>\nstream\nBT /F1 18 Tf 72 720 Td (Hello Backplane) Tj ET\nendstream\nendobj\n",
            "6 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 792 612] /Resources << /Font << /F1 4 0 R >> >> /Contents 7 0 R >>\nendobj\n",
            "7 0 obj\n<< /Length 44 >>\nstream\nBT /F1 18 Tf 72 520 Td (Page Two) Tj ET\nendstream\nendobj\n",
        ];
        let mut out = b"%PDF-1.4\n".to_vec();
        let mut offsets = vec![0usize];
        for obj in &objects {
            offsets.push(out.len());
            out.extend_from_slice(obj.as_bytes());
        }
        let xref_pos = out.len();
        out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", offsets.len()).as_bytes());
        for off in &offsets[1..] {
            out.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
        }
        out.extend_from_slice(format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref_pos}\n%%EOF\n", offsets.len()).as_bytes());
        out
    }
}
