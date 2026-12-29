/-
  GerberIso.Polarity — the image of a layer under LPD / LPC, exactly.

  RS-274X: objects are laid down in file order; a dark object (LPD) adds its points, a clear one
  (LPC) takes its points away from what is there so far.  `occ objs p` is that, point by point.

  1. `occ_iff`            copper at `p`  ⇔  some dark object covers `p` and no clear object after it does.
  2. `lpc_trap`           a point under a clear object with no dark object after it is not copper,
                          whatever the object under it claims to be (its X2 net attribute included).
  3. `negative_layer`     a negative file (TF.FilePolarity,Negative) inside its frame is the complement.
  4. `cut_exact`, `resid_exact`, `atoms_exact`
                          the copper of a layer is exactly the union of convex ATOMS: each dark piece
                          with the clear polygons after it cut out (a polygon minus a convex polygon is
                          a union of convex polygons with integer half-planes, on the lattice).
-/
import GerberIso.Cert

namespace GerberIso

/-- An object of the image: dark or clear, a union of convex pieces. -/
structure Obj where
  dark : Bool
  pieces : List Prim
deriving Repr

def Obj.covers (o : Obj) (p : Pt) : Bool := o.pieces.any (·.covers p)

def paint (p : Pt) (cu : Bool) (o : Obj) : Bool := if o.covers p then o.dark else cu

/-- The copper-occupancy predicate of a layer: its objects painted in order. -/
def occFrom (init : Bool) (objs : List Obj) (p : Pt) : Bool := objs.foldl (paint p) init
def occ (objs : List Obj) (p : Pt) : Bool := occFrom false objs p

/-- No clear object of the list covers `p`. -/
def NoClear (objs : List Obj) (p : Pt) : Prop := ∀ o ∈ objs, o.dark = false → o.covers p = false

/-- Some dark object of the list covers `p`, and no clear object after it does. -/
def LastDark (objs : List Obj) (p : Pt) : Prop :=
  ∃ pre o post, objs = pre ++ o :: post ∧ o.dark = true ∧ o.covers p = true ∧ NoClear post p

