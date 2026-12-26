//! Backplane: windows of the headless client, for layout tests. A window here has a size and a scale and no surface: views are laid out,
//! prepainted and painted with the real text system, and what they draw goes nowhere. Off unless `enable_headless_windows` is called
//! (a program with no display still gets upstream's error).
use crate::{
    AtlasKey, AtlasTextureId, AtlasTextureKind, AtlasTile, Bounds, Capslock, DevicePixels,
    DispatchEventResult, GpuSpecs, Modifiers, Pixels, PlatformAtlas, PlatformDisplay,
    PlatformInput, PlatformInputHandler, PlatformWindow, Point, PromptButton, PromptLevel,
    RequestFrameOptions, Scene, Size, TileId, WindowAppearance, WindowBackgroundAppearance,
    WindowBounds, WindowControlArea, WindowParams,
};
use collections::HashMap;
use parking_lot::Mutex;
use raw_window_handle::{DisplayHandle, HandleError, HasDisplayHandle, HasWindowHandle, WindowHandle};
use std::{
    borrow::Cow,
    cell::{Cell, RefCell},
    rc::{Rc, Weak},
    sync::Arc,
    sync::atomic::{AtomicBool, Ordering},
};

static ENABLED: AtomicBool = AtomicBool::new(false);

/// Let `Application::headless()` open windows that draw nowhere (layout tests).
pub fn enable_headless_windows() {
    ENABLED.store(true, Ordering::Relaxed);
}

thread_local! { static SCALE: Cell<f32> = const { Cell::new(1.) }; }

/// The display scale of this thread's headless windows (1 until it is called). An open window takes it at `Window::bounds_changed`.
pub fn set_headless_scale(scale: f32) {
    SCALE.with(|s| s.set(scale));
}

pub(crate) fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

/// The monitor and the graphics adapter of a headless window, for tests that count presents.
#[derive(Default)]
pub struct HeadlessScreen {
    software: Cell<bool>,
    repeats: Cell<Option<crate::Repeats>>,
    failing: Cell<bool>,
    lost: Cell<bool>,
    draws: Cell<usize>,
    presents: Cell<usize>,
    request_frame: RefCell<Option<Box<dyn FnMut(RequestFrameOptions)>>>,
}

thread_local! { static SCREEN: RefCell<Weak<HeadlessScreen>> = const { RefCell::new(Weak::new()) } }

impl HeadlessScreen {
    /// The screen of the window opened last on this thread, while that window is open.
    pub fn last() -> Option<Rc<Self>> {
        SCREEN.with(|s| s.borrow().upgrade())
    }
    /// Make the adapter one that draws on the processor, or a real one (as it starts).
    pub fn set_software(&self, software: bool) {
        self.software.set(software);
    }
    /// Make the monitor one that needs these repeats, or one that does not say (as it starts).
    pub fn set_repeats(&self, repeats: Option<crate::Repeats>) {
        self.repeats.set(repeats);
    }
    /// From now on no picture reaches the monitor, or every one does (as it starts).
    pub fn set_failing(&self, failing: bool) {
        self.failing.set(failing);
    }
    /// The graphics card reports now that the last picture was lost.
    pub fn lose_last(&self) {
        self.lost.set(true);
    }
    /// How many pictures were drawn for the monitor so far, the lost ones too.
    pub fn draws(&self) -> usize {
        self.draws.get()
    }
    /// The monitor refreshes `n` times. Answers how many pictures were presented. Call it outside an `App` update.
    pub fn refresh(&self, n: usize, exposed: bool) -> usize {
        let before = self.presents.get();
        for _ in 0..n {
            let mut request_frame = self.request_frame.borrow_mut();
            request_frame.as_mut().expect("the window asks for frames")(RequestFrameOptions {
                require_presentation: exposed,
                force_render: false,
            });
        }
        self.presents.get() - before
    }
}

pub(crate) struct HeadlessWindow {
    screen: Rc<HeadlessScreen>,
    bounds: Bounds<Pixels>,
    input_handler: Option<PlatformInputHandler>,
    atlas: Arc<SizeAtlas>,
}

impl HeadlessWindow {
    pub(crate) fn new(params: WindowParams) -> Self {
        let screen = Rc::new(HeadlessScreen::default());
        SCREEN.with(|s| *s.borrow_mut() = Rc::downgrade(&screen));
        Self {
            screen,
            bounds: params.bounds,
            input_handler: None,
            atlas: Arc::new(SizeAtlas::default()),
        }
    }
}

impl HasWindowHandle for HeadlessWindow {
    fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
        Err(HandleError::Unavailable)
    }
}

impl HasDisplayHandle for HeadlessWindow {
    fn display_handle(&self) -> Result<DisplayHandle<'_>, HandleError> {
        Err(HandleError::Unavailable)
    }
}

