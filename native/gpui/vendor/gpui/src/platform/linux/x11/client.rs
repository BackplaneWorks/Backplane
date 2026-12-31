use crate::{Capslock, xcb_flush};
use anyhow::{Context as _, anyhow};
use ashpd::WindowIdentifier;
use calloop::{
    EventLoop, LoopHandle, RegistrationToken,
    generic::{FdWrapper, Generic},
};
use collections::HashMap;
use core::str;
use http_client::Url;
use log::Level;
use smallvec::SmallVec;
use std::{
    cell::RefCell,
    collections::{BTreeMap, HashSet},
    ops::Deref,
    path::PathBuf,
    rc::{Rc, Weak},
    time::{Duration, Instant},
};
use util::ResultExt;

use x11rb::{
    connection::{Connection, RequestConnection},
    cursor,
    errors::ConnectionError,
    protocol::randr::ConnectionExt as _,
    protocol::xinput::ConnectionExt,
    protocol::xkb::ConnectionExt as _,
    protocol::xproto::{
        AtomEnum, ChangeWindowAttributesAux, ClientMessageData, ClientMessageEvent,
        ConnectionExt as _, EventMask, Visibility,
    },
    protocol::{Event, randr, render, xinput, xkb, xproto},
    resource_manager::Database,
    wrapper::ConnectionExt as _,
    xcb_ffi::XCBConnection,
};
use xim::{AttributeName, Client, InputStyle, x11rb::X11rbClient};
use xkbc::x11::ffi::{XKB_X11_MIN_MAJOR_XKB_VERSION, XKB_X11_MIN_MINOR_XKB_VERSION};
use xkbcommon::xkb::{self as xkbc, STATE_LAYOUT_EFFECTIVE};

use super::{
    ButtonOrScroll, GPUI_X11_SCALE_FACTOR_ENV, ScrollDirection, X11Display, X11EnvScale,
    X11Monitor, X11Rect, X11ScalePolicy, X11WindowStatePtr, XcbAtoms, XimCallbackEvent,
    XimHandler, any_x11_monitor_overlaps, button_or_scroll_from_event_detail, check_reply,
    clipboard::{self, Clipboard},
    get_reply, get_valuator_axis_index, handle_connection_error, modifiers_from_state,
    parse_x11_env_scale, pressed_button_from_mask, resolve_x11_initial_scale,
    resolve_x11_scale_policy, resolve_x11_window_scale,
};

use crate::platform::{
    LinuxCommon, PlatformWindow,
    blade::BladeContext,
    linux::{
        DEFAULT_CURSOR_ICON_NAME, LinuxClient, get_xkb_compose_state, is_within_click_distance,
        log_cursor_icon_warning, open_uri_internal,
        platform::{DOUBLE_CLICK_INTERVAL, SCROLL_LINES},
        reveal_path_internal,
        xdg_desktop_portal::{Event as XDPEvent, XDPEventSource},
    },
};
use crate::{
    AnyWindowHandle, Bounds, ClipboardItem, CursorStyle, DisplayId, FileDropEvent, Keystroke,
    LinuxKeyboardLayout, Modifiers, ModifiersChangedEvent, MouseButton, Pixels, Platform,
    PlatformDisplay, PlatformInput, PlatformKeyboardLayout, Point, RequestFrameOptions,
    ScrollDelta, Size, TouchPhase, WindowParams, X11Sight, X11Window,
    modifiers_from_xinput_info, point, px, x11_hidden_wait,
};

/// Value for DeviceId parameters which selects all devices.
pub(crate) const XINPUT_ALL_DEVICES: xinput::DeviceId = 0;

/// Value for DeviceId parameters which selects all device groups. Events that
/// occur within the group are emitted by the group itself.
///
/// In XInput 2's interface, these are referred to as "master devices", but that
/// terminology is both archaic and unclear.
pub(crate) const XINPUT_ALL_DEVICE_GROUPS: xinput::DeviceId = 1;

pub(crate) struct WindowRef {
    window: X11WindowStatePtr,
    refresh_state: Option<RefreshState>,
    expose_event_received: bool,
    /// Backplane patch (PATCH.md): whether the window can be seen (visibility.rs)
    sight: X11Sight,
    /// mapped at least once: until then it draws nothing
    was_mapped: bool,
    /// the windows between this one and the root (a window manager's frame), whose mapping is watched
    ancestors: Vec<xproto::Window>,
}

impl WindowRef {
    pub fn handle(&self) -> AnyWindowHandle {
        self.window.state.borrow().handle
    }
}

impl Deref for WindowRef {
    type Target = X11WindowStatePtr;

    fn deref(&self) -> &Self::Target {
        &self.window
    }
}

enum RefreshState {
    Hidden {
        refresh_rate: Duration,
        /// none with BACKPLANE_GPUI_HIDDEN_SLOW=0
        event_loop_token: Option<RegistrationToken>,
    },
    PeriodicRefresh {
        refresh_rate: Duration,
        event_loop_token: RegistrationToken,
    },
}

impl RefreshState {
    fn token(self) -> Option<RegistrationToken> {
        match self {
            Self::PeriodicRefresh {
                event_loop_token, ..
            } => Some(event_loop_token),
            Self::Hidden {
                event_loop_token, ..
            } => event_loop_token,
        }
    }
}

#[derive(Debug)]
#[non_exhaustive]
pub enum EventHandlerError {
    XCBConnectionError(ConnectionError),
    XIMClientError(xim::ClientError),
}

impl std::error::Error for EventHandlerError {}

impl std::fmt::Display for EventHandlerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            EventHandlerError::XCBConnectionError(err) => err.fmt(f),
            EventHandlerError::XIMClientError(err) => err.fmt(f),
        }
    }
}

impl From<ConnectionError> for EventHandlerError {
    fn from(err: ConnectionError) -> Self {
        EventHandlerError::XCBConnectionError(err)
    }
}

impl From<xim::ClientError> for EventHandlerError {
    fn from(err: xim::ClientError) -> Self {
        EventHandlerError::XIMClientError(err)
    }
}

#[derive(Debug, Default)]
pub struct Xdnd {
    other_window: xproto::Window,
    drag_type: u32,
    retrieved: bool,
    /// the selection was asked for (once a drag: a second ask while the first is answered loses the data under some bridges)
    requested: bool,
    /// the drop came before the data: it is submitted when the data arrives (Backplane: Hyprland's Xwayland bridge answers late)
    dropped: bool,
    position: Point<Pixels>,
}

#[derive(Debug)]
struct PointerDeviceState {
    horizontal: ScrollAxisState,
    vertical: ScrollAxisState,
}

#[derive(Debug, Default)]
struct ScrollAxisState {
    /// Valuator number for looking up this axis's scroll value.
    valuator_number: Option<u16>,
    /// Conversion factor from scroll units to lines.
    multiplier: f32,
    /// Last scroll value for calculating scroll delta.
    ///
    /// This gets set to `None` whenever it might be invalid - when devices change or when window focus changes.
    /// The logic errs on the side of invalidating this, since the consequence is just skipping the delta of one scroll event.
    /// The consequence of not invalidating it can be large invalid deltas, which are much more user visible.
    scroll_value: Option<f32>,
}

pub struct X11ClientState {
    pub(crate) loop_handle: LoopHandle<'static, X11Client>,
    pub(crate) event_loop: Option<calloop::EventLoop<'static, X11Client>>,

    pub(crate) last_click: Instant,
    pub(crate) last_mouse_button: Option<MouseButton>,
    pub(crate) last_location: Point<Pixels>,
    pub(crate) current_count: usize,

    gpu_context: BladeContext,

    pub(crate) scale_factor: f32,
    pub(crate) scale_policy: X11ScalePolicy,
    pub(crate) randr_available: bool,
    pub(crate) monitors: Vec<X11Monitor>,

    xkb_context: xkbc::Context,
    pub(crate) xcb_connection: Rc<XCBConnection>,
    xkb_device_id: i32,
    client_side_decorations_supported: bool,
    pub(crate) x_root_index: usize,
    pub(crate) _resource_database: Database,
    pub(crate) atoms: XcbAtoms,
    pub(crate) windows: HashMap<xproto::Window, WindowRef>,
    /// Backplane patch (PATCH.md): each window's key proxy (proxy -> window), see `open_window`
    pub(crate) key_proxies: HashMap<xproto::Window, xproto::Window>,
    pub(crate) mouse_focused_window: Option<xproto::Window>,
    pub(crate) keyboard_focused_window: Option<xproto::Window>,
    pub(crate) xkb: xkbc::State,
    keyboard_layout: LinuxKeyboardLayout,
    pub(crate) ximc: Option<X11rbClient<Rc<XCBConnection>>>,
    pub(crate) xim_handler: Option<XimHandler>,
    pub modifiers: Modifiers,
    pub capslock: Capslock,
    // TODO: Can the other updates to `modifiers` be removed so that this is unnecessary?
    // capslock logic was done analog to modifiers
    pub last_modifiers_changed_event: Modifiers,
    pub last_capslock_changed_event: Capslock,

    pub(crate) compose_state: Option<xkbc::compose::State>,
    pub(crate) pre_edit_text: Option<String>,
    pub(crate) composing: bool,
    pub(crate) pre_key_char_down: Option<Keystroke>,
    pub(crate) cursor_handle: cursor::Handle,
    pub(crate) cursor_styles: HashMap<xproto::Window, CursorStyle>,
    pub(crate) cursor_cache: HashMap<CursorStyle, Option<xproto::Cursor>>,

    pointer_device_states: BTreeMap<xinput::DeviceId, PointerDeviceState>,

    pub(crate) common: LinuxCommon,
    pub(crate) clipboard: Clipboard,
    pub(crate) clipboard_item: Option<ClipboardItem>,
    pub(crate) xdnd_state: Xdnd,
}

#[derive(Clone)]
pub struct X11ClientStatePtr(pub Weak<RefCell<X11ClientState>>);

impl X11ClientStatePtr {
    fn get_client(&self) -> Option<X11Client> {
        self.0.upgrade().map(X11Client)
    }

    pub fn drop_window(&self, x_window: u32) {
        let Some(client) = self.get_client() else {
            return;
        };
        let mut state = client.0.borrow_mut();

        if let Some(window_ref) = state.windows.remove(&x_window) {
            if let Some(token) = window_ref.refresh_state.and_then(RefreshState::token) {
                state.loop_handle.remove(token);
            }
            state.unwatch(window_ref.ancestors);
        }
        if state.mouse_focused_window == Some(x_window) {
            state.mouse_focused_window = None;
        }
        if state.keyboard_focused_window == Some(x_window) {
            state.keyboard_focused_window = None;
        }
        state.key_proxies.retain(|_, w| *w != x_window);
        state.cursor_styles.remove(&x_window);

        if state.windows.is_empty() {
            state.common.signal.stop();
        }
    }

    pub fn update_ime_position(&self, bounds: Bounds<Pixels>) {
        let Some(client) = self.get_client() else {
            return;
        };
        let mut state = client.0.borrow_mut();
        if state.composing || state.ximc.is_none() {
            return;
        }

        let Some(mut ximc) = state.ximc.take() else {
            log::error!("bug: xim connection not set");
            return;
        };
        let Some(xim_handler) = state.xim_handler.take() else {
            log::error!("bug: xim handler not set");
            state.ximc = Some(ximc);
            return;
        };
        let scale_factor = state.window_scale_factor(xim_handler.window);
        let scaled_bounds = bounds.scale(scale_factor);
        let ic_attributes = ximc
            .build_ic_attributes()
            .push(
                xim::AttributeName::InputStyle,
                xim::InputStyle::PREEDIT_CALLBACKS,
            )
            .push(xim::AttributeName::ClientWindow, xim_handler.window)
            .push(xim::AttributeName::FocusWindow, xim_handler.window)
            .nested_list(xim::AttributeName::PreeditAttributes, |b| {
                b.push(
                    xim::AttributeName::SpotLocation,
                    xim::Point {
                        x: u32::from(scaled_bounds.origin.x + scaled_bounds.size.width) as i16,
                        y: u32::from(scaled_bounds.origin.y + scaled_bounds.size.height) as i16,
                    },
                );
            })
            .build();
        let _ = ximc
            .set_ic_values(xim_handler.im_id, xim_handler.ic_id, ic_attributes)
            .log_err();
        state.ximc = Some(ximc);
        state.xim_handler = Some(xim_handler);
    }
}

#[derive(Clone)]
pub(crate) struct X11Client(Rc<RefCell<X11ClientState>>);

/// BACKPLANE_GPUI_LOOPTRACE=1: the main loop's slow steps (a foreground task, a frame, an X batch over 50 ms) and each change of a window's
/// refresh loop, on stderr as `GPUI_LOOP {...}` (Backplane's stall hunt; not upstream).
pub(crate) fn loop_trace() -> bool { static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new(); *ON.get_or_init(|| std::env::var_os("BACKPLANE_GPUI_LOOPTRACE").is_some()) }
pub(crate) fn loop_note(what: &str, ms: f64) { if loop_trace() { let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis()); eprintln!("GPUI_LOOP {{\"what\":\"{what}\",\"ms\":{ms:.1},\"at_ms\":{t}}}"); } }

