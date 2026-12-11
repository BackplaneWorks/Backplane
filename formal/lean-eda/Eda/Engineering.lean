import Eda.Interval
/-!
# Engineering bounds over all tolerance corners

* `Valid_Stackup` — a mechanical tolerance chain (enclosure, PCB, connector, fastener) keeps its
  gap inside `[gapMin, gapMax]` for *every* combination of dimensions; the bound is tight
  (`stackup_lo_attained`, `stackup_hi_attained`).
* `Valid_Divider` — a resistive divider into an ADC stays inside the input range for every
  supply and resistor value (exact rational inequality, cleared of denominators), with corner
  counterexamples when it does not.
* `Valid_Thermal` — junction temperature `Tj = Ta + (Vin − Vout)·I·θja ≤ Tj,max` over all corners.

Rust mirror: `native/host/src/kicad/formal/engineering.rs`.
-/
namespace Eda

/-! ## Mechanical tolerance stack-up -/

/-- One link of a dimension chain: signed coefficient and the toleranced dimension. -/
abbrev Link := Int × I

/-- Realised gap for concrete dimensions `ds`. -/
def stackValue : List Link → List Int → Int
  | (k, _) :: ls, d :: ds => k * d + stackValue ls ds
  | _, _ => 0

/-- Dimensions `ds` are within tolerance, one per link. -/
def InTol : List Link → List Int → Prop
  | [], [] => True
  | (_, i) :: ls, d :: ds => d ∈ i ∧ InTol ls ds
  | _, _ => False

def stackInterval : List Link → I
  | [] => I.point 0
  | (k, i) :: ls => I.add (I.scale k i) (stackInterval ls)

structure StackSpec where
  id : Nat
  links : List Link
  gap : I
  deriving Repr, Inhabited

def Valid_Stackup (s : StackSpec) : Prop := ∀ ds, InTol s.links ds → stackValue s.links ds ∈ s.gap

def checkStackup (s : StackSpec) : Bool := I.subset (stackInterval s.links) s.gap

theorem stackValue_mem : ∀ (ls : List Link) (ds : List Int), InTol ls ds →
    stackValue ls ds ∈ stackInterval ls := by
  intro ls
  induction ls with
  | nil => intro ds h; cases ds <;> simp_all [InTol, stackValue, stackInterval, I.mem_point]
  | cons l ls ih =>
    intro ds h
    obtain ⟨k, i⟩ := l
    cases ds with
    | nil => simp [InTol] at h
    | cons d ds => exact I.mem_add (I.mem_scale k h.1) (ih ds h.2)

/-- **Stack-up soundness**: the fit holds at every tolerance corner and everywhere in between. -/
theorem checkStackup_sound {s : StackSpec} (h : checkStackup s = true) : Valid_Stackup s :=
  fun ds hd => I.mem_of_subset h (stackValue_mem s.links ds hd)

/-- Worst-case corners. -/
def cornerLo : List Link → List Int
  | [] => []
  | (k, i) :: ls => (if 0 ≤ k then i.lo else i.hi) :: cornerLo ls
def cornerHi : List Link → List Int
  | [] => []
  | (k, i) :: ls => (if 0 ≤ k then i.hi else i.lo) :: cornerHi ls

def WellFormed : List Link → Prop
  | [] => True
  | (_, i) :: ls => i.lo ≤ i.hi ∧ WellFormed ls

theorem cornerLo_inTol : ∀ ls : List Link, WellFormed ls → InTol ls (cornerLo ls) := by
  intro ls
  induction ls with
  | nil => intro _; trivial
  | cons l ls ih =>
    intro h; obtain ⟨k, i⟩ := l
    refine ⟨?_, ih h.2⟩
    have := h.1
    simp only [I.mem_def]; split <;> omega

theorem cornerHi_inTol : ∀ ls : List Link, WellFormed ls → InTol ls (cornerHi ls) := by
  intro ls
  induction ls with
  | nil => intro _; trivial
  | cons l ls ih =>
    intro h; obtain ⟨k, i⟩ := l
    refine ⟨?_, ih h.2⟩
    have := h.1
    simp only [I.mem_def]; split <;> omega

/-- The lower bound is attained: interval stack-up is exact, not merely conservative. -/
theorem stackup_lo_attained : ∀ ls : List Link, stackValue ls (cornerLo ls) = (stackInterval ls).lo := by
  intro ls
  induction ls with
  | nil => rfl
  | cons l ls ih =>
    obtain ⟨k, i⟩ := l
    simp only [cornerLo, stackValue, stackInterval, I.add, I.scale, ih]
    split <;> rfl

