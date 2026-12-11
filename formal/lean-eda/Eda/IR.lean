import Eda.Pcb
import Eda.Creepage
import Eda.Power
import Eda.Signal
import Eda.Engineering
import Eda.Schematic
/-!
# Serialized board IR and the report both implementations must agree on

The IR is a line-oriented text file of integers: one record per line, a keyword followed by
integer fields (nanometres, layer indices, net ids, …). The Rust side
(`native/host/src/kicad/formal/ir.rs`) writes it from a real KiCad board and parses it back; this
file parses the same text, runs the *proved* checkers and prints one verdict line per spec. The
differential test asserts the two reports are byte-identical.
-/
namespace Eda

/-- A spec record, in file order. -/
inductive Spec where
  | moat (m : Moat)
  | ret (s : ReturnSpec)
  | stitch (s : StitchSpec)
  | loop (s : LoopSpec)
  | keepout3d (id : Nat)
  | creep (s : CreepSpec)
  | creep3 (s : Creep3Spec)
  | pdn (s : PdnSpec)
  | decap (s : DecapSpec)
  | imp (s : ImpSpec)
  | skew (s : SkewSpec)
  | stack (s : StackSpec)
  | divider (s : DividerSpec)
  | thermal (s : ThermalSpec)
  | amp (id : Nat) (w : Int)
  | isqrt (id : Nat) (n : Int)
  | ival (id : Nat) (op : Int) (a b : I)
  | refine (id old new : Nat)
  | schgeom (id sheet : Nat)
  deriving Inhabited

structure Model where
  board : Board := {}
  boxes : List Box3 := []
  sheets : List (Nat × Sheet) := []
  specs : List Spec := []
  errors : List String := []
  deriving Inhabited

def pts : List Int → List Pt
  | x :: y :: r => ⟨x, y⟩ :: pts r
  | _ => []

def triples : List Int → List (Nat × Nat × Int)
  | u :: v :: c :: r => (u.toNat, v.toNat, c) :: triples r
  | _ => []

def knots : List Int → List Knot
  | w :: z :: r => (w, z) :: knots r
  | _ => []

def links : List Int → List Link
  | k :: lo :: hi :: r => (k, ⟨lo, hi⟩) :: links r
  | _ => []

def Model.sheet (m : Model) (k : Nat) : Sheet :=
  match m.sheets.find? (·.1 == k) with
  | some (_, s) => s
  | none => {}

def Model.updSheet (m : Model) (k : Nat) (f : Sheet → Sheet) : Model :=
  if m.sheets.any (·.1 == k) then
    { m with sheets := m.sheets.map fun (i, s) => if i == k then (i, f s) else (i, s) }
  else { m with sheets := (k, f {}) :: m.sheets }

/-- Records are prepended while reading; `finish` restores file order. -/
def Model.finish (m : Model) : Model :=
  let b := m.board
  { m with
    board := { tracks := b.tracks.reverse, vias := b.vias.reverse, pads := b.pads.reverse,
               fills := b.fills.reverse }
    boxes := m.boxes.reverse
    specs := m.specs.reverse
    errors := m.errors.reverse
    sheets := m.sheets.map fun (k, s) =>
      (k, { s with wires := s.wires.reverse, pins := s.pins.reverse, labels := s.labels.reverse,
                   juncs := s.juncs.reverse, boxes := s.boxes.reverse, powers := s.powers.reverse }) }

