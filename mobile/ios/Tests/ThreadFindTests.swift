import Foundation

// ThreadFind.swift: when a query is worth asking the hub for.
var failed = 0
func check(_ ok: Bool, _ what: String) { if !ok { failed += 1; print("FAILED: \(what)") } }

for q in ["ab", " ab ", "電", "あ", "ア", "가", "\u{20000}", "é1"] { check(ThreadFind.asks(q), "asks for \(q)") }
for q in ["", " ", "a", " é ", "1", "🚀"] { check(!ThreadFind.asks(q), "does not ask for \(q)") }
print(failed == 0 ? "ThreadFind: all passed" : "ThreadFind: \(failed) failed")
exit(failed == 0 ? 0 : 1)
