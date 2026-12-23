import Foundation

// What a person's Focus asks of Backplane (Settings › Focus › a Focus › Focus filters). It is one rule, kept apart from the person's own settings: a Focus never changes
// Streamer Mode or Read answers aloud, it only adds to them while it is on. The app writes it in the vault, so the widgets, Siri and the car follow the same rule.
// A request that waits for the person always passes: a filter may quiet news, never a question an agent is stopped on.
struct FocusRule: Codable, Equatable {
    /// Hide names and requests, as Streamer Mode does, on this phone only.
    var hide = false
    /// Only what waits for the person.
    var urgent = false
    /// Read answers and new requests aloud.
    var voice = false
    /// "<hub>|<project>"; empty: every project.
    var projects: [String] = []

    var on: Bool { self != FocusRule() }
    var narrows: Bool { urgent || !projects.isEmpty }
    func lets(_ hub: String, _ project: String) -> Bool { projects.isEmpty || projects.contains(hub + "|" + project) }

    /// Which notifications break through, over the words the hub puts in `filter-criteria` (push/apns.rs `criteria`): "needs|news project=<id> hidden|named".
    /// While the Focus hides names, one the hub did not redact is kept quiet too: a hub that has not heard yet must not show a name.
    var predicate: NSPredicate {
        var all: [NSPredicate] = []
        let needs = NSPredicate(format: "SELF BEGINSWITH %@", "needs ")
        if urgent { all.append(needs) } else if !projects.isEmpty {
            all.append(NSCompoundPredicate(orPredicateWithSubpredicates: [needs] + projects.map { NSPredicate(format: "SELF CONTAINS %@", " project=" + ($0.split(separator: "|", maxSplits: 1).last.map(String.init) ?? "") + " ") }))
        }
        if hide { all.append(NSPredicate(format: "SELF ENDSWITH %@", " hidden")) }
        return all.isEmpty ? NSPredicate(value: true) : NSCompoundPredicate(andPredicateWithSubpredicates: all)
    }
    /// The same words for an alert this phone makes itself.
    static func criteria(needs: Bool, project: String = "", hidden: Bool) -> String { "\(needs ? "needs" : "news") project=\(project) \(hidden ? "hidden" : "named")" }
}
extension SurfaceVault {
    /// The app's own copy; nil in the extensions, which read the vault.
    nonisolated(unsafe) static var ownFocus: FocusRule?
    static var focus: FocusRule { ownFocus ?? read("focus", FocusRule.self) ?? FocusRule() }
    static func save(focus: FocusRule) { ownFocus = focus; write("focus", focus.on ? focus : nil) }
}
extension Overview {
    /// The picture a Focus leaves. What waits for the person stays, the projects it is about first; the counts are of what is left, and `filtered` says how much is not shown.
    func through(_ f: FocusRule) -> Overview {
        guard f.narrows else { return self }
        var out = self; out.filtered = 0
        for i in hubs.indices {
            let key = hubs[i].key, g = hubs[i].glance
            func stays(_ r: Glance.Row) -> Bool { r.asks > 0 || (!f.urgent && f.lets(key, r.projectId)) }
            var n = g
            n.threads = g.threads.filter(stays); n.recent = g.recent.filter(stays)
            n.projects = g.projects.filter { $0.asks > 0 || (!f.urgent && f.lets(key, $0.id)) }
            n.running = min(g.running, n.threads.filter(\.running).count)
            out.filtered += (g.threads.count - n.threads.count) + (g.recent.count - n.recent.count)
            out.hubs[i].glance = n
        }
        out.first = f.projects
        return out
    }
}
