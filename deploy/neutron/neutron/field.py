"""Quasi-TEM transmission lines on a nonuniform 2D electrostatic mesh."""

from functools import lru_cache
import math


def _axis(np, breaks, h):
    """Grade the grid toward interfaces and conductor corners."""
    points = [0.0]
    for stop in sorted(set(breaks)):
        start = points[-1]
        span = stop - start
        if span <= h * 1e-9:
            continue
        if span > 4 * h and stop != max(breaks):
            # Mirror the grading about the midpoint. In the odd-mode
            # half-domain the conductor is at the *far* end of the gap.
            half = np.geomspace(h / 80, span / 2, 36)
            points.extend(start + half)
            points.extend(stop - half[-2::-1])
            points.append(stop)
        elif span > 4 * h:
            points.extend(start + np.geomspace(h / 40, span, 32))
        else:
            n = max(4, math.ceil(16 * math.sqrt(span / h)))
            points.extend(start + span * (1 - np.cos(np.arange(1, n + 1) * math.pi / n)) / 2)
        points[-1] = stop
    return np.array(points)


def _capacity(np, x, y, dielectric, copper, fixed):
    # Each rectangular cell contributes half its displacement flux to
    # each parallel edge. This enforces continuity at material boundaries.
    dx, dy = np.diff(x)[None, :], np.diff(y)[:, None]
    horizontal = dielectric * dy / (2 * dx)
    vertical = dielectric * dx / (2 * dy)
    gx = np.pad(horizontal, ((1, 0), (0, 0))) + np.pad(horizontal, ((0, 1), (0, 0)))
    gy = np.pad(vertical, ((0, 0), (1, 0))) + np.pad(vertical, ((0, 0), (0, 1)))
    diag = np.zeros(copper.shape)
    diag[:, 1:] += gx
    diag[:, :-1] += gx
    diag[1:] += gy
    diag[:-1] += gy

    def laplace(v):
        result = diag * v
        result[:, :-1] -= gx * v[:, 1:]
        result[:, 1:] -= gx * v[:, :-1]
        result[:-1] -= gy * v[1:]
        result[1:] -= gy * v[:-1]
        result[fixed] = 0
        return result

    # Preconditioned conjugate gradients with fixed-potential nodes removed.
    v = copper.astype(float)
    r = -laplace(v)
    direction = r / diag
    rz = (r * direction).sum()
    tol = rz * 1e-16
    for _ in range(2000):
        product = laplace(direction)
        step = rz / (direction * product).sum()
        v += step * direction
        r -= step * product
        z = r / diag
        new = (r * z).sum()
        if new < tol:
            break
        direction = z + (new / rz) * direction
        rz = new
    else:
        raise ArithmeticError("Electrostatic field solver did not converge")
    # Energy at 1 V, in units of epsilon_0.
    return float((gx * np.diff(v, axis=1) ** 2).sum() + (gy * np.diff(v, axis=0) ** 2).sum())


@lru_cache(maxsize=256)
def solve(w, h, t, er, gap, top, mask, mask_er):
    import numpy as np

    # Odd symmetry between opposite-polarity traces. For one trace the
    # centreline has zero normal field and we integrate half the conductor.
    left, right = (gap / 2, gap / 2 + w) if gap else (0, w / 2)
    upper = h + t
    coat = 0 if top else mask
    x = _axis(np, [max(0, left - coat), left, right, right + coat, right + coat + 14 * h], h)
    y = _axis(
        np, [h, upper, upper + top] if top else [h, h + mask, upper, upper + mask, upper + mask + 14 * h], h
    )
    copper = (x >= left) & (x <= right) & (y[:, None] >= h) & (y[:, None] <= upper)
    fixed = copper.copy()
    fixed[0] = True
    if top:
        fixed[-1] = True
    if gap:
        fixed[:, 0] = True
    vacuum = _capacity(np, x, y, 1.0, copper, fixed)
    if top:
        loaded = er * vacuum
    else:
        # A conformal layer coats the substrate, sidewalls and trace top.
        lateral = (x[1:] + x[:-1]) / 2
        mid = (y[1:] + y[:-1])[:, None] / 2
        wall = (lateral >= left - mask) & (lateral <= right + mask)
        coated = (mid < h + mask) | (wall & (mid < upper + mask))
        eps = np.where(mid < h, er, np.where(coated & (mask > 0), mask_er, 1.0))
        loaded = _capacity(np, x, y, eps, copper, fixed)
    z = 376.730313668 / math.sqrt(vacuum * loaded)
    return (2 * z if gap else z / 2), loaded / vacuum


def calc_impedance(
    mode: str,
    width_mm: float,
    h_mm: float,
    er: float = 4.05,
    t_mm: float = 0.035,
    gap_mm: float | None = None,
    h2_mm: float | None = None,
    mask_mm: float = 0.015,
    mask_er: float = 3.5,
) -> dict:
    if mode not in ("microstrip_se", "microstrip_diff", "stripline_se", "stripline_diff"):
        raise ValueError(f"Unknown mode {mode!r}")
    if min(width_mm, h_mm) <= 0 or min(t_mm, mask_mm) < 0 or min(er, mask_er) < 1:
        raise ValueError("Invalid trace, dielectric or mask parameters")
    top = (h_mm if h2_mm is None else h2_mm) if mode.startswith("stripline") else None
    gap = gap_mm if mode.endswith("_diff") else None
    if (top is not None and top <= 0) or (mode.endswith("_diff") and (not gap or gap <= 0)):
        raise ValueError("Positive plane spacing and differential gap required")
    args = width_mm, h_mm, t_mm, er
    z, eff = solve(*args, gap, top, mask_mm, mask_er)
    result = dict(
        mode=mode,
        width_mm=width_mm,
        h_mm=h_mm,
        er_eff=round(eff, 4),
        solver="2D finite difference",
        t_mm=t_mm,
    )
    if top:
        result["b_mm"] = round(h_mm + top + t_mm, 5)
    else:
        result.update(mask_mm=mask_mm, mask_er=mask_er)
    if gap:
        se, _ = solve(*args, None, top, mask_mm, mask_er)
        result.update(zdiff_ohm=round(z, 2), z0_se_ohm=round(se, 2), gap_mm=gap)
    else:
        result["z0_ohm"] = round(z, 2)
    return result


def solve_impedance_width(
    mode: str,
    target_ohm: float,
    h_mm: float,
    er: float = 4.05,
    t_mm: float = 0.035,
    gap_mm: float | None = None,
    h2_mm: float | None = None,
    mask_mm: float = 0.015,
    mask_er: float = 3.5,
) -> dict:
    lo, hi = 0.005, max(2.5, 10 * h_mm)
    key = "zdiff_ohm" if mode.endswith("_diff") else "z0_ohm"
    for _ in range(18):
        mid = round((lo + hi) / 2, 5)
        result = calc_impedance(mode, mid, h_mm, er, t_mm, gap_mm, h2_mm, mask_mm, mask_er)
        error = result[key] - target_ohm
        if abs(error) < 0.02:
            break
        if error > 0:
            lo = mid
        else:
            hi = mid
    if abs(error) > 0.1:
        raise ValueError("Target outside the solvable width range")
    return dict(result, target_ohm=target_ohm)