theorem stackup_hi_attained : ∀ ls : List Link, stackValue ls (cornerHi ls) = (stackInterval ls).hi := by
  intro ls
  induction ls with
  | nil => rfl
  | cons l ls ih =>
    obtain ⟨k, i⟩ := l
    simp only [cornerHi, stackValue, stackInterval, I.add, I.scale, ih]
    split <;> rfl

/-- **Counterexample witness**: if the check fails, a real in-tolerance build violates the fit. -/
theorem checkStackup_complete {s : StackSpec} (hw : WellFormed s.links)
    (h : checkStackup s = false) : ¬ Valid_Stackup s := by
  intro hv
  have h1 := hv _ (cornerLo_inTol s.links hw)
  have h2 := hv _ (cornerHi_inTol s.links hw)
  rw [stackup_lo_attained] at h1; rw [stackup_hi_attained] at h2
  simp only [checkStackup, I.subset, Bool.and_eq_false_iff, decide_eq_false_iff_not] at h
  simp only [I.mem_def] at h1 h2; omega

/-! ## Voltage divider into an ADC -/

structure DividerSpec where
  id : Nat
  vin : I   -- µV
  r1 : I    -- top resistor (mΩ)
  r2 : I    -- bottom resistor (mΩ)
  adc : I   -- allowed pin voltage (µV)
  deriving Repr, Inhabited

/-- `adc.lo ≤ vin·r2/(r1+r2) ≤ adc.hi` for all values, as an exact inequality without division. -/
def Valid_Divider (s : DividerSpec) : Prop :=
  ∀ vin r1 r2 : Int, vin ∈ s.vin → r1 ∈ s.r1 → r2 ∈ s.r2 →
    s.adc.lo * (r1 + r2) ≤ vin * r2 ∧ vin * r2 ≤ s.adc.hi * (r1 + r2)

def dividerPre (s : DividerSpec) : Bool :=
  decide (0 < s.r1.lo) && decide (0 < s.r2.lo) && decide (0 ≤ s.vin.lo) && decide (0 ≤ s.adc.lo) &&
  decide (s.adc.lo ≤ s.adc.hi)

/-- Worst corners: highest output at `(vin.hi, r1.lo, r2.hi)`, lowest at `(vin.lo, r1.hi, r2.lo)`. -/
def checkDivider (s : DividerSpec) : Bool :=
  dividerPre s &&
  decide (s.vin.hi * s.r2.hi ≤ s.adc.hi * (s.r1.lo + s.r2.hi)) &&
  decide (s.adc.lo * (s.r1.hi + s.r2.lo) ≤ s.vin.lo * s.r2.lo)

theorem checkDivider_sound {s : DividerSpec} (h : checkDivider s = true) : Valid_Divider s := by
  simp only [checkDivider, dividerPre, Bool.and_eq_true, decide_eq_true_eq] at h
  obtain ⟨⟨⟨⟨⟨⟨hr1, hr2⟩, hv0⟩, ha0⟩, haa⟩, hup⟩, hlo⟩ := h
  intro vin r1 r2 hv h1 h2
  simp only [I.mem_def] at hv h1 h2
  constructor
  · -- lower: adc.lo (r1 + r2) ≤ vin r2
    have a1 : s.adc.lo * r1 ≤ s.adc.lo * s.r1.hi := mul_le_mul_left_nonneg ha0 h1.2
    have a2 : s.vin.lo * r2 ≤ vin * r2 := mul_le_mul_right_nonneg (by omega) hv.1
    rcases Int.le_total s.adc.lo s.vin.lo with hc | hc
    · have a3 : (s.vin.lo - s.adc.lo) * s.r2.lo ≤ (s.vin.lo - s.adc.lo) * r2 :=
        mul_le_mul_left_nonneg (by omega) h2.1
      grind
    · -- the check can only pass here when adc.lo = vin.lo = 0
      have e0 : s.adc.lo * (s.r1.hi + s.r2.lo) = s.adc.lo * s.r1.hi + s.adc.lo * s.r2.lo := by grind
      have hav : s.adc.lo = s.vin.lo := by
        apply Int.le_antisymm _ hc
        apply Int.not_lt.mp; intro hlt
        have p1 : 0 < (s.adc.lo - s.vin.lo) * s.r2.lo := Int.mul_pos (by omega) hr2
        have p2 : 0 ≤ s.adc.lo * s.r1.hi := Int.mul_nonneg ha0 (by omega)
        have e1 : (s.adc.lo - s.vin.lo) * s.r2.lo = s.adc.lo * s.r2.lo - s.vin.lo * s.r2.lo := by grind
        omega
      have ha : s.adc.lo = 0 := by
        apply Int.le_antisymm _ ha0
        apply Int.not_lt.mp; intro hlt
        have p1 : 0 < s.adc.lo * s.r1.hi := Int.mul_pos hlt (by omega)
        rw [hav] at e0 hlo p1; omega
      rw [ha, Int.zero_mul]
      exact Int.mul_nonneg (by omega) (by omega)
  · have a1 : s.adc.hi * s.r1.lo ≤ s.adc.hi * r1 := mul_le_mul_left_nonneg (by omega) h1.1
    have a2 : vin * r2 ≤ s.vin.hi * r2 := mul_le_mul_right_nonneg (by omega) hv.2
    rcases Int.le_total s.vin.hi s.adc.hi with hc | hc
    · have a3 : 0 ≤ (s.adc.hi - s.vin.hi) * r2 := Int.mul_nonneg (by omega) (by omega)
      have a4 : 0 ≤ s.adc.hi * r1 := Int.mul_nonneg (by omega) (by omega)
      grind
    · have a3 : (s.vin.hi - s.adc.hi) * r2 ≤ (s.vin.hi - s.adc.hi) * s.r2.hi :=
        mul_le_mul_left_nonneg (by omega) h2.2
      grind