def addLine (m : Model) (kw : String) (a : List Int) : Model :=
  let n (x : Int) : Nat := x.toNat
  let spec (s : Spec) : Model := { m with specs := s :: m.specs }
  let b := m.board
  match kw, a with
  | "track", [id, net, layer, ax, ay, bx, by_, w] =>
    { m with board := { b with tracks := ⟨n id, n net, n layer, ⟨ax, ay⟩, ⟨bx, by_⟩, w⟩ :: b.tracks } }
  | "via", [id, net, x, y, dia, l0, l1] =>
    { m with board := { b with vias := ⟨n id, n net, ⟨x, y⟩, dia, n l0, n l1⟩ :: b.vias } }
  | "pad", [id, net, l0, l1, x0, y0, x1, y1] =>
    { m with board := { b with pads := ⟨n id, n net, n l0, n l1, ⟨x0, y0, x1, y1⟩⟩ :: b.pads } }
  | "fill", id :: net :: layer :: ps =>
    { m with board := { b with fills := ⟨n id, n net, n layer, pts ps⟩ :: b.fills } }
  | "box3", [id, x0, y0, z0, x1, y1, z1] => { m with boxes := ⟨n id, x0, y0, z0, x1, y1, z1⟩ :: m.boxes }
  | "moat", [id, l0, l1, x0, y0, x1, y1] => spec (.moat ⟨n id, ⟨x0, y0, x1, y1⟩, n l0, n l1⟩)
  | "return", [id, net, layer, refNet, refLayer] => spec (.ret ⟨n id, n net, n layer, n refNet, n refLayer⟩)
  | "stitch", [id, net, refNet, dmax] => spec (.stitch ⟨n id, n net, n refNet, dmax⟩)
  | "loop", id :: amax2 :: net :: l0 :: l1 :: sens :: kx0 :: ky0 :: kx1 :: ky1 :: ps =>
    spec (.loop ⟨n id, pts ps, amax2, n net, n l0, n l1, n sens, ⟨kx0, ky0, kx1, ky1⟩⟩)
  | "keepout3d", [id] => spec (.keepout3d (n id))
  | "creep", [id, req, ax, ay, bx, by_, sx0, sy0, sx1, sy1] =>
    spec (.creep ⟨n id, ⟨ax, ay⟩, ⟨bx, by_⟩, ⟨sx0, sy0, sx1, sy1⟩, req⟩)
  | "creep3", [id, req, ax, ay, bx, by_, sx0, sy0, sx1, sy1, t, opp] =>
    spec (.creep3 ⟨⟨n id, ⟨ax, ay⟩, ⟨bx, by_⟩, ⟨sx0, sy0, sx1, sy1⟩, req⟩, t, opp != 0⟩)
  | "pdn", id :: nn :: src :: dst :: req :: es => spec (.pdn ⟨n id, n nn, triples es, n src, n dst, req⟩)
  | "decap", id :: nn :: src :: cap :: pin :: maxDist :: slack :: es =>
    spec (.decap ⟨n id, n nn, triples es, n src, n cap, n pin, maxDist, slack⟩)
  | "imp", id :: net :: layer :: etch :: zlo :: zhi :: ks =>
    spec (.imp ⟨n id, n net, n layer, knots ks, etch, ⟨zlo, zhi⟩⟩)
  | "skew", [id, netP, netN, tlo, thi, budget] => spec (.skew ⟨n id, n netP, n netN, ⟨tlo, thi⟩, budget⟩)
  | "stack", id :: glo :: ghi :: ls => spec (.stack ⟨n id, links ls, ⟨glo, ghi⟩⟩)
  | "divider", [id, vlo, vhi, r1lo, r1hi, r2lo, r2hi, alo, ahi] =>
    spec (.divider ⟨n id, ⟨vlo, vhi⟩, ⟨r1lo, r1hi⟩, ⟨r2lo, r2hi⟩, ⟨alo, ahi⟩⟩)
  | "thermal", [id, talo, tahi, vilo, vihi, volo, vohi, ilo, ihi, thlo, thhi, tjmax] =>
    spec (.thermal ⟨n id, ⟨talo, tahi⟩, ⟨vilo, vihi⟩, ⟨volo, vohi⟩, ⟨ilo, ihi⟩, ⟨thlo, thhi⟩, tjmax⟩)
  | "amp", [id, w] => spec (.amp (n id) w)
  | "isqrt", [id, x] => spec (.isqrt (n id) x)
  | "ival", [id, op, alo, ahi, blo, bhi] => spec (.ival (n id) op ⟨alo, ahi⟩ ⟨blo, bhi⟩)
  | "refine", [id, old, new] => spec (.refine (n id) (n old) (n new))
  | "schgeom", [id, k] => spec (.schgeom (n id) (n k))
  | "sheet", [k, nn, grid] => m.updSheet (n k) fun s => { s with n := n nn, grid := grid }
  | "swire", [k, id, node, ax, ay, bx, by_] =>
    m.updSheet (n k) fun s => { s with wires := ⟨n id, n node, ⟨ax, ay⟩, ⟨bx, by_⟩⟩ :: s.wires }
  | "spin", [k, node, sym, pin, etype, x, y] =>
    m.updSheet (n k) fun s => { s with pins := ⟨n node, n sym, n pin, n etype, ⟨x, y⟩⟩ :: s.pins }
  | "slabel", [k, id, node, name, x, y] =>
    m.updSheet (n k) fun s => { s with labels := ⟨n id, n node, n name, ⟨x, y⟩⟩ :: s.labels }
  | "sjunc", [k, x, y] => m.updSheet (n k) fun s => { s with juncs := ⟨x, y⟩ :: s.juncs }
  | "sbox", [k, id, x0, y0, x1, y1] =>
    m.updSheet (n k) fun s => { s with boxes := (n id, ⟨x0, y0, x1, y1⟩) :: s.boxes }
  | "spower", [k, id, kind, px, py, bx, by_] =>
    m.updSheet (n k) fun s => { s with powers := ⟨n id, n kind, ⟨px, py⟩, ⟨bx, by_⟩⟩ :: s.powers }
  | _, _ => { m with errors := s!"bad record: {kw} ({a.length} fields)" :: m.errors }

