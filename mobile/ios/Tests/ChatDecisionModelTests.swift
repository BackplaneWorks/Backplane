import Foundation

var failed = 0
func check(_ cond: Bool, _ name: String) { if !cond { failed += 1; print("FAIL \(name)") } }
typealias M = ChatDecisionModel

let bash = M.split("Bash: cargo test --offline")
check(bash?.tool == "Bash" && bash?.detail == "cargo test --offline", "a command")
check(M.split("Bash") == nil, "a tool alone")
check(M.split("Send these files for a quote?\nboard.zip: 2 MB") == nil, "a question over two lines stays whole")
check(M.split("Which one: a or b?") == nil, "a sentence with a colon stays whole")
check(M.split("Bash:  ") == nil, "nothing after the tool")
check(M.split("Edit: a: b")?.detail == "a: b", "only the first colon parts them")

let three = M.split(ids: ["accept", "session", "decline"])
check(three?.pair == ["decline", "accept"] && three?.rest == ["session"], "no, yes, then the rest")
check(M.split(ids: ["Red", "Blue"]) == nil, "choices are a list")
check(M.split(ids: ["implement"])?.pair == ["implement"], "a yes alone")
check(M.split(ids: ["decline"]) == nil, "a no alone is a list")

check(!M.isLong("cargo test"), "a short command")
check(!M.isLong(String(repeating: "x", count: 320)), "eight full lines")
check(M.isLong(String(repeating: "x", count: 321)), "a ninth line by width")
check(M.isLong("1\n2\n3\n4\n5\n6\n7\n8\n9"), "a ninth line")

check(M.combined(["a", "b", "c"], selected: ["c", "a"], typed: " d ") == "a, c, d", "ticks in order, then the words")
check(M.combined(["a"], selected: ["a"], typed: "a") == "a", "the same said twice")
check(M.combined(["a"], selected: [], typed: "  ").isEmpty, "nothing chosen")

if failed > 0 { print("\(failed) failed"); exit(1) }
print("ChatDecisionModelTests passed")