/// Backplane patch (PATCH.md): BACKPLANE_GPUI_HIDDEN_SLOW=0 turns off what is done for windows nobody can see: a window then stops only on
/// its own UnmapNotify or FullyObscured, as upstream's does, and one whose frame was unmapped draws as if it were seen.
fn hidden_slow() -> bool { static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new(); *ON.get_or_init(|| std::env::var_os("BACKPLANE_GPUI_HIDDEN_SLOW").is_none_or(|v| v != "0")) }

impl X11Client {
    pub(crate) fn new() -> anyhow::Result<Self> {
        // Device discovery and creation do not need an X window. Run them
        // alongside XKB, font discovery, and monitor/clipboard setup. The
        // surface still belongs to the main thread. A scoped worker cannot
        // outlive a failed X11 connection.
        let init = || BladeContext::new().context("Unable to init GPU context");
        #[cfg(target_os = "linux")]
        if BladeContext::may_retry_driver_discovery() {
            let gpu = init()?;
            return Self::connect(|| Ok(gpu));
        }
        std::thread::scope(|scope| {
            let gpu = std::thread::Builder::new()
                .name("gpui-vulkan-init".into())
                .spawn_scoped(scope, init);
            match gpu {
                Ok(worker) => Self::connect(|| {
                    worker.join().unwrap_or_else(|panic| std::panic::resume_unwind(panic))
                }),
                Err(_) => Self::connect(init),
            }
        })
    }

    fn connect(gpu: impl FnOnce() -> anyhow::Result<BladeContext>) -> anyhow::Result<Self> {
        let event_loop = EventLoop::try_new()?;

        let (xcb_connection, x_root_index) = XCBConnection::connect(None)?;
        xcb_connection.prefetch_extension_information(xkb::X11_EXTENSION_NAME)?;
        xcb_connection.prefetch_extension_information(randr::X11_EXTENSION_NAME)?;
        xcb_connection.prefetch_extension_information(render::X11_EXTENSION_NAME)?;
        xcb_connection.prefetch_extension_information(xinput::X11_EXTENSION_NAME)?;

        // Announce to X server that XInput up to 2.1 is supported. To increase this to 2.2 and
        // beyond, support for touch events would need to be added.
        let xinput_version = get_reply(
            || "XInput XiQueryVersion failed",
            xcb_connection.xinput_xi_query_version(2, 1),
        )?;
        assert!(
            xinput_version.major_version >= 2,
            "XInput version >= 2 required."
        );

        let pointer_device_states =
            current_pointer_device_states(&xcb_connection, &BTreeMap::new()).unwrap_or_default();

        let atoms = XcbAtoms::new(&xcb_connection)
            .context("Failed to get XCB atoms")?
            .reply()
            .context("Failed to get XCB atoms")?;

        let root = xcb_connection.setup().roots[0].root;
        let compositor_present = check_compositor_present(&xcb_connection, root);
        let gtk_frame_extents_supported =
            check_gtk_frame_extents_supported(&xcb_connection, &atoms, root);
        let client_side_decorations_supported = compositor_present && gtk_frame_extents_supported;
        log::info!(
            "x11: compositor present: {}, gtk_frame_extents_supported: {}",
            compositor_present,
            gtk_frame_extents_supported
        );

        let xkb = get_reply(
            || "Failed to initialize XKB extension",
            xcb_connection
                .xkb_use_extension(XKB_X11_MIN_MAJOR_XKB_VERSION, XKB_X11_MIN_MINOR_XKB_VERSION),
        )?;
        assert!(xkb.supported);

        let events = xkb::EventType::STATE_NOTIFY
            | xkb::EventType::MAP_NOTIFY
            | xkb::EventType::NEW_KEYBOARD_NOTIFY;
        let map_notify_parts = xkb::MapPart::KEY_TYPES
            | xkb::MapPart::KEY_SYMS
            | xkb::MapPart::MODIFIER_MAP
            | xkb::MapPart::EXPLICIT_COMPONENTS
            | xkb::MapPart::KEY_ACTIONS
            | xkb::MapPart::KEY_BEHAVIORS
            | xkb::MapPart::VIRTUAL_MODS
            | xkb::MapPart::VIRTUAL_MOD_MAP;
        check_reply(
            || "Failed to select XKB events",
            xcb_connection.xkb_select_events(
                xkb::ID::USE_CORE_KBD.into(),
                0u8.into(),
                events,
                map_notify_parts,
                map_notify_parts,
                &xkb::SelectEventsAux::new(),
            ),
        )?;

        let xkb_context = xkbc::Context::new(xkbc::CONTEXT_NO_FLAGS);
        let xkb_device_id = xkbc::x11::get_core_keyboard_device_id(&xcb_connection);
        let xkb_state = {
            let xkb_keymap = xkbc::x11::keymap_new_from_device(
                &xkb_context,
                &xcb_connection,
                xkb_device_id,
                xkbc::KEYMAP_COMPILE_NO_FLAGS,
            );
            xkbc::x11::state_new_from_device(&xkb_keymap, &xcb_connection, xkb_device_id)
        };
        let compose_state = get_xkb_compose_state(&xkb_context);
        let layout_idx = xkb_state.serialize_layout(STATE_LAYOUT_EFFECTIVE);
        let layout_name = xkb_state
            .get_keymap()
            .layout_get_name(layout_idx)
            .to_string();
        let keyboard_layout = LinuxKeyboardLayout::new(layout_name.into());

        let (common, main_receiver) = LinuxCommon::new(event_loop.get_signal());

        let handle = event_loop.handle();

        handle
            .insert_source(main_receiver, {
                let handle = handle.clone();
                move |event, _, _: &mut X11Client| {
                    if let calloop::channel::Event::Msg(runnable) = event {
                        // Insert the runnables as idle callbacks, so we make sure that user-input and X11
                        // events have higher priority and runnables are only worked off after the event
                        // callbacks.
                        handle.insert_idle(|_| {
                            let t = Instant::now();
                            runnable.run();
                            let ms = t.elapsed().as_secs_f64() * 1e3;
                            if ms > 50. { loop_note("task", ms) }
                        });
                    }
                }
            })
            .map_err(|err| {
                anyhow!("Failed to initialize event loop handling of foreground tasks: {err:?}")
            })?;

        let resource_database = x11rb::resource_manager::new_from_default(&xcb_connection)
            .context("Failed to create resource database")?;
        let scale_policy = init_scale_policy(&resource_database);
        let screen_root = xcb_connection.setup().roots[x_root_index].root;
        let randr_available = xcb_connection
            .randr_query_version(1, 6)
            .ok()
            .and_then(|c| c.reply().ok())
            .is_some();
        if randr_available {
            let _ = xcb_connection.randr_select_input(
                screen_root,
                randr::NotifyMask::SCREEN_CHANGE
                    | randr::NotifyMask::CRTC_CHANGE
                    | randr::NotifyMask::OUTPUT_CHANGE,
            );
        }
        let monitors = if randr_available {
            query_randr_monitors(&xcb_connection, x_root_index)
        } else {
            Vec::new()
        };
        let scale_factor = resolve_x11_window_scale(scale_policy, &monitors, None);
        if matches!(scale_policy, X11ScalePolicy::Randr) {
            log::info!(
                "Using per-window RandR scale factor (fallback: {}, monitors: {})",
                scale_factor,
                monitors.len()
            );
        }
        let cursor_handle = cursor::Handle::new(&xcb_connection, x_root_index, &resource_database)
            .context("Failed to initialize cursor theme handler")?
            .reply()
            .context("Failed to initialize cursor theme handler")?;

        let clipboard = Clipboard::new().context("Failed to initialize clipboard")?;

        let xcb_connection = Rc::new(xcb_connection);

        let ximc = X11rbClient::init(Rc::clone(&xcb_connection), x_root_index, None).ok();
        let xim_handler = if ximc.is_some() {
            Some(XimHandler::new())
        } else {
            None
        };

        // Safety: Safe if xcb::Connection always returns a valid fd
        let fd = unsafe { FdWrapper::new(Rc::clone(&xcb_connection)) };

        handle
            .insert_source(
                Generic::new_with_error::<EventHandlerError>(
                    fd,
                    calloop::Interest::READ,
                    calloop::Mode::Level,
                ),
                {
                    let xcb_connection = xcb_connection.clone();
                    move |_readiness, _, client| {
                        let t = Instant::now();
                        client.process_x11_events(&xcb_connection)?;
                        let ms = t.elapsed().as_secs_f64() * 1e3;
                        if ms > 50. { loop_note("x11", ms) }
                        Ok(calloop::PostAction::Continue)
                    }
                },
            )
            .map_err(|err| anyhow!("Failed to initialize X11 event source: {err:?}"))?;

        handle
            .insert_source(XDPEventSource::new(&common.background_executor), {
                move |event, _, client| match event {
                    XDPEvent::WindowAppearance(appearance) => {
                        client.with_common(|common| common.appearance = appearance);
                        for window in client.0.borrow_mut().windows.values_mut() {
                            window.window.set_appearance(appearance);
                        }
                    }
                    XDPEvent::CursorTheme(_) | XDPEvent::CursorSize(_) => {
                        // noop, X11 manages this for us.
                    }
                }
            })
            .map_err(|err| anyhow!("Failed to initialize XDP event source: {err:?}"))?;

        xcb_flush(&xcb_connection);

        let gpu_context = gpu()?;
        Ok(X11Client(Rc::new(RefCell::new(X11ClientState {
            modifiers: Modifiers::default(),
            capslock: Capslock::default(),
            last_modifiers_changed_event: Modifiers::default(),
            last_capslock_changed_event: Capslock::default(),
            event_loop: Some(event_loop),
            loop_handle: handle,
            common,
            last_click: Instant::now(),
            last_mouse_button: None,
            last_location: Point::new(px(0.0), px(0.0)),
            current_count: 0,
            gpu_context,
            scale_factor,
            scale_policy,
            randr_available,
            monitors,

            xkb_context,
            xcb_connection,
            xkb_device_id,
            client_side_decorations_supported,
            x_root_index,
            _resource_database: resource_database,
            atoms,
            windows: HashMap::default(),
            key_proxies: HashMap::default(),
            mouse_focused_window: None,
            keyboard_focused_window: None,
            xkb: xkb_state,
            keyboard_layout,
            ximc,
            xim_handler,

            compose_state,
            pre_edit_text: None,
            pre_key_char_down: None,
            composing: false,

            cursor_handle,
            cursor_styles: HashMap::default(),
            cursor_cache: HashMap::default(),

            pointer_device_states,

            clipboard,
            clipboard_item: None,
            xdnd_state: Xdnd::default(),
        }))))
    }

    /// Backplane patch (PATCH.md): a key read by a window's key proxy is the window's own
    fn from_key_proxy(&self, mut event: Event) -> Event {
        let state = self.0.borrow();
        let target = match &mut event {
            Event::KeyPress(e) => Some(&mut e.event),
            Event::KeyRelease(e) => Some(&mut e.event),
            _ => None,
        };
        if let Some(target) = target
            && let Some(&w) = state.key_proxies.get(target)
        {
            *target = w;
        }
        drop(state);
        event
    }

