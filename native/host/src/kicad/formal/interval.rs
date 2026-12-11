//! Sound integer interval arithmetic. Lean: `formal/lean-eda/Eda/Interval.lean` and `Eda/Arith.lean`.
//! Every operation here is the same integer formula as its Lean definition, so the interval a Rust check computes is the interval
//! the Lean theorem speaks about.
use super::Z;

/// Floor division, Lean's `Int./` for a positive divisor (`Int.ediv`).
pub fn fdiv(a: Z, b: Z) -> Z { a.div_euclid(b) }

/// Lean `Eda.I`: the closed interval `[lo, hi]`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct I { pub lo: Z, pub hi: Z }

impl I {
    pub fn new(lo: Z, hi: Z) -> I { I { lo, hi } }
    /// Lean `I.point`.
    pub fn point(c: Z) -> I { I { lo: c, hi: c } }
    /// Lean `I.Mem`.
    pub fn has(&self, x: Z) -> bool { self.lo <= x && x <= self.hi }
    /// Lean `I.add`; sound by `I.mem_add`.
    pub fn add(self, b: I) -> I { I { lo: self.lo + b.lo, hi: self.hi + b.hi } }
    /// Lean `I.neg`; sound by `I.mem_neg`.
    pub fn neg(self) -> I { I { lo: -self.hi, hi: -self.lo } }
    /// Lean `I.sub`; sound by `I.mem_sub`.
    pub fn sub(self, b: I) -> I { I { lo: self.lo - b.hi, hi: self.hi - b.lo } }
    /// Lean `I.mul` (four corners); sound by `I.mem_mul`.
    pub fn mul(self, b: I) -> I {
        let c = [self.lo * b.lo, self.lo * b.hi, self.hi * b.lo, self.hi * b.hi];
        I { lo: c[0].min(c[1]).min(c[2].min(c[3])), hi: c[0].max(c[1]).max(c[2].max(c[3])) }
    }
    /// Lean `I.scale`; sound by `I.mem_scale`.
    pub fn scale(self, k: Z) -> I { if 0 <= k { I { lo: k * self.lo, hi: k * self.hi } } else { I { lo: k * self.hi, hi: k * self.lo } } }
    /// Lean `I.div`: floor division by a strictly positive interval; sound by `I.mem_div`.
    pub fn div(self, b: I) -> Option<I> {
        if 0 < b.lo { Some(I { lo: fdiv(self.lo, b.lo).min(fdiv(self.lo, b.hi)), hi: fdiv(self.hi, b.lo).max(fdiv(self.hi, b.hi)) }) } else { None }
    }
    /// Lean `I.subset`; `I.mem_of_subset`.
    pub fn subset(self, b: I) -> bool { b.lo <= self.lo && self.hi <= b.hi }
}

/// Lean `Eda.Expr`.
// the whole of Lean's `Expr` is here; the checkers build no negation themselves
#[allow(dead_code)]
#[derive(Clone, Debug)]
pub enum Expr { Const(Z), Var(usize), Add(Box<Expr>, Box<Expr>), Sub(Box<Expr>, Box<Expr>), Neg(Box<Expr>), Mul(Box<Expr>, Box<Expr>), Div(Box<Expr>, Box<Expr>) }

impl Expr {
    /// Lean `Expr.ieval`. Theorem `eval_mem_interval`: the exact value of the expression lies in the result for every assignment
    /// of the variables inside their intervals.
    pub fn ieval(&self, env: &dyn Fn(usize) -> I) -> Option<I> {
        Some(match self {
            Expr::Const(c) => I::point(*c),
            Expr::Var(i) => env(*i),
            Expr::Add(a, b) => a.ieval(env)?.add(b.ieval(env)?),
            Expr::Sub(a, b) => a.ieval(env)?.sub(b.ieval(env)?),
            Expr::Neg(a) => a.ieval(env)?.neg(),
            Expr::Mul(a, b) => a.ieval(env)?.mul(b.ieval(env)?),
            Expr::Div(a, b) => return a.ieval(env)?.div(b.ieval(env)?),
        })
    }
    /// Lean `Expr.eval` (exact; `Div` is floor division by a positive value, 0 for a zero divisor as in Lean).
    pub fn eval(&self, env: &dyn Fn(usize) -> Z) -> Z {
        match self {
            Expr::Const(c) => *c,
            Expr::Var(i) => env(*i),
            Expr::Add(a, b) => a.eval(env) + b.eval(env),
            Expr::Sub(a, b) => a.eval(env) - b.eval(env),
            Expr::Neg(a) => -a.eval(env),
            Expr::Mul(a, b) => a.eval(env) * b.eval(env),
            Expr::Div(a, b) => { let d = b.eval(env); if d == 0 { 0 } else { a.eval(env).div_euclid(d) } }
        }
    }
}

/// Lean `checkExprWithin`; theorem `checkExprWithin_sound`.
pub fn check_expr_within(env: &dyn Fn(usize) -> I, e: &Expr, bound: I) -> bool { e.ieval(env).is_some_and(|r| r.subset(bound)) }

/// Lean `isqrt`: the floor square root, checked (`isqrt_spec`: `s² ≤ n < (s+1)²`; `IsSqrt.unique`: the value is unique, so any
/// correct method agrees with Lean's Newton iteration).
pub fn isqrt(n: Z) -> Option<Z> {
    if n < 0 { return None }
    if n == 0 { return Some(0) }
    let mut x = n;
    for _ in 0..200 { let y = (x + n / x) / 2; if y < x { x = y } else { break } }
    if 0 <= x && x.checked_mul(x).is_some_and(|q| q <= n) && (x + 1).checked_mul(x + 1).is_some_and(|q| n < q) { Some(x) } else { None }
}
