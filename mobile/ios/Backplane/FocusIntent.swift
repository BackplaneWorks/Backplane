import AppIntents
import Foundation

/// Backplane in Settings › Focus › a Focus › Focus filters. The system runs `perform` when the Focus starts, changes and ends (then with nothing chosen), the app running or not.
struct BackplaneFocusFilterIntent: SetFocusFilterIntent {
    static var title: LocalizedStringResource = "Set Backplane filter"
    static var description: IntentDescription? = IntentDescription("Hide names, let only urgent requests and priority projects through, and hear answers aloud while this Focus is on.")

    @Parameter(title: "Streamer Mode", description: "Hides project names, thread names and requests on this iPhone.") var streamerMode: Bool?
    @Parameter(title: "Only what needs you", description: "Quiets news of finished and running work. A request that waits for you always comes through.", default: false) var urgentOnly: Bool
    @Parameter(title: "Priority projects", description: "Only news of these projects comes through. Leave it empty for all.") var projects: [ProjectEntity]?
    @Parameter(title: "Voice first", description: "Reads answers, new requests and a short briefing aloud.", default: false) var voiceFirst: Bool

    var rule: FocusRule { FocusRule(hide: streamerMode ?? false, urgent: urgentOnly, voice: voiceFirst, projects: (projects ?? []).map(\.id).sorted()) }
    var displayRepresentation: DisplayRepresentation {
        let r = rule
        var on: [String] = []
        if r.hide { on.append(Tr.k("gpui.streamer.mode")) }
        if r.urgent { on.append(Tr.k("surface.focus.urgent")) }
        if !r.projects.isEmpty { on.append(Tr.surface_focus_projects(n: r.projects.count)) }
        if r.voice { on.append(Tr.k("surface.focus.voice")) }
        return DisplayRepresentation(title: "Backplane", subtitle: "\(on.isEmpty ? Tr.k("surface.focus.none") : on.joined(separator: ", "))")
    }
    var appContext: FocusFilterAppContext { FocusFilterAppContext(notificationFilterPredicate: rule.on ? rule.predicate : nil) }

    @MainActor func perform() async throws -> some IntentResult {
        await SurfaceCenter.shared.heard(focus: rule)
        return .result()
    }
}