    pub fn process_x11_events(
        &self,
        xcb_connection: &XCBConnection,
    ) -> Result<(), EventHandlerError> {
        loop {
            let mut events = Vec::new();
            let mut windows_to_refresh = HashSet::new();

            let mut last_key_release = None;

            // event handlers for new keyboard / remapping refresh the state without using event
            // details, this deduplicates them.
            let mut last_keymap_change_event: Option<Event> = None;

            loop {
                match xcb_connection.poll_for_event() {
                    Ok(Some(event)) => {
                        let event = self.from_key_proxy(event);
                        self.0.borrow_mut().watch_visibility(&event);
                        match event {
                            Event::Expose(expose_event) => {
                                windows_to_refresh.insert(expose_event.window);
                            }
                            Event::KeyRelease(_) => {
                                if let Some(last_keymap_change_event) =
                                    last_keymap_change_event.take()
                                {
                                    if let Some(last_key_release) = last_key_release.take() {
                                        events.push(last_key_release);
                                    }
                                    events.push(last_keymap_change_event);
                                }

                                last_key_release = Some(event);
                            }
                            Event::KeyPress(key_press) => {
                                if let Some(last_keymap_change_event) =
                                    last_keymap_change_event.take()
                                {
                                    if let Some(last_key_release) = last_key_release.take() {
                                        events.push(last_key_release);
                                    }
                                    events.push(last_keymap_change_event);
                                }

                                if let Some(Event::KeyRelease(key_release)) =
                                    last_key_release.take()
                                {
                                    // We ignore that last KeyRelease if it's too close to this KeyPress,
                                    // suggesting that it's auto-generated by X11 as a key-repeat event.
                                    if key_release.detail != key_press.detail
                                        || key_press.time.saturating_sub(key_release.time) > 20
                                    {
                                        events.push(Event::KeyRelease(key_release));
                                    }
                                }
                                events.push(Event::KeyPress(key_press));
                            }
                            Event::XkbNewKeyboardNotify(_) | Event::XkbMapNotify(_) => {
                                if let Some(release_event) = last_key_release.take() {
                                    events.push(release_event);
                                }
                                last_keymap_change_event = Some(event);
                            }
                            Event::RandrScreenChangeNotify(_) | Event::RandrNotify(_) => {
                                if let Some(release_event) = last_key_release.take() {
                                    events.push(release_event);
                                }
                                // Collapse burst RandR notifications while preserving ordering
                                // relative to ConfigureNotify and other window events.
                                if !matches!(
                                    events.last(),
                                    Some(Event::RandrScreenChangeNotify(_) | Event::RandrNotify(_))
                                ) {
                                    events.push(event);
                                }
                            }
                            _ => {
                                if let Some(release_event) = last_key_release.take() {
                                    events.push(release_event);
                                }
                                events.push(event);
                            }
                        }
                    }
                    Ok(None) => {
                        break;
                    }
                    Err(err) => {
                        // Backplane: the X server is gone (its socket closed): nothing can be drawn or read again, and the event source
                        // stays readable, so this loop would log this line without end (23 GB in 15 min on a test display that was stopped).
                        // Leave as an X client does when its display goes away.
                        if matches!(err, x11rb::errors::ConnectionError::IoError(_)) {
                            eprintln!("Backplane: the display's connection was lost ({err:?}); quitting");
                            std::process::exit(1);
                        }
                        let err = handle_connection_error(err);
                        log::warn!("error while polling for X11 events: {err:?}");
                        break;
                    }
                }
            }

            if let Some(release_event) = last_key_release.take() {
                events.push(release_event);
            }
            if let Some(keymap_change_event) = last_keymap_change_event.take() {
                events.push(keymap_change_event);
            }

            if events.is_empty() && windows_to_refresh.is_empty() {
                break;
            }

            for window in windows_to_refresh.into_iter() {
                let mut state = self.0.borrow_mut();
                if let Some(window) = state.windows.get_mut(&window) {
                    window.expose_event_received = true;
                }
            }

            for event in events.into_iter() {
                let mut state = self.0.borrow_mut();
                if !state.has_xim() {
                    drop(state);
                    self.handle_event(event);
                    continue;
                }

                let Some((mut ximc, mut xim_handler)) = state.take_xim() else {
                    continue;
                };
                let xim_connected = xim_handler.connected;
                drop(state);

                let xim_filtered = ximc.filter_event(&event, &mut xim_handler);
                let xim_callback_event = xim_handler.last_callback_event.take();

                let mut state = self.0.borrow_mut();
                state.restore_xim(ximc, xim_handler);
                drop(state);

                if let Some(event) = xim_callback_event {
                    self.handle_xim_callback_event(event);
                }

                match xim_filtered {
                    Ok(handled) => {
                        if handled {
                            continue;
                        }
                        if xim_connected && !self.keeps_from_ime(&event) {
                            self.xim_handle_event(event);
                        } else {
                            self.handle_event(event);
                        }
                    }
                    Err(err) => {
                        // this might happen when xim server crashes on one of the events
                        // we do lose 1-2 keys when crash happens since there is no reliable way to get that info
                        // luckily, x11 sends us window not found error when xim server crashes upon further key press
                        // hence we fall back to handle_event
                        log::error!("XIMClientError: {}", err);
                        let mut state = self.0.borrow_mut();
                        state.take_xim();
                        drop(state);
                        self.handle_event(event);
                    }
                }
            }
        }
        Ok(())
    }

    pub fn enable_ime(&self) {
        let mut state = self.0.borrow_mut();
        if !state.has_xim() {
            return;
        }

        let Some((mut ximc, mut xim_handler)) = state.take_xim() else {
            return;
        };
        let mut ic_attributes = ximc
            .build_ic_attributes()
            .push(AttributeName::InputStyle, InputStyle::PREEDIT_CALLBACKS)
            .push(AttributeName::ClientWindow, xim_handler.window)
            .push(AttributeName::FocusWindow, xim_handler.window);

        let window_id = state.keyboard_focused_window;
        drop(state);
        if let Some(window_id) = window_id {
            let Some(window) = self.get_window(window_id) else {
                log::error!("Failed to get window for IME positioning");
                let mut state = self.0.borrow_mut();
                state.ximc = Some(ximc);
                state.xim_handler = Some(xim_handler);
                return;
            };
            if let Some(scaled_area) = window.get_ime_area() {
                ic_attributes =
                    ic_attributes.nested_list(xim::AttributeName::PreeditAttributes, |b| {
                        b.push(
                            xim::AttributeName::SpotLocation,
                            xim::Point {
                                x: u32::from(scaled_area.origin.x + scaled_area.size.width) as i16,
                                y: u32::from(scaled_area.origin.y + scaled_area.size.height) as i16,
                            },
                        );
                    });
            }
        }
        ximc.create_ic(xim_handler.im_id, ic_attributes.build())
            .ok();
        let mut state = self.0.borrow_mut();
        state.restore_xim(ximc, xim_handler);
    }

    pub fn reset_ime(&self) {
        let mut state = self.0.borrow_mut();
        state.composing = false;
        if let Some(mut ximc) = state.ximc.take() {
            if let Some(xim_handler) = state.xim_handler.as_ref() {
                ximc.reset_ic(xim_handler.im_id, xim_handler.ic_id).ok();
            } else {
                log::error!("bug: xim handler not set in reset_ime");
            }
            state.ximc = Some(ximc);
        }
    }

    fn get_window(&self, win: xproto::Window) -> Option<X11WindowStatePtr> {
        let state = self.0.borrow();
        state
            .windows
            .get(&win)
            .filter(|window_reference| !window_reference.window.state.borrow().destroyed)
            .map(|window_reference| window_reference.window.clone())
    }

    fn resolve_window_scale_for_rect(
        &self,
        x_window: xproto::Window,
        width: u32,
        height: u32,
    ) -> Option<(X11Rect, f32)> {
        let (scale_policy, xcb_connection, x_root_index, window_root, window_screen_index) = {
            let state = self.0.borrow();
            if !state.randr_available || !matches!(state.scale_policy, X11ScalePolicy::Randr) {
                return None;
            }
            let win_ref = state.windows.get(&x_window)?;
            let win_state = win_ref.window.state.borrow();
            if win_state.destroyed {
                return None;
            }
            (
                state.scale_policy,
                state.xcb_connection.clone(),
                state.x_root_index,
                win_state.x_root_window,
                win_state.x_screen_index,
            )
        };

        let translated = xcb_connection
            .translate_coordinates(x_window, window_root, 0, 0)
            .ok()?
            .reply()
            .ok()?;
        let root_rect = X11Rect {
            x: i32::from(translated.dst_x),
            y: i32::from(translated.dst_y),
            width,
            height,
        };

        let scale = if window_screen_index == x_root_index {
            let mut state = self.0.borrow_mut();
            if state.monitors.is_empty() || !any_x11_monitor_overlaps(&state.monitors, root_rect) {
                let refreshed = query_randr_monitors(&xcb_connection, x_root_index);
                if !refreshed.is_empty() {
                    state.monitors = refreshed;
                    state.scale_factor =
                        resolve_x11_window_scale(state.scale_policy, &state.monitors, None);
                }
            }
            resolve_x11_window_scale(scale_policy, &state.monitors, Some(root_rect))
        } else {
            let monitors = query_randr_monitors(&xcb_connection, window_screen_index);
            resolve_x11_window_scale(scale_policy, &monitors, Some(root_rect))
        };

        Some((root_rect, scale))
    }

    fn sync_window_scale(&self, x_window: xproto::Window) {
        let (xcb_connection, is_randr) = {
            let state = self.0.borrow();
            (
                state.xcb_connection.clone(),
                state.randr_available && matches!(state.scale_policy, X11ScalePolicy::Randr),
            )
        };
        if !is_randr {
            return;
        }
        let Some(window) = self.get_window(x_window) else {
            return;
        };
        let Ok(geom_cookie) = xcb_connection.get_geometry(x_window) else {
            return;
        };
        let Ok(geom) = geom_cookie.reply() else {
            return;
        };
        if let Some((_, scale)) = self.resolve_window_scale_for_rect(
            x_window,
            u32::from(geom.width),
            u32::from(geom.height),
        ) {
            window
                .set_scale_factor(scale)
                .context("X11: Failed to update window scale factor")
                .log_err();
        }
    }

    fn refresh_monitors_and_window_scales(&self) {
        let (window_ids, is_randr) = {
            let mut state = self.0.borrow_mut();
            if !state.randr_available {
                return;
            }
            state.monitors = query_randr_monitors(&state.xcb_connection, state.x_root_index);
            state.scale_factor =
                resolve_x11_window_scale(state.scale_policy, &state.monitors, None);
            let is_randr = matches!(state.scale_policy, X11ScalePolicy::Randr);
            let window_ids: Vec<xproto::Window> = if is_randr {
                state.windows.keys().copied().collect()
            } else {
                Vec::new()
            };
            (window_ids, is_randr)
        };
        if is_randr {
            for x_window in window_ids {
                self.sync_window_scale(x_window);
            }
        }
    }

    /// One turn of a window's refresh loop: its frame, if it wants one, and the X events that came meanwhile.
    fn refresh_window(&self, x_window: xproto::Window) {
        let mut state = self.0.borrow_mut();
        let xcb_connection = state.xcb_connection.clone();
        let window = state.windows.get_mut(&x_window).map(|window_ref| {
            (
                window_ref.window.clone(),
                std::mem::take(&mut window_ref.expose_event_received),
            )
        });
        drop(state);
        if let Some((window, expose_event_received)) = window {
            let t = Instant::now();
            window.refresh(RequestFrameOptions {
                require_presentation: expose_event_received,
                force_render: false,
            });
            let ms = t.elapsed().as_secs_f64() * 1e3;
            if ms > 50. { loop_note("frame", ms) }
        }
        self.process_x11_events(&xcb_connection).log_err();
    }

    /// Backplane patch (PATCH.md): an X request answered anywhere on the main thread reads the events that came before its answer into
    /// the connection's queue, where the socket no longer wakes the loop for them. A window's refresh loop reads them within a frame. A
    /// window without one (hidden, or not mapped yet) may be waiting for the very event that starts it, so then the queue is read after
    /// every turn of the main loop.
    fn read_queued_events(&self) {
        let xcb_connection = self.0.borrow().xcb_connection.clone();
        self.process_x11_events(&xcb_connection).log_err();
    }

