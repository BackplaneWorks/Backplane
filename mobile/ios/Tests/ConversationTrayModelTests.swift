import Foundation

var passed = 0, failed = 0
func check(_ cond: Bool, _ name: String, _ got: Any = "") {
    if cond { passed += 1 } else { failed += 1; print("FAIL \(name): got \(got)") }
}

// 1. Activity-kind mapping
check(ConversationTraySection.fromActivityKind("refused") == .queue, "refused maps to queue")
check(ConversationTraySection.fromActivityKind("queue") == .queue, "queue maps to queue")
check(ConversationTraySection.fromActivityKind("work") == .work, "work maps to work")
check(ConversationTraySection.fromActivityKind("plan") == .plan, "plan maps to plan")
check(ConversationTraySection.fromActivityKind("context") == .context, "context maps to context")
check(ConversationTraySection.fromActivityKind("asks") == .queue, "asks falls back to queue")

// 2. Empty input still keeps context controls one tap away
do {
    let layout = ConversationTrayLayout(input: ConversationTrayInput())
    check(layout.sections == [.context], "empty tray shows only context", layout.sections)
    check(layout.focused == .context, "empty tray focuses context", String(describing: layout.focused))
    check(layout.queueBadge == nil && layout.workBadge == nil, "empty tray has no badges")
    check(!layout.highlightRefused, "empty tray does not highlight refused")
}

// 3. Default urgency ordering: queue -> work -> plan -> context
do {
    let input = ConversationTrayInput(
        queuedCount: 2,
        refusedCount: 1,
        liveWorkCount: 1,
        totalWorkCount: 3,
        planActive: true,
        planPhase: "planning",
        ctxPct: 72
    )
    let layout = ConversationTrayLayout(input: input)
    check(layout.sections == [.queue, .work, .plan, .context], "default urgency order", layout.sections)
    check(layout.badge(for: .queue) == 2, "queue badge is 2", String(describing: layout.badge(for: .queue)))
    check(layout.badge(for: .work) == 1, "work badge prefers live count", String(describing: layout.badge(for: .work)))
    check(layout.badge(for: .plan) == nil && layout.badge(for: .context) == nil, "plan and context have no count badge")
    check(layout.highlightRefused, "refused count highlights queue")
}

// 4. Focus pinning moves the tapped section to the top
do {
    let input = ConversationTrayInput(
        queuedCount: 2,
        liveWorkCount: 0,
        totalWorkCount: 2,
        botTaskCount: 1,
        planActive: true,
        planPhase: "armed"
    )
    let workFocused = ConversationTrayLayout(input: input, focus: .work)
    check(workFocused.sections == [.work, .queue, .plan, .context], "work focus pinned first", workFocused.sections)
    check(workFocused.focused == .work, "focused is work")
    check(workFocused.badge(for: .work) == 3, "work badge sums total + bot tasks when live == 0", String(describing: workFocused.badge(for: .work)))

    let planFocused = ConversationTrayLayout(input: input, focus: .plan)
    check(planFocused.sections == [.plan, .queue, .work, .context], "plan focus pinned first", planFocused.sections)

    let ctxFocused = ConversationTrayLayout(input: input, focus: .context)
    check(ctxFocused.sections == [.context, .queue, .work, .plan], "context focus pinned first", ctxFocused.sections)
}

// 5. Focus on an absent section keeps natural order
do {
    let input = ConversationTrayInput(queuedCount: 1)
    let layout = ConversationTrayLayout(input: input, focus: .work)
    check(layout.sections == [.queue, .context], "absent work section omitted", layout.sections)
    check(layout.focused == .queue, "fallback focus is first visible section")
}

// 6. Queue error alone makes queue section visible and highlighted
do {
    let input = ConversationTrayInput(hasQueueError: true)
    let layout = ConversationTrayLayout(input: input)
    check(layout.sections == [.queue, .context], "queue error shows queue section", layout.sections)
    check(layout.highlightRefused, "queue error highlights queue")
    check(layout.queueBadge == nil, "queue error with 0 rows has no numeric badge")
}

// 7. Plan phase "off" hides plan section even if planActive flag is stale
do {
    let input = ConversationTrayInput(planActive: true, planPhase: "off")
    let layout = ConversationTrayLayout(input: input)
    check(layout.sections == [.context], "plan phase off hides plan section", layout.sections)
}

// 8. Work row tone & destructive action classification
check(ConversationWorkTone.classify(state: "watching") == .running, "watching is running")
check(ConversationWorkTone.classify(state: "working") == .running, "working is running")
check(ConversationWorkTone.classify(state: "reserved") == .waiting, "reserved is waiting")
check(ConversationWorkTone.classify(state: "succeeded") == .done, "succeeded is done")
check(ConversationWorkTone.classify(state: "failed") == .failed, "failed is failed")
check(ConversationWorkTone.classify(state: "unknown", kind: "watch") == .running, "watch kind defaults to running")
check(ConversationWorkTone.classify(state: "idle") == .idle, "idle is idle")

check(ConversationWorkTone.isDestructiveAction("stop", label: "Stop"), "stop is destructive")
check(ConversationWorkTone.isDestructiveAction("sub-kill", label: "Stop"), "sub-kill is destructive")
check(!ConversationWorkTone.isDestructiveAction("open-thread", label: "Open"), "open-thread is not destructive")

// 9. Queue button role classification
check(ConversationQueueActionRole.classify(action: "q-steer") == .primary, "q-steer is primary")
check(ConversationQueueActionRole.classify(action: "q-remove") == .destructive, "q-remove is destructive")
check(ConversationQueueActionRole.classify(action: "u-remove") == .destructive, "u-remove is destructive")
check(ConversationQueueActionRole.classify(action: "q-edit") == .secondary, "q-edit is secondary")
check(ConversationQueueActionRole.classify(action: "q-up") == .hidden, "q-up is hidden")

// 10. Context severity classification
check(ConversationContextTone.classify(percent: 42) == .normal, "42% is normal")
check(ConversationContextTone.classify(percent: 60) == .elevated, "60% is elevated")
check(ConversationContextTone.classify(percent: 85) == .critical, "85% is critical")
check(ConversationContextTone.classify(percent: 20, memoryHeld: true) == .elevated, "held memory elevates normal context")
check(ConversationContextTone.classify(percent: 90, memoryHeld: true) == .critical, "critical pct stays critical when memory held")

// 11. Launched pills slice capping
do {
    let items = ["t1", "t2", "t3", "t4", "t5"]
    let collapsed = ConversationLaunchedSlice(items: items, expanded: false)
    check(collapsed.visible == ["t1", "t2", "t3"], "default cap keeps 3 items", collapsed.visible)
    check(collapsed.overflowCount == 2 && collapsed.hasOverflow, "overflow count is 2", collapsed.overflowCount)

    let expanded = ConversationLaunchedSlice(items: items, expanded: true)
    check(expanded.visible == items && !expanded.hasOverflow, "expanded shows all items")

    let ax = ConversationLaunchedSlice(items: items, expanded: false, limit: ConversationLaunchedSlice<String>.accessibilityLimit)
    check(ax.visible == ["t1", "t2"] && ax.overflowCount == 3, "AX cap keeps 2 items")

    let small = ConversationLaunchedSlice(items: ["t1", "t2"], expanded: false)
    check(small.visible == ["t1", "t2"] && !small.hasOverflow, "small list has no overflow")
}

print("conversation tray model: \(passed) passed, \(failed) failed")
exit(failed == 0 ? 0 : 1)
