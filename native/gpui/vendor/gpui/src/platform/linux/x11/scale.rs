//! Pure X11 RandR monitor matching and scale-factor resolution helpers.
//!
//! Kept free of XCB/connection dependencies so the Backplane client can unit-test
//! multi-monitor matching, monitor changes, and override precedence deterministically
//! (this vendored crate's own tests do not run).

pub(crate) const GPUI_X11_SCALE_FACTOR_ENV: &str = "GPUI_X11_SCALE_FACTOR";

/// Axis-aligned rectangle in X11 root-window device pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct X11Rect {
    /// Left coordinate in root pixels.
    pub x: i32,
    /// Top coordinate in root pixels.
    pub y: i32,
    /// Width in device pixels.
    pub width: u32,
    /// Height in device pixels.
    pub height: u32,
}

/// Active RandR monitor geometry and physical dimensions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct X11Monitor {
    /// Monitor bounds in root-window device pixels.
    pub rect: X11Rect,
    /// Physical width in millimeters (`0` if unreported).
    pub width_mm: u64,
    /// Physical height in millimeters (`0` if unreported).
    pub height_mm: u64,
    /// Whether RandR marks this monitor/output as primary.
    pub primary: bool,
}

impl X11Monitor {
    /// Scale factor computed from this monitor's pixel resolution and physical dimensions,
    /// or `None` when resolution or physical dimensions are zero/unreported.
    pub fn scale_factor(&self) -> Option<f32> {
        if self.rect.width == 0
            || self.rect.height == 0
            || self.width_mm == 0
            || self.height_mm == 0
        {
            return None;
        }
        Some(x11_dpi_factor(
            (self.rect.width, self.rect.height),
            (self.width_mm, self.height_mm),
        ))
    }
}

/// Parsed `GPUI_X11_SCALE_FACTOR` environment override.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum X11EnvScale {
    /// `GPUI_X11_SCALE_FACTOR=randr` (case-insensitive).
    Randr,
    /// `GPUI_X11_SCALE_FACTOR=<positive normal f32>`.
    Fixed(f32),
    /// Unset or empty.
    Unset,
}

/// How an X11 client resolves window scale factors.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum X11ScalePolicy {
    /// Fixed process-wide scale factor (from `GPUI_X11_SCALE_FACTOR=<num>` or `Xft.dpi`).
    Fixed(f32),
    /// Per-window scale factor derived from the RandR monitor containing each window.
    Randr,
}

#[inline]
pub(crate) fn valid_scale_factor(scale_factor: f32) -> bool {
    scale_factor.is_sign_positive() && scale_factor.is_normal()
}

/// Parses a raw `GPUI_X11_SCALE_FACTOR` environment value.
pub fn parse_x11_env_scale(raw: Option<&str>) -> Result<X11EnvScale, String> {
    let Some(var) = raw.map(str::trim) else {
        return Ok(X11EnvScale::Unset);
    };
    if var.is_empty() {
        return Ok(X11EnvScale::Unset);
    }
    if var.eq_ignore_ascii_case("randr") {
        return Ok(X11EnvScale::Randr);
    }
    if let Ok(scale) = var.parse::<f32>() {
        if valid_scale_factor(scale) {
            return Ok(X11EnvScale::Fixed(scale));
        }
        return Err(format!(
            "`{}` must be a positive normal number or `randr`. Got `{}`",
            GPUI_X11_SCALE_FACTOR_ENV, var
        ));
    }
    Err(format!(
        "`{}` must be a positive number or `randr`. Got `{}`",
        GPUI_X11_SCALE_FACTOR_ENV, var
    ))
}

/// Resolves the active X11 scaling policy from `GPUI_X11_SCALE_FACTOR` and optional `Xft.dpi`.
///
/// Precedence:
/// 1. Numeric `GPUI_X11_SCALE_FACTOR` -> fixed process-wide scale.
/// 2. `GPUI_X11_SCALE_FACTOR=randr` -> per-window RandR scale (ignores `Xft.dpi`).
/// 3. Valid `Xft.dpi` -> fixed scale `dpi / 96.0`.
/// 4. Otherwise -> per-window RandR scale.
pub fn resolve_x11_scale_policy(env: X11EnvScale, xft_dpi: Option<f32>) -> X11ScalePolicy {
    match env {
        X11EnvScale::Fixed(scale) => X11ScalePolicy::Fixed(scale),
        X11EnvScale::Randr => X11ScalePolicy::Randr,
        X11EnvScale::Unset => {
            if let Some(dpi) = xft_dpi {
                let scale = dpi / 96.0;
                if valid_scale_factor(scale) {
                    return X11ScalePolicy::Fixed(scale);
                }
            }
            X11ScalePolicy::Randr
        }
    }
}

