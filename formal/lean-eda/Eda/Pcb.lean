import Eda.Polygon
import Eda.Graph
/-!
# PCB layout invariants that DRC does not check

Board model (integer nanometres) and the geometric invariants:

* `Valid_Moat`      — no copper of any kind, on any layer in range, anywhere inside an HV moat;
* `Valid_Return`    — every point under a high-speed trace lies over reference-plane copper;
* `Valid_Stitch`    — every signal layer transition has a return via within distance `d`;
* `Valid_Loop`      — hot-loop area bound, layer restriction, sensitive-trace keep-out;
* `Valid_Keepout3D` — 3-D component envelopes are pairwise disjoint.

Each has a checker returning violation witnesses and a theorem `*_sound`.

Rust mirror: `native/host/src/kicad/formal/pcb.rs`.
-/
namespace Eda

structure Track where
  id : Nat
  net : Nat
  layer : Nat
  a : Pt
  b : Pt
  w : Int
  deriving Repr, Inhabited

structure Via where
  id : Nat
  net : Nat
  c : Pt
  dia : Int
  l0 : Nat
  l1 : Nat
  deriving Repr, Inhabited

structure Pad where
  id : Nat
  net : Nat
  l0 : Nat
  l1 : Nat
  r : Rect
  deriving Repr, Inhabited

structure Fill where
  id : Nat
  net : Nat
  layer : Nat
  poly : List Pt
  deriving Repr, Inhabited

structure Board where
  tracks : List Track := []
  vias : List Via := []
  pads : List Pad := []
  fills : List Fill := []
  deriving Repr, Inhabited

/-- Half width, rounded up (conservative for odd widths). -/
def halfW (w : Int) : Int := (w + 1) / 2

/-- Copper point sets (exact Euclidean semantics on the nanometre lattice). -/
def Track.Copper (t : Track) (p : Pt) : Prop := InCapsule t.a t.b (halfW t.w) p
def Via.Copper (v : Via) (p : Pt) : Prop := InCapsule v.c v.c (halfW v.dia) p
def Pad.Copper (pd : Pad) (p : Pt) : Prop := p ∈ pd.r
def Fill.Copper (f : Fill) (p : Pt) : Prop := insideEO f.poly p = true

theorem filter_map_nil {α β : Type} {l : List α} {p : α → Bool} {f : α → β}
    (h : (l.filter p).map f = []) : ∀ x ∈ l, p x = false := by
  intro x hx
  have h' : l.filter p = [] := by simpa using h
  rw [List.filter_eq_nil_iff] at h'
  simpa using h' x hx

/-! ## HV moat: a multi-layer keep-out volume -/

/-- A keep-out volume: rectangle `r` on copper layers `l0..l1` (inclusive). -/
structure Moat where
  id : Nat
  r : Rect
  l0 : Nat
  l1 : Nat
  deriving Repr, Inhabited

def Valid_Moat (b : Board) (m : Moat) : Prop :=
  ∀ p : Pt, p ∈ m.r →
    (∀ t ∈ b.tracks, m.l0 ≤ t.layer → t.layer ≤ m.l1 → ¬ t.Copper p) ∧
    (∀ v ∈ b.vias, m.l0 ≤ v.l1 → v.l0 ≤ m.l1 → ¬ v.Copper p) ∧
    (∀ pd ∈ b.pads, m.l0 ≤ pd.l1 → pd.l0 ≤ m.l1 → ¬ pd.Copper p) ∧
    (∀ f ∈ b.fills, m.l0 ≤ f.layer → f.layer ≤ m.l1 → ¬ f.Copper p)

def trackInMoat (m : Moat) (t : Track) : Bool :=
  decide (m.l0 ≤ t.layer) && decide (t.layer ≤ m.l1) && !capsuleClearsRect t.a t.b (halfW t.w) m.r
def viaInMoat (m : Moat) (v : Via) : Bool :=
  decide (m.l0 ≤ v.l1) && decide (v.l0 ≤ m.l1) && !capsuleClearsRect v.c v.c (halfW v.dia) m.r
def padInMoat (m : Moat) (pd : Pad) : Bool :=
  decide (m.l0 ≤ pd.l1) && decide (pd.l0 ≤ m.l1) && !rectsDisjoint pd.r m.r
def fillInMoat (m : Moat) (f : Fill) : Bool :=
  decide (m.l0 ≤ f.layer) && decide (f.layer ≤ m.l1) && !polyClearsRect f.poly m.r

