//! Customizable application icon (Ghostty-style) powered by Apple Icon Composer 27.3 Liquid Glass renders:
//! - Live Dock & Cmd+Tab icon on macOS (`NSApp.setApplicationIconImage:`) with exact Apple HIG 9.77% margin & shadow.
//! - Crisp Liquid Glass previews in Settings -> Appearance and Window -> Theme, plus the Studio top-left menu-bar logo.
//! - Falls back to crisp vector rendering for custom arbitrary HSL accent colors outside the 8 curated accent presets.
use crate::art::{logo_segs, Seg};
use gpui::{
    AnyElement, Bounds, FillOptions, Hsla, Image, ImageFormat, ImageSource, IntoElement,
    ParentElement, PathBuilder, PathStyle, Pixels, Rgba, Styled, Window, canvas, div, img,
    linear_color_stop, linear_gradient, point, px, rgb, rgba,
};
use std::sync::{Arc, OnceLock};

/// Every selectable app icon style: `(id, label)` (labels go through `trs`).
pub const ICONS: [(&str, &str); 8] = [
    ("auto", "Auto"),             // i18n-ok: drawn through trs
    ("studio", "Studio"),         // i18n-ok: drawn through trs
    ("classic", "Classic"),       // i18n-ok: drawn through trs
    ("blueprint", "Blueprint"),   // i18n-ok: drawn through trs
    ("enig-green", "ENIG/Green"), // i18n-ok: drawn through trs
    ("enig-black", "ENIG/Black"), // i18n-ok: drawn through trs
    ("silver", "Silver"),         // i18n-ok: drawn through trs
    ("mono", "Monochrome"),       // i18n-ok: drawn through trs
];

pub fn known(id: &str) -> bool { ICONS.iter().any(|(k, _)| *k == id) }

/// Pre-rendered Apple Icon Composer Liquid Glass PNGs (256×256 sRGB, full-bleed squircle).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rendered {
    StudioOrange,
    StudioAmber,
    StudioRed,
    StudioPink,
    StudioPurple,
    StudioBlue,
    StudioCyan,
    StudioGreen,
    Classic,
    Blueprint,
    EnigGreen,
    EnigBlack,
    Silver,
    Mono,
}

impl Rendered {
    const ALL: [Rendered; 14] = [
        Rendered::StudioOrange,
        Rendered::StudioAmber,
        Rendered::StudioRed,
        Rendered::StudioPink,
        Rendered::StudioPurple,
        Rendered::StudioBlue,
        Rendered::StudioCyan,
        Rendered::StudioGreen,
        Rendered::Classic,
        Rendered::Blueprint,
        Rendered::EnigGreen,
        Rendered::EnigBlack,
        Rendered::Silver,
        Rendered::Mono,
    ];
    fn idx(self) -> usize { self as usize }
    pub fn bytes(self) -> &'static [u8] {
        match self {
            Rendered::StudioOrange => include_bytes!("../../../assets/icon/variants/studio-orange.png"),
            Rendered::StudioAmber => include_bytes!("../../../assets/icon/variants/studio-amber.png"),
            Rendered::StudioRed => include_bytes!("../../../assets/icon/variants/studio-red.png"),
            Rendered::StudioPink => include_bytes!("../../../assets/icon/variants/studio-pink.png"),
            Rendered::StudioPurple => include_bytes!("../../../assets/icon/variants/studio-purple.png"),
            Rendered::StudioBlue => include_bytes!("../../../assets/icon/variants/studio-blue.png"),
            Rendered::StudioCyan => include_bytes!("../../../assets/icon/variants/studio-cyan.png"),
            Rendered::StudioGreen => include_bytes!("../../../assets/icon/variants/studio-green.png"),
            Rendered::Classic => include_bytes!("../../../assets/icon/variants/classic.png"),
            Rendered::Blueprint => include_bytes!("../../../assets/icon/variants/blueprint.png"),
            Rendered::EnigGreen => include_bytes!("../../../assets/icon/variants/solder.png"),
            Rendered::EnigBlack => include_bytes!("../../../assets/icon/variants/enig-black.png"),
            Rendered::Silver => include_bytes!("../../../assets/icon/variants/silver.png"),
            Rendered::Mono => include_bytes!("../../../assets/icon/variants/mono.png"),
        }
    }
    fn image_for(self, logical_size: f32) -> Arc<Image> {
        static CACHE_FULL: OnceLock<Vec<Arc<Image>>> = OnceLock::new();
        static CACHE_TILE: OnceLock<Vec<Arc<Image>>> = OnceLock::new();
        static CACHE_MINI: OnceLock<Vec<Arc<Image>>> = OnceLock::new();
        let (cache, target) = if logical_size <= 24. {
            (&CACHE_MINI, Some(40))
        } else if logical_size <= 56. {
            (&CACHE_TILE, Some(96))
        } else {
            (&CACHE_FULL, None)
        };
        cache.get_or_init(|| {
            Self::ALL.iter().map(|r| {
                let bytes = match target {
                    Some(sz) => downsample_png(r.bytes(), sz).unwrap_or_else(|| r.bytes().to_vec()),
                    None => r.bytes().to_vec(),
                };
                Arc::new(Image::from_bytes(ImageFormat::Png, bytes))
            }).collect()
        })[self.idx()].clone()
    }
}

