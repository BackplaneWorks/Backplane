import Foundation

var failed = 0
func check(_ cond: Bool, _ name: String) { if !cond { failed += 1; print("FAIL \(name)") } }

var utc = Calendar(identifier: .gregorian)
utc.timeZone = TimeZone(identifier: "UTC")!
let min = 60_000
let noon = 1_798_804_800_000 // 2027-01-01 12:00 UTC
func m(_ id: String, _ at: Int) -> ChatRowModel.Mark { .init(id: id, at: at) }
func stamped(_ rows: [ChatRowModel.Mark], older: Bool = false) -> Set<String> { ChatRowModel.stamped(rows, hasOlder: older, calendar: utc) }

check(stamped([]).isEmpty, "no rows, no time")
check(stamped([m("a", noon), m("b", noon + min), m("c", noon + 9 * min)]) == ["a"], "one stretch says the time once")
check(stamped([m("a", noon), m("b", noon + 10 * min)]) == ["a", "b"], "a pause starts a stretch")
check(stamped([m("a", noon), m("b", noon + min)], older: true).isEmpty, "the top row waits for the older ones")
let midnight = noon + 12 * 60 * min
check(stamped([m("a", midnight - min), m("b", midnight + min)]) == ["a", "b"], "a new day says so without a pause")
check(stamped([m("a", noon), m("x", 0), m("b", noon + min)]) == ["a"], "a row without a time changes nothing")
check(stamped([m("a", noon), m("late", noon - 30 * min), m("b", noon + min)]) == ["a"], "a row out of order is not a pause")

check(ChatRowModel.symbol(tool: "Bash") == "terminal", "a command")
check(ChatRowModel.symbol(tool: "Edit") == "pencil" && ChatRowModel.symbol(tool: "apply_patch") == "pencil", "a change")
check(ChatRowModel.symbol(tool: "Read") == "doc.text", "a read")
check(ChatRowModel.symbol(tool: "WebSearch") == "globe", "the web before a search")
check(ChatRowModel.symbol(tool: "thread_read") == "person.2", "another agent before a read")
check(ChatRowModel.symbol(tool: "mystery") == "wrench.and.screwdriver", "an unknown tool")
check(ChatRowModel.symbol(tools: [], steps: 0, live: false) == "brain", "thinking alone")
check(ChatRowModel.symbol(tools: [], steps: 2, live: false) == "square.and.pencil", "design changes alone")
check(ChatRowModel.symbol(tools: ["Bash", "Bash"], steps: 0, live: false) == "terminal", "one kind of work")
check(ChatRowModel.symbol(tools: ["Bash", "Read"], steps: 0, live: false) == "square.stack.3d.up", "several kinds")
check(ChatRowModel.symbol(tools: ["Bash", "Read"], steps: 0, live: true) == "doc.text", "the work of the moment")

check(ChatRowModel.sentence("NEEDS YOU") == "Needs you", "capitals as a sentence")
check(ChatRowModel.sentence("3 UPDATES") == "3 updates", "after a number no capital")
check(ChatRowModel.sentence("PR") == "PR" && ChatRowModel.sentence("Update") == "Update", "a name and plain words stay")
check(ChatRowModel.sentence("\u{66F4}\u{65B0} 3 \u{4EF6}") == "\u{66F4}\u{65B0} 3 \u{4EF6}", "Japanese has no capitals")

typealias L = ChatRowModel.Line
func once(_ l: [L]) -> (gone: Set<String>, failed: Set<String>) { ChatRowModel.once(l) }
check(once([L(id: "t", kind: .tool, words: "AskUserQuestion"), L(id: "c", kind: .ask)]).gone == ["t"], "the card says the question, not its call")
check(once([L(id: "r", kind: .tool, words: "Read"), L(id: "t", kind: .tool, words: "ExitPlanMode"), L(id: "s", kind: .reply, words: "Ready."), L(id: "c", kind: .ask)]).gone == ["t"], "a plan with words between")
check(once([L(id: "c", kind: .ask), L(id: "t", kind: .tool, words: "AskUserQuestion")]).gone == ["t"], "a card before its call")
check(once([L(id: "t", kind: .tool, words: "AskUserQuestion")]).gone.isEmpty, "no card, the call stays")
check(once([L(id: "t", kind: .tool, words: "AskUserQuestion"), L(id: "u", kind: .user), L(id: "c", kind: .ask)]).gone.isEmpty, "another turn's card is not its card")
check(once([L(id: "b", kind: .tool, words: "Bash"), L(id: "c", kind: .ask)]).gone.isEmpty, "a command stays beside its approval")
let broken = L(id: "a", kind: .reply, words: "API Error: 400 too large")
check(once([broken, L(id: "e", kind: .turnError, words: ChatRowModel.noReason)]) == (["e"], ["a"]), "the reason once, as the error")
check(once([broken, L(id: "e", kind: .turnError, words: "400 too large")]) == (["e"], ["a"]), "the same reason again")
check(once([broken, L(id: "e", kind: .turnError, words: "Start a new thread.\n\nAPI Error: 400 too large")]) == (["a"], []), "a hint is kept")
check(once([broken, L(id: "e", kind: .turnError, words: "disk full")]) == ([], []), "another reason is its own")
check(once([L(id: "a", kind: .reply, words: "Done."), L(id: "e", kind: .turnError, words: ChatRowModel.noReason)]) == ([], []), "a failure after plain words is still said")
check(once([broken, L(id: "u", kind: .user), L(id: "e", kind: .turnError, words: ChatRowModel.noReason)]) == ([], []), "not across turns")

if failed > 0 { print("\(failed) failed"); exit(1) }
print("ChatRowsTests passed")
