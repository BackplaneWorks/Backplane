//! macOS: a layer tree of another process shown inside a view of ours (CAContext in that process, CALayerHost here), as Chromium and
//! WebKit show their GPU processes. The window server composites it, so it moves, clips, joins Spaces and goes full screen with our
//! window, and a crash of the other process leaves an empty layer. It takes no input: the owner forwards what it needs.
//!
//! `behind`: in a view of its own under gpui's, seen where gpui clears its layer (`Window::paint_clear`); all that gpui draws later lies over it
//! with its own shadows and transparency. Otherwise over gpui's view, with what gpui draws over it cut out of it as rectangles.
#![allow(unused_unsafe)] // `send!` nests in its own arguments
use super::{kicad_pane::layer_rect, native_child::R};
use std::{cell::Cell, ffi::{CStr, c_void}};

type Id = *mut c_void;
#[repr(C)]
#[derive(Clone, Copy)]
struct Rect { x: f64, y: f64, w: f64, h: f64 }
#[repr(C)]
#[derive(Clone, Copy)]
struct Point { x: f64, y: f64 }
#[link(name = "objc")]
unsafe extern "C" {
    fn sel_registerName(n: *const std::ffi::c_char) -> Id;
    fn objc_getClass(n: *const std::ffi::c_char) -> Id;
    fn objc_msgSend();
}
#[link(name = "CoreGraphics", kind = "framework")] // i18n-ok: a framework name for the linker
unsafe extern "C" {
    fn CGPathCreateMutable() -> Id;
    fn CGPathAddRect(path: Id, transform: *const c_void, rect: Rect);
    fn CGPathRelease(path: Id);
    fn CGColorCreateSRGB(r: f64, g: f64, b: f64, a: f64) -> Id;
    fn CGColorRelease(color: Id);
}
#[link(name = "QuartzCore", kind = "framework")] // i18n-ok: a framework name for the linker
unsafe extern "C" {}

fn sel(n: &CStr) -> Id { unsafe { sel_registerName(n.as_ptr()) } }
fn class(n: &CStr) -> Id { unsafe { objc_getClass(n.as_ptr()) } }
macro_rules! send {
    ($o:expr, $s:expr $(, $a:expr => $t:ty)* => $r:ty) => { unsafe {
        let f: unsafe extern "C" fn(Id, Id $(, $t)*) -> $r = std::mem::transmute(objc_msgSend as *const ());
        f($o, sel($s) $(, $a)*)
    } };
}

/// Changes to layers with no implicit animation, on the main thread.
fn quietly(f: impl FnOnce()) {
    let t = class(c"CATransaction"); // i18n-ok: an Objective-C class name
    send!(t, c"begin" => ());
    send!(t, c"setDisableActions:", true => bool => ());
    f();
    send!(t, c"commit" => ());
}

pub struct LayerHost {
    clip: Id, host: Id, mask: Id,
    /// the view it was attached to (gpui's window's content view)
    view: Id,
    /// `behind`: the view of its own it is in there, under gpui's, and its root layer
    under: Id,
    under_layer: Id,
    ground_rgb: Cell<u32>,
    /// the other side draws down from its origin
    pub hangs: bool,
    /// under gpui's view instead of over it; set before the first `attach`
    pub behind: bool,
    shown: Cell<bool>,
}

impl LayerHost {
    /// None when the system has no CALayerHost.
    pub fn new(context: u32) -> Option<Self> {
        let host_class = class(c"CALayerHost"); // i18n-ok: an Objective-C class name
        if context == 0 || host_class.is_null() { return None }
        let make = |c: Id| {
            let l = send!(send!(c, c"alloc" => Id), c"init" => Id);
            send!(l, c"setAnchorPoint:", Point { x: 0., y: 0. } => Point => ());
            l
        };
        let (clip, host, mask) = (make(class(c"CALayer")), make(host_class), make(class(c"CAShapeLayer"))); // i18n-ok: Objective-C class names
        if clip.is_null() || host.is_null() || mask.is_null() { return None }
        quietly(|| {
            send!(host, c"setContextId:", context => u32 => ());
            send!(clip, c"setMasksToBounds:", true => bool => ());
            send!(clip, c"setHidden:", true => bool => ());
            send!(clip, c"addSublayer:", host => Id => ());
        });
        Some(Self { clip, host, mask, view: std::ptr::null_mut(), under: std::ptr::null_mut(), under_layer: std::ptr::null_mut(), ground_rgb: Cell::new(u32::MAX), hangs: false, behind: false, shown: Cell::new(false) })
    }

    /// Shows another context's layers from now on.
    pub fn show(&self, context: u32) { quietly(|| send!(self.host, c"setContextId:", context => u32 => ())); }

    /// It is placed somewhere now, not hidden.
    pub fn shown(&self) -> bool { self.shown.get() }

