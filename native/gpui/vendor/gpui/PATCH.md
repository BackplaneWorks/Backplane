gpui 0.2.2 (Apache-2.0) vendored without `examples/` (and its `[[example]]` targets), with these changes:

- `build.rs`: gpui's Windows step (`mod windows`) is behind the build host's cfg, so a Windows client built on Linux had no shader bytes to include and no manifest. `mod windows_cross` runs instead when the host is not Windows: for a target without debug assertions it copies `windows-shaders/shaders_bytes.rs` into `OUT_DIR`, refusing it unless its first line is the FNV-1a 64 of every `src/platform/windows/*.hlsl`; with `windows-manifest` it embeds the manifest through embed-resource (llvm-rc for -msvc, windres for -gnu*).
- `Cargo.toml` keeps the `image` 0.25.10 default formats and Rayon except for `avif`, which builds the unused ravif/rav1e encoder. The decoder requires the separate `avif-native` feature, already off. Check the format list when updating `image`.
- `Cargo.toml`: `embed-resource` is a build dependency on every host, not only Windows.
- `src/platform/mac/platform.rs`: `GPUIApplication` answers Chromium's `isHandlingSendEvent` / `setHandlingSendEvent:` (CrAppControlProtocol) and keeps that flag set inside `-sendEvent:`, as CEF's own applications do, so the embedded Chromium of the Browser tab (feature `cef`) runs inside gpui's NSApplication; also exposes `set_mac_mouse_down_observer` (`src/platform.rs`) so `-sendEvent:` notifies embedded CEF on mouse-down events before AppKit routes them to child views.
- A single `ClipboardEntry::File` publishes a file URL on macOS, a wide CF_HDROP on Windows and both text/uri-list and x-special/gnome-copied-files on Linux. Image entries keep their bitmap formats.
- `App::try_write_image` exposes native clipboard write success to Studio. Windows publishes the original PNG once, avoiding a duplicate decode and write.
- Linux clipboard writes every form an item has (`src/platform/linux/clipboard_offer.rs`, used by `x11/clipboard.rs` `set_item` and `wayland/clipboard.rs`): upstream offered
  every item as text only, so a copied picture was an empty string (the client's Copy image gave nothing to paste). A picture goes as `image/png` (transcoded from JPEG,
  WebP, GIF, BMP, TIFF or SVG) and in its own format, its strings as text. No `text/uri-list` of a picture's file: snap Firefox took it over the image and
  pasted a picture it could not decode. X11 serves the text aliases it advertises (upstream listed `text/plain;charset=utf-8` and answered nothing for
  it), fixes `set_image`'s atom, and sends a reply too large for one request in INCR segments (ICCCM 2.7.2). Wayland names the newer of the last key press and the last
  click as the selection's serial (`SerialTracker::latest_input`): a copy from a menu click named an older key press, which mutter refuses when another app copied since.
  `linux_clipboard_offers` / `linux_clipboard_bytes_for` are public so the client tests them (this crate's own tests do not run).
- `src/platform/linux/x11/clipboard.rs`: a large item comes in pieces, and each next piece is waited for up to 1 s, counted anew at every piece
  (`PIECE_TIMEOUT_DUR`; upstream 10 ms, and a picture pasted on a busy machine was dropped without a word). The first piece has what is left of the
  4 s for the answer, at least 1 s. The window stands still while it waits, so for up to 1 s when the program with the clipboard dies in the middle.
- `src/platform/windows/clipboard.rs`: a clipboard holding only a bitmap (CF_DIB: PrintScreen, many programs' Copy) reads as a PNG (`read_bitmap_as_png`, tried only when no PNG, GIF, JPEG or SVG is there); upstream read nothing from it.

- `src/window.rs`: `Window::on_frame_drawn` (a listener run after every frame the window draws, for as long as it answers true), `Window::hitbox_drawn_after` (in the
  frame last drawn, a hitbox's visible bounds and those of every hitbox drawn after it over them), and `Window::after_present` /
  `PlatformWindow::flush_present` (one-shot callbacks invoked after `present()` with GPU/X11 flush so native child windows move after host presentation): the windowed
  Browser tab and SolidCraft pane place native child windows over their panes and hide or clip them against overlays (`viewers/cef_page.rs`, `viewers/solidcraft_pane.rs`).
- `src/platform/linux/x11/window.rs`: `X11Window` gives its window id as a raw window handle (upstream: `unimplemented!()`), the parent of Chromium's window.
- `src/platform/linux/x11/client.rs`: a `FocusOut` with detail `Inferior` (the keyboard went to a child window of ours: the Browser tab's Chromium, or the
  window's key proxy below) leaves the window active. A `FocusIn` with detail `Pointer` activates it only in X's `PointerRoot` mode. Otherwise,
  switching i3 workspaces with the pointer over the window can undo the preceding `FocusOut(Virtual)` while the keyboard is elsewhere.
- `src/platform/linux/x11/client.rs`: each window gets a key proxy (`key_proxy`: an InputOnly 1x1 child outside the window, selecting only key events, named in the
  window's `_BACKPLANE_KEY_PROXY` property), and a key it reads is the window's own (`from_key_proxy`). With the X focus on the window itself, core X gives a key
  to the window under the pointer when that is inside it, so a native child (the embedded KiCad pane) took keys typed with the pointer resting over it; the client
  focuses the proxy instead while the keyboard is Backplane's (`viewers/native_child.rs`). A key never propagates above the focus window: the proxy must read it.

- `src/platform/linux/x11/client.rs` (`keeps_from_ime`), `x11/window.rs`, `src/platform.rs` (`on_shortcut_query`), `src/window.rs` (`Window::is_bound`): Ctrl+Shift+U goes to
  the window, not to the input method, where it is bound and no text is being composed. IBus takes it for its Unicode code entry (an underlined `u`), so the uberbot's
  shortcut never ran. Where it is not bound (a terminal, or the shortcut cleared or moved in Settings), IBus still has it.

- `src/platform/windows/directx_renderer.rs`: the DirectComposition target is not topmost (`CreateTargetForHwnd(hwnd, false)`), so child windows (the Browser tab's
  Chromium) are composited above gpui's drawing; topmost, DWM put gpui's visual over them and the page could not be seen.
- `src/platform/windows/window.rs`: only popups get `WS_EX_NOREDIRECTIONBITMAP`: a window without a redirection surface shows nothing of a child that paints through
  GDI (Chromium without GPU compositing).

- `resources/windows/gpui.manifest.xml`: a `compatibility` section (Windows 7 to 11), as CEF's own applications have: without it Windows runs the client as a
  Vista-era program, where a child window cannot be layered and Chromium takes older code paths.

- Trackpad pinch (#1106): `PinchEvent` (`src/interactive.rs`: position, AppKit's magnification as `delta`, modifiers, phase) and `PlatformInput::Pinch`, dispatched
  as a mouse event (`src/window.rs` keeps the pointer and modifiers from it), with `on_pinch` on elements (`src/elements/div.rs`, hit-tested as the scroll wheel is).
  `src/platform/mac/window.rs` registers `magnifyWithEvent:` on `GPUIView` and `src/platform/mac/events.rs` turns `NSEventTypeMagnify` into it; upstream dropped
  pinches. A pinch is its own event, not a ctrl + wheel, so lists, the terminal and pages that scroll never take it for a scroll.

`windows-shaders/shaders_bytes.rs` is made on a Windows machine by `scripts/windows-shaders.sh HOST` (fxc.exe with gpui's own arguments). A Windows build host still compiles the shaders itself, as upstream does.

- `src/platform/linux/x11/client.rs`: `BACKPLANE_GPUI_LOOPTRACE=1` (off unless set) logs the main loop's slow steps on stderr as `GPUI_LOOP {...}`: a foreground task, a frame or an X batch over 50 ms, and each start or stop of a window's refresh loop (mapped, visibility). The client adds a 100 ms foreground timer that logs when it wakes more than 50 ms late (`src/main.rs`). For finding what holds the main thread.

- `src/elements/text.rs`: a process-wide text filter (`set_text_filter`, `TextFilter`) that every text element's layout passes its string
  through (the client's streamer mode hides the person's identifiers). The filter answers byte ranges and their replacements; the layout
  draws the replaced text, fits the style runs to it, and keeps a map so `index_for_position`, `position_for_index` and
  `line_layout_for_index` still speak the original text's indices (links, selections, highlights). Off, it costs one atomic load per layout.

- Paths that cost less a frame (a board plot is hundreds of thousands of path vertices, drawn again every frame the window draws):
  `Window::paint_path_at` paints a path the caller keeps, moved by an offset (`Path::scale_moved`: one copy, where `paint_path` of a kept
  path was a clone and then a scaled copy), so a plot tessellated once follows the camera through a drag. `Scene::insert_path` keeps a path
  once (`PaintOperation::Path(PathId)`; `insert_primitive` kept it in its list and again in `paint_operations`), and `replay` finds it by id
  in the scene it replays from; `paint_path` uses it too. `src/platform/blade/blade_renderer.rs` + `shaders.wgsl`: a path vertex for the
  shader is 24 bytes (position, st, its path's index) and each path's colour and bounds are sent once (`PathRasterizationPath`,
  `b_path_data`), where every vertex carried them (104 bytes); the vertex list is one buffer kept between frames. Measured on a routed
  8-layer board (608 000 vertices): the renderer's vertex list 42 ms -> 7 ms a frame, its upload 8 ms -> 2 ms. The Metal and DirectX
  renderers are as upstream.

- `src/window.rs`: `DispatchEventResult` is `pub` (was `pub(crate)`), so the client's test-mode `pointer` script step can call the public
  `Window::dispatch_event` with a mouse move, down and up at a control's rect (scripted e2e only; no behaviour change).
- `src/audit.rs`, hooks in window.rs, elements/text.rs, elements/div.rs: the layout audit (records painted text, named divs, opaque quads; off unless enabled), for the size-matrix e2e.
- `src/window.rs` & `src/view.rs`: added `Window::try_current_view()` and updated `Window::request_animation_frame()` and `Window::use_asset()` to fall back to `window.refresh()` when called outside a rendered view (e.g., from an `on_next_frame` callback where `rendered_entity_stack` is empty), matching `request_animation_frame`'s doc contract instead of panicking in `current_view()`. Wrapped `Entity<V>::request_layout` in `window.with_rendered_view` so `view.render` sees its view ID like `AnyView::request_layout` does.
- `src/text_system/line_layout.rs` & `src/elements/text.rs`: `WrappedLineLayout::index_for_position` returns `Err(self.unwrapped_layout.len)` instead of `Err(0)` when the pointer falls below the last wrapped line (preventing selection snaps to offset 0), and `TextLayout::closest_index_for_position` exposes midpoint-rounded hit-testing (`closest_index_for_x`) alongside `index_for_position`.
- `src/elements/text.rs`: `TextLayout::range_rects` and the pure `wrapped_range_rects` (public so the client tests it): the rectangles a byte range is drawn in,
  row by wrapped row, each from the range's first glyph on the row to its last. `position_for_index` puts an index on a wrap point at the end of the row before,
  so a code span that wrapped whole onto the next row was shaded from the end of the row above to the text's edge (the client's `screens/timeline.rs` `SelText`).
- `src/text_system/line.rs`: `paint_line` (via `visit_line_decorations`, exposed for tests as `wrapped_underline_segments`) and `paint_line_background` skip painting a
  finished underline, strikethrough or background stub on the new line when the decoration run ended right at a `WrapBoundary`, and carry continuing wrapped
  decorations to the next line's aligned x instead of unaligned `origin.x`.
- `src/platform/mac/window.rs`: `GPUIView` registers `rightMouseDragged:` and `otherMouseDragged:` with `handle_view_event` alongside `mouseDragged:` (backport of upstream `zed-industries/zed#49637`, #1887); `src/platform/mac/events.rs` already translates `NSRightMouseDragged` and `NSOtherMouseDragged` into `MouseMoveEvent`.
- `src/taffy.rs`: exposes pure `TestLayoutNode`, `TestNodeLayout`, and `compute_test_layout` (re-exported in `src/gpui.rs`) so client unit tests can run GPUI's exact `Style::to_taffy` + Taffy 0.9 layout engine deterministically without a platform window or `test-support` dev-dependencies.
- `src/styled.rs` and `src/elements/text.rs` give remaining-space flex items and ellipsizing text leaves a zero horizontal minimum, preserving explicit minima. Text measurement distinguishes intrinsic and constrained wrap widths in both directions. `src/text_system/line_wrapper.rs` omits an ellipsis too wide for its slot. A line that fits as shaped (kerned) is never cut, although its single glyphs add up to more than the slot.
- `src/audit.rs`, `src/elements/div.rs` and `src/text_system/line.rs` expose opt-in parent/child extents and aligned, uncapped glyph advances for the client's `src/screens/text_bounds.rs`.
- `src/platform/linux/x11/{scale.rs,client.rs,window.rs}` (#2610): per-window RandR scale factor resolution instead of one process-wide scale from the first/primary monitor. Each window resolves its scale from the RandR monitor overlapping its root-window geometry (`translate_coordinates` on `ConfigureNotify`, `MapNotify`, `ReparentNotify`, and RandR `SCREEN_CHANGE`/`CRTC_CHANGE`/`OUTPUT_CHANGE` notifications), pointer/parent fallback before mapping, and per-window scale for XInput/Xdnd/IME coordinates, while preserving `GPUI_X11_SCALE_FACTOR` and valid `Xft.dpi` precedence (non-positive/invalid `Xft.dpi` falls through to RandR). Pure matching/policy helpers are re-exported from `platform.rs` for client unit tests.
- `src/platform/blade/blade_context.rs`, `src/platform/linux/{x11,wayland}/client.rs`, `src/platform.rs` (#2671): on Linux, `BladeContext::new()` now runs before `LinuxCommon::new()` spawns worker/timer threads and supports a single-shot fallback when the application auto-narrowed `VK_DRIVER_FILES` (`set_vk_driver_files_auto_narrowed(true)`): if `blade_graphics::Context::init` fails with a non-loader error (e.g. `NoSupportedDeviceFound`), it unsets `VK_DRIVER_FILES` (before any app threads exist; on incompatible-ICD errors before any Vulkan instance/driver threads exist) and retries once with default Vulkan ICD discovery. `init_gpu_with_vk_driver_fallback` is re-exported for client unit tests.
- `src/platform/linux/headless/{client.rs,window.rs}`, `src/platform/linux/headless.rs`, `src/platform/linux.rs`, `src/platform.rs`: `gpui::enable_headless_windows()` (Linux; off unless called) lets the headless platform open windows that draw nowhere: real layout, prepaint and paint with the real text system at any size, no display and no GPU (sprites get a place in an atlas of sizes only). Without the call a headless `open_window` fails as upstream's does. For the client's size matrix in the merge gate (`src/screens/size_matrix.rs`). `HeadlessScreen` is such a window's monitor and adapter: a test refreshes it and counts the pictures presented.
- `src/window.rs`, `src/platform.rs` (`PlatformWindow::draws_in_software`), `src/platform/{blade/blade_renderer.rs,linux/{x11,wayland}/window.rs,windows/{window.rs,directx_renderer.rs}}`: for one second after an input upstream presents the same picture again at every refresh, so a variable-rate display does not slow down. Where the adapter says it draws on the processor (Vulkan device type CPU: llvmpipe, SwiftShader; DXGI's software flag: WARP) each repeat is a whole picture drawn by the CPU, so there it is skipped; what changed, was uncovered or was not presented yet is still presented. Every other adapter, one that cannot say (Metal, see the next entry) and a virtual machine's GPU behave as upstream. Test: the client's `src/screens/present_repeat.rs`.
- `src/{present.rs,window.rs,platform.rs}` (`PlatformWindow::{repeats_presents,take_lost_picture}`), `src/platform/mac/{window.rs,metal_renderer.rs}`, `src/platform/linux/headless/window.rs`: on macOS the repeats above are left out on a screen that has one fixed rate of 60 Hz or less (`NSScreen`'s most frames a second, and equal shortest and longest refresh intervals). The rate is read again when the window changes screen, when its display link starts and when a screen is added, removed or changes mode; a faster screen with one fixed rate gets the repeats only after fast input: 6 inputs that changed the window within 100 ms, held for a second (Zed's own later rule, its #45369; `InputRate`). A screen that varies, or cannot say (before macOS 12), gets upstream's; `BACKPLANE_GPUI_SKIP_REPEATS=2` gives one that varies the fast-input rule too, to try it. The repeats also hid lost pictures, so those are now presented again: no drawable, a drawable of another size than the layer, a scene that did not fit, a command buffer that ended in an error; at the next refresh first, then after 2, 4, ... 64 refreshes. A window that becomes visible, changes screen, becomes key or whose layer asks to be displayed, and every window when the screens wake or change, presents its picture once. `BACKPLANE_GPUI_SKIP_REPEATS=0` turns all of it off (upstream's behaviour). `repeats_presents` is the one place that decides, for Windows and Linux to follow; they behave as before. Test: `src/screens/present_repeat.rs`.
- `src/platform/linux/x11/window.rs`, `src/platform/blade/blade_renderer.rs` (`take_lost_picture`): a picture an X11 window lost because its swapchain is out of date (no image to draw into, or the present refused) is presented again. Such a swapchain takes no later picture either, so it is made anew first, also when the window's size is as it was: upstream does it only on a new size, and until then the window kept its old picture. A lost graphics card or surface still ends the program, as upstream.
- `src/audit.rs`, `src/elements/div.rs`: a painted text's record has `sx` when it is inside a box that scrolls sideways (its part past the edge is reached by scrolling, not cut). `text` and `sideways` are public, for text the client paints itself (the composer).
- Backplane-eCAD in src/window.rs adds paint_path_zoomed using the existing scale_moved copy to transform cached triangles during zoom while keeping clipping in window coordinates.
- Embedded editors can opt a focus handle out of focus changes during drawing. This protects the composer when a background document load completes.
- `src/platform/mac/metal_renderer.rs`: a frame's instance buffer may grow to 2 GB, or to the device's own limit where that is less (`MAX_INSTANCE_BUFFER_SIZE`).
  Upstream gave up at 256 MB and presented nothing, so a large board fitted in the view stayed on an old frame.
  A buffer over 64 MB is given back after 30 frames in a row that used less than a quarter of it.
- `src/platform/linux/x11/client.rs`: `run` handles the events already in xcb's queue before every wait. A request that waits for its reply can read events
  into that queue, and the socket's event source does not wake for them; a `MapNotify` left there kept a new window blank until something else happened.
- On Linux, macOS and Windows, `src/scene.rs` shares logical path vertices across projections with copy-on-write storage. `src/platform/blade/blade_renderer.rs` applies the offset and scale during vertex packing. Path bounds and clipping stay in physical screen coordinates. Other backends keep their existing vertex layout.
- Linux paths submitted consecutively under the same clip share a bounds-tree entry after the first path. Stable sorting retains source order. Blade resolves the union once even for equal orders, since these paths can overlap. Explicit non-overlapping paint layers keep their original order.

- `src/platform/blade/kept_vertices.rs` (Linux only): vertices of a path that its painter holds on to stay on the GPU, in pages of 16 MB,
  up to 512 MB; what does not fit is sent each frame as before. Each path is one draw whose instance is its index, and the vertex shader
  places it (`PathRasterizationPath::offset`, `scale`), where the CPU moved and sent every vertex of the plot again each frame. An entry is
  named by its `Arc` and holds a `Weak`, so vertices go once the client drops them.
  With `KB_PROFILE_GPU` set, each frame that sends some says how many. `Window::send_path_ahead` sends the vertices of a path that a
  later frame paints (`Scene::ahead`), and `Window::KEPT_VERTICES` is the limit, 0 on the platforms that keep none.
- `src/scene.rs`: `Path::append`, `vertex_count` and `bounds`, so a painter can put many filled shapes of one colour into one path, and
  `outset`, so the box a path is clipped to does not cut its antialiased edge.
- `src/platform/mac/kept_vertices.rs`, `metal_renderer.rs`, `shaders.metal`: the same for Metal, whose paths share their vertices as on Linux
  (`src/scene.rs`). Upstream wrote 104 bytes a path vertex into the frame's instance buffer and presents nothing once that passes 256 MB, which
  is 2.58 million vertices: less than a large board. Vertices (16 bytes) are now in buffers of their own, kept or made for the frame.
- `src/platform/mac/metal_renderer.rs`: `InstanceBufferPool` keeps three spare buffers at most, where it kept every one it had made.
- `src/platform/blade/blade_context.rs`: `on_gpu_init_failure(fn())` (Linux), called when no GPU could be opened and before that is reported.
  The KiCad app leaves out Vulkan drivers of cards that are not there (`gpui-app/src/gpus.rs`) and starts anew with all of them from there.
- `src/platform/windows/kept_vertices.rs`, `directx_renderer.rs`, `shaders.hlsl`: the same for Direct3D 11. Upstream sent 104 bytes a path
  vertex every frame in one buffer, whose size Direct3D 11 promises only up to 128 MB. Vertices now come through an input layout; a second
  buffer of numbers, read per instance, names the path, since `SV_InstanceID` leaves out a draw's first instance. What is not kept goes
  through one 16 MB buffer, each path behind the last, in parts of whole triangles. The path fragment shader had the test for a straight edge the wrong way round
  (`length(..)` without `< 0.001`, which the other two have), so curves were filled to their corners. After a change of `shaders.hlsl` a
  release build needs new bytes from `scripts/windows-shaders.sh`.
- `src/window/prompts.rs`: the drawn prompt (Linux, where the desktop has none) covers what is under it. A click on one of its buttons
  also reached the window below. Its text wraps (upstream: a long line is cut off at the box's edge).
- `src/platform/linux/x11/{visibility.rs,client.rs,window.rs}`, `src/platform/blade/blade_renderer.rs`, `src/platform.rs`: a window that cannot be seen draws about once a second instead of at the screen's rate. Upstream stops the refresh loop on the window's own `UnmapNotify` or `FullyObscured`; a reparenting window manager (i3's other workspaces and scratchpad) unmaps its frame, and our window is told nothing. The client selects StructureNotify on every ancestor (walked again on `ReparentNotify`) and on each such event asks the server for the window's `map_state`: the event is only the reason to ask. A window that is not viewable or fully obscured (`X11Sight::seen`) builds its frame and presents nothing (`X11WindowState::unseen`; `BladeRenderer::draw_unseen` still sends the atlas's uploads, whose textures may be gone by the next presented frame). The window manager's hint `_NET_WM_STATE_HIDDEN` is not used: one that sets it wrongly would slow a visible window. It never stops altogether, because `render` also carries work (the focus told to the hub, a pane's placement); each tick asks the server again, so no lost event keeps a window hidden. While a window has no full-rate loop (hidden, or not mapped yet) the connection's event queue is read after every turn of the main loop (`read_queued_events`): a request answered elsewhere may have read the event that shows it (a window could stay blank from its start that way). `BACKPLANE_GPUI_HIDDEN_SLOW=0` turns all of it off (upstream's behaviour). Pure rules in `visibility.rs`, tested by the client (`src/plat.rs`).
- `src/platform.rs`, `src/window.rs`, `src/app/context.rs`, `src/platform/linux/x11/{client.rs,window.rs}`, `src/platform/mac/window.rs`,
  `src/platform/windows/{window.rs,events.rs}`: `Window::is_hidden` (read only) and `Context::observe_window_hidden` (told when it changes, in a turn of its
  own): the system says that no pixel of the window is on a screen. X11: `X11Sight` as above; macOS: the occlusion state; Windows: minimised only. Upstream
  keeps this to itself. Nothing about drawing changes. For the client's Browser pane (`src/viewers/browser_sight.rs`).
- `src/text_system.rs`, `src/text_system/line_layout.rs`: the paragraph cache (`WindowTextSystem::paragraph`) never drops what this frame or the one before drew.
  It held 256 paragraphs, first in first out, so a window drawing about that many or more could drop each just before it was needed, and shape it all again.
  Paragraphs no longer drawn are bounded by number (256) and bytes (4 MB), dropped oldest first in batches; all of them by 16 MB. A view drawn again from the frame
  before keeps its paragraphs (`LineLayoutIndex::paragraphs_index`). `paragraphs_kept` and `lines_shaped` are for the client's tests (`src/paragraphs.rs`).
- `src/text_system/line.rs`, `src/text_system/line_layout.rs`: `WrappedLine::restyled` gives a shaped line other colours or another wrap width and keeps its glyphs (None when the styles would change at
  other places), for the client's text boxes, which keep their rows (`src/screens/rows.rs`). A `WrappedLine` holds one decoration run inline (upstream: 32, about 3 KB a line); more go to the heap.
- `src/text_system/line.rs`, `src/text_system/line_layout.rs`: `WrappedLine::spaced` gives a shaped line room before and after some of its words (widths, places, hits and wraps count it),
  for the pills in the client's text boxes, whose box and caret reach past the word (`src/screens/rows.rs`).
- `src/taffy.rs`, `src/window.rs`: `Window::unrounded_height(LayoutId)`, a laid out node's height in device pixels before the layout rounds it. The rounded height
  is a device pixel more or less by where the node stands, so it cannot be kept and used for the same row elsewhere (the client's Diff page, `screens/diffview.rs`).
- `src/platform/linux/headless/window.rs`, `src/window.rs`: `gpui::set_headless_scale` gives headless windows a display scale other than 1, and
  `Window::bounds_changed` is `pub` so a test can move an open window to it. For the client's tests; nothing else calls either.
- `src/elements/img.rs`: an animated `img` asks for a draw when its frame's delay is over (one timer an image, held in the element's state), not on
  every screen frame (upstream: `request_animation_frame` for as long as it is laid out). The frames show when they did (the client's `screens/gif_frames.rs`), but one more
  than a second behind goes on from the frame it is at. Another image under the same id with fewer frames starts at its first (upstream: a panic).
- `src/platform/windows/window.rs`: `activate` leaves out its simulated Alt press when the window is in front already (upstream: always).
- `src/elements/list.rs`: `ListState::short_at_top`, off by default: a bottom aligned list with fewer rows than fit starts at the top instead of at the
  bottom, and still follows its end. Only the client's plain room uses it.
- `src/elements/list.rs`: the wheel handler passes each event's own movement to `scroll` (upstream: the sum since the last paint). `scroll` starts from the live place here, not from the painted
  one as upstream, so with the sum the second event of a frame counted twice and the third three times.
- `src/elements/list.rs`: wheel and programmatic steps share the live viewport, including the bottom between paints. Unseen rows in bottom-aligned lists keep the first viewport's estimate until reset. Documents keep the default estimate so measuring one card changes only that card's contribution to the scrollbar range.
- `src/app.rs`, `src/window.rs`: a global `SystemDialogs` is told the title of each file chooser and system question when it opens and when it closes. The embedded
  Backplane-eCAD editor passes this on to its host. Without the global nothing changes.
- `src/elements/div.rs`: a style for hover, group hover or pressed is laid over the element's text style one property at a time (upstream: the whole text style is replaced, so a hover
  that sets a colour also drops a size or typeface). `Interactivity::set_active_style` sets the pressed style of an element known only as an `InteractiveElement` (`src/screens/kit.rs`).
- `src/window.rs`: `Window::tooltip_drawn_over` (the part of a hitbox the tooltip on show covers) and `Window::occluded_after` (something drawn later keeps the mouse from all
  of it), read only, for KiCad's canvas drawn in our window on macOS (`src/viewers/kicad_pane.rs`).
- `src/window.rs`: `Window::paint_clear` makes a rectangle of the window transparent again at its place in the order, so that a layer of another view behind gpui's own (KiCad's canvas on
  macOS, the client's `src/viewers/layer_host.rs`) shows through and everything painted later blends over it. In `src/scene.rs` it is a primitive of its own (`Primitive::Clear`,
  `PrimitiveBatch::Clears`), in `src/platform/mac/metal_renderer.rs` the quads' shaders with a pipeline whose four blend factors are `Zero`. These exist only with the Metal renderer:
  elsewhere the function does nothing.
- `src/platform/mac/metal_renderer.rs`: the destination's alpha factor of the pipelines that draw to the window is `OneMinusSourceAlpha` (upstream: `One`). `One` adds the alphas up, which
  over a transparent place makes two soft shadows on each other too dark; over an opaque one both give 1.