/// Premultiplied Catmull-Rom downsampler for embedded 256×256 icon PNGs so small GPUI `img()` elements
/// (which sample without GPU mipmaps) render razor-sharp at 20 pt (40 px @ 2×) and 36–48 pt (96 px @ 2×).
fn downsample_png(src: &[u8], target: u32) -> Option<Vec<u8>> {
    let mut img = image::load_from_memory_with_format(src, image::ImageFormat::Png).ok()?.to_rgba8();
    for p in img.pixels_mut() {
        let a = p[3] as f32 / 255.0;
        p[0] = (p[0] as f32 * a).round() as u8;
        p[1] = (p[1] as f32 * a).round() as u8;
        p[2] = (p[2] as f32 * a).round() as u8;
    }
    let mut small = image::imageops::resize(&img, target, target, image::imageops::FilterType::CatmullRom);
    for p in small.pixels_mut() {
        let a = p[3];
        if a > 0 {
            let inv = 255.0 / a as f32;
            p[0] = (p[0] as f32 * inv).round().min(255.0) as u8;
            p[1] = (p[1] as f32 * inv).round().min(255.0) as u8;
            p[2] = (p[2] as f32 * inv).round().min(255.0) as u8;
        }
    }
    let mut out = Vec::new();
    image::DynamicImage::ImageRgba8(small).write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png).ok()?;
    Some(out)
}

/// Resolved palette & optional Apple Icon Composer Liquid Glass render for one icon instance.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct IconSpec {
    pub rendered: Option<Rendered>,
    pub top: u32,
    pub bot: u32,
    pub lip: u32,
    pub rim: u32,
    pub rim_alpha: f32,
    pub glow: Option<(u32, f32)>,
    pub mark: u32,
}

fn mix_rgb(a: u32, b: u32, t: f32) -> u32 {
    let t = t.clamp(0., 1.);
    let ch = |sh: u32| -> u32 {
        let x = ((a >> sh) & 0xff) as f32;
        let y = ((b >> sh) & 0xff) as f32;
        (x + (y - x) * t).round().clamp(0., 255.) as u32
    };
    (ch(16) << 16) | (ch(8) << 8) | ch(0)
}

fn studio_rendered(accent_rgb: u32) -> Option<Rendered> {
    Some(match accent_rgb {
        0xff6a00 => Rendered::StudioOrange,
        0xffc000 => Rendered::StudioAmber,
        0xff2a3c => Rendered::StudioRed,
        0xff2494 => Rendered::StudioPink,
        0x963cff => Rendered::StudioPurple,
        0x148aff => Rendered::StudioBlue,
        0x00e0ff => Rendered::StudioCyan,
        0x00e866 => Rendered::StudioGreen,
        _ => return None,
    })
}