    fn handle_event(&self, event: Event) -> Option<()> {
        match event {
            // whether the window can be seen: `watch_visibility`, for every event as it is read
            Event::MapNotify(event) => {
                self.sync_window_scale(event.window);
            }
            Event::ReparentNotify(event) => {
                self.sync_window_scale(event.window);
            }
            Event::RandrScreenChangeNotify(_) | Event::RandrNotify(_) => {
                self.refresh_monitors_and_window_scales();
            }
            Event::ClientMessage(event) => {
                let window = self.get_window(event.window)?;
                let [atom, arg1, arg2, arg3, arg4] = event.data.as_data32();
                let mut state = self.0.borrow_mut();

                if atom == state.atoms.WM_DELETE_WINDOW {
                    // window "x" button clicked by user
                    if window.should_close() {
                        // Rest of the close logic is handled in drop_window()
                        window.close();
                    }
                } else if atom == state.atoms._NET_WM_SYNC_REQUEST {
                    window.state.borrow_mut().last_sync_counter =
                        Some(x11rb::protocol::sync::Int64 {
                            lo: arg2,
                            hi: arg3 as i32,
                        })
                }

                if event.type_ == state.atoms.XdndEnter {
                    state.xdnd_state.other_window = atom;
                    if (arg1 & 0x1) == 0x1 {
                        state.xdnd_state.drag_type = xdnd_get_supported_atom(
                            &state.xcb_connection,
                            &state.atoms,
                            state.xdnd_state.other_window,
                        );
                    } else {
                        if let Some(atom) = [arg2, arg3, arg4]
                            .into_iter()
                            .find(|atom| xdnd_is_atom_supported(*atom, &state.atoms))
                        {
                            state.xdnd_state.drag_type = atom;
                        }
                    }
                } else if event.type_ == state.atoms.XdndLeave {
                    let position = state.xdnd_state.position;
                    drop(state);
                    window
                        .handle_input(PlatformInput::FileDrop(FileDropEvent::Pending { position }));
                    window.handle_input(PlatformInput::FileDrop(FileDropEvent::Exited {}));
                    self.0.borrow_mut().xdnd_state = Xdnd::default();
                } else if event.type_ == state.atoms.XdndPosition {
                    // Backplane: the position the message carries (root coordinates, data.l[2] = x << 16 | y), in the window's logical
                    // pixels. Asking the server for the pointer (as gpui did) is stale while a Wayland client drags into an Xwayland window:
                    // the X pointer does not follow that drag, so the drop landed where the pointer last was, often outside every element.
                    let root = state.xcb_connection.setup().roots[state.x_root_index].root;
                    let (rx, ry) = ((arg2 >> 16) as i16, (arg2 & 0xffff) as i16);
                    if let Ok(t) = get_reply(
                        || "Failed to translate the drag position",
                        state.xcb_connection.translate_coordinates(root, event.window, rx, ry),
                    ) {
                        let scale_factor = window.scale_factor();
                        state.xdnd_state.position = Point::new(
                            Pixels(t.dst_x as f32 / scale_factor),
                            Pixels(t.dst_y as f32 / scale_factor),
                        );
                    }
                    if !state.xdnd_state.retrieved && !state.xdnd_state.requested {
                        state.xdnd_state.requested = true;
                        check_reply(
                            || "Failed to convert selection for drag and drop",
                            state.xcb_connection.convert_selection(
                                event.window,
                                state.atoms.XdndSelection,
                                state.xdnd_state.drag_type,
                                state.atoms.XDND_DATA,
                                arg3,
                            ),
                        )
                        .log_err();
                    }
                    xdnd_send_status(
                        &state.xcb_connection,
                        &state.atoms,
                        event.window,
                        state.xdnd_state.other_window,
                        arg4,
                    );
                    let position = state.xdnd_state.position;
                    drop(state);
                    window
                        .handle_input(PlatformInput::FileDrop(FileDropEvent::Pending { position }));
                } else if event.type_ == state.atoms.XdndDrop {
                    if !state.xdnd_state.retrieved {
                        // Backplane: the data has not come yet (or was never asked for): the drop waits for it (SelectionNotify),
                        // and Finished is sent once it is read, so the source keeps it until then
                        state.xdnd_state.dropped = true;
                        if !state.xdnd_state.requested {
                            state.xdnd_state.requested = true;
                            check_reply(
                                || "Failed to convert selection for drag and drop",
                                state.xcb_connection.convert_selection(
                                    event.window,
                                    state.atoms.XdndSelection,
                                    state.xdnd_state.drag_type,
                                    state.atoms.XDND_DATA,
                                    arg2,
                                ),
                            )
                            .log_err();
                        }
                        return Some(());
                    }
                    xdnd_send_finished(
                        &state.xcb_connection,
                        &state.atoms,
                        event.window,
                        state.xdnd_state.other_window,
                    );
                    let position = state.xdnd_state.position;
                    drop(state);
                    window
                        .handle_input(PlatformInput::FileDrop(FileDropEvent::Submit { position }));
                    self.0.borrow_mut().xdnd_state = Xdnd::default();
                }
            }
            Event::SelectionNotify(event) => {
                let window = self.get_window(event.requestor)?;
                let mut state = self.0.borrow_mut();
                if event.property == x11rb::NONE && state.xdnd_state.dropped {
                    // Backplane: the source could not give the data for a drop that waited for it: end the drag, nothing dropped
                    xdnd_send_finished(&state.xcb_connection, &state.atoms, event.requestor, state.xdnd_state.other_window);
                    state.xdnd_state = Xdnd::default();
                    drop(state);
                    window.handle_input(PlatformInput::FileDrop(FileDropEvent::Exited {}));
                    return Some(());
                }
                let reply = get_reply(
                    || "Failed to get XDND_DATA",
                    state.xcb_connection.get_property(
                        false,
                        event.requestor,
                        state.atoms.XDND_DATA,
                        AtomEnum::ANY,
                        0,
                        1024,
                    ),
                )
                .log_err();
                let Some(reply) = reply else {
                    return Some(());
                };
                if let Ok(file_list) = str::from_utf8(&reply.value) {
                    let paths: SmallVec<[_; 2]> = file_list
                        .lines()
                        .filter_map(|path| Url::parse(path).log_err())
                        .filter_map(|url| url.to_file_path().log_err())
                        .collect();
                    let position = state.xdnd_state.position;
                    let input = PlatformInput::FileDrop(FileDropEvent::Entered {
                        position,
                        paths: crate::ExternalPaths(paths),
                    });
                    let dropped = state.xdnd_state.dropped;
                    if dropped {
                        xdnd_send_finished(
                            &state.xcb_connection,
                            &state.atoms,
                            event.requestor,
                            state.xdnd_state.other_window,
                        );
                    }
                    drop(state);
                    window.handle_input(input);
                    if dropped {
                        // the drop that waited for this data
                        window.handle_input(PlatformInput::FileDrop(FileDropEvent::Submit { position }));
                        self.0.borrow_mut().xdnd_state = Xdnd::default();
                    } else {
                        self.0.borrow_mut().xdnd_state.retrieved = true;
                    }
                }
            }
            Event::ConfigureNotify(event) => {
                let window = self.get_window(event.window)?;
                let resolved = self.resolve_window_scale_for_rect(
                    event.window,
                    u32::from(event.width),
                    u32::from(event.height),
                );
                let (origin_x, origin_y, scale_factor) = match resolved {
                    Some((root_rect, scale)) => (root_rect.x, root_rect.y, Some(scale)),
                    None => (event.x.into(), event.y.into(), None),
                };
                let bounds = Bounds {
                    origin: Point {
                        x: origin_x,
                        y: origin_y,
                    },
                    size: Size {
                        width: event.width.into(),
                        height: event.height.into(),
                    },
                };
                window
                    .set_bounds(bounds, scale_factor)
                    .context("X11: Failed to set window bounds")
                    .log_err();
            }
            Event::PropertyNotify(event) => {
                let window = self.get_window(event.window)?;
                window
                    .property_notify(event)
                    .context("X11: Failed to handle property notify")
                    .log_err();
            }
            Event::FocusIn(event) => {
                // Backplane: i3 can move focus from our proxy to an ancestor
                // while switching workspaces. The resulting FocusOut(Virtual)
                // is followed by FocusIn(Pointer) under the stationary mouse.
                // Only treat the pointer as focus in X's PointerRoot mode.
                if event.detail == xproto::NotifyDetail::POINTER {
                    let state = self.0.borrow();
                    let focus = state.xcb_connection.get_input_focus().ok()?.reply().ok()?.focus;
                    if focus != u32::from(xproto::InputFocus::POINTER_ROOT) {
                        return None;
                    }
                }
                let window = self.get_window(event.event)?;
                window.set_active(true);
                let mut state = self.0.borrow_mut();
                state.keyboard_focused_window = Some(event.event);
                if let Some(handler) = state.xim_handler.as_mut() {
                    handler.window = event.event;
                }
                drop(state);
                self.enable_ime();
            }
            // Backplane patch: the keyboard going to a child window of ours (the Browser tab's Chromium, the window's key proxy) leaves this window the active one
            Event::FocusOut(event) if event.detail == xproto::NotifyDetail::INFERIOR => {}
            Event::FocusOut(event) => {
                let window = self.get_window(event.event)?;
                window.set_active(false);
                let mut state = self.0.borrow_mut();
                state.keyboard_focused_window = None;
                if let Some(compose_state) = state.compose_state.as_mut() {
                    compose_state.reset();
                }
                state.pre_edit_text.take();
                drop(state);
                self.reset_ime();
                window.handle_ime_delete();
            }
            Event::XkbNewKeyboardNotify(_) | Event::XkbMapNotify(_) => {
                let mut state = self.0.borrow_mut();
                let xkb_state = {
                    let xkb_keymap = xkbc::x11::keymap_new_from_device(
                        &state.xkb_context,
                        &state.xcb_connection,
                        state.xkb_device_id,
                        xkbc::KEYMAP_COMPILE_NO_FLAGS,
                    );
                    xkbc::x11::state_new_from_device(
                        &xkb_keymap,
                        &state.xcb_connection,
                        state.xkb_device_id,
                    )
                };
                state.xkb = xkb_state;
                drop(state);
                self.handle_keyboard_layout_change();
            }
            Event::XkbStateNotify(event) => {
                let mut state = self.0.borrow_mut();
                let old_layout = state.xkb.serialize_layout(STATE_LAYOUT_EFFECTIVE);
                let new_layout = u32::from(event.group);
                state.xkb.update_mask(
                    event.base_mods.into(),
                    event.latched_mods.into(),
                    event.locked_mods.into(),
                    event.base_group as u32,
                    event.latched_group as u32,
                    event.locked_group.into(),
                );
                let modifiers = Modifiers::from_xkb(&state.xkb);
                let capslock = Capslock::from_xkb(&state.xkb);
                if state.last_modifiers_changed_event == modifiers
                    && state.last_capslock_changed_event == capslock
                {
                    drop(state);
                } else {
                    let focused_window_id = state.keyboard_focused_window?;
                    state.modifiers = modifiers;
                    state.last_modifiers_changed_event = modifiers;
                    state.capslock = capslock;
                    state.last_capslock_changed_event = capslock;
                    drop(state);

                    let focused_window = self.get_window(focused_window_id)?;
                    focused_window.handle_input(PlatformInput::ModifiersChanged(
                        ModifiersChangedEvent {
                            modifiers,
                            capslock,
                        },
                    ));
                }

                if new_layout != old_layout {
                    self.handle_keyboard_layout_change();
                }
            }
            Event::KeyPress(event) => {
                let window = self.get_window(event.event)?;
                let mut state = self.0.borrow_mut();

                let modifiers = modifiers_from_state(event.state);
                state.modifiers = modifiers;
                state.pre_key_char_down.take();
                let keystroke = {
                    let code = event.detail.into();
                    let mut keystroke = crate::Keystroke::from_xkb(&state.xkb, modifiers, code);
                    let keysym = state.xkb.key_get_one_sym(code);

                    if keysym.is_modifier_key() {
                        return Some(());
                    }

                    // should be called after key_get_one_sym
                    state.xkb.update_key(code, xkbc::KeyDirection::Down);

                    if let Some(mut compose_state) = state.compose_state.take() {
                        compose_state.feed(keysym);
                        match compose_state.status() {
                            xkbc::Status::Composed => {
                                state.pre_edit_text.take();
                                keystroke.key_char = compose_state.utf8();
                                if let Some(keysym) = compose_state.keysym() {
                                    keystroke.key = xkbc::keysym_get_name(keysym);
                                }
                            }
                            xkbc::Status::Composing => {
                                keystroke.key_char = None;
                                state.pre_edit_text = compose_state
                                    .utf8()
                                    .or(crate::Keystroke::underlying_dead_key(keysym));
                                let pre_edit =
                                    state.pre_edit_text.clone().unwrap_or(String::default());
                                drop(state);
                                window.handle_ime_preedit(pre_edit);
                                state = self.0.borrow_mut();
                            }
                            xkbc::Status::Cancelled => {
                                let pre_edit = state.pre_edit_text.take();
                                drop(state);
                                if let Some(pre_edit) = pre_edit {
                                    window.handle_ime_commit(pre_edit);
                                }
                                if let Some(current_key) = Keystroke::underlying_dead_key(keysym) {
                                    window.handle_ime_preedit(current_key);
                                }
                                state = self.0.borrow_mut();
                                compose_state.feed(keysym);
                            }
                            _ => {}
                        }
                        state.compose_state = Some(compose_state);
                    }
                    keystroke
                };
                drop(state);
                window.handle_input(PlatformInput::KeyDown(crate::KeyDownEvent {
                    keystroke,
                    is_held: false,
                }));
            }
            Event::KeyRelease(event) => {
                let window = self.get_window(event.event)?;
                let mut state = self.0.borrow_mut();

                let modifiers = modifiers_from_state(event.state);
                state.modifiers = modifiers;

                let keystroke = {
                    let code = event.detail.into();
                    let keystroke = crate::Keystroke::from_xkb(&state.xkb, modifiers, code);
                    let keysym = state.xkb.key_get_one_sym(code);

                    if keysym.is_modifier_key() {
                        return Some(());
                    }

                    // should be called after key_get_one_sym
                    state.xkb.update_key(code, xkbc::KeyDirection::Up);

                    keystroke
                };
                drop(state);
                window.handle_input(PlatformInput::KeyUp(crate::KeyUpEvent { keystroke }));
            }
            Event::XinputButtonPress(event) => {
                let window = self.get_window(event.event)?;
                let mut state = self.0.borrow_mut();

                let modifiers = modifiers_from_xinput_info(event.mods);
                state.modifiers = modifiers;

                let scale_factor = window.scale_factor();
                let position = point(
                    px(event.event_x as f32 / u16::MAX as f32 / scale_factor),
                    px(event.event_y as f32 / u16::MAX as f32 / scale_factor),
                );

                if state.composing && state.ximc.is_some() {
                    drop(state);
                    self.reset_ime();
                    window.handle_ime_unmark();
                    state = self.0.borrow_mut();
                } else if let Some(text) = state.pre_edit_text.take() {
                    if let Some(compose_state) = state.compose_state.as_mut() {
                        compose_state.reset();
                    }
                    drop(state);
                    window.handle_ime_commit(text);
                    state = self.0.borrow_mut();
                }
                match button_or_scroll_from_event_detail(event.detail) {
                    Some(ButtonOrScroll::Button(button)) => {
                        let click_elapsed = state.last_click.elapsed();
                        if click_elapsed < DOUBLE_CLICK_INTERVAL
                            && state
                                .last_mouse_button
                                .is_some_and(|prev_button| prev_button == button)
                            && is_within_click_distance(state.last_location, position)
                        {
                            state.current_count += 1;
                        } else {
                            state.current_count = 1;
                        }

                        state.last_click = Instant::now();
                        state.last_mouse_button = Some(button);
                        state.last_location = position;
                        let current_count = state.current_count;

                        drop(state);
                        window.handle_input(PlatformInput::MouseDown(crate::MouseDownEvent {
                            button,
                            position,
                            modifiers,
                            click_count: current_count,
                            first_mouse: false,
                        }));
                    }
                    Some(ButtonOrScroll::Scroll(direction)) => {
                        drop(state);
                        // Emulated scroll button presses are sent simultaneously with smooth scrolling XinputMotion events.
                        // Since handling those events does the scrolling, they are skipped here.
                        if !event
                            .flags
                            .contains(xinput::PointerEventFlags::POINTER_EMULATED)
                        {
                            let scroll_delta = match direction {
                                ScrollDirection::Up => Point::new(0.0, SCROLL_LINES),
                                ScrollDirection::Down => Point::new(0.0, -SCROLL_LINES),
                                ScrollDirection::Left => Point::new(SCROLL_LINES, 0.0),
                                ScrollDirection::Right => Point::new(-SCROLL_LINES, 0.0),
                            };
                            window.handle_input(PlatformInput::ScrollWheel(
                                make_scroll_wheel_event(position, scroll_delta, modifiers),
                            ));
                        }
                    }
                    None => {
                        log::error!("Unknown x11 button: {}", event.detail);
                    }
                }
            }
            Event::XinputButtonRelease(event) => {
                let window = self.get_window(event.event)?;
                let mut state = self.0.borrow_mut();
                let modifiers = modifiers_from_xinput_info(event.mods);
                state.modifiers = modifiers;

                let scale_factor = window.scale_factor();
                let position = point(
                    px(event.event_x as f32 / u16::MAX as f32 / scale_factor),
                    px(event.event_y as f32 / u16::MAX as f32 / scale_factor),
                );
                match button_or_scroll_from_event_detail(event.detail) {
                    Some(ButtonOrScroll::Button(button)) => {
                        let click_count = state.current_count;
                        drop(state);
                        window.handle_input(PlatformInput::MouseUp(crate::MouseUpEvent {
                            button,
                            position,
                            modifiers,
                            click_count,
                        }));
                    }
                    Some(ButtonOrScroll::Scroll(_)) => {}
                    None => {}
                }
            }
            Event::XinputMotion(event) => {
                let window = self.get_window(event.event)?;
                let mut state = self.0.borrow_mut();
                let pressed_button = pressed_button_from_mask(event.button_mask[0]);
                let scale_factor = window.scale_factor();
                let position = point(
                    px(event.event_x as f32 / u16::MAX as f32 / scale_factor),
                    px(event.event_y as f32 / u16::MAX as f32 / scale_factor),
                );
                let modifiers = modifiers_from_xinput_info(event.mods);
                state.modifiers = modifiers;
                drop(state);

                if event.valuator_mask[0] & 3 != 0 {
                    window.handle_input(PlatformInput::MouseMove(crate::MouseMoveEvent {
                        position,
                        pressed_button,
                        modifiers,
                    }));
                }

                state = self.0.borrow_mut();
                if let Some(mut pointer) = state.pointer_device_states.get_mut(&event.sourceid) {
                    let scroll_delta = get_scroll_delta_and_update_state(pointer, &event);
                    drop(state);
                    if let Some(scroll_delta) = scroll_delta {
                        window.handle_input(PlatformInput::ScrollWheel(make_scroll_wheel_event(
                            position,
                            scroll_delta,
                            modifiers,
                        )));
                    }
                }
            }
            Event::XinputEnter(event) if event.mode == xinput::NotifyMode::NORMAL => {
                let window = self.get_window(event.event)?;
                window.set_hovered(true);
                let mut state = self.0.borrow_mut();
                state.mouse_focused_window = Some(event.event);
            }
            Event::XinputLeave(event) if event.mode == xinput::NotifyMode::NORMAL => {
                let mut state = self.0.borrow_mut();

                // Set last scroll values to `None` so that a large delta isn't created if scrolling is done outside the window (the valuator is global)
                reset_all_pointer_device_scroll_positions(&mut state.pointer_device_states);
                state.mouse_focused_window = None;
                let pressed_button = pressed_button_from_mask(event.buttons[0]);
                let scale_factor = state.window_scale_factor(event.event);
                let position = point(
                    px(event.event_x as f32 / u16::MAX as f32 / scale_factor),
                    px(event.event_y as f32 / u16::MAX as f32 / scale_factor),
                );
                let modifiers = modifiers_from_xinput_info(event.mods);
                state.modifiers = modifiers;
                drop(state);

                let window = self.get_window(event.event)?;
                window.handle_input(PlatformInput::MouseExited(crate::MouseExitEvent {
                    pressed_button,
                    position,
                    modifiers,
                }));
                window.set_hovered(false);
            }
            Event::XinputHierarchy(event) => {
                let mut state = self.0.borrow_mut();
                // Temporarily use `state.pointer_device_states` to only store pointers that still have valid scroll values.
                // Any change to a device invalidates its scroll values.
                for info in event.infos {
                    if is_pointer_device(info.type_) {
                        state.pointer_device_states.remove(&info.deviceid);
                    }
                }
                if let Some(pointer_device_states) = current_pointer_device_states(
                    &state.xcb_connection,
                    &state.pointer_device_states,
                ) {
                    state.pointer_device_states = pointer_device_states;
                }
            }
            Event::XinputDeviceChanged(event) => {
                let mut state = self.0.borrow_mut();
                if let Some(mut pointer) = state.pointer_device_states.get_mut(&event.sourceid) {
                    reset_pointer_device_scroll_positions(pointer);
                }
            }
            _ => {}
        };

        Some(())
    }

