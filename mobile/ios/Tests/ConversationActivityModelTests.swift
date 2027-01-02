import Foundation

var passed = 0, failed = 0
func check(_ cond: Bool, _ name: String, _ got: Any = "") { if cond { passed += 1 } else { failed += 1; print("FAIL \(name): got \(got)") } }
typealias A = ConversationActivity

// nothing going on: no line, so the conversation has its height
check(A(.init()) == nil, "nothing")
check(A(.init(plan: "off", context: 84)) == nil, "plan off and room left in the context")

// one thing is the line, with nothing beside it
for (facts, kind) in [(A.Facts(asks: "Run kicad-cli?"), .asks), (.init(queue: ["Then export"], refused: 1), .refused), (.init(queue: ["Then export"]), .queue),
                      (.init(work: ["watch"]), .work), (.init(plan: "armed"), .plan), (.init(context: 85), .context)] as [(A.Facts, A.Kind)] {
    let a = A(facts)
    check(a?.lead == kind && a?.rest == [], "alone: \(kind)", String(describing: a))
}

// everything at once: the question leads, the rest follow by urgency
let all = A(.init(asks: "?", queue: ["a", "b"], refused: 1, work: ["w"], plan: "planning", context: 97))
check(all?.lead == .asks && all?.rest == [.refused, .queue, .work, .plan, .context], "all", String(describing: all))
// another thread's request leads what only runs, and stands behind this thread's own messages
check(A(.init(elsewhere: ["Motor Driver"], work: ["w"]))?.lead == .elsewhere, "elsewhere before work")
check(A(.init(queue: ["a"], elsewhere: ["Motor Driver"]))?.rest == [.elsewhere], "elsewhere behind the queue")
// a message that did not go is not also counted as waiting
check(A(.init(queue: ["a"], refused: 1, work: ["w"]))?.rest == [.work], "refused only")

for (chip, name) in [("claude / claude-opus-5-6 / high", "Opus 5.6"), ("codex / gpt-6.3-astra / auto", "GPT 6.3 Astra"), ("claude / default / auto", ""),
                     ("claude-haiku-4-5-20251001", "Haiku 4.5"), ("opus", "Opus"), ("Opus 5.6 · 40%", "Opus 5.6"), ("openrouter / some/model-7 / auto", "some/model-7"), ("", "")] {
    check(ModelWords.short(chip: chip) == name, "model \(chip)", ModelWords.short(chip: chip))
}

print("conversation activity: \(passed) passed, \(failed) failed")
exit(failed == 0 ? 0 : 1)