    /// Shows it in `view` (an NSView with a layer), leaving any other.
    pub fn attach(&mut self, view: Id) {
        if view == self.view || view.is_null() { return }
        let into = if self.behind {
            // A view and not a bare sublayer: AppKit puts the layers of a view's subviews in order anew (a resize, full screen, another Space) and
            // knows nothing of a layer of ours between them. Its own layer is the pane's ground (kicad_pane.rs), so that where gpui is
            // cleared and no canvas is there (the frame in which one goes, the strip a resize opens) the ground shows and not black.
            let (under, root) = (send!(send!(class(c"NSView"), c"alloc" => Id), c"initWithFrame:", send!(view, c"bounds" => Rect) => Rect => Id), send!(class(c"CALayer"), c"layer" => Id)); // i18n-ok: Objective-C class names
            if under.is_null() || root.is_null() { return }
            let surf = crate::theme::surface_color();
            quietly(|| {
                let ground = unsafe { CGColorCreateSRGB(f64::from(surf.r), f64::from(surf.g), f64::from(surf.b), 1.) };
                send!(root, c"setBackgroundColor:", ground => Id => ());
                unsafe { CGColorRelease(ground) };
                send!(under, c"setLayer:", root => Id => ()); // the layer first, then wantsLayer: the layer is ours to fill
                send!(under, c"setWantsLayer:", true => bool => ());
                send!(under, c"setAutoresizingMask:", 2 | 16 => usize => ()); // width and height go with the window's
                send!(view, c"addSubview:positioned:relativeTo:", under => Id, -1 => isize, std::ptr::null_mut() => Id => ()); // NSWindowBelow all
            });
            self.leave();
            self.under = under;
            self.under_layer = root;
            self.ground_rgb.set(rgb_key(surf));
            root
        } else { send!(view, c"layer" => Id) };
        if into.is_null() { return }
        quietly(|| {
            send!(self.clip, c"setMask:", if self.behind { std::ptr::null_mut() } else { self.mask } => Id => ());
            send!(self.clip, c"removeFromSuperlayer" => ());
            send!(into, c"addSublayer:", self.clip => Id => ());
        });
        self.view = view;
    }
    /// The view of its own away again, if it has one.
    fn leave(&mut self) {
        let was = std::mem::replace(&mut self.under, std::ptr::null_mut());
        self.under_layer = std::ptr::null_mut();
        self.ground_rgb.set(u32::MAX);
        if !was.is_null() { send!(was, c"removeFromSuperview" => ()); send!(was, c"release" => ()); }
    }

    /// Puts it at `at` (window pixels from the top left of a view `height` points tall). Not `behind`: seen only through `keep`, pixels from
    /// the top left of `at` itself, as `native_child::cut` gives them. None hides it.
    pub fn place(&self, at: Option<(R, &[R])>, scale: f32, height: f32) {
        if self.view.is_null() { return }
        if !self.under_layer.is_null() {
            let surf = crate::theme::surface_color();
            let k = rgb_key(surf);
            if self.ground_rgb.get() != k {
                self.ground_rgb.set(k);
                quietly(|| {
                    let ground = unsafe { CGColorCreateSRGB(f64::from(surf.r), f64::from(surf.g), f64::from(surf.b), 1.) };
                    send!(self.under_layer, c"setBackgroundColor:", ground => Id => ());
                    unsafe { CGColorRelease(ground) };
                });
            }
        }
        let k = f64::from(scale);
        self.shown.set(at.is_some());
        quietly(|| {
            let Some((r, keep)) = at else { send!(self.clip, c"setHidden:", true => bool => ()); return };
            // Layers of an unflipped view count up from its bottom edge, the mask's rectangles from the bottom of the layer it is on.
            let flipped = send!(if self.under.is_null() { self.view } else { self.under }, c"isFlipped" => bool);
            let to = |r: R, tall: f64| { let (x, y, w, h) = layer_rect(r, k, tall, flipped); Rect { x, y, w, h } };
            let a = to(r, f64::from(height));
            let local = Rect { x: 0., y: 0., w: a.w, h: a.h };
            send!(self.clip, c"setBounds:", local => Rect => ());
            send!(self.clip, c"setPosition:", Point { x: a.x, y: a.y } => Point => ());
            send!(self.host, c"setBounds:", local => Rect => ());
            // the other side's picture hangs from its origin: that is the top left here, so a picture of another size (a resize) stays put
            if self.hangs { send!(self.host, c"setPosition:", Point { x: 0., y: a.h } => Point => ()); }
            if !self.behind {
                send!(self.mask, c"setBounds:", local => Rect => ());
                send!(self.mask, c"setPosition:", Point { x: 0., y: 0. } => Point => ());
                let path = unsafe { CGPathCreateMutable() };
                for r in keep { unsafe { CGPathAddRect(path, std::ptr::null(), to(*r, a.h)) }; }
                send!(self.mask, c"setPath:", path => Id => ());
                unsafe { CGPathRelease(path) };
            }
            send!(self.clip, c"setHidden:", false => bool => ());
        });
    }
}

fn rgb_key(c: gpui::Rgba) -> u32 {
    let b = |v: f32| (v * 255.).round().clamp(0., 255.) as u32;
    (b(c.r) << 16) | (b(c.g) << 8) | b(c.b)
}

impl Drop for LayerHost {
    fn drop(&mut self) {
        quietly(|| { send!(self.clip, c"removeFromSuperlayer" => ()); self.leave(); });
        for o in [self.host, self.mask, self.clip] { send!(o, c"release" => ()); }
    }
}