    fn handle_xim_callback_event(&self, event: XimCallbackEvent) {
        match event {
            XimCallbackEvent::XimXEvent(event) => {
                self.handle_event(event);
            }
            XimCallbackEvent::XimCommitEvent(window, text) => {
                self.xim_handle_commit(window, text);
            }
            XimCallbackEvent::XimPreeditEvent(window, text) => {
                self.xim_handle_preedit(window, text);
            }
        };
    }

    /// Backplane patch (PATCH.md): IBus begins its Unicode code entry on Ctrl+Shift+U and never gives the key back,
    /// so a binding on it did not run. The key stays ours where it is bound, unless a text is being composed.
    /// Only this chord: a key that skips the input method can overtake text still on its way back from it.
    fn keeps_from_ime(&self, event: &Event) -> bool {
        let Event::KeyPress(event) = event else {
            return false;
        };
        let modifiers = modifiers_from_state(event.state);
        if modifiers != Modifiers::control_shift() {
            return false;
        }
        let state = self.0.borrow();
        if state.composing {
            return false;
        }
        let keystroke = Keystroke::from_xkb(&state.xkb, modifiers, event.detail.into());
        drop(state);
        keystroke.key == "u"
            && self
                .get_window(event.event)
                .is_some_and(|window| window.is_shortcut(&keystroke))
    }

    fn xim_handle_event(&self, event: Event) -> Option<()> {
        match event {
            Event::KeyPress(event) | Event::KeyRelease(event) => {
                let mut state = self.0.borrow_mut();
                state.pre_key_char_down = Some(Keystroke::from_xkb(
                    &state.xkb,
                    state.modifiers,
                    event.detail.into(),
                ));
                let (mut ximc, mut xim_handler) = state.take_xim()?;
                drop(state);
                xim_handler.window = event.event;
                ximc.forward_event(
                    xim_handler.im_id,
                    xim_handler.ic_id,
                    xim::ForwardEventFlag::empty(),
                    &event,
                )
                .context("X11: Failed to forward XIM event")
                .log_err();
                let mut state = self.0.borrow_mut();
                state.restore_xim(ximc, xim_handler);
                drop(state);
            }
            event => {
                self.handle_event(event);
            }
        }
        Some(())
    }

    fn xim_handle_commit(&self, window: xproto::Window, text: String) -> Option<()> {
        let Some(window) = self.get_window(window) else {
            log::error!("bug: Failed to get window for XIM commit");
            return None;
        };
        let mut state = self.0.borrow_mut();
        state.composing = false;
        drop(state);
        window.handle_ime_commit(text);
        Some(())
    }

    fn xim_handle_preedit(&self, window: xproto::Window, text: String) -> Option<()> {
        let Some(window) = self.get_window(window) else {
            log::error!("bug: Failed to get window for XIM preedit");
            return None;
        };

        let mut state = self.0.borrow_mut();
        let (mut ximc, mut xim_handler) = state.take_xim()?;
        state.composing = !text.is_empty();
        drop(state);
        window.handle_ime_preedit(text);

        if let Some(scaled_area) = window.get_ime_area() {
            let ic_attributes = ximc
                .build_ic_attributes()
                .push(
                    xim::AttributeName::InputStyle,
                    xim::InputStyle::PREEDIT_CALLBACKS,
                )
                .push(xim::AttributeName::ClientWindow, xim_handler.window)
                .push(xim::AttributeName::FocusWindow, xim_handler.window)
                .nested_list(xim::AttributeName::PreeditAttributes, |b| {
                    b.push(
                        xim::AttributeName::SpotLocation,
                        xim::Point {
                            x: u32::from(scaled_area.origin.x + scaled_area.size.width) as i16,
                            y: u32::from(scaled_area.origin.y + scaled_area.size.height) as i16,
                        },
                    );
                })
                .build();
            ximc.set_ic_values(xim_handler.im_id, xim_handler.ic_id, ic_attributes)
                .ok();
        }
        let mut state = self.0.borrow_mut();
        state.restore_xim(ximc, xim_handler);
        drop(state);
        Some(())
    }

    fn handle_keyboard_layout_change(&self) {
        let mut state = self.0.borrow_mut();
        let layout_idx = state.xkb.serialize_layout(STATE_LAYOUT_EFFECTIVE);
        let keymap = state.xkb.get_keymap();
        let layout_name = keymap.layout_get_name(layout_idx);
        if layout_name != state.keyboard_layout.name() {
            state.keyboard_layout = LinuxKeyboardLayout::new(layout_name.to_string().into());
            if let Some(mut callback) = state.common.callbacks.keyboard_layout_change.take() {
                drop(state);
                callback();
                state = self.0.borrow_mut();
                state.common.callbacks.keyboard_layout_change = Some(callback);
            }
        }
    }
}