/// Pure resolver from `(icon_id, editor_shell, accent_rgb)` to concrete icon colors + Apple Icon Composer render.
/// - `auto`: uses `studio` when Studio mode (`editor_shell`) is active, `classic` otherwise.
/// - `studio`: bright accent mark on a vibrant color-matched squircle driven by the active accent (orange by default).
pub fn resolve(icon_id: &str, editor_shell: bool, accent_rgb: u32) -> IconSpec {
    let id = match icon_id {
        "" | "auto" => if editor_shell { "studio" } else { "classic" },
        other => other,
    };
    match id {
        "studio" => IconSpec {
            rendered: studio_rendered(accent_rgb),
            top: mix_rgb(0x101116, accent_rgb, 0.56),
            bot: mix_rgb(0x06070a, accent_rgb, 0.24),
            lip: mix_rgb(0x040507, accent_rgb, 0.14),
            rim: accent_rgb,
            rim_alpha: 0.42,
            glow: Some((accent_rgb, 0.34)),
            mark: mix_rgb(accent_rgb, 0xffffff, 0.22),
        },
        "blueprint" => IconSpec {
            rendered: Some(Rendered::Blueprint),
            top: 0x194b8c,
            bot: 0x0a2040,
            lip: 0x061326,
            rim: 0x7dd3fc,
            rim_alpha: 0.24,
            glow: Some((0x38bdf8, 0.18)),
            mark: 0xeaf6ff,
        },
        "enig-green" | "solder" => IconSpec {
            rendered: Some(Rendered::EnigGreen),
            top: 0x13472c,
            bot: 0x072013,
            lip: 0x04120b,
            rim: 0xf5ca58,
            rim_alpha: 0.24,
            glow: Some((0x22c55e, 0.14)),
            mark: 0xf5ca58,
        },
        "enig-black" => IconSpec {
            rendered: Some(Rendered::EnigBlack),
            top: 0x191a1d,
            bot: 0x070709,
            lip: 0x040405,
            rim: 0xf5ca58,
            rim_alpha: 0.24,
            glow: Some((0xf5ca58, 0.14)),
            mark: 0xf5ca58,
        },
        "silver" => IconSpec {
            rendered: Some(Rendered::Silver),
            top: 0xf2f3f5,
            bot: 0xcfd3dc,
            lip: 0x9aa0ac,
            rim: 0xffffff,
            rim_alpha: 0.65,
            glow: None,
            mark: 0x15171b,
        },
        "mono" => IconSpec {
            rendered: Some(Rendered::Mono),
            top: 0x1a1b1f,
            bot: 0x08090b,
            lip: 0x040405,
            rim: 0xffffff,
            rim_alpha: 0.12,
            glow: None,
            mark: 0xf7f8fa,
        },
        _ => IconSpec {
            rendered: Some(Rendered::Classic),
            top: 0x262b24,
            bot: 0x151813,
            lip: 0x0b0d0a,
            rim: 0xffffff,
            rim_alpha: 0.08,
            glow: None,
            mark: 0xe6e9de,
        },
    }
}

/// Active icon spec for the current local settings and resolved theme accent.
pub fn resolve_for(local: &crate::local::Local) -> IconSpec {
    let accent = crate::theme::active_accent_rgb(local.light(false));
    resolve(&local.app_icon, local.editor_shell, accent)
}

fn rgba_u32(c: u32, a: f32) -> Rgba {
    rgba((c << 8) | (a.clamp(0., 1.) * 255.).round() as u32)
}

fn paint_mark(b: Bounds<Pixels>, window: &mut Window, tx: f32, ty: f32, sc: f32, size: f32, color: u32) {
    let s = size / 256.0;
    let o = b.origin;
    let mut pb = PathBuilder::fill().with_style(PathStyle::Fill(FillOptions::even_odd().with_tolerance(0.02)));
    for seg in logo_segs() {
        match *seg {
            Seg::M(x, y) => pb.move_to(point(o.x + px((tx + x * sc) * s), o.y + px((ty + y * sc) * s))),
            Seg::L(x, y) => pb.line_to(point(o.x + px((tx + x * sc) * s), o.y + px((ty + y * sc) * s))),
            Seg::Z => pb.close(),
            _ => {}
        }
    }
    if let Ok(path) = pb.build() {
        window.paint_path(path, rgb(color));
    }
}