theorem occFrom_iff (objs : List Obj) (p : Pt) (init : Bool) :
    occFrom init objs p = true ↔ (init = true ∧ NoClear objs p) ∨ LastDark objs p := by
  induction objs generalizing init with
  | nil =>
    simp only [occFrom, List.foldl_nil, NoClear, LastDark]
    constructor
    · intro h; exact Or.inl ⟨h, by intro o ho; cases ho⟩
    · rintro (⟨h, _⟩ | ⟨pre, o, post, he, _⟩)
      · exact h
      · cases pre <;> cases he
  | cons o t ih =>
    have step : occFrom init (o :: t) p = occFrom (paint p init o) t p := rfl
    rw [step, ih]
    constructor
    · rintro (⟨hp, hn⟩ | ⟨pre, o', post, he, hd, hc, hn⟩)
      · -- what `o` painted survived the rest
        by_cases hco : o.covers p = true
        · have hdark : o.dark = true := by simpa [paint, hco] using hp
          exact Or.inr ⟨[], o, t, rfl, hdark, hco, hn⟩
        · have hinit : init = true := by simpa [paint, hco] using hp
          refine Or.inl ⟨hinit, ?_⟩
          intro o' ho' hd'
          rcases List.mem_cons.mp ho' with rfl | hm
          · simpa using hco
          · exact hn o' hm hd'
      · exact Or.inr ⟨o :: pre, o', post, by simp [he], hd, hc, hn⟩
    · rintro (⟨hi, hn⟩ | ⟨pre, o', post, he, hd, hc, hn⟩)
      · left
        refine ⟨?_, fun o' ho' => hn o' (List.mem_cons_of_mem _ ho')⟩
        by_cases hco : o.covers p = true
        · have : o.dark = true := by
            cases hdk : o.dark with
            | true => rfl
            | false => have := hn o (List.mem_cons_self ..) hdk; rw [this] at hco; cases hco
          simp [paint, hco, this]
        · simp [paint, hco, hi]
      · cases pre with
        | nil =>
          simp only [List.nil_append, List.cons.injEq] at he
          obtain ⟨rfl, rfl⟩ := he
          left; exact ⟨by simp [paint, hc, hd], hn⟩
        | cons q pre' =>
          simp only [List.cons_append, List.cons.injEq] at he
          obtain ⟨rfl, rfl⟩ := he
          right; exact ⟨pre', o', post, rfl, hd, hc, hn⟩

/-- **Exact polarity semantics.** A lattice point is copper exactly when a dark object covers it
and no clear object drawn after that one does. -/
theorem occ_iff (objs : List Obj) (p : Pt) : occ objs p = true ↔ LastDark objs p := by
  unfold occ; rw [occFrom_iff]; simp

/-- **The LPC trap.** If a clear object covers `p` and nothing after it does, `p` is not copper —
no matter how much dark copper (a plane, a pad claiming a net) lies under it. -/
theorem lpc_trap {pre post : List Obj} {c : Obj} {p : Pt}
    (hc : c.dark = false) (hcov : c.covers p = true) (hpost : ∀ o ∈ post, o.covers p = false) :
    occ (pre ++ c :: post) p = false := by
  cases h : occ (pre ++ c :: post) p with
  | false => rfl
  | true =>
    exfalso
    obtain ⟨pre', o, post', he, hd, hco, hn⟩ := (occ_iff _ _).mp h
    -- `o` is before `c` (then `c` clears it), is `c` (but `c` is clear), or after `c` (but nothing there covers `p`)
    have hmem : o ∈ pre ++ c :: post := by rw [he]; simp
    rcases List.append_eq_append_iff.mp he with ⟨as, h1, h2⟩ | ⟨bs, h1, h2⟩
    · -- pre' = pre ++ as,  c :: post = as ++ o :: post'
      cases as with
      | nil =>
        simp only [List.nil_append, List.cons.injEq] at h2
        rw [← h2.1] at hd; rw [hc] at hd; cases hd
      | cons a as' =>
        simp only [List.cons_append, List.cons.injEq] at h2
        have : o ∈ post := by rw [h2.2]; simp
        rw [hpost o this] at hco; cases hco
    · -- pre = pre' ++ bs,  o :: post' = bs ++ c :: post
      cases bs with
      | nil =>
        simp only [List.nil_append, List.cons.injEq] at h2
        rw [h2.1] at hd; rw [hc] at hd; cases hd
      | cons b bs' =>
        simp only [List.cons_append, List.cons.injEq] at h2
        have : c ∈ post' := by rw [h2.2]; simp
        have := hn c this hc
        rw [this] at hcov; cases hcov

/-! ### Negative layers -/

def Obj.flip (o : Obj) : Obj := { o with dark := !o.dark }

theorem flip_covers (o : Obj) (p : Pt) : o.flip.covers p = o.covers p := rfl

theorem occFrom_flip (objs : List Obj) (p : Pt) (init : Bool) :
    occFrom (!init) (objs.map Obj.flip) p = !occFrom init objs p := by
  induction objs generalizing init with
  | nil => rfl
  | cons o t ih =>
    have s1 : occFrom (!init) ((o :: t).map Obj.flip) p = occFrom (paint p (!init) o.flip) (t.map Obj.flip) p := rfl
    have s2 : occFrom init (o :: t) p = occFrom (paint p init o) t p := rfl
    rw [s1, s2, ← ih]
    congr 1
    have e : o.flip.covers p = o.covers p := rfl
    simp only [paint, e]
    have e2 : o.flip.dark = !o.dark := rfl
    by_cases h : o.covers p = true <;> simp [h, e2]

/-- **Negative layer.** With the frame (the board area, one dark object) drawn first and every
object's polarity turned over, the copper inside the frame is exactly what the file does not draw. -/
theorem negative_layer (frame : Obj) (objs : List Obj) (p : Pt)
    (hd : frame.dark = true) (hin : frame.covers p = true) :
    occ (frame :: objs.map Obj.flip) p = !occ objs p := by
  have s : occ (frame :: objs.map Obj.flip) p = occFrom (paint p false frame) (objs.map Obj.flip) p := rfl
  rw [s]
  have : paint p false frame = !false := by simp [paint, hin, hd]
  rw [this, occFrom_flip]; rfl

/-! ### Cutting a clear polygon out of a polygon -/

/-- `cutGo q done c`: the pieces of the polygon `q` outside the convex polygon whose half-planes are
`done.reverse ++ c`, given that the point is inside all of `done`. One piece for each half-plane `h`
of `c`: `q`, outside `h`, and inside the half-planes before `h`, each loosened by `k` lattice steps
(`k·(|a| + |b|)`), so neighbouring pieces overlap along their seam and are seen to touch. -/
def HP.seam (h : HP) (k : Nat) : HP := h.relax (k * (h.a.natAbs + h.b.natAbs))

def cutGo (k : Nat) (q done : List HP) : List HP → List (List HP)
  | [] => []
  | h :: t => (h.neg :: (done ++ q)) :: cutGo k q (h.seam k :: done) t

def cutPoly (k : Nat) (q c : List HP) : List (List HP) := cutGo k q [] c

theorem cutGo_sound {k : Nat} {q : List HP} {p : Pt} :
    ∀ (c done : List HP) (r : List HP), r ∈ cutGo k q done c → polyCov r p = true →
      polyCov q p = true ∧ polyCov c p = false := by
  intro c
  induction c with
  | nil => intro done r hr; cases hr
  | cons h t ih =>
    intro done r hr hcov
    rcases List.mem_cons.mp hr with rfl | hr
    · simp only [polyCov, List.all_cons, List.all_append, Bool.and_eq_true] at hcov
      obtain ⟨hneg, _, hq⟩ := hcov
      rw [HP.neg_test] at hneg
      refine ⟨hq, ?_⟩
      have : h.test p = false := by simpa using hneg
      simp [polyCov, this]
    · obtain ⟨hq, hc⟩ := ih _ r hr hcov
      refine ⟨hq, ?_⟩
      simp only [polyCov, List.all_cons] at hc ⊢
      simp [hc]

theorem cutGo_complete {k : Nat} {q : List HP} {p : Pt} (hq : polyCov q p = true) :
    ∀ (c done : List HP), polyCov done p = true → polyCov c p = false →
      ∃ r ∈ cutGo k q done c, polyCov r p = true := by
  intro c
  induction c with
  | nil => intro done _ hc; simp [polyCov] at hc
  | cons h t ih =>
    intro done hdone hc
    by_cases hh : h.test p = true
    · -- inside `h`: the point is outside a later half-plane
      have hc' : polyCov t p = false := by
        simp only [polyCov, List.all_cons, hh, Bool.true_and] at hc; exact hc
      have hdone' : polyCov (h.seam k :: done) p = true := by
        simp only [polyCov, List.all_cons, Bool.and_eq_true]
        exact ⟨HP.relax_test _ hh, hdone⟩
      obtain ⟨r, hr, hcov⟩ := ih _ hdone' hc'
      exact ⟨r, List.mem_cons_of_mem _ hr, hcov⟩
    · refine ⟨_, List.mem_cons_self .., ?_⟩
      simp only [polyCov, List.all_cons, List.all_append, Bool.and_eq_true]
      refine ⟨?_, hdone, hq⟩
      rw [HP.neg_test]; simpa using hh

/-- **A polygon minus a convex clear polygon, exactly.** A lattice point is in some piece of
`cutPoly k q c` exactly when it is in `q` and not in `c`. -/
theorem cut_exact (k : Nat) (q c : List HP) (p : Pt) :
    (∃ r ∈ cutPoly k q c, polyCov r p = true) ↔ (polyCov q p = true ∧ polyCov c p = false) := by
  constructor
  · rintro ⟨r, hr, hcov⟩; exact cutGo_sound c [] r hr hcov
  · rintro ⟨hq, hc⟩; exact cutGo_complete hq c [] (by simp [polyCov]) hc

/-- What is left of the polygon `q` when the clear polygons `cs` are taken out, one after another. -/
def residPoly (k : Nat) (q : List HP) : List (List HP) → List (List HP)
  | [] => [q]
  | c :: cs => (cutPoly k q c).flatMap (fun r => residPoly k r cs)

theorem resid_exact (k : Nat) (cs : List (List HP)) : ∀ (q : List HP) (p : Pt),
    (∃ r ∈ residPoly k q cs, polyCov r p = true) ↔ (polyCov q p = true ∧ ∀ c ∈ cs, polyCov c p = false) := by
  induction cs with
  | nil => intro q p; simp [residPoly]
  | cons c cs ih =>
    intro q p
    simp only [residPoly, List.mem_flatMap]
    constructor
    · rintro ⟨r, ⟨r0, hr0, hr⟩, hcov⟩
      obtain ⟨h0, hrest⟩ := (ih r0 p).mp ⟨r, hr, hcov⟩
      obtain ⟨hq, hc⟩ := (cut_exact k q c p).mp ⟨r0, hr0, h0⟩
      refine ⟨hq, ?_⟩
      intro c' hc'
      rcases List.mem_cons.mp hc' with rfl | hm
      · exact hc
      · exact hrest c' hm
    · rintro ⟨hq, hall⟩
      obtain ⟨r0, hr0, h0⟩ := (cut_exact k q c p).mpr ⟨hq, hall c (List.mem_cons_self ..)⟩
      obtain ⟨r, hr, hcov⟩ := (ih r0 p).mpr ⟨h0, fun c' hc' => hall c' (List.mem_cons_of_mem _ hc')⟩
      exact ⟨r, ⟨r0, hr0, hr⟩, hcov⟩