impl LinuxClient for X11Client {
    fn compositor_name(&self) -> &'static str {
        "X11"
    }

    fn with_common<R>(&self, f: impl FnOnce(&mut LinuxCommon) -> R) -> R {
        f(&mut self.0.borrow_mut().common)
    }

    fn keyboard_layout(&self) -> Box<dyn PlatformKeyboardLayout> {
        let state = self.0.borrow();
        Box::new(state.keyboard_layout.clone())
    }

    fn displays(&self) -> Vec<Rc<dyn PlatformDisplay>> {
        let state = self.0.borrow();
        let setup = state.xcb_connection.setup();
        setup
            .roots
            .iter()
            .enumerate()
            .filter_map(|(root_id, _)| {
                Some(Rc::new(
                    X11Display::new(&state.xcb_connection, state.scale_factor, root_id).ok()?,
                ) as Rc<dyn PlatformDisplay>)
            })
            .collect()
    }

    fn primary_display(&self) -> Option<Rc<dyn PlatformDisplay>> {
        let state = self.0.borrow();
        X11Display::new(
            &state.xcb_connection,
            state.scale_factor,
            state.x_root_index,
        )
        .log_err()
        .map(|display| Rc::new(display) as Rc<dyn PlatformDisplay>)
    }

    fn display(&self, id: DisplayId) -> Option<Rc<dyn PlatformDisplay>> {
        let state = self.0.borrow();

        Some(Rc::new(
            X11Display::new(&state.xcb_connection, state.scale_factor, id.0 as usize).ok()?,
        ))
    }

    #[cfg(feature = "screen-capture")]
    fn is_screen_capture_supported(&self) -> bool {
        true
    }

    #[cfg(feature = "screen-capture")]
    fn screen_capture_sources(
        &self,
    ) -> futures::channel::oneshot::Receiver<anyhow::Result<Vec<Rc<dyn crate::ScreenCaptureSource>>>>
    {
        crate::platform::scap_screen_capture::scap_screen_sources(
            &self.0.borrow().common.foreground_executor,
        )
    }

    fn open_window(
        &self,
        handle: AnyWindowHandle,
        params: WindowParams,
    ) -> anyhow::Result<Box<dyn PlatformWindow>> {
        let mut state = self.0.borrow_mut();
        let parent_window = state
            .keyboard_focused_window
            .and_then(|focused_window| state.windows.get(&focused_window))
            .map(|window| window.window.x_window);
        let parent_scale = parent_window
            .and_then(|focused_window| state.windows.get(&focused_window))
            .map(|window| window.window.scale_factor());
        let window_screen_index = params
            .display_id
            .map_or(state.x_root_index, |did| did.0 as usize);
        let initial_scale = match state.scale_policy {
            X11ScalePolicy::Fixed(scale) => scale,
            X11ScalePolicy::Randr if !state.randr_available => state.scale_factor,
            X11ScalePolicy::Randr => {
                if window_screen_index == state.x_root_index && state.monitors.is_empty() {
                    state.monitors = query_randr_monitors(&state.xcb_connection, state.x_root_index);
                }
                let pointer_pos = if parent_scale.is_none() {
                    state
                        .xcb_connection
                        .setup()
                        .roots
                        .get(window_screen_index)
                        .and_then(|screen| query_pointer_root_pos(&state.xcb_connection, screen.root))
                } else {
                    None
                };
                if window_screen_index == state.x_root_index {
                    resolve_x11_initial_scale(
                        state.scale_policy,
                        &state.monitors,
                        parent_scale,
                        pointer_pos,
                    )
                } else {
                    let monitors = query_randr_monitors(&state.xcb_connection, window_screen_index);
                    resolve_x11_initial_scale(
                        state.scale_policy,
                        &monitors,
                        parent_scale,
                        pointer_pos,
                    )
                }
            }
        };
        let x_window = state
            .xcb_connection
            .generate_id()
            .context("X11: Failed to generate window ID")?;

        let window = X11Window::new(
            handle,
            X11ClientStatePtr(Rc::downgrade(&self.0)),
            state.common.foreground_executor.clone(),
            &state.gpu_context,
            params,
            &state.xcb_connection,
            state.client_side_decorations_supported,
            state.x_root_index,
            x_window,
            &state.atoms,
            initial_scale,
            state.common.appearance,
            parent_window,
        )?;
        check_reply(
            || "Failed to set XdndAware property",
            state.xcb_connection.change_property32(
                xproto::PropMode::REPLACE,
                x_window,
                state.atoms.XdndAware,
                state.atoms.XA_ATOM,
                &[5],
            ),
        )
        .log_err();
        xcb_flush(&state.xcb_connection);

        let window_ref = WindowRef {
            window: window.0.clone(),
            refresh_state: None,
            expose_event_received: false,
            sight: X11Sight::default(),
            was_mapped: false,
            ancestors: Vec::new(),
        };

        state.windows.insert(x_window, window_ref);
        if let Some(proxy) = key_proxy(&state.xcb_connection, x_window) {
            state.key_proxies.insert(proxy, x_window);
        }
        Ok(Box::new(window))
    }

    fn set_cursor_style(&self, style: CursorStyle) {
        let mut state = self.0.borrow_mut();
        let Some(focused_window) = state.mouse_focused_window else {
            return;
        };
        let current_style = state
            .cursor_styles
            .get(&focused_window)
            .unwrap_or(&CursorStyle::Arrow);
        if *current_style == style {
            return;
        }

        let Some(cursor) = state.get_cursor_icon(style) else {
            return;
        };

        state.cursor_styles.insert(focused_window, style);
        check_reply(
            || "Failed to set cursor style",
            state.xcb_connection.change_window_attributes(
                focused_window,
                &ChangeWindowAttributesAux {
                    cursor: Some(cursor),
                    ..Default::default()
                },
            ),
        )
        .log_err();
        state.xcb_connection.flush().log_err();
    }

    fn open_uri(&self, uri: &str) {
        #[cfg(any(feature = "wayland", feature = "x11"))]
        open_uri_internal(self.background_executor(), uri, None);
    }

    fn reveal_path(&self, path: PathBuf) {
        #[cfg(any(feature = "x11", feature = "wayland"))]
        reveal_path_internal(self.background_executor(), path, None);
    }

    fn write_to_primary(&self, item: crate::ClipboardItem) {
        let state = self.0.borrow_mut();
        state
            .clipboard
            .set_text(
                std::borrow::Cow::Owned(item.text().unwrap_or_default()),
                clipboard::ClipboardKind::Primary,
                clipboard::WaitConfig::None,
            )
            .context("X11 Failed to write to clipboard (primary)")
            .log_with_level(log::Level::Debug);
    }

    fn write_to_clipboard(&self, item: crate::ClipboardItem) -> bool {
        let mut state = self.0.borrow_mut();
        // every form the item has (a picture as image/png), not only its text (Backplane patch, PATCH.md)
        let written = state
            .clipboard
            .set_item(&item, clipboard::ClipboardKind::Clipboard, clipboard::WaitConfig::None)
            .context("X11: Failed to write to clipboard (clipboard)")
            .log_with_level(log::Level::Debug);
        if written.is_some() {
            state.clipboard_item.replace(item);
        }
        written.is_some()
    }

    fn read_from_primary(&self) -> Option<crate::ClipboardItem> {
        let state = self.0.borrow_mut();
        state
            .clipboard
            .get_any(clipboard::ClipboardKind::Primary)
            .context("X11: Failed to read from clipboard (primary)")
            .log_with_level(log::Level::Debug)
    }

    fn read_from_clipboard(&self) -> Option<crate::ClipboardItem> {
        let state = self.0.borrow_mut();
        // if the last copy was from this app, return our cached item
        // which has metadata attached.
        if state
            .clipboard
            .is_owner(clipboard::ClipboardKind::Clipboard)
        {
            return state.clipboard_item.clone();
        }
        state
            .clipboard
            .get_any(clipboard::ClipboardKind::Clipboard)
            .context("X11: Failed to read from clipboard (clipboard)")
            .log_with_level(log::Level::Debug)
    }

    fn run(&self) {
        let Some(mut event_loop) = self
            .0
            .borrow_mut()
            .event_loop
            .take()
            .context("X11Client::run called but it's already running")
            .log_err()
        else {
            return;
        };

        // Backplane: take what is already in xcb's queue before every wait, the first one included (`read_queued_events`).
        self.read_queued_events();
        event_loop
            .run(None, &mut self.clone(), |client| client.read_queued_events())
            .log_err();
    }

    fn active_window(&self) -> Option<AnyWindowHandle> {
        let state = self.0.borrow();
        state.keyboard_focused_window.and_then(|focused_window| {
            state
                .windows
                .get(&focused_window)
                .map(|window| window.handle())
        })
    }

    fn window_stack(&self) -> Option<Vec<AnyWindowHandle>> {
        let state = self.0.borrow();
        let root = state.xcb_connection.setup().roots[state.x_root_index].root;

        let reply = state
            .xcb_connection
            .get_property(
                false,
                root,
                state.atoms._NET_CLIENT_LIST_STACKING,
                xproto::AtomEnum::WINDOW,
                0,
                u32::MAX,
            )
            .ok()?
            .reply()
            .ok()?;

        let window_ids = reply
            .value
            .chunks_exact(4)
            .filter_map(|chunk| chunk.try_into().ok().map(u32::from_ne_bytes))
            .collect::<Vec<xproto::Window>>();

        let mut handles = Vec::new();

        // We need to reverse, since _NET_CLIENT_LIST_STACKING has
        // a back-to-front order.
        // See: https://specifications.freedesktop.org/wm-spec/1.3/ar01s03.html
        for window_ref in window_ids
            .iter()
            .rev()
            .filter_map(|&win| state.windows.get(&win))
        {
            if !window_ref.window.state.borrow().destroyed {
                handles.push(window_ref.handle());
            }
        }

        Some(handles)
    }

    fn window_identifier(&self) -> impl Future<Output = Option<WindowIdentifier>> + Send + 'static {
        let state = self.0.borrow();
        state
            .keyboard_focused_window
            .and_then(|focused_window| state.windows.get(&focused_window))
            .map(|window| window.window.x_window as u64)
            .map(|x_window| std::future::ready(Some(WindowIdentifier::from_xid(x_window))))
            .unwrap_or(std::future::ready(None))
    }
}

impl X11ClientState {
    fn window_scale_factor(&self, x_window: xproto::Window) -> f32 {
        self.windows
            .get(&x_window)
            .map(|w| w.window.scale_factor())
            .unwrap_or(self.scale_factor)
    }

    fn has_xim(&self) -> bool {
        self.ximc.is_some() && self.xim_handler.is_some()
    }

    fn take_xim(&mut self) -> Option<(X11rbClient<Rc<XCBConnection>>, XimHandler)> {
        let ximc = self
            .ximc
            .take()
            .ok_or(anyhow!("bug: XIM connection not set"))
            .log_err()?;
        if let Some(xim_handler) = self.xim_handler.take() {
            Some((ximc, xim_handler))
        } else {
            self.ximc = Some(ximc);
            log::error!("bug: XIM handler not set");
            None
        }
    }

    fn restore_xim(&mut self, ximc: X11rbClient<Rc<XCBConnection>>, xim_handler: XimHandler) {
        self.ximc = Some(ximc);
        self.xim_handler = Some(xim_handler);
    }

    /// Backplane patch (PATCH.md): what an event says about whether a window can be seen. A reparenting window manager (i3) hides its own
    /// frame, not our window, and the server tells our window nothing, so the frame's events are read too. An event is only the reason to
    /// ask: the answer is the server's (`map_state`), so events read late or out of step cannot leave a wrong one.
    fn watch_visibility(&mut self, event: &Event) {
        match event {
            Event::UnmapNotify(xproto::UnmapNotifyEvent { window, .. })
            | Event::MapNotify(xproto::MapNotifyEvent { window, .. })
            | Event::ReparentNotify(xproto::ReparentNotifyEvent { window, .. }) => {
                let mapped = matches!(event, Event::MapNotify(_));
                let moved = matches!(event, Event::ReparentNotify(_));
                let ours: SmallVec<[_; 2]> = self
                    .windows
                    .iter()
                    .filter(|(id, w)| *id == window || w.ancestors.contains(window))
                    .map(|(id, _)| *id)
                    .collect();
                for x_window in ours {
                    let Some(window_ref) = self.windows.get_mut(&x_window) else {
                        continue;
                    };
                    let first = mapped && x_window == *window && !window_ref.was_mapped;
                    if mapped {
                        window_ref.was_mapped |= x_window == *window;
                    }
                    if !hidden_slow() {
                        if !moved {
                            window_ref.sight.set_viewable(Some(mapped));
                            self.update_refresh_loop(x_window);
                        }
                        continue;
                    }
                    if moved || first {
                        self.watch_ancestors(x_window);
                    }
                    self.ask_viewable(x_window);
                }
            }
            Event::VisibilityNotify(event) => {
                if let Some(window_ref) = self.windows.get_mut(&event.window) {
                    window_ref
                        .sight
                        .set_obscured(event.state == Visibility::FULLY_OBSCURED);
                    if hidden_slow() {
                        self.ask_viewable(event.window);
                    } else {
                        self.update_refresh_loop(event.window);
                    }
                }
            }
            Event::FocusIn(xproto::FocusInEvent { event: window, .. })
            | Event::ConfigureNotify(xproto::ConfigureNotifyEvent { window, .. }) => {
                self.on_screen(*window, false)
            }
            Event::Expose(xproto::ExposeEvent { window, .. })
            | Event::KeyPress(xproto::KeyPressEvent { event: window, .. })
            | Event::XinputButtonPress(xinput::ButtonPressEvent { event: window, .. })
            | Event::XinputMotion(xinput::MotionEvent { event: window, .. })
            | Event::XinputEnter(xinput::EnterEvent { event: window, .. }) => {
                self.on_screen(*window, true)
            }
            _ => {}
        }
    }

    /// Something that happens to a window on a screen happened to this one: when it was believed hidden, the server is asked again.
    /// `uncovered`: no window can be covering it (input or an Expose reached it).
    fn on_screen(&mut self, x_window: xproto::Window, uncovered: bool) {
        if hidden_slow()
            && let Some(window_ref) = self.windows.get_mut(&x_window)
            && !window_ref.sight.seen()
        {
            if uncovered {
                window_ref.sight.set_obscured(false);
            }
            self.ask_viewable(x_window);
        }
    }

    /// The server's word on whether the window and all its ancestors are mapped, and the refresh loop set by it.
    fn ask_viewable(&mut self, x_window: xproto::Window) {
        let viewable = self
            .xcb_connection
            .get_window_attributes(x_window)
            .ok()
            .and_then(|cookie| cookie.reply().ok())
            .map(|attributes| attributes.map_state == xproto::MapState::VIEWABLE);
        if let Some(window_ref) = self.windows.get_mut(&x_window) {
            window_ref.sight.set_viewable(viewable);
        }
        self.update_refresh_loop(x_window);
    }

    /// Asks for the structure events of every window between this one and the root, each before its own parent is asked for, so a
    /// reparent in between is heard of and walked again.
    fn watch_ancestors(&mut self, x_window: xproto::Window) {
        let mut ancestors = Vec::new();
        let mut window = x_window;
        while let Some(tree) = self
            .xcb_connection
            .query_tree(window)
            .ok()
            .and_then(|cookie| cookie.reply().ok())
        {
            if tree.parent == tree.root || tree.parent == x11rb::NONE {
                break;
            }
            window = tree.parent;
            self.select_structure(window, EventMask::STRUCTURE_NOTIFY);
            ancestors.push(window);
        }
        if let Some(window_ref) = self.windows.get_mut(&x_window) {
            let old = std::mem::replace(&mut window_ref.ancestors, ancestors);
            self.unwatch(old);
        }
    }

    /// Windows that were ancestors of one of ours: their events are not asked for any more, unless they still are one's.
    fn unwatch(&self, old: Vec<xproto::Window>) {
        for window in old {
            if !self.windows.values().any(|w| w.ancestors.contains(&window)) {
                self.select_structure(window, EventMask::NO_EVENT);
            }
        }
    }