/// Squircle app-icon preview drawn in GPUI (Settings and Theme panel tiles).
pub fn preview(spec: IconSpec, size: f32) -> AnyElement {
    if let Some(r) = spec.rendered {
        return img(ImageSource::Image(r.image_for(size))).size(px(size)).into_any_element();
    }
    let r = (size * (44.0 / 224.0)).max(4.0);
    let bg = linear_gradient(180., linear_color_stop(Hsla::from(rgb(spec.top)), 0.), linear_color_stop(Hsla::from(rgb(spec.bot)), 1.));
    let rim = rgba_u32(spec.rim, spec.rim_alpha);
    let mut tile = div()
        .relative()
        .size(px(size))
        .rounded(px(r))
        .overflow_hidden()
        .bg(bg)
        .border_1()
        .border_color(rim);
    if let Some((gc, ga)) = spec.glow {
        let wash = linear_gradient(180., linear_color_stop(Hsla::from(rgb(gc)).opacity(ga), 0.), linear_color_stop(Hsla::from(rgb(gc)).opacity(0.), 0.72));
        tile = tile.child(div().absolute().inset_0().bg(wash));
    }
    tile.child(
        canvas(|_, _, _| (), move |b, _, w, _| paint_mark(b, w, 10.50, 17.54, 1.0, size, spec.mark))
            .absolute()
            .inset_0(),
    )
    .into_any_element()
}

/// Crisp menu-bar mark (`shell::top` 17×17 logo) tinted to match the active app icon.
pub fn mini_logo(spec: IconSpec, size: f32, name: &'static str) -> AnyElement {
    if let Some(r) = spec.rendered {
        return div()
            .relative()
            .size(px(size))
            .child(img(ImageSource::Image(r.image_for(size))).size_full())
            .child(
                canvas(|_, _, _| (), move |b, _, w, _| crate::art::report(name, b, w.scale_factor()))
                    .absolute()
                    .inset_0(),
            )
            .into_any_element();
    }
    let r = (size * 0.2).max(2.0);
    let bg = linear_gradient(180., linear_color_stop(Hsla::from(rgb(spec.top)), 0.), linear_color_stop(Hsla::from(rgb(spec.bot)), 1.));
    div()
        .relative()
        .size(px(size))
        .rounded(px(r))
        .overflow_hidden()
        .bg(bg)
        .border_1()
        .border_color(rgba_u32(spec.rim, (spec.rim_alpha * 1.1).min(0.65)))
        .child(
            canvas(|_, _, _| (), move |b, _, w, _| {
                crate::art::report(name, b, w.scale_factor());
                paint_mark(b, w, 10.50, 17.54, 1.0, size, spec.mark);
            })
            .absolute()
            .inset_0(),
        )
        .into_any_element()
}

/// Walks ancestors of `cf_process_path` (macOS launcher wrappers) or `exe` to find the enclosing `.app` bundle directory.
pub(crate) fn bundle_path_from(cf_process_path: Option<&str>, exe: Option<&std::path::Path>) -> Option<std::path::PathBuf> {
    let find_app = |p: &std::path::Path| {
        p.ancestors()
            .find(|a| a.extension().and_then(|e| e.to_str()) == Some("app"))
            .map(std::path::Path::to_path_buf)
    };
    cf_process_path
        .filter(|s| !s.is_empty())
        .and_then(|s| find_app(std::path::Path::new(s)))
        .or_else(|| exe.and_then(find_app))
}

/// Applies the resolved app icon to the host OS (macOS Dock + Cmd+Tab via `NSApplication.setApplicationIconImage:`,
/// plus `NSWorkspace.setIcon:forFile:options:` on the `.app` bundle so the Dock keeps your chosen icon after quitting).
pub fn apply(local: &crate::local::Local) {
    let spec = resolve_for(local);
    apply_spec(spec);
}

#[cfg(not(target_os = "macos"))]
pub fn apply_spec(_spec: IconSpec) {}

#[cfg(target_os = "macos")]
pub fn apply_spec(spec: IconSpec) {
    use std::sync::Mutex;
    static LAST: Mutex<Option<IconSpec>> = Mutex::new(None);
    {
        let mut g = LAST.lock().unwrap_or_else(|e| e.into_inner());
        if *g == Some(spec) { return }
        *g = Some(spec);
    }
    mac::set_dock_icon(spec);
}

#[cfg(target_os = "macos")]
#[allow(unsafe_op_in_unsafe_fn)]
mod mac {
    use super::IconSpec;
    use crate::art::{logo_segs, Seg};
    use std::ffi::{c_void, CStr};

    type Id = *mut c_void;
    #[repr(C)] #[derive(Clone, Copy)] struct CGPoint { x: f64, y: f64 }
    #[repr(C)] #[derive(Clone, Copy)] struct CGSize { w: f64, h: f64 }
    #[repr(C)] #[derive(Clone, Copy)] struct CGRect { origin: CGPoint, size: CGSize }