/-! ### The atoms of a layer -/

/-- The half-plane lists of a clear object's polygon pieces. -/
def clearPolys (objs : List Obj) : List (List HP) :=
  objs.flatMap (fun o => if o.dark then [] else o.pieces.filterMap (fun q => match q with | .poly hs => some hs | _ => none))

/-- What is left of one dark piece under the clear polygons drawn after it. A polygon is cut into
polygons. A stroke is cut into clipped strokes: the stroke, inside each piece of what the clears
leave of the whole plane (the polygon of no half-planes). -/
def residPrim (k : Nat) (cs : List (List HP)) : Prim → List Prim
  | .poly q => (residPoly k q cs).map .poly
  | .cap a b d => (residPoly k [] cs).map (.clip a b d)
  | .clip a b d hs => (residPoly k hs cs).map (.clip a b d)

/-- The atoms of a layer: every dark piece, less the clear polygons after it. -/
def atoms (k : Nat) : List Obj → List Prim
  | [] => []
  | o :: rest => (if o.dark then o.pieces.flatMap (residPrim k (clearPolys rest)) else []) ++ atoms k rest

/-- The side condition under which the atoms are exact: clear objects are made of polygons. (A clear
stroke is bracketed instead: `cut_over_sound`, `cut_under_complete` below.) -/
def PolyClears (objs : List Obj) : Prop :=
  ∀ o ∈ objs, o.dark = false → ∀ q ∈ o.pieces, ∃ hs, q = .poly hs