    /// (each client has its own event mask on a window: the window manager's is not touched. The window may be gone already.)
    fn select_structure(&self, window: xproto::Window, mask: EventMask) {
        if let Ok(cookie) = self.xcb_connection.change_window_attributes(
            window,
            &ChangeWindowAttributesAux::new().event_mask(mask),
        ) {
            cookie.ignore_error();
        }
    }

    fn update_refresh_loop(&mut self, x_window: xproto::Window) {
        let Some(window_ref) = self.windows.get_mut(&x_window) else {
            return;
        };
        if !window_ref.was_mapped {
            return;
        }
        let is_visible = window_ref.sight.seen();
        window_ref.window.set_unseen(!is_visible);
        let refresh_rate = match window_ref.refresh_state {
            Some(RefreshState::PeriodicRefresh { .. }) if is_visible => return,
            Some(RefreshState::Hidden { .. }) if !is_visible => return,
            Some(
                RefreshState::PeriodicRefresh { refresh_rate, .. }
                | RefreshState::Hidden { refresh_rate, .. },
            ) => refresh_rate,
            None if !is_visible && !hidden_slow() => return,
            None => match self.query_refresh_rate(x_window) {
                Some(refresh_rate) => refresh_rate,
                None => return,
            },
        };
        if loop_trace() { loop_note(&format!("refresh x{x_window:x} seen={is_visible}"), 0.) }
        let next = if is_visible {
            RefreshState::PeriodicRefresh {
                refresh_rate,
                event_loop_token: self.start_refresh_loop(x_window, refresh_rate),
            }
        } else {
            RefreshState::Hidden {
                refresh_rate,
                event_loop_token: hidden_slow().then(|| self.start_hidden_loop(x_window)),
            }
        };
        let Some(window_ref) = self.windows.get_mut(&x_window) else {
            return;
        };
        // the frames built while hidden were not presented: the first one now is, whether or not an Expose comes
        window_ref.expose_event_received |= is_visible && hidden_slow();
        let old = window_ref.refresh_state.replace(next);
        if let Some(token) = old.and_then(RefreshState::token) {
            self.loop_handle.remove(token);
        }
    }

    fn query_refresh_rate(&self, x_window: xproto::Window) -> Option<Duration> {
        let screen_resources = get_reply(
            || "Failed to get screen resources",
            self.xcb_connection
                .randr_get_screen_resources_current(x_window),
        )
        .log_err()?;

        // Ideally this would be re-queried when the window changes screens, but there
        // doesn't seem to be an efficient / straightforward way to do this. Should also be
        // updated when screen configurations change.
        let mode_info = screen_resources.crtcs.iter().find_map(|crtc| {
            let crtc_info = self
                .xcb_connection
                .randr_get_crtc_info(*crtc, x11rb::CURRENT_TIME)
                .ok()?
                .reply()
                .ok()?;

            screen_resources
                .modes
                .iter()
                .find(|m| m.id == crtc_info.mode)
        });
        Some(match mode_info {
            Some(mode_info) => mode_refresh_rate(mode_info),
            None => {
                log::error!(
                    "Failed to get screen mode info from xrandr, \
                    defaulting to 60hz refresh rate."
                );
                Duration::from_micros(1_000_000 / 60)
            }
        })
    }

    #[must_use]
    fn start_refresh_loop(
        &self,
        x_window: xproto::Window,
        refresh_rate: Duration,
    ) -> RegistrationToken {
        self.loop_handle
            .insert_source(calloop::timer::Timer::immediate(), {
                move |mut instant, (), client| {
                    client.refresh_window(x_window);

                    // Take into account that some frames have been skipped
                    let now = Instant::now();
                    while instant < now {
                        instant += refresh_rate;
                    }
                    calloop::timer::TimeoutAction::ToInstant(instant)
                }
            })
            .expect("Failed to initialize window refresh timer")
    }

    /// Backplane patch (PATCH.md): the refresh loop of a window that cannot be seen (visibility.rs)
    #[must_use]
    fn start_hidden_loop(&self, x_window: xproto::Window) -> RegistrationToken {
        let mut ticks = 0;
        self.loop_handle
            .insert_source(
                calloop::timer::Timer::from_duration(x11_hidden_wait(ticks)),
                move |_, (), client| {
                    let hidden = {
                        let mut state = client.0.borrow_mut();
                        state.ask_viewable(x_window);
                        state.windows.get(&x_window).is_some_and(|w| {
                            matches!(w.refresh_state, Some(RefreshState::Hidden { .. }))
                        })
                    };
                    if !hidden {
                        // seen again (its refresh loop is started), or closed
                        return calloop::timer::TimeoutAction::Drop;
                    }
                    client.refresh_window(x_window);
                    ticks += 1;
                    calloop::timer::TimeoutAction::ToDuration(x11_hidden_wait(ticks))
                },
            )
            .expect("Failed to initialize hidden window timer")
    }

    fn get_cursor_icon(&mut self, style: CursorStyle) -> Option<xproto::Cursor> {
        if let Some(cursor) = self.cursor_cache.get(&style) {
            return *cursor;
        }

        let mut result;
        match style {
            CursorStyle::None => match create_invisible_cursor(&self.xcb_connection) {
                Ok(loaded_cursor) => result = Ok(loaded_cursor),
                Err(err) => result = Err(err.context("X11: error while creating invisible cursor")),
            },
            _ => 'outer: {
                let mut errors = String::new();
                let cursor_icon_names = style.to_icon_names();
                for cursor_icon_name in cursor_icon_names {
                    match self
                        .cursor_handle
                        .load_cursor(&self.xcb_connection, cursor_icon_name)
                    {
                        Ok(loaded_cursor) => {
                            if loaded_cursor != x11rb::NONE {
                                result = Ok(loaded_cursor);
                                break 'outer;
                            }
                        }
                        Err(err) => {
                            errors.push_str(&err.to_string());
                            errors.push('\n');
                        }
                    }
                }
                if errors.is_empty() {
                    result = Err(anyhow!(
                        "errors while loading cursor icons {:?}:\n{}",
                        cursor_icon_names,
                        errors
                    ));
                } else {
                    result = Err(anyhow!("did not find cursor icons {:?}", cursor_icon_names));
                }
            }
        };

        let cursor = match result {
            Ok(cursor) => Some(cursor),
            Err(err) => {
                match self
                    .cursor_handle
                    .load_cursor(&self.xcb_connection, DEFAULT_CURSOR_ICON_NAME)
                {
                    Ok(default) => {
                        log_cursor_icon_warning(err.context(format!(
                            "X11: error loading cursor icon, falling back on default icon '{}'",
                            DEFAULT_CURSOR_ICON_NAME
                        )));
                        Some(default)
                    }
                    Err(default_err) => {
                        log_cursor_icon_warning(err.context(default_err).context(format!(
                            "X11: error loading default cursor fallback '{}'",
                            DEFAULT_CURSOR_ICON_NAME
                        )));
                        None
                    }
                }
            }
        };

        self.cursor_cache.insert(style, cursor);
        cursor
    }
}

// Adapted from:
// https://docs.rs/winit/0.29.11/src/winit/platform_impl/linux/x11/monitor.rs.html#103-111
pub fn mode_refresh_rate(mode: &randr::ModeInfo) -> Duration {
    if mode.dot_clock == 0 || mode.htotal == 0 || mode.vtotal == 0 {
        return Duration::from_millis(16);
    }

    let millihertz = mode.dot_clock as u64 * 1_000 / (mode.htotal as u64 * mode.vtotal as u64);
    let micros = 1_000_000_000 / millihertz;
    log::info!("Refreshing every {}ms", micros / 1_000);
    Duration::from_micros(micros)
}

fn fp3232_to_f32(value: xinput::Fp3232) -> f32 {
    value.integral as f32 + value.frac as f32 / u32::MAX as f32
}

fn check_compositor_present(xcb_connection: &XCBConnection, root: u32) -> bool {
    // Method 1: Check for _NET_WM_CM_S{root}
    let atom_name = format!("_NET_WM_CM_S{}", root);
    let atom1 = get_reply(
        || format!("Failed to intern {atom_name}"),
        xcb_connection.intern_atom(false, atom_name.as_bytes()),
    );
    let method1 = match atom1.log_with_level(Level::Debug) {
        Some(reply) if reply.atom != x11rb::NONE => {
            let atom = reply.atom;
            get_reply(
                || format!("Failed to get {atom_name} owner"),
                xcb_connection.get_selection_owner(atom),
            )
            .map(|reply| reply.owner != 0)
            .log_with_level(Level::Debug)
            .unwrap_or(false)
        }
        _ => false,
    };

    // Method 2: Check for _NET_WM_CM_OWNER
    let atom_name = "_NET_WM_CM_OWNER";
    let atom2 = get_reply(
        || format!("Failed to intern {atom_name}"),
        xcb_connection.intern_atom(false, atom_name.as_bytes()),
    );
    let method2 = match atom2.log_with_level(Level::Debug) {
        Some(reply) if reply.atom != x11rb::NONE => {
            let atom = reply.atom;
            get_reply(
                || format!("Failed to get {atom_name}"),
                xcb_connection.get_property(false, root, atom, xproto::AtomEnum::WINDOW, 0, 1),
            )
            .map(|reply| reply.value_len > 0)
            .unwrap_or(false)
        }
        _ => return false,
    };

    // Method 3: Check for _NET_SUPPORTING_WM_CHECK
    let atom_name = "_NET_SUPPORTING_WM_CHECK";
    let atom3 = get_reply(
        || format!("Failed to intern {atom_name}"),
        xcb_connection.intern_atom(false, atom_name.as_bytes()),
    );
    let method3 = match atom3.log_with_level(Level::Debug) {
        Some(reply) if reply.atom != x11rb::NONE => {
            let atom = reply.atom;
            get_reply(
                || format!("Failed to get {atom_name}"),
                xcb_connection.get_property(false, root, atom, xproto::AtomEnum::WINDOW, 0, 1),
            )
            .map(|reply| reply.value_len > 0)
            .unwrap_or(false)
        }
        _ => return false,
    };

    log::debug!(
        "Compositor detection: _NET_WM_CM_S?={}, _NET_WM_CM_OWNER={}, _NET_SUPPORTING_WM_CHECK={}",
        method1,
        method2,
        method3
    );

    method1 || method2 || method3
}

fn check_gtk_frame_extents_supported(
    xcb_connection: &XCBConnection,
    atoms: &XcbAtoms,
    root: xproto::Window,
) -> bool {
    let Some(supported_atoms) = get_reply(
        || "Failed to get _NET_SUPPORTED",
        xcb_connection.get_property(
            false,
            root,
            atoms._NET_SUPPORTED,
            xproto::AtomEnum::ATOM,
            0,
            1024,
        ),
    )
    .log_with_level(Level::Debug) else {
        return false;
    };

    let supported_atom_ids: Vec<u32> = supported_atoms
        .value
        .chunks_exact(4)
        .filter_map(|chunk| chunk.try_into().ok().map(u32::from_ne_bytes))
        .collect();

    supported_atom_ids.contains(&atoms._GTK_FRAME_EXTENTS)
}

fn xdnd_is_atom_supported(atom: u32, atoms: &XcbAtoms) -> bool {
    atom == atoms.TEXT
        || atom == atoms.STRING
        || atom == atoms.UTF8_STRING
        || atom == atoms.TEXT_PLAIN
        || atom == atoms.TEXT_PLAIN_UTF8
        || atom == atoms.TextUriList
}

fn xdnd_get_supported_atom(
    xcb_connection: &XCBConnection,
    supported_atoms: &XcbAtoms,
    target: xproto::Window,
) -> u32 {
    if let Some(reply) = get_reply(
        || "Failed to get XDnD supported atoms",
        xcb_connection.get_property(
            false,
            target,
            supported_atoms.XdndTypeList,
            AtomEnum::ANY,
            0,
            1024,
        ),
    )
    .log_with_level(Level::Warn)
        && let Some(atoms) = reply.value32()
    {
        for atom in atoms {
            if xdnd_is_atom_supported(atom, supported_atoms) {
                return atom;
            }
        }
    }
    0
}

fn xdnd_send_finished(
    xcb_connection: &XCBConnection,
    atoms: &XcbAtoms,
    source: xproto::Window,
    target: xproto::Window,
) {
    let message = ClientMessageEvent {
        format: 32,
        window: target,
        type_: atoms.XdndFinished,
        data: ClientMessageData::from([source, 1, atoms.XdndActionCopy, 0, 0]),
        sequence: 0,
        response_type: xproto::CLIENT_MESSAGE_EVENT,
    };
    check_reply(
        || "Failed to send XDnD finished event",
        xcb_connection.send_event(false, target, EventMask::default(), message),
    )
    .log_err();
    xcb_connection.flush().log_err();
}

fn xdnd_send_status(
    xcb_connection: &XCBConnection,
    atoms: &XcbAtoms,
    source: xproto::Window,
    target: xproto::Window,
    action: u32,
) {
    let message = ClientMessageEvent {
        format: 32,
        window: target,
        type_: atoms.XdndStatus,
        data: ClientMessageData::from([source, 1, 0, 0, action]),
        sequence: 0,
        response_type: xproto::CLIENT_MESSAGE_EVENT,
    };
    check_reply(
        || "Failed to send XDnD status event",
        xcb_connection.send_event(false, target, EventMask::default(), message),
    )
    .log_err();
    xcb_connection.flush().log_err();
}