/// Computes the quantized GPUI scale factor from pixel resolution and physical size in millimeters.
pub fn x11_dpi_factor((width_px, height_px): (u32, u32), (width_mm, height_mm): (u64, u64)) -> f32 {
    if width_px == 0 || height_px == 0 || width_mm == 0 || height_mm == 0 {
        return 1.0;
    }

    let ppmm =
        ((width_px as f64 * height_px as f64) / (width_mm as f64 * height_mm as f64)).sqrt(); // pixels per mm

    const MM_PER_INCH: f64 = 25.4;
    const BASE_DPI: f64 = 96.0;
    const QUANTIZE_STEP: f64 = 12.0; // e.g. 1.25 = 15/12, 1.5 = 18/12, 1.75 = 21/12, 2.0 = 24/12
    const MIN_SCALE: f64 = 1.0;
    const MAX_SCALE: f64 = 20.0;

    let dpi_factor =
        ((ppmm * (QUANTIZE_STEP * MM_PER_INCH / BASE_DPI)).round() / QUANTIZE_STEP).max(MIN_SCALE);

    let validated_factor = if dpi_factor <= MAX_SCALE {
        dpi_factor
    } else {
        MIN_SCALE
    };

    if valid_scale_factor(validated_factor as f32) {
        validated_factor as f32
    } else {
        log::warn!(
            "Calculated DPI factor {} is invalid, using 1.0",
            validated_factor
        );
        1.0
    }
}

fn rect_overlap_area(a: X11Rect, b: X11Rect) -> u128 {
    let ax0 = i64::from(a.x);
    let ay0 = i64::from(a.y);
    let ax1 = ax0 + i64::from(a.width.max(1));
    let ay1 = ay0 + i64::from(a.height.max(1));

    let bx0 = i64::from(b.x);
    let by0 = i64::from(b.y);
    let bx1 = bx0 + i64::from(b.width);
    let by1 = by0 + i64::from(b.height);

    let ox = (ax1.min(bx1) - ax0.max(bx0)).max(0) as u128;
    let oy = (ay1.min(by1) - ay0.max(by0)).max(0) as u128;
    ox * oy
}

fn rect_contains_point(rect: X11Rect, x: i32, y: i32) -> bool {
    if rect.width == 0 || rect.height == 0 {
        return false;
    }
    let px = i64::from(x);
    let py = i64::from(y);
    let rx0 = i64::from(rect.x);
    let ry0 = i64::from(rect.y);
    let rx1 = rx0 + i64::from(rect.width);
    let ry1 = ry0 + i64::from(rect.height);
    px >= rx0 && px < rx1 && py >= ry0 && py < ry1
}

/// Returns `true` if `window` overlaps any non-empty monitor in `monitors`.
pub(crate) fn any_x11_monitor_overlaps(monitors: &[X11Monitor], window: X11Rect) -> bool {
    monitors
        .iter()
        .any(|m| m.rect.width > 0 && m.rect.height > 0 && rect_overlap_area(window, m.rect) > 0)
}