    #[link(name = "objc")] // i18n-ok: linker framework
    unsafe extern "C" {
        fn sel_registerName(n: *const std::ffi::c_char) -> Id;
        fn objc_getClass(n: *const std::ffi::c_char) -> Id;
        fn objc_msgSend();
    }
    #[link(name = "CoreGraphics", kind = "framework")] // i18n-ok: linker framework
    unsafe extern "C" {
        fn CGColorSpaceCreateDeviceRGB() -> Id;
        fn CGColorSpaceRelease(space: Id);
        fn CGColorCreateSRGB(r: f64, g: f64, b: f64, a: f64) -> Id;
        fn CGColorRelease(color: Id);
        fn CGDataProviderCreateWithData(info: *mut c_void, data: *const c_void, size: usize, release: *const c_void) -> Id;
        fn CGDataProviderRelease(provider: Id);
        fn CGImageCreateWithPNGDataProvider(source: Id, decode: *const f64, should_interpolate: bool, intent: i32) -> Id;
        fn CGBitmapContextCreate(data: *mut c_void, w: usize, h: usize, bpc: usize, bpr: usize, space: Id, info: u32) -> Id;
        fn CGBitmapContextCreateImage(ctx: Id) -> Id;
        fn CGContextRelease(ctx: Id);
        fn CGImageRelease(img: Id);
        fn CGContextSaveGState(ctx: Id);
        fn CGContextRestoreGState(ctx: Id);
        fn CGContextTranslateCTM(ctx: Id, tx: f64, ty: f64);
        fn CGContextScaleCTM(ctx: Id, sx: f64, sy: f64);
        fn CGContextSetShadowWithColor(ctx: Id, offset: CGSize, blur: f64, color: Id);
        fn CGContextDrawImage(ctx: Id, rect: CGRect, image: Id);
        fn CGContextSetRGBFillColor(ctx: Id, r: f64, g: f64, b: f64, a: f64);
        fn CGContextSetRGBStrokeColor(ctx: Id, r: f64, g: f64, b: f64, a: f64);
        fn CGContextSetLineWidth(ctx: Id, w: f64);
        fn CGContextBeginPath(ctx: Id);
        fn CGContextAddPath(ctx: Id, path: Id);
        fn CGContextClip(ctx: Id);
        fn CGContextFillPath(ctx: Id);
        fn CGContextEOFillPath(ctx: Id);
        fn CGContextStrokePath(ctx: Id);
        fn CGPathCreateWithRoundedRect(rect: CGRect, cw: f64, ch: f64, transform: *const c_void) -> Id;
        fn CGPathCreateMutable() -> Id;
        fn CGPathMoveToPoint(path: Id, transform: *const c_void, x: f64, y: f64);
        fn CGPathAddLineToPoint(path: Id, transform: *const c_void, x: f64, y: f64);
        fn CGPathCloseSubpath(path: Id);
        fn CGPathRelease(path: Id);
        fn CGGradientCreateWithColorComponents(space: Id, comps: *const f64, locs: *const f64, count: usize) -> Id;
        fn CGGradientRelease(grad: Id);
        fn CGContextDrawLinearGradient(ctx: Id, grad: Id, start: CGPoint, end: CGPoint, options: u32);
        fn CGContextDrawRadialGradient(ctx: Id, grad: Id, sc: CGPoint, sr: f64, ec: CGPoint, er: f64, options: u32);
    }

    fn sel(n: &CStr) -> Id { unsafe { sel_registerName(n.as_ptr()) } }
    fn cls(n: &CStr) -> Id { unsafe { objc_getClass(n.as_ptr()) } }
    fn rgb_f(c: u32) -> (f64, f64, f64) {
        (((c >> 16) & 0xff) as f64 / 255.0, ((c >> 8) & 0xff) as f64 / 255.0, (c & 0xff) as f64 / 255.0)
    }