theorem noClear_iff_clearPolys {objs : List Obj} (hp : PolyClears objs) (p : Pt) :
    NoClear objs p ↔ ∀ c ∈ clearPolys objs, polyCov c p = false := by
  constructor
  · intro hn c hc
    simp only [clearPolys, List.mem_flatMap] at hc
    obtain ⟨o, ho, hc⟩ := hc
    by_cases hd : o.dark = true
    · simp [hd] at hc
    · have hd' : o.dark = false := by simpa using hd
      simp only [hd', Bool.false_eq_true, ite_false, List.mem_filterMap] at hc
      obtain ⟨q, hq, hsome⟩ := hc
      have hcov := hn o ho hd'
      simp only [Obj.covers, List.any_eq_false] at hcov
      cases q with
      | cap a b d => simp at hsome
      | clip a b d hs => simp at hsome
      | poly hs =>
        simp only [Option.some.injEq] at hsome; subst hsome
        have := hcov _ hq
        simpa [Prim.covers] using this
  · intro hall o ho hd
    simp only [Obj.covers, List.any_eq_false]
    intro q hq
    obtain ⟨hs, rfl⟩ := hp o ho hd q hq
    have : hs ∈ clearPolys objs := by
      simp only [clearPolys, List.mem_flatMap]
      refine ⟨o, ho, ?_⟩
      simp only [hd, Bool.false_eq_true, ite_false, List.mem_filterMap]
      exact ⟨.poly hs, hq, rfl⟩
    have := hall hs this
    simpa [Prim.covers] using this

/-- A stroke clipped to the pieces of what the clears leave of `hs` is the stroke, inside `hs`,
outside every clear. -/
theorem residClip_exact (k : Nat) (cs : List (List HP)) (a b : Pt) (d : Int) (hs : List HP) (p : Pt) :
    (∃ r ∈ (residPoly k hs cs).map (Prim.clip a b d), r.covers p = true) ↔
      ((capCov a b d p = true ∧ polyCov hs p = true) ∧ ∀ c ∈ cs, polyCov c p = false) := by
  simp only [List.mem_map]
  constructor
  · rintro ⟨r, ⟨r0, hr0, rfl⟩, hcov⟩
    simp only [Prim.covers, Bool.and_eq_true] at hcov
    obtain ⟨hq, hall⟩ := (resid_exact k cs hs p).mp ⟨r0, hr0, hcov.2⟩
    exact ⟨⟨hcov.1, hq⟩, hall⟩
  · rintro ⟨⟨hc, hq⟩, hall⟩
    obtain ⟨r0, hr0, hcov⟩ := (resid_exact k cs hs p).mpr ⟨hq, hall⟩
    refine ⟨.clip a b d r0, ⟨r0, hr0, rfl⟩, ?_⟩
    simp only [Prim.covers, Bool.and_eq_true]
    exact ⟨hc, hcov⟩

/-- What is left of any dark piece is the piece outside every clear polygon: for a polygon, for a
stroke, for a stroke already clipped. No side condition. -/
theorem residPrim_exact {k : Nat} {cs : List (List HP)} {q : Prim} {p : Pt} :
    (∃ r ∈ residPrim k cs q, r.covers p = true) ↔ (q.covers p = true ∧ ∀ c ∈ cs, polyCov c p = false) := by
  cases q with
  | poly hs =>
    simp only [residPrim, List.mem_map]
    constructor
    · rintro ⟨r, ⟨r0, hr0, rfl⟩, hcov⟩
      exact (resid_exact k cs hs p).mp ⟨r0, hr0, hcov⟩
    · intro h
      obtain ⟨r0, hr0, hcov⟩ := (resid_exact k cs hs p).mpr h
      exact ⟨.poly r0, ⟨r0, hr0, rfl⟩, hcov⟩
  | cap a b d =>
    have h := residClip_exact k cs a b d [] p
    have e : polyCov [] p = true := by simp [polyCov]
    simp only [e, and_true] at h
    simpa only [residPrim, Prim.covers] using h
  | clip a b d hs =>
    have h := residClip_exact k cs a b d hs p
    simpa only [residPrim, Prim.covers, Bool.and_eq_true] using h

/-- **The polarity normal form.** When the clears are polygons, a lattice point is copper exactly when
one of the layer's atoms covers it: tracks, flashes and regions alike, each cut by every clear drawn
after it. The atoms are convex, so each is one piece of conductor; what connects to what is then a
question about pairs of atoms (GerberIso.Conn). -/
theorem atoms_exact (k : Nat) : ∀ (objs : List Obj) (p : Pt), PolyClears objs →
    (occ objs p = true ↔ ∃ a ∈ atoms k objs, a.covers p = true) := by
  intro objs
  induction objs with
  | nil => intro p _; simp [occ, occFrom, atoms]
  | cons o rest ih =>
    intro p hpc
    have hpc' : PolyClears rest := fun o' ho' => hpc o' (List.mem_cons_of_mem _ ho')
    have hrest := ih p hpc'
    have hnc := noClear_iff_clearPolys hpc' p
    rw [occ_iff] at hrest ⊢
    simp only [atoms, List.mem_append]
    constructor
    · rintro ⟨pre, o', post, he, hd, hc, hn⟩
      cases pre with
      | nil =>
        simp only [List.nil_append, List.cons.injEq] at he
        obtain ⟨rfl, rfl⟩ := he
        simp only [Obj.covers, List.any_eq_true] at hc
        obtain ⟨q, hq, hqc⟩ := hc
        obtain ⟨r, hr, hrc⟩ := (residPrim_exact (k := k) (cs := clearPolys rest) (q := q) (p := p)).mpr ⟨hqc, hnc.mp hn⟩
        refine ⟨r, Or.inl ?_, hrc⟩
        simp only [hd, ite_true, List.mem_flatMap]
        exact ⟨q, hq, hr⟩
      | cons q pre' =>
        simp only [List.cons_append, List.cons.injEq] at he
        obtain ⟨rfl, rfl⟩ := he
        obtain ⟨a, ha, hac⟩ := hrest.mp ⟨pre', o', post, rfl, hd, hc, hn⟩
        exact ⟨a, Or.inr ha, hac⟩
    · rintro ⟨a, ha | ha, hac⟩
      · by_cases hd : o.dark = true
        · simp only [hd, ite_true, List.mem_flatMap] at ha
          obtain ⟨q, hq, hr⟩ := ha
          have hres := (residPrim_exact (k := k) (cs := clearPolys rest) (q := q) (p := p)).mp ⟨a, hr, hac⟩
          refine ⟨[], o, rest, rfl, hd, ?_, hnc.mpr hres.2⟩
          simp only [Obj.covers, List.any_eq_true]
          exact ⟨q, hq, hres.1⟩
        · simp [hd] at ha
      · obtain ⟨pre, o', post, he, hd, hc, hn⟩ := hrest.mpr ⟨a, ha, hac⟩
        exact ⟨o :: pre, o', post, by simp [he], hd, hc, hn⟩

/-- When a clear object is a stroke (a routed slot, a round antipad), the engine cuts with a polygon
that encloses it instead: what is left is copper for certain (a sound under-approximation). -/
theorem cut_over_sound {k : Nat} {q o r : List HP} {C : Prim} {p : Pt}
    (hencl : ∀ h ∈ o, C.encl h = true) (hr : r ∈ cutPoly k q o) (hcov : polyCov r p = true) :
    polyCov q p = true ∧ C.covers p = false := by
  obtain ⟨hq, ho⟩ := (cut_exact k q o p).mp ⟨r, hr, hcov⟩
  refine ⟨hq, ?_⟩
  cases hc : C.covers p with
  | false => rfl
  | true =>
    have : polyCov o p = true := by
      simp only [polyCov, List.all_eq_true]
      exact fun h hm => encl_sound (hencl h hm) hc
    rw [this] at ho; cases ho

/-- And for what may be left, the engine cuts with a polygon inside the clear stroke (`Prim.inner`):
every point of copper that is left is in one of the pieces (a sound over-approximation). -/
theorem cut_under_complete {k : Nat} {q i : List HP} {C : Prim} {g t : Int} {p : Pt}
    (hi : C.inner g t = some i) (hq : polyCov q p = true) (hc : C.covers p = false) :
    ∃ r ∈ cutPoly k q i, polyCov r p = true := by
  apply (cut_exact k q i p).mpr
  refine ⟨hq, ?_⟩
  cases h : polyCov i p with
  | false => rfl
  | true => rw [inner_sub hi h] at hc; cases hc

end GerberIso