def parseLine (m : Model) (line : String) : Model :=
  let toks := (line.splitOn " ").filter (· ≠ "")
  match toks with
  | [] => m
  | kw :: rest =>
    if kw.startsWith "#" then m
    else
      match rest.mapM String.toInt? with
      | some a => addLine m kw a
      | none => { m with errors := s!"non-integer field in: {kw}" :: m.errors }

def parse (text : String) : Model :=
  ((text.splitOn "\n").foldl parseLine {}).finish

def verdict (ok : Bool) : String := if ok then "PASS" else "FAIL"

/-- Items are printed once each (a diagonal track is several collinear pieces with one id). -/
def pairs2 (l : List (Nat × Nat)) : String :=
  String.join (l.eraseDups.map fun (a, b) => s!" {a}:{b}")
def pairs3 (l : List (Nat × Nat × Nat)) : String :=
  String.join (l.map fun (a, b, c) => s!" {a}:{b}:{c}")
def ids (l : List Nat) : String := String.join (l.eraseDups.map fun a => s!" {a}")

/-- One verdict line per spec. Every `PASS` is backed by the corresponding `*_sound` theorem. -/
def report (m : Model) (s : Spec) : String :=
  match s with
  | .moat x => s!"moat {x.id} {verdict (checkMoat m.board x)}{pairs2 (moatViolations m.board x)}"
  | .ret x => s!"return {x.id} {verdict (checkReturn m.board x)}{ids (returnViolations m.board x)}"
  | .stitch x => s!"stitch {x.id} {verdict (checkStitch m.board x)}{ids (stitchViolations m.board x)}"
  | .loop x =>
    s!"loop {x.id} {verdict (checkLoop m.board x)} area2={area2 x.poly}{pairs2 (loopViolations m.board x)}"
  | .keepout3d id => s!"keepout3d {id} {verdict (checkKeepout3D m.boxes)}{pairs2 (collisions m.boxes)}"
  | .creep x => s!"creep {x.id} {verdict (checkCreepage x)} bound={creepBound x}"
  | .creep3 x => s!"creep3 {x.base.id} {verdict (checkCreepage3 x)} bound={creepBound3 x}"
  | .pdn x =>
    let r := pdnAnalyse x
    let cut := cutCap3 (cutSide r) x.edges
    let cert := if checkPdn x then "flow" else if checkPdnCut x then "cut" else "none"
    s!"pdn {x.id} {verdict (checkPdn x)} value={r.value} cut={cut} cert={cert}"
  | .decap x =>
    match decapDistances x with
    | some (d, sc, sp) => s!"decap {x.id} {verdict (checkDecap x)} d={d} sc={sc} sp={sp}"
    | none => s!"decap {x.id} FAIL unreachable"
  | .imp x => s!"imp {x.id} {verdict (checkImpedance m.board x)}{ids (impViolations m.board x)}"
  | .skew x =>
    match skewInterval m.board x with
    | some i => s!"skew {x.id} {verdict (checkSkew m.board x)} lo={i.lo} hi={i.hi}"
    | none => s!"skew {x.id} FAIL none"
  | .stack x =>
    let i := stackInterval x.links
    s!"stack {x.id} {verdict (checkStackup x)} lo={i.lo} hi={i.hi}"
  | .divider x => s!"divider {x.id} {verdict (checkDivider x)}"
  | .thermal x =>
    match tjUpper x with
    | some u => s!"thermal {x.id} {verdict (checkThermal x)} tj6={u}"
    | none => s!"thermal {x.id} FAIL none"
  | .amp id w => s!"amp {id} {traceAmpacity w}"
  | .isqrt id x =>
    match isqrt x with
    | some r => s!"isqrt {id} {r}"
    | none => s!"isqrt {id} none"
  | .ival id op a b =>
    let r : Option I :=
      if op = 0 then some (I.add a b) else if op = 1 then some (I.sub a b)
      else if op = 2 then some (I.mul a b) else I.div a b
    match r with
    | some i => s!"ival {id} {i.lo} {i.hi}"
    | none => s!"ival {id} none"
  | .refine id old new => s!"refine {id} {verdict (checkRefine (m.sheet old) (m.sheet new))}"
  | .schgeom id k =>
    let sh := m.sheet k
    s!"schgeom {id} {verdict (checkSchGeom sh)}{pairs3 (schViolations sh)}"

def reportAll (m : Model) : String :=
  String.join ((m.errors.map fun e => s!"error {e}\n") ++ (m.specs.map fun s => report m s ++ "\n"))

end Eda