    pub fn set_dock_icon(spec: IconSpec) {
        const DIM: usize = 512;
        const PREMULTIPLIED_LAST: u32 = 1; // kCGImageAlphaPremultipliedLast
        unsafe {
            let space = CGColorSpaceCreateDeviceRGB();
            if space.is_null() { return }
            let ctx = CGBitmapContextCreate(std::ptr::null_mut(), DIM, DIM, 8, DIM * 4, space, PREMULTIPLIED_LAST);
            if ctx.is_null() { CGColorSpaceRelease(space); return }

            let drew_png = if let Some(rendered) = spec.rendered {
                let bytes = rendered.bytes();
                let provider = CGDataProviderCreateWithData(std::ptr::null_mut(), bytes.as_ptr() as *const c_void, bytes.len(), std::ptr::null());
                if !provider.is_null() {
                    let src = CGImageCreateWithPNGDataProvider(provider, std::ptr::null(), true, 0);
                    CGDataProviderRelease(provider);
                    if !src.is_null() {
                        // Exact Apple HIG macOS Dock squircle margin (824/1024 = 9.77% -> 50px inset on 512px) + soft Dock shadow
                        let margin = 50.0;
                        let side = DIM as f64 - margin * 2.0;
                        let shadow = CGColorCreateSRGB(0.0, 0.0, 0.0, 0.36);
                        CGContextSaveGState(ctx);
                        if !shadow.is_null() {
                            CGContextSetShadowWithColor(ctx, CGSize { w: 0.0, h: -8.0 }, 16.0, shadow);
                            CGColorRelease(shadow);
                        }
                        CGContextDrawImage(ctx, CGRect { origin: CGPoint { x: margin, y: margin }, size: CGSize { w: side, h: side } }, src);
                        CGContextRestoreGState(ctx);
                        CGImageRelease(src);
                        true
                    } else { false }
                } else { false }
            } else { false };

            if !drew_png {
                // Vector fallback for arbitrary custom HSL accent colors (exact HIG squircle padding)
                CGContextTranslateCTM(ctx, 0.0, DIM as f64);
                CGContextScaleCTM(ctx, DIM as f64 / 256.0, -(DIM as f64 / 256.0));
                let rect = |x, y, w, h| CGRect { origin: CGPoint { x, y }, size: CGSize { w, h } };
                let fill_rr = |r: CGRect, rad: f64, c: u32, a: f64| {
                    let p = CGPathCreateWithRoundedRect(r, rad, rad, std::ptr::null());
                    let (cr, cg, cb) = rgb_f(c);
                    CGContextSetRGBFillColor(ctx, cr, cg, cb, a);
                    CGContextBeginPath(ctx);
                    CGContextAddPath(ctx, p);
                    CGContextFillPath(ctx);
                    CGPathRelease(p);
                };
                fill_rr(rect(25.0, 29.0, 206.0, 206.0), 46.0, 0x000000, 0.24);
                let face = CGPathCreateWithRoundedRect(rect(25.0, 25.0, 206.0, 206.0), 46.0, 46.0, std::ptr::null());
                CGContextSaveGState(ctx);
                CGContextBeginPath(ctx);
                CGContextAddPath(ctx, face);
                CGContextClip(ctx);
                let (tr, tg, tb) = rgb_f(spec.top);
                let (br, bg, bb) = rgb_f(spec.bot);
                let comps = [tr, tg, tb, 1.0, br, bg, bb, 1.0];
                let locs = [0.0, 1.0];
                let grad = CGGradientCreateWithColorComponents(space, comps.as_ptr(), locs.as_ptr(), 2);
                if !grad.is_null() {
                    CGContextDrawLinearGradient(ctx, grad, CGPoint { x: 128.0, y: 25.0 }, CGPoint { x: 128.0, y: 231.0 }, 3);
                    CGGradientRelease(grad);
                }
                if let Some((gc, ga)) = spec.glow {
                    let (gr, gg, gb) = rgb_f(gc);
                    let gcomps = [gr, gg, gb, ga as f64, gr, gg, gb, 0.0];
                    let rgrad = CGGradientCreateWithColorComponents(space, gcomps.as_ptr(), locs.as_ptr(), 2);
                    if !rgrad.is_null() {
                        CGContextDrawRadialGradient(ctx, rgrad, CGPoint { x: 128.0, y: 118.0 }, 8.0, CGPoint { x: 128.0, y: 128.0 }, 118.0, 2);
                        CGGradientRelease(rgrad);
                    }
                }
                CGContextRestoreGState(ctx);
                CGPathRelease(face);

                let rim = CGPathCreateWithRoundedRect(rect(26.0, 26.0, 204.0, 204.0), 45.0, 45.0, std::ptr::null());
                let (rr, rg, rb) = rgb_f(spec.rim);
                CGContextSetRGBStrokeColor(ctx, rr, rg, rb, spec.rim_alpha as f64);
                CGContextSetLineWidth(ctx, 2.0);
                CGContextBeginPath(ctx);
                CGContextAddPath(ctx, rim);
                CGContextStrokePath(ctx);
                CGPathRelease(rim);

                let mark_path = CGPathCreateMutable();
                for seg in logo_segs() {
                    match *seg {
                        Seg::M(x, y) => CGPathMoveToPoint(mark_path, std::ptr::null(), 30.0 + x as f64 * 0.83, 36.0 + y as f64 * 0.83),
                        Seg::L(x, y) => CGPathAddLineToPoint(mark_path, std::ptr::null(), 30.0 + x as f64 * 0.83, 36.0 + y as f64 * 0.83),
                        Seg::Z => CGPathCloseSubpath(mark_path),
                        _ => {}
                    }
                }
                let (mr, mg, mb) = rgb_f(spec.mark);
                CGContextSetRGBFillColor(ctx, mr, mg, mb, 1.0);
                CGContextBeginPath(ctx);
                CGContextAddPath(ctx, mark_path);
                CGContextEOFillPath(ctx);
                CGPathRelease(mark_path);
            }

            let cg_img = CGBitmapContextCreateImage(ctx);
            CGContextRelease(ctx);
            CGColorSpaceRelease(space);
            if cg_img.is_null() { return }

            let alloc: unsafe extern "C" fn(Id, Id) -> Id = std::mem::transmute(objc_msgSend as *const ());
            let init_cg: unsafe extern "C" fn(Id, Id, Id, CGSize) -> Id = std::mem::transmute(objc_msgSend as *const ());
            let shared: unsafe extern "C" fn(Id, Id) -> Id = std::mem::transmute(objc_msgSend as *const ());
            let set_icon: unsafe extern "C" fn(Id, Id, Id) = std::mem::transmute(objc_msgSend as *const ());
            let release: unsafe extern "C" fn(Id, Id) = std::mem::transmute(objc_msgSend as *const ());

            let ns_img = init_cg(alloc(cls(c"NSImage"), sel(c"alloc")), sel(c"initWithCGImage:size:"), cg_img, CGSize { w: 512.0, h: 512.0 }); // i18n-ok: ObjC class
            CGImageRelease(cg_img);
            if ns_img.is_null() { return }
            let app = shared(cls(c"NSApplication"), sel(c"sharedApplication")); // i18n-ok: ObjC class
            if !app.is_null() {
                set_icon(app, sel(c"setApplicationIconImage:"), ns_img);
            }
            // Persist the chosen icon onto the `.app` bundle so macOS Dock, Finder, and Spotlight keep it after quit.
            if !cfg!(test) {
                let ws = shared(cls(c"NSWorkspace"), sel(c"sharedWorkspace")); // i18n-ok: ObjC class
                if !ws.is_null() {
                    let from_utf8: unsafe extern "C" fn(Id, Id, *const std::ffi::c_char) -> Id = std::mem::transmute(objc_msgSend as *const ());
                    let set_file_icon: unsafe extern "C" fn(Id, Id, Id, Id, usize) -> bool = std::mem::transmute(objc_msgSend as *const ());
                    let bundle = super::bundle_path_from(
                        std::env::var("CFProcessPath").ok().as_deref(),
                        std::env::current_exe().ok().as_deref(),
                    );
                    let ns_path = if let Some(p) = bundle.and_then(|p| std::ffi::CString::new(p.to_string_lossy().as_bytes()).ok()) {
                        from_utf8(cls(c"NSString"), sel(c"stringWithUTF8String:"), p.as_ptr()) // i18n-ok: ObjC class
                    } else {
                        let main_bundle = shared(cls(c"NSBundle"), sel(c"mainBundle")); // i18n-ok: ObjC class
                        if main_bundle.is_null() { std::ptr::null_mut() } else {
                            let bp = shared(main_bundle, sel(c"bundlePath"));
                            let has_suffix: unsafe extern "C" fn(Id, Id, Id) -> bool = std::mem::transmute(objc_msgSend as *const ());
                            let suffix = from_utf8(cls(c"NSString"), sel(c"stringWithUTF8String:"), c".app".as_ptr()); // i18n-ok: ObjC class
                            if !bp.is_null() && !suffix.is_null() && has_suffix(bp, sel(c"hasSuffix:"), suffix) { bp } else { std::ptr::null_mut() }
                        }
                    };
                    if !ns_path.is_null() {
                        set_file_icon(ws, sel(c"setIcon:forFile:options:"), ns_img, ns_path, 0);
                    }
                }
            }
            release(ns_img, sel(c"release"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_follows_studio_mode_and_studio_tints_from_accent() {
        let orange_studio = resolve("auto", true, 0xff6a00);
        assert_eq!(orange_studio, resolve("studio", false, 0xff6a00));
        assert_eq!(orange_studio.rendered, Some(Rendered::StudioOrange));
        assert_eq!(resolve("auto", false, 0xff6a00), resolve("classic", true, 0xff6a00));
        assert_eq!(resolve("auto", false, 0xff6a00).rendered, Some(Rendered::Classic));
        // Studio icon tints both the mark and the dark squircle background toward the chosen accent.
        let r_top = (orange_studio.top >> 16) & 0xff;
        let b_top = orange_studio.top & 0xff;
        assert!(r_top > b_top + 15, "orange Studio icon background should carry a warm orange tint: {:06x}", orange_studio.top);
        let blue_studio = resolve("studio", true, 0x148aff);
        assert_eq!(blue_studio.rendered, Some(Rendered::StudioBlue));
        assert!((blue_studio.top & 0xff) > ((blue_studio.top >> 16) & 0xff), "blue Studio icon background should carry a cool blue tint");
        // Custom arbitrary accent falls back to dynamic vector rendering.
        assert_eq!(resolve("studio", true, 0x123456).rendered, None);
    }

    #[test]
    fn every_icon_preset_and_accent_has_valid_png_and_distinct_spec() {
        for (id, _) in ICONS { assert!(known(id), "{id}"); }
        assert!(!known("nope"));
        for (_, _, rgb) in crate::theme::ACCENTS {
            let spec = resolve("studio", true, rgb);
            let r = spec.rendered.expect("every curated accent has an Apple Icon Composer render");
            assert!(r.bytes().starts_with(b"\x89PNG\r\n\x1a\n"));
        }
        for r in Rendered::ALL {
            assert!(r.bytes().starts_with(b"\x89PNG\r\n\x1a\n"));
        }
        let specs: Vec<IconSpec> = ["studio", "classic", "blueprint", "enig-green", "enig-black", "silver", "mono"]
            .into_iter()
            .map(|id| resolve(id, true, 0xff6a00))
            .collect();
        for i in 0..specs.len() {
            for j in (i + 1)..specs.len() {
                assert_ne!(specs[i], specs[j], "presets {i} and {j} must differ");
            }
        }
    }

    #[test]
    fn bundle_path_finds_enclosing_app_bundle() {
        use std::path::{Path, PathBuf};
        assert_eq!(
            bundle_path_from(
                Some("/Users/user/Applications/Backplane Studio.app/Contents/MacOS/Backplane Studio"),
                Some(Path::new("/Users/user/.local/share/backplane-studio/build/backplane-gpui")),
            ),
            Some(PathBuf::from("/Users/user/Applications/Backplane Studio.app"))
        );
        assert_eq!(
            bundle_path_from(None, Some(Path::new("/Applications/Backplane.app/Contents/MacOS/backplane-gpui"))),
            Some(PathBuf::from("/Applications/Backplane.app"))
        );
        assert_eq!(bundle_path_from(None, Some(Path::new("/usr/local/bin/backplane-gpui"))), None);
    }

    #[test]
    fn downsampled_mini_and_tile_icons_keep_alpha_and_exact_dimensions() {
        for target in [40u32, 96u32] {
            let png = downsample_png(Rendered::StudioBlue.bytes(), target).expect("valid png");
            let dec = image::load_from_memory_with_format(&png, image::ImageFormat::Png).unwrap().to_rgba8();
            assert_eq!(dec.dimensions(), (target, target));
            assert_eq!(dec.get_pixel(0, 0)[3], 0, "squircle corner stays transparent");
            assert_eq!(dec.get_pixel(target / 2, target / 2)[3], 255, "center stays opaque");
        }
    }
}