/// Recomputes `pointer_device_states` by querying all pointer devices.
/// When a device is present in `scroll_values_to_preserve`, its value for `ScrollAxisState.scroll_value` is used.
fn current_pointer_device_states(
    xcb_connection: &XCBConnection,
    scroll_values_to_preserve: &BTreeMap<xinput::DeviceId, PointerDeviceState>,
) -> Option<BTreeMap<xinput::DeviceId, PointerDeviceState>> {
    let devices_query_result = get_reply(
        || "Failed to query XInput devices",
        xcb_connection.xinput_xi_query_device(XINPUT_ALL_DEVICES),
    )
    .log_err()?;

    let mut pointer_device_states = BTreeMap::new();
    pointer_device_states.extend(
        devices_query_result
            .infos
            .iter()
            .filter(|info| is_pointer_device(info.type_))
            .filter_map(|info| {
                let scroll_data = info
                    .classes
                    .iter()
                    .filter_map(|class| class.data.as_scroll())
                    .copied()
                    .rev()
                    .collect::<Vec<_>>();
                let old_state = scroll_values_to_preserve.get(&info.deviceid);
                let old_horizontal = old_state.map(|state| &state.horizontal);
                let old_vertical = old_state.map(|state| &state.vertical);
                let horizontal = scroll_data
                    .iter()
                    .find(|data| data.scroll_type == xinput::ScrollType::HORIZONTAL)
                    .map(|data| scroll_data_to_axis_state(data, old_horizontal));
                let vertical = scroll_data
                    .iter()
                    .find(|data| data.scroll_type == xinput::ScrollType::VERTICAL)
                    .map(|data| scroll_data_to_axis_state(data, old_vertical));
                if horizontal.is_none() && vertical.is_none() {
                    None
                } else {
                    Some((
                        info.deviceid,
                        PointerDeviceState {
                            horizontal: horizontal.unwrap_or_else(Default::default),
                            vertical: vertical.unwrap_or_else(Default::default),
                        },
                    ))
                }
            }),
    );
    if pointer_device_states.is_empty() {
        log::error!("Found no xinput mouse pointers.");
    }
    Some(pointer_device_states)
}

/// Returns true if the device is a pointer device. Does not include pointer device groups.
fn is_pointer_device(type_: xinput::DeviceType) -> bool {
    type_ == xinput::DeviceType::SLAVE_POINTER
}

fn scroll_data_to_axis_state(
    data: &xinput::DeviceClassDataScroll,
    old_axis_state_with_valid_scroll_value: Option<&ScrollAxisState>,
) -> ScrollAxisState {
    ScrollAxisState {
        valuator_number: Some(data.number),
        multiplier: SCROLL_LINES / fp3232_to_f32(data.increment),
        scroll_value: old_axis_state_with_valid_scroll_value.and_then(|state| state.scroll_value),
    }
}

fn reset_all_pointer_device_scroll_positions(
    pointer_device_states: &mut BTreeMap<xinput::DeviceId, PointerDeviceState>,
) {
    pointer_device_states
        .iter_mut()
        .for_each(|(_, device_state)| reset_pointer_device_scroll_positions(device_state));
}

fn reset_pointer_device_scroll_positions(pointer: &mut PointerDeviceState) {
    pointer.horizontal.scroll_value = None;
    pointer.vertical.scroll_value = None;
}

/// Returns the scroll delta for a smooth scrolling motion event, or `None` if no scroll data is present.
fn get_scroll_delta_and_update_state(
    pointer: &mut PointerDeviceState,
    event: &xinput::MotionEvent,
) -> Option<Point<f32>> {
    let delta_x = get_axis_scroll_delta_and_update_state(event, &mut pointer.horizontal);
    let delta_y = get_axis_scroll_delta_and_update_state(event, &mut pointer.vertical);
    if delta_x.is_some() || delta_y.is_some() {
        Some(Point::new(delta_x.unwrap_or(0.0), delta_y.unwrap_or(0.0)))
    } else {
        None
    }
}

fn get_axis_scroll_delta_and_update_state(
    event: &xinput::MotionEvent,
    axis: &mut ScrollAxisState,
) -> Option<f32> {
    let axis_index = get_valuator_axis_index(&event.valuator_mask, axis.valuator_number?)?;
    if let Some(axis_value) = event.axisvalues.get(axis_index) {
        let new_scroll = fp3232_to_f32(*axis_value);
        let delta_scroll = axis
            .scroll_value
            .map(|old_scroll| (old_scroll - new_scroll) * axis.multiplier);
        axis.scroll_value = Some(new_scroll);
        delta_scroll
    } else {
        log::error!("Encountered invalid XInput valuator_mask, scrolling may not work properly.");
        None
    }
}

fn make_scroll_wheel_event(
    position: Point<Pixels>,
    scroll_delta: Point<f32>,
    modifiers: Modifiers,
) -> crate::ScrollWheelEvent {
    // When shift is held down, vertical scrolling turns into horizontal scrolling.
    let delta = if modifiers.shift {
        Point {
            x: scroll_delta.y,
            y: 0.0,
        }
    } else {
        scroll_delta
    };
    crate::ScrollWheelEvent {
        position,
        delta: ScrollDelta::Lines(delta),
        modifiers,
        touch_phase: TouchPhase::default(),
    }
}

fn create_invisible_cursor(
    connection: &XCBConnection,
) -> anyhow::Result<crate::platform::linux::x11::client::xproto::Cursor> {
    let empty_pixmap = connection.generate_id()?;
    let root = connection.setup().roots[0].root;
    connection.create_pixmap(1, empty_pixmap, root, 1, 1)?;

    let cursor = connection.generate_id()?;
    connection.create_cursor(cursor, empty_pixmap, empty_pixmap, 0, 0, 0, 0, 0, 0, 0, 0)?;

    connection.free_pixmap(empty_pixmap)?;

    xcb_flush(connection);
    Ok(cursor)
}

fn init_scale_policy(resource_database: &Database) -> X11ScalePolicy {
    let env_raw = std::env::var(GPUI_X11_SCALE_FACTOR_ENV).ok();
    let env_scale = match parse_x11_env_scale(env_raw.as_deref()) {
        Ok(scale) => scale,
        Err(message) => panic!("{}", message),
    };
    let xft_dpi = resource_database
        .get_value::<f32>("Xft.dpi", "Xft.dpi")
        .ok()
        .flatten();
    let policy = resolve_x11_scale_policy(env_scale, xft_dpi);

    match (env_scale, policy) {
        (X11EnvScale::Fixed(scale), _) => {
            log::info!(
                "Using scale factor from {}: {}",
                GPUI_X11_SCALE_FACTOR_ENV,
                scale
            );
        }
        (X11EnvScale::Randr, _) => {
            log::info!(
                "Using per-window RandR scale factor from {}=randr",
                GPUI_X11_SCALE_FACTOR_ENV
            );
        }
        (X11EnvScale::Unset, X11ScalePolicy::Fixed(scale)) => {
            log::info!("Using scale factor from Xft.dpi: {}", scale);
        }
        (X11EnvScale::Unset, X11ScalePolicy::Randr) => {}
    }

    policy
}

fn query_pointer_root_pos(connection: &XCBConnection, root: xproto::Window) -> Option<(i32, i32)> {
    let reply = connection.query_pointer(root).ok()?.reply().ok()?;
    if reply.same_screen {
        Some((i32::from(reply.root_x), i32::from(reply.root_y)))
    } else {
        None
    }
}

fn query_randr_monitors(connection: &XCBConnection, screen_index: usize) -> Vec<X11Monitor> {
    let Some(root) = connection.setup().roots.get(screen_index).map(|s| s.root) else {
        return Vec::new();
    };

    let Ok(version_cookie) = connection.randr_query_version(1, 6) else {
        return Vec::new();
    };
    let Ok(version_reply) = version_cookie.reply() else {
        return Vec::new();
    };
    if version_reply.major_version < 1
        || (version_reply.major_version == 1 && version_reply.minor_version < 5)
    {
        return legacy_query_randr_monitors(connection, root); // for randr <1.5
    }

    let Ok(monitors_cookie) = connection.randr_get_monitors(root, true) else {
        return Vec::new();
    };
    let Ok(monitors_reply) = monitors_cookie.reply() else {
        return Vec::new();
    };

    monitors_reply
        .monitors
        .into_iter()
        .filter(|monitor| monitor.width > 0 && monitor.height > 0)
        .map(|monitor| X11Monitor {
            rect: X11Rect {
                x: i32::from(monitor.x),
                y: i32::from(monitor.y),
                width: u32::from(monitor.width),
                height: u32::from(monitor.height),
            },
            width_mm: u64::from(monitor.width_in_millimeters),
            height_mm: u64::from(monitor.height_in_millimeters),
            primary: monitor.primary,
        })
        .collect()
}

fn legacy_query_randr_monitors(connection: &XCBConnection, root: u32) -> Vec<X11Monitor> {
    let primary_output = connection
        .randr_get_output_primary(root)
        .ok()
        .and_then(|c| c.reply().ok())
        .map(|r| r.output)
        .unwrap_or(0);

    let Ok(resources_cookie) = connection.randr_get_screen_resources_current(root) else {
        return Vec::new();
    };
    let Ok(screen_resources) = resources_cookie.reply() else {
        return Vec::new();
    };

    let mut crtc_cookies = Vec::with_capacity(screen_resources.crtcs.len());
    for &crtc in &screen_resources.crtcs {
        if let Ok(cookie) = connection.randr_get_crtc_info(crtc, x11rb::CURRENT_TIME) {
            crtc_cookies.push(cookie);
        }
    }

    let mut active_crtcs = Vec::new();
    let mut seen_outputs: HashSet<randr::Output> = HashSet::new();
    for cookie in crtc_cookies {
        if let Ok(reply) = cookie.reply()
            && reply.width > 0
            && reply.height > 0
            && !reply.outputs.is_empty()
        {
            seen_outputs.extend(&reply.outputs);
            active_crtcs.push(reply);
        }
    }

    if seen_outputs.is_empty() {
        return Vec::new();
    }

    let mut output_cookies = Vec::with_capacity(seen_outputs.len());
    for output in seen_outputs {
        if let Ok(cookie) = connection.randr_get_output_info(output, x11rb::CURRENT_TIME) {
            output_cookies.push((output, cookie));
        }
    }
    let mut output_infos: HashMap<randr::Output, randr::GetOutputInfoReply> = HashMap::default();
    for (output, cookie) in output_cookies {
        if let Ok(reply) = cookie.reply() {
            output_infos.insert(output, reply);
        }
    }

    let mut monitors = Vec::new();
    for crtc_info in active_crtcs {
        for &output in &crtc_info.outputs {
            let Some(output_info) = output_infos.get(&output) else {
                continue;
            };
            if output_info.connection != randr::Connection::CONNECTED {
                continue;
            }
            monitors.push(X11Monitor {
                rect: X11Rect {
                    x: i32::from(crtc_info.x),
                    y: i32::from(crtc_info.y),
                    width: u32::from(crtc_info.width),
                    height: u32::from(crtc_info.height),
                },
                width_mm: u64::from(output_info.mm_width),
                height_mm: u64::from(output_info.mm_height),
                primary: primary_output != 0 && output == primary_output,
            });
        }
    }

    monitors
}

/// Backplane patch (PATCH.md): a window's key proxy, an InputOnly 1x1 child outside the window that reads its keys, named in the window's
/// `_BACKPLANE_KEY_PROXY` property. With the X focus on the window itself, core X gives each key to the window under the pointer when
/// that is inside it: a native child of the window (the KiCad pane) took the keys typed with the pointer resting over it. A program that
/// embeds such a child focuses the proxy instead while the keyboard is this window's (Backplane's native_child); a key event never
/// propagates above the focus window, so the proxy reads them itself and they are handled as the window's (`from_key_proxy`). A focus on
/// the proxy is a focus inside the window: its FocusOut is detail Inferior (not a deactivation), and leaving the proxy for another
/// program is NonlinearVirtual on the window (a deactivation, as before).
fn key_proxy(xcb: &XCBConnection, x_window: xproto::Window) -> Option<xproto::Window> {
    let proxy = xcb.generate_id().ok()?;
    xcb.create_window(
        0,
        proxy,
        x_window,
        -10,
        -10,
        1,
        1,
        0,
        xproto::WindowClass::INPUT_ONLY,
        x11rb::COPY_FROM_PARENT,
        &xproto::CreateWindowAux::new()
            .event_mask(xproto::EventMask::KEY_PRESS | xproto::EventMask::KEY_RELEASE),
    )
    .ok()?
    .check()
    .ok()?;
    xcb.map_window(proxy).ok()?;
    let atom = xcb
        .intern_atom(false, b"_BACKPLANE_KEY_PROXY")
        .ok()?
        .reply()
        .ok()?
        .atom;
    xcb.change_property32(
        xproto::PropMode::REPLACE,
        x_window,
        atom,
        xproto::AtomEnum::WINDOW,
        &[proxy],
    )
    .ok()?;
    xcb_flush(xcb);
    Some(proxy)
}
