import Eda.IR
/-!
`lake exe edacheck <board.ir>` — run the proved checkers on a serialized board IR and print one
verdict line per spec. The Rust implementation prints the same report from the same file; the
differential tests compare the two byte for byte.
-/
def main (args : List String) : IO UInt32 := do
  match args with
  | [path] =>
    let text ← IO.FS.readFile path
    IO.print (Eda.reportAll (Eda.parse text))
    return 0
  | _ =>
    IO.eprintln "usage: edacheck <board.ir>"
    return 2