/// Finds the index of the RandR monitor best matching `window` in root-window pixel coordinates.
///
/// Chooses the monitor with the largest overlap area with `window`. Ties prefer the monitor
/// containing the window's center, then a primary monitor, then the earlier monitor in list order.
/// If `window` overlaps no monitor (for example, temporarily off-screen), chooses the monitor
/// closest to `window`'s center.
pub fn match_x11_monitor(monitors: &[X11Monitor], window: X11Rect) -> Option<usize> {
    let wx0 = i64::from(window.x);
    let wy0 = i64::from(window.y);
    let wx1 = wx0 + i64::from(window.width.max(1));
    let wy1 = wy0 + i64::from(window.height.max(1));
    let cx2 = wx0 + wx1;
    let cy2 = wy0 + wy1;

    let mut best_overlap: Option<(usize, u128, bool, bool)> = None;
    let mut best_nearest: Option<(usize, u128, bool)> = None;

    for (idx, monitor) in monitors.iter().enumerate() {
        if monitor.rect.width == 0 || monitor.rect.height == 0 {
            continue;
        }
        let mx0 = i64::from(monitor.rect.x);
        let my0 = i64::from(monitor.rect.y);
        let mx1 = mx0 + i64::from(monitor.rect.width);
        let my1 = my0 + i64::from(monitor.rect.height);

        let area = rect_overlap_area(window, monitor.rect);
        if area > 0 {
            let contains_center =
                cx2 >= 2 * mx0 && cx2 < 2 * mx1 && cy2 >= 2 * my0 && cy2 < 2 * my1;
            let better = match best_overlap {
                None => true,
                Some((_, best_area, best_center, best_primary)) => {
                    (area, contains_center, monitor.primary)
                        > (best_area, best_center, best_primary)
                }
            };
            if better {
                best_overlap = Some((idx, area, contains_center, monitor.primary));
            }
        } else if best_overlap.is_none() {
            let dx = if cx2 < 2 * mx0 {
                2 * mx0 - cx2
            } else if cx2 > 2 * mx1 {
                cx2 - 2 * mx1
            } else {
                0
            } as i128;
            let dy = if cy2 < 2 * my0 {
                2 * my0 - cy2
            } else if cy2 > 2 * my1 {
                cy2 - 2 * my1
            } else {
                0
            } as i128;
            let dist2 = (dx * dx + dy * dy) as u128;
            let better = match best_nearest {
                None => true,
                Some((_, best_dist2, best_primary)) => {
                    dist2 < best_dist2 || (dist2 == best_dist2 && monitor.primary && !best_primary)
                }
            };
            if better {
                best_nearest = Some((idx, dist2, monitor.primary));
            }
        }
    }

    best_overlap
        .map(|(idx, _, _, _)| idx)
        .or_else(|| best_nearest.map(|(idx, _, _)| idx))
}

/// Fallback RandR scale factor when no window geometry is available yet.
///
/// Prefers the primary monitor if it reports valid physical dimensions, otherwise the first
/// monitor with valid physical dimensions, otherwise `1.0`.
pub fn fallback_x11_randr_scale(monitors: &[X11Monitor]) -> f32 {
    if let Some(primary) = monitors
        .iter()
        .find(|m| m.primary)
        .and_then(X11Monitor::scale_factor)
    {
        return primary;
    }
    monitors
        .iter()
        .find_map(X11Monitor::scale_factor)
        .unwrap_or(1.0)
}

/// Resolves the scale factor for a mapped X11 window given its root-window rectangle (if known).
///
/// When `policy` is `X11ScalePolicy::Randr` and `window_rect` matches a monitor whose physical
/// dimensions are unreported (`0` mm), returns `1.0` instead of borrowing another monitor's DPI.
pub fn resolve_x11_window_scale(
    policy: X11ScalePolicy,
    monitors: &[X11Monitor],
    window_rect: Option<X11Rect>,
) -> f32 {
    match policy {
        X11ScalePolicy::Fixed(scale) => scale,
        X11ScalePolicy::Randr => {
            if let Some(rect) = window_rect
                && let Some(idx) = match_x11_monitor(monitors, rect)
            {
                return monitors[idx].scale_factor().unwrap_or(1.0);
            }
            fallback_x11_randr_scale(monitors)
        }
    }
}

/// Resolves the initial scale factor for a window before it is mapped and placed by the WM.
///
/// Precedence under `X11ScalePolicy::Randr`:
/// 1. Parent window's scale (if valid),
/// 2. The RandR monitor strictly containing `pointer_pos` (if any),
/// 3. [`fallback_x11_randr_scale`].
pub fn resolve_x11_initial_scale(
    policy: X11ScalePolicy,
    monitors: &[X11Monitor],
    parent_scale: Option<f32>,
    pointer_pos: Option<(i32, i32)>,
) -> f32 {
    match policy {
        X11ScalePolicy::Fixed(scale) => scale,
        X11ScalePolicy::Randr => {
            if let Some(scale) = parent_scale
                && valid_scale_factor(scale)
            {
                return scale;
            }
            if let Some((px, py)) = pointer_pos {
                // Prefer primary if multiple overlapping/cloned monitors contain the pointer.
                let mut hit: Option<&X11Monitor> = None;
                for m in monitors {
                    if rect_contains_point(m.rect, px, py) {
                        if m.primary {
                            hit = Some(m);
                            break;
                        } else if hit.is_none() {
                            hit = Some(m);
                        }
                    }
                }
                if let Some(m) = hit {
                    return m.scale_factor().unwrap_or(1.0);
                }
            }
            fallback_x11_randr_scale(monitors)
        }
    }
}