impl PlatformWindow for HeadlessWindow {
    fn bounds(&self) -> Bounds<Pixels> {
        self.bounds
    }
    fn is_maximized(&self) -> bool {
        false
    }
    fn window_bounds(&self) -> WindowBounds {
        WindowBounds::Windowed(self.bounds)
    }
    fn content_size(&self) -> Size<Pixels> {
        self.bounds.size
    }
    fn resize(&mut self, size: Size<Pixels>) {
        self.bounds.size = size;
    }
    fn scale_factor(&self) -> f32 {
        SCALE.with(|s| s.get())
    }
    fn appearance(&self) -> WindowAppearance {
        WindowAppearance::Light
    }
    fn display(&self) -> Option<Rc<dyn PlatformDisplay>> {
        None
    }
    fn mouse_position(&self) -> Point<Pixels> {
        // off every control: nothing is hovered
        crate::point(crate::px(-1.), crate::px(-1.))
    }
    fn modifiers(&self) -> Modifiers {
        Modifiers::default()
    }
    fn capslock(&self) -> Capslock {
        Capslock::default()
    }
    fn set_input_handler(&mut self, input_handler: PlatformInputHandler) {
        self.input_handler = Some(input_handler);
    }
    fn take_input_handler(&mut self) -> Option<PlatformInputHandler> {
        self.input_handler.take()
    }
    fn prompt(
        &self,
        _: PromptLevel,
        _: &str,
        _: Option<&str>,
        _: &[PromptButton],
    ) -> Option<futures::channel::oneshot::Receiver<usize>> {
        None
    }
    fn activate(&self) {}
    fn is_active(&self) -> bool {
        true
    }
    fn is_hovered(&self) -> bool {
        false
    }
    fn set_title(&mut self, _: &str) {}
    fn set_background_appearance(&self, _: WindowBackgroundAppearance) {}
    fn minimize(&self) {}
    fn zoom(&self) {}
    fn toggle_fullscreen(&self) {}
    fn is_fullscreen(&self) -> bool {
        false
    }
    fn on_request_frame(&self, callback: Box<dyn FnMut(RequestFrameOptions)>) {
        *self.screen.request_frame.borrow_mut() = Some(callback);
    }
    fn on_input(&self, _: Box<dyn FnMut(PlatformInput) -> DispatchEventResult>) {}
    fn on_active_status_change(&self, _: Box<dyn FnMut(bool)>) {}
    fn on_hover_status_change(&self, _: Box<dyn FnMut(bool)>) {}
    fn on_resize(&self, _: Box<dyn FnMut(Size<Pixels>, f32)>) {}
    fn on_moved(&self, _: Box<dyn FnMut()>) {}
    fn on_should_close(&self, _: Box<dyn FnMut() -> bool>) {}
    fn on_hit_test_window_control(&self, _: Box<dyn FnMut() -> Option<WindowControlArea>>) {}
    fn on_close(&self, _: Box<dyn FnOnce()>) {}
    fn on_appearance_changed(&self, _: Box<dyn FnMut()>) {}
    fn draw(&self, _: &Scene) {
        self.screen.draws.set(self.screen.draws.get() + 1);
        if self.screen.failing.get() {
            self.screen.lost.set(true);
        } else {
            self.screen.presents.set(self.screen.presents.get() + 1);
        }
    }
    fn sprite_atlas(&self) -> Arc<dyn PlatformAtlas> {
        self.atlas.clone()
    }
    fn update_ime_position(&self, _: Bounds<Pixels>) {}
    fn gpu_specs(&self) -> Option<GpuSpecs> {
        None
    }
    fn draws_in_software(&self) -> bool {
        self.screen.software.get()
    }
    fn repeats_presents(&self) -> crate::Repeats {
        if self.draws_in_software() {
            crate::Repeats::Never
        } else {
            self.screen.repeats.get().unwrap_or(crate::Repeats::AfterEveryInput)
        }
    }
    fn take_lost_picture(&self) -> bool {
        self.screen.lost.take()
    }
}

/// The size of every glyph and picture, and no pixels.
#[derive(Default)]
struct SizeAtlas(Mutex<HashMap<AtlasKey, AtlasTile>>);

impl PlatformAtlas for SizeAtlas {
    fn get_or_insert_with<'a>(
        &self,
        key: &AtlasKey,
        build: &mut dyn FnMut() -> anyhow::Result<Option<(Size<DevicePixels>, Cow<'a, [u8]>)>>,
    ) -> anyhow::Result<Option<AtlasTile>> {
        if let Some(tile) = self.0.lock().get(key) {
            return Ok(Some(tile.clone()));
        }
        let Some((size, _)) = build()? else {
            return Ok(None);
        };
        let mut tiles = self.0.lock();
        let tile = AtlasTile {
            texture_id: AtlasTextureId {
                index: 0,
                kind: AtlasTextureKind::Monochrome,
            },
            tile_id: TileId(tiles.len() as u32 + 1),
            padding: 0,
            bounds: Bounds {
                origin: Point::default(),
                size,
            },
        };
        tiles.insert(key.clone(), tile.clone());
        Ok(Some(tile))
    }

    fn remove(&self, key: &AtlasKey) {
        self.0.lock().remove(key);
    }
}
