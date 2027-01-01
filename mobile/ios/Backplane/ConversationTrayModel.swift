import Foundation

// Pure state & ordering logic for the Conversation Tray sheet and launched-thread pills.
// No SwiftUI here: Tests/ConversationTrayModelTests.swift runs it directly.

/// Sections available inside the Conversation Tray sheet, opened from the single activity line.
enum ConversationTraySection: String, CaseIterable, Hashable, Identifiable {
    /// Queued, held, unsent and refused messages (plus any queue error).
    case queue
    /// Background work rows (subagents, watches, locks) and bot tasks.
    case work
    /// Active plan mode status and scope controls (1 turn / Always / Off).
    case plan
    /// Context meter, memory progress, and quick links (Model, Usage, Context & Prompt, Compact).
    case context

    var id: String { rawValue }

    /// Maps an activity-line kind name (`asks`, `refused`, `queue`, `work`, `plan`, `context`) to its tray section.
    static func fromActivityKind(_ raw: String) -> ConversationTraySection {
        switch raw {
        case "refused", "queue": return .queue
        case "work": return .work
        case "plan": return .plan
        case "context": return .context
        default: return .queue
        }
    }
}

/// Pure snapshot of everything the tray needs to decide section order, visibility and badges.
struct ConversationTrayInput: Equatable {
    var queuedCount: Int = 0
    var refusedCount: Int = 0
    var hasQueueError: Bool = false
    var liveWorkCount: Int = 0
    var totalWorkCount: Int = 0
    var botTaskCount: Int = 0
    var planActive: Bool = false
    var planPhase: String = ""
    var ctxPct: Int? = nil
    var hasMemory: Bool = false
    var memoryHeld: Bool = false

    var hasQueue: Bool { queuedCount > 0 || refusedCount > 0 || hasQueueError }
    var hasWork: Bool { totalWorkCount > 0 || botTaskCount > 0 }
    var hasPlan: Bool { planActive && !planPhase.isEmpty && planPhase != "off" }
}

/// Deterministic section order and counts for `ConversationTraySheet`.
struct ConversationTrayLayout: Equatable {
    let sections: [ConversationTraySection]
    let focused: ConversationTraySection?
    let queueBadge: Int?
    let workBadge: Int?
    let highlightRefused: Bool

    init(input: ConversationTrayInput, focus: ConversationTraySection? = nil) {
        var ordered: [ConversationTraySection] = []
        if input.hasQueue { ordered.append(.queue) }
        if input.hasWork { ordered.append(.work) }
        if input.hasPlan { ordered.append(.plan) }
        // Context & controls are always available so Model, Usage, Context & Prompt and Compact stay one tap away.
        ordered.append(.context)

        if let focus, let idx = ordered.firstIndex(of: focus), idx > 0 {
            ordered.remove(at: idx)
            ordered.insert(focus, at: 0)
            self.focused = focus
        } else {
            self.focused = ordered.first
        }

        self.sections = ordered
        let qTotal = max(input.queuedCount, input.refusedCount)
        self.queueBadge = qTotal > 0 ? qTotal : nil
        let wTotal = input.liveWorkCount > 0 ? input.liveWorkCount : (input.totalWorkCount + input.botTaskCount)
        self.workBadge = wTotal > 0 ? wTotal : nil
        self.highlightRefused = input.refusedCount > 0 || input.hasQueueError
    }

    func badge(for section: ConversationTraySection) -> Int? {
        switch section {
        case .queue: return queueBadge
        case .work: return workBadge
        case .plan, .context: return nil
        }
    }
}

/// Semantic classification of a background work row's state so symbol and colour never depend on ad-hoc string checks in the view.
enum ConversationWorkTone: Equatable {
    case running, waiting, done, failed, idle

    static func classify(state: String, kind: String = "") -> ConversationWorkTone {
        let s = state.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        switch s {
        case "running", "working", "active", "watching", "live", "in_progress":
            return .running
        case "waiting", "queued", "pending", "held", "reserved", "paused":
            return .waiting
        case "done", "succeeded", "finished", "completed", "ok":
            return .done
        case "failed", "error", "blocked", "stalled", "cancelled", "canceled":
            return .failed
        default:
            let k = kind.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
            if k == "watch" || k == "subagent" { return .running }
            return .idle
        }
    }

    static func isDestructiveAction(_ act: String?, label: String?) -> Bool {
        let a = (act ?? "").trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        if ["stop", "cancel", "kill", "remove", "abort", "delete", "work-stop", "sub-stop"].contains(a) { return true }
        if a.hasSuffix("-stop") || a.hasSuffix("-cancel") || a.hasSuffix("-kill") || a.hasSuffix("-remove") { return true }
        let l = (label ?? "").trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        return l == "stop" || l == "cancel" || l == "kill" || l == "remove"
    }
}

/// Classification of a queue row's action button (`q-steer`, `*-remove`, `*-edit`, `q-up`).
enum ConversationQueueActionRole: Equatable {
    case primary
    case destructive
    case secondary
    case hidden

    static func classify(action: String) -> ConversationQueueActionRole {
        if action == "q-up" { return .hidden }
        if action == "q-steer" { return .primary }
        if action.hasSuffix("-remove") || action == "remove" { return .destructive }
        return .secondary
    }
}

/// Context meter severity level shared between the tray and accessibility descriptions.
enum ConversationContextTone: Equatable {
    case normal, elevated, critical

    static func classify(percent: Int?, memoryHeld: Bool = false) -> ConversationContextTone {
        if let pct = percent, pct >= 85 { return .critical }
        if memoryHeld { return .elevated }
        if let pct = percent, pct >= 60 { return .elevated }
        return .normal
    }
}

/// Caps inline launched-thread pills so a swarm fan-out never floods the transcript, while keeping every thread reachable.
struct ConversationLaunchedSlice<Item: Equatable>: Equatable {
    static var defaultLimit: Int { 3 }
    static var accessibilityLimit: Int { 2 }

    let visible: [Item]
    let overflowCount: Int
    var hasOverflow: Bool { overflowCount > 0 }

    init(items: [Item], expanded: Bool, limit: Int = Self.defaultLimit) {
        let cap = max(1, limit)
        if expanded || items.count <= cap {
            self.visible = items
            self.overflowCount = 0
        } else {
            self.visible = Array(items.prefix(cap))
            self.overflowCount = items.count - cap
        }
    }
}