/-- **Counterexample witness**: with sane inputs, a failed check means one of the two named
corners really drives the ADC pin out of range. -/
theorem checkDivider_complete {s : DividerSpec} (hpre : dividerPre s = true)
    (hw : s.vin.lo ≤ s.vin.hi ∧ s.r1.lo ≤ s.r1.hi ∧ s.r2.lo ≤ s.r2.hi)
    (h : checkDivider s = false) : ¬ Valid_Divider s := by
  intro hv
  have c1 := hv s.vin.hi s.r1.lo s.r2.hi (by simp only [I.mem_def]; omega)
    (by simp only [I.mem_def]; omega) (by simp only [I.mem_def]; omega)
  have c2 := hv s.vin.lo s.r1.hi s.r2.lo (by simp only [I.mem_def]; omega)
    (by simp only [I.mem_def]; omega) (by simp only [I.mem_def]; omega)
  simp only [checkDivider, hpre, Bool.true_and, Bool.and_eq_false_iff, decide_eq_false_iff_not] at h
  omega

/-! ## Junction temperature of a linear regulator -/

structure ThermalSpec where
  id : Nat
  ta : I      -- ambient (mK)
  vin : I     -- mV
  vout : I    -- mV
  iload : I   -- mA
  theta : I   -- junction-to-ambient (mK/W)
  tjMax : Int -- mK
  deriving Repr, Inhabited

/-- `10⁶·Tj` in mK: `10⁶·Ta + (Vin − Vout)[mV]·I[mA]·θ[mK/W]` (µW × mK/W = 10⁻⁶ mK). -/
def tjExpr : Expr :=
  .add (.mul (.const 1000000) (.var 0)) (.mul (.mul (.sub (.var 1) (.var 2)) (.var 3)) (.var 4))

def thermalEnv (s : ThermalSpec) : Nat → I
  | 0 => s.ta | 1 => s.vin | 2 => s.vout | 3 => s.iload | 4 => s.theta | _ => I.point 0

def Valid_Thermal (s : ThermalSpec) : Prop :=
  ∀ ta vin vout i th : Int, ta ∈ s.ta → vin ∈ s.vin → vout ∈ s.vout → i ∈ s.iload → th ∈ s.theta →
    1000000 * ta + (vin - vout) * i * th ≤ 1000000 * s.tjMax

/-- Worst-case `10⁶·Tj` upper bound (for reporting the margin). -/
def tjUpper (s : ThermalSpec) : Option Int := (tjExpr.ieval (thermalEnv s)).map (·.hi)

def checkThermal (s : ThermalSpec) : Bool :=
  match tjExpr.ieval (thermalEnv s) with
  | some r => decide (r.hi ≤ 1000000 * s.tjMax)
  | none => false

theorem checkThermal_sound {s : ThermalSpec} (h : checkThermal s = true) : Valid_Thermal s := by
  intro ta vin vout i th h0 h1 h2 h3 h4
  simp only [checkThermal] at h
  split at h
  · rename_i r hr
    simp only [decide_eq_true_eq] at h
    let env : Nat → Int := fun n => match n with
      | 0 => ta | 1 => vin | 2 => vout | 3 => i | 4 => th | _ => 0
    have henv : ∀ n, env n ∈ thermalEnv s n := by
      intro n
      match n with
      | 0 => exact h0 | 1 => exact h1 | 2 => exact h2 | 3 => exact h3 | 4 => exact h4
      | _ + 5 => exact I.mem_point 0
    have := eval_mem_interval env (thermalEnv s) henv tjExpr r hr
    simp only [I.mem_def] at this
    have e : tjExpr.eval env = 1000000 * ta + (vin - vout) * i * th := rfl
    omega
  · cases h

end Eda