/-- Violation witnesses as `(kind, id)` with kind 0 = track, 1 = via, 2 = pad, 3 = zone fill. -/
def moatViolations (b : Board) (m : Moat) : List (Nat × Nat) :=
  ((b.tracks.filter (trackInMoat m)).map fun t => (0, t.id)) ++
  ((b.vias.filter (viaInMoat m)).map fun v => (1, v.id)) ++
  ((b.pads.filter (padInMoat m)).map fun pd => (2, pd.id)) ++
  ((b.fills.filter (fillInMoat m)).map fun f => (3, f.id))

def checkMoat (b : Board) (m : Moat) : Bool := (moatViolations b m).isEmpty

/-- **Moat soundness**: a passing check means the keep-out volume holds no copper at all. -/
theorem checkMoat_sound {b : Board} {m : Moat} (h : checkMoat b m = true) : Valid_Moat b m := by
  simp only [checkMoat, moatViolations, List.isEmpty_iff, List.append_eq_nil_iff] at h
  obtain ⟨⟨⟨ht, hv⟩, hp⟩, hf⟩ := h
  intro p hp'
  refine ⟨fun t ht' h0 h1 hc => ?_, fun v hv' h0 h1 hc => ?_, fun pd hpd h0 h1 hc => ?_,
    fun f hf' h0 h1 hc => ?_⟩
  · have := filter_map_nil ht t ht'
    simp only [trackInMoat, h0, h1, decide_true, Bool.true_and, Bool.not_eq_false'] at this
    exact capsuleClearsRect_sound this p hp' hc
  · have := filter_map_nil hv v hv'
    simp only [viaInMoat, h0, h1, decide_true, Bool.true_and, Bool.not_eq_false'] at this
    exact capsuleClearsRect_sound this p hp' hc
  · have := filter_map_nil hp pd hpd
    simp only [padInMoat, h0, h1, decide_true, Bool.true_and, Bool.not_eq_false'] at this
    exact rectsDisjoint_sound this p hc hp'
  · have := filter_map_nil hf f hf'
    simp only [fillInMoat, h0, h1, decide_true, Bool.true_and, Bool.not_eq_false'] at this
    have := polyClearsRect_sound this p hp'
    simp only [Fill.Copper] at hc; rw [hc] at this; cases this

/-- **Counterexample witness** for pads: a reported pad really has a copper point in the moat. -/
theorem padInMoat_witness {m : Moat} {pd : Pad} (h : padInMoat m pd = true)
    (hpd : pd.r.x0 ≤ pd.r.x1 ∧ pd.r.y0 ≤ pd.r.y1) (hm : m.r.x0 ≤ m.r.x1 ∧ m.r.y0 ≤ m.r.y1) :
    ∃ p : Pt, p ∈ m.r ∧ pd.Copper p := by
  simp only [padInMoat, Bool.and_eq_true, Bool.not_eq_true'] at h
  have := rectsDisjoint_complete hpd hm h.2
  exact ⟨_, this.2, this.1⟩

/-- **Counterexample witness** for tracks: an endpoint inside the moat is copper inside the moat. -/
theorem track_endpoint_witness {m : Moat} {t : Track} (hw : 0 ≤ t.w) (h : t.a ∈ m.r) :
    ∃ p : Pt, p ∈ m.r ∧ t.Copper p :=
  ⟨t.a, h, endpoint_in_capsule t.a t.b (by simp only [halfW]; omega)⟩

/-! ## Reference-plane continuity under high-speed traces -/

/-- Tracks of net `net` on `layer` must run entirely over `refNet` copper on `refLayer`. -/
structure ReturnSpec where
  id : Nat
  net : Nat
  layer : Nat
  refNet : Nat
  refLayer : Nat
  deriving Repr, Inhabited

def Valid_Return (b : Board) (s : ReturnSpec) : Prop :=
  ∀ t ∈ b.tracks, t.net = s.net → t.layer = s.layer → ∀ p : Pt, t.Copper p →
    ∃ f ∈ b.fills, f.net = s.refNet ∧ f.layer = s.refLayer ∧ f.Copper p

/-- Bounding box of the track copper. -/
def Track.box (t : Track) : Rect :=
  ⟨min t.a.x t.b.x - halfW t.w, min t.a.y t.b.y - halfW t.w,
   max t.a.x t.b.x + halfW t.w, max t.a.y t.b.y + halfW t.w⟩

def trackCovered (b : Board) (s : ReturnSpec) (t : Track) : Bool :=
  decide (0 ≤ t.w) &&
  b.fills.any fun f => f.net == s.refNet && f.layer == s.refLayer && polyCoversRect f.poly t.box

def returnViolations (b : Board) (s : ReturnSpec) : List Nat :=
  (b.tracks.filter fun t => t.net == s.net && t.layer == s.layer && !trackCovered b s t).map (·.id)

def checkReturn (b : Board) (s : ReturnSpec) : Bool := (returnViolations b s).isEmpty

/-- **Return-path soundness**: no point of the trace is over a plane gap, split or void. -/
theorem checkReturn_sound {b : Board} {s : ReturnSpec} (h : checkReturn b s = true) :
    Valid_Return b s := by
  simp only [checkReturn, returnViolations, List.isEmpty_iff] at h
  intro t ht hn hl p hc
  have := filter_map_nil h t ht
  simp only [hn, hl, beq_self_eq_true, Bool.true_and, Bool.not_eq_false'] at this
  simp only [trackCovered, Bool.and_eq_true, decide_eq_true_eq, List.any_eq_true, beq_iff_eq] at this
  obtain ⟨hw, f, hf, ⟨hfn, hfl⟩, hcov⟩ := this
  refine ⟨f, hf, hfn, hfl, ?_⟩
  apply polyCoversRect_sound hcov
  have hb := capsule_bbox (show 0 ≤ halfW t.w by simp only [halfW]; omega) hc
  simp only [Rect.mem_def, Track.box]; omega

/-! ## Stitching vias at layer transitions -/

structure StitchSpec where
  id : Nat
  net : Nat
  refNet : Nat
  dmax : Int
  deriving Repr, Inhabited

def Valid_Stitch (b : Board) (s : StitchSpec) : Prop :=
  ∀ v ∈ b.vias, v.net = s.net →
    ∃ g ∈ b.vias, g.net = s.refNet ∧ dist2 v.c g.c ≤ s.dmax * s.dmax

def viaStitched (b : Board) (s : StitchSpec) (v : Via) : Bool :=
  b.vias.any fun g => g.net == s.refNet && decide (dist2 v.c g.c ≤ s.dmax * s.dmax)

def stitchViolations (b : Board) (s : StitchSpec) : List Nat :=
  (b.vias.filter fun v => v.net == s.net && !viaStitched b s v).map (·.id)

def checkStitch (b : Board) (s : StitchSpec) : Bool := (stitchViolations b s).isEmpty

/-- Stitching is decided exactly: the check passes iff the invariant holds. -/
theorem checkStitch_iff {b : Board} {s : StitchSpec} : checkStitch b s = true ↔ Valid_Stitch b s := by
  simp only [checkStitch, stitchViolations, List.isEmpty_iff]
  constructor
  · intro h v hv hn
    have := filter_map_nil h v hv
    simp only [hn, beq_self_eq_true, Bool.true_and, Bool.not_eq_false'] at this
    simp only [viaStitched, List.any_eq_true, Bool.and_eq_true, beq_iff_eq, decide_eq_true_eq] at this
    exact this
  · intro h
    simp only [List.map_eq_nil_iff, List.filter_eq_nil_iff]
    intro v hv hbad
    simp only [Bool.and_eq_true, beq_iff_eq, Bool.not_eq_true'] at hbad
    obtain ⟨g, hg, hgn, hd⟩ := h v hv hbad.1
    have : viaStitched b s v = true := by
      simp only [viaStitched, List.any_eq_true, Bool.and_eq_true, beq_iff_eq, decide_eq_true_eq]
      exact ⟨g, hg, hgn, hd⟩
    rw [this] at hbad; exact absurd hbad.2 (by simp)

theorem checkStitch_sound {b : Board} {s : StitchSpec} (h : checkStitch b s = true) :
    Valid_Stitch b s := checkStitch_iff.mp h

/-! ## Critical current loops -/

/-- Twice the signed area of a closed polygon (shoelace formula). -/
def area2 (poly : List Pt) : Int := sumBy (fun e => e.1.x * e.2.y - e.2.x * e.1.y) (edges poly)

def translate (d : Pt) (poly : List Pt) : List Pt := poly.map fun p => ⟨p.x + d.x, p.y + d.y⟩

theorem sumBy_chain_telescope (g : Pt → Int) (first : Pt) : ∀ (l : List Pt) (v : Pt),
    sumBy (fun e => g e.2 - g e.1) (chain first (v :: l)) = g first - g v := by
  intro l
  induction l with
  | nil => intro v; simp [chain, sumBy]
  | cons w rest ih => intro v; simp only [chain, sumBy]; rw [ih w]; omega

theorem chain_map (f : Pt → Pt) (first : Pt) : ∀ (l : List Pt),
    chain (f first) (l.map f) = (chain first l).map fun e => (f e.1, f e.2) := by
  intro l
  induction l with
  | nil => rfl
  | cons v rest ih =>
    cases rest with
    | nil => rfl
    | cons w r => simp only [List.map_cons, chain] at ih ⊢; rw [ih]

theorem sumBy_map {α β : Type} (f : β → Int) (g : α → β) (l : List α) :
    sumBy f (l.map g) = sumBy (fun a => f (g a)) l := by
  induction l with
  | nil => rfl
  | cons a l ih => simp only [List.map_cons, sumBy, ih]

/-- The enclosed area does not depend on where the board origin is. -/
theorem area2_translate (d : Pt) (poly : List Pt) : area2 (translate d poly) = area2 poly := by
  cases poly with
  | nil => rfl
  | cons v rest =>
    simp only [area2, translate, edges, List.map_cons]
    have := chain_map (fun p : Pt => (⟨p.x + d.x, p.y + d.y⟩ : Pt)) v (v :: rest)
    simp only [List.map_cons] at this
    rw [this, sumBy_map]
    have hexp : ∀ e : Pt × Pt, (e.1.x + d.x) * (e.2.y + d.y) - (e.2.x + d.x) * (e.1.y + d.y) =
        (e.1.x * e.2.y - e.2.x * e.1.y) +
          ((d.x * e.2.y - d.y * e.2.x) - (d.x * e.1.y - d.y * e.1.x)) := by
      intro e; grind
    rw [sumBy_congr (fun e _ => hexp e), sumBy_add,
      sumBy_chain_telescope (fun p => d.x * p.y - d.y * p.x)]
    omega

structure LoopSpec where
  id : Nat
  /-- ordered vertices of the current loop -/
  poly : List Pt
  /-- bound on twice the enclosed area (nm²) -/
  amax2 : Int
  /-- nets forming the loop and the layers they may use -/
  net : Nat
  l0 : Nat
  l1 : Nat
  /-- sensitive net that must stay out of `keep` -/
  sens : Nat
  keep : Rect
  deriving Repr, Inhabited

def Valid_Loop (b : Board) (s : LoopSpec) : Prop :=
  (-s.amax2 ≤ area2 s.poly ∧ area2 s.poly ≤ s.amax2) ∧
  (∀ t ∈ b.tracks, t.net = s.net → s.l0 ≤ t.layer ∧ t.layer ≤ s.l1) ∧
  (∀ p : Pt, p ∈ s.keep → (∀ t ∈ b.tracks, t.net = s.sens → ¬ t.Copper p) ∧
    (∀ v ∈ b.vias, v.net = s.sens → ¬ v.Copper p))

/-- Witnesses `(kind, id)`: 0 = area exceeded, 1 = loop track off its layers,
2 = sensitive track in keep-out, 3 = sensitive via in keep-out. -/
def loopViolations (b : Board) (s : LoopSpec) : List (Nat × Nat) :=
  (if -s.amax2 ≤ area2 s.poly ∧ area2 s.poly ≤ s.amax2 then [] else [(0, s.id)]) ++
  ((b.tracks.filter fun t => t.net == s.net && !(decide (s.l0 ≤ t.layer) && decide (t.layer ≤ s.l1))).map
    fun t => (1, t.id)) ++
  ((b.tracks.filter fun t => t.net == s.sens && !capsuleClearsRect t.a t.b (halfW t.w) s.keep).map
    fun t => (2, t.id)) ++
  ((b.vias.filter fun v => v.net == s.sens && !capsuleClearsRect v.c v.c (halfW v.dia) s.keep).map
    fun v => (3, v.id))

def checkLoop (b : Board) (s : LoopSpec) : Bool := (loopViolations b s).isEmpty

theorem checkLoop_sound {b : Board} {s : LoopSpec} (h : checkLoop b s = true) : Valid_Loop b s := by
  simp only [checkLoop, loopViolations, List.isEmpty_iff, List.append_eq_nil_iff] at h
  obtain ⟨⟨⟨ha, hl⟩, ht⟩, hv⟩ := h
  refine ⟨?_, fun t ht' hn => ?_, fun p hp => ⟨fun t ht' hn hc => ?_, fun v hv' hn hc => ?_⟩⟩
  · split at ha
    · assumption
    · cases ha
  · have := filter_map_nil hl t ht'
    simp only [hn, beq_self_eq_true, Bool.true_and, Bool.not_eq_false', Bool.and_eq_true,
      decide_eq_true_eq] at this
    exact this
  · have := filter_map_nil ht t ht'
    simp only [hn, beq_self_eq_true, Bool.true_and, Bool.not_eq_false'] at this
    exact capsuleClearsRect_sound this p hp hc
  · have := filter_map_nil hv v hv'
    simp only [hn, beq_self_eq_true, Bool.true_and, Bool.not_eq_false'] at this
    exact capsuleClearsRect_sound this p hp hc

/-! ## 3-D mechanical keep-outs -/

/-- A component envelope: courtyard footprint extruded over `[z0, z1]`. -/
structure Box3 where
  id : Nat
  x0 : Int
  y0 : Int
  z0 : Int
  x1 : Int
  y1 : Int
  z1 : Int
  deriving Repr, Inhabited

def Box3.Mem (b : Box3) (x y z : Int) : Prop :=
  b.x0 ≤ x ∧ x ≤ b.x1 ∧ b.y0 ≤ y ∧ y ≤ b.y1 ∧ b.z0 ≤ z ∧ z ≤ b.z1

/-- Envelopes may touch but not interpenetrate. -/
def boxesClear (a b : Box3) : Bool :=
  decide (a.x1 ≤ b.x0) || decide (b.x1 ≤ a.x0) || decide (a.y1 ≤ b.y0) || decide (b.y1 ≤ a.y0) ||
  decide (a.z1 ≤ b.z0) || decide (b.z1 ≤ a.z0)

/-- Open-interior overlap: a point strictly inside both. -/
def Box3.Interior (b : Box3) (x y z : Int) : Prop :=
  b.x0 < x ∧ x < b.x1 ∧ b.y0 < y ∧ y < b.y1 ∧ b.z0 < z ∧ z < b.z1

/-- Colliding pairs among `a :: rest` (ordered pairs, earlier first). -/
def collisions : List Box3 → List (Nat × Nat)
  | [] => []
  | a :: rest => ((rest.filter fun b => !boxesClear a b).map fun b => (a.id, b.id)) ++ collisions rest

def Valid_Keepout3D : List Box3 → Prop
  | [] => True
  | a :: rest => (∀ b ∈ rest, ∀ x y z : Int, a.Interior x y z → b.Interior x y z → False) ∧
      Valid_Keepout3D rest

def checkKeepout3D (bs : List Box3) : Bool := (collisions bs).isEmpty

theorem checkKeepout3D_sound : ∀ {bs : List Box3}, checkKeepout3D bs = true → Valid_Keepout3D bs := by
  intro bs
  induction bs with
  | nil => intro _; trivial
  | cons a rest ih =>
    intro h
    simp only [checkKeepout3D, collisions, List.isEmpty_iff, List.append_eq_nil_iff] at h
    refine ⟨fun b hb x y z ha hb' => ?_, ih (by simp only [checkKeepout3D, List.isEmpty_iff]; exact h.2)⟩
    have := filter_map_nil h.1 b hb
    simp only [Bool.not_eq_false', boxesClear, Bool.or_eq_true, decide_eq_true_eq] at this
    simp only [Box3.Interior] at ha hb'; omega

/-- **Counterexample witness** (doubled coordinates so the midpoint is exact): a reported pair of
non-degenerate envelopes shares an interior point. -/
theorem boxesClear_complete {a b : Box3} (h : boxesClear a b = false)
    (ha : a.x0 < a.x1 ∧ a.y0 < a.y1 ∧ a.z0 < a.z1) (hb : b.x0 < b.x1 ∧ b.y0 < b.y1 ∧ b.z0 < b.z1) :
    ∃ x y z : Int,
      (2 * a.x0 < x ∧ x < 2 * a.x1 ∧ 2 * a.y0 < y ∧ y < 2 * a.y1 ∧ 2 * a.z0 < z ∧ z < 2 * a.z1) ∧
      (2 * b.x0 < x ∧ x < 2 * b.x1 ∧ 2 * b.y0 < y ∧ y < 2 * b.y1 ∧ 2 * b.z0 < z ∧ z < 2 * b.z1) := by
  simp only [boxesClear, Bool.or_eq_false_iff, decide_eq_false_iff_not] at h
  exact ⟨max a.x0 b.x0 + min a.x1 b.x1, max a.y0 b.y0 + min a.y1 b.y1,
    max a.z0 b.z0 + min a.z1 b.z1, by omega, by omega⟩

end Eda
