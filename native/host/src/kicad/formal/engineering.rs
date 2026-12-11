//! Engineering bounds over all tolerance corners. Lean: `formal/lean-eda/Eda/Engineering.lean`.
use super::interval::{Expr, I};
use super::Z;

/// Lean `StackSpec`: a dimension chain of `(signed coefficient, toleranced dimension)` and the allowed gap.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StackSpec { pub id: usize, pub links: Vec<(Z, I)>, pub gap: I }
/// Lean `stackInterval`; exact by `stackup_lo_attained` / `stackup_hi_attained`.
pub fn stack_interval(links: &[(Z, I)]) -> I { links.iter().rev().fold(I::point(0), |acc, (k, i)| i.scale(*k).add(acc)) }
/// Lean `checkStackup`. Theorems `checkStackup_sound` (the fit holds for every in-tolerance build) and `checkStackup_complete`
/// (a failure is a real in-tolerance build that does not fit).
pub fn check_stackup(s: &StackSpec) -> bool { stack_interval(&s.links).subset(s.gap) }

/// Lean `DividerSpec`: supply (µV), resistors (mΩ), allowed ADC pin voltage (µV).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DividerSpec { pub id: usize, pub vin: I, pub r1: I, pub r2: I, pub adc: I }
/// Lean `checkDivider`. Theorems `checkDivider_sound` and `checkDivider_complete`.
pub fn check_divider(s: &DividerSpec) -> bool {
    0 < s.r1.lo && 0 < s.r2.lo && 0 <= s.vin.lo && 0 <= s.adc.lo && s.adc.lo <= s.adc.hi
        && s.vin.hi * s.r2.hi <= s.adc.hi * (s.r1.lo + s.r2.hi) && s.adc.lo * (s.r1.hi + s.r2.lo) <= s.vin.lo * s.r2.lo
}

/// Lean `ThermalSpec`: ambient (mK), input and output (mV), load (mA), θja (mK/W), limit (mK).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThermalSpec { pub id: usize, pub ta: I, pub vin: I, pub vout: I, pub iload: I, pub theta: I, pub tj_max: Z }
/// Lean `tjExpr`: `10⁶·Ta + (Vin − Vout)·I·θ`.
pub fn tj_expr() -> Expr {
    use Expr::*;
    Add(Box::new(Mul(Box::new(Const(1_000_000)), Box::new(Var(0)))), Box::new(Mul(Box::new(Mul(Box::new(Sub(Box::new(Var(1)), Box::new(Var(2)))), Box::new(Var(3)))), Box::new(Var(4)))))
}
/// Lean `tjUpper`.
pub fn tj_upper(s: &ThermalSpec) -> Option<Z> {
    let env = |i: usize| match i { 0 => s.ta, 1 => s.vin, 2 => s.vout, 3 => s.iload, 4 => s.theta, _ => I::point(0) };
    tj_expr().ieval(&env).map(|r| r.hi)
}
/// Lean `checkThermal`. Theorem `checkThermal_sound`: `Tj ≤ Tj,max` at every corner.
pub fn check_thermal(s: &ThermalSpec) -> bool { tj_upper(s).is_some_and(|u| u <= 1_000_000 * s.tj_max) }
