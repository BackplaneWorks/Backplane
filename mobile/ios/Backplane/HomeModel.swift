import Foundation

// The phone's home (docs/ALWAYS-ON.md section 8 on a phone): three tabs over the hub's sections (present/sections.rs through data/1
// `sidebar.sections`). Inbox is what needs the person, what runs and what they put off; Crew is Bub, the bots and the rooms; Bench is the
// projects. The hub decides what is in each section; this file only says which tab draws it and how a row's status reads. No SwiftUI here:
// HomeModelTests compiles it alone. The same rules as the Android app's HomeModel.kt.

enum HomeTab: String, CaseIterable {
    case inbox, bench, crew
    /// Parse a tab name from `BACKPLANE_TAB` or the hub's `tabs[].id` (`focus`|`projects`|`crew`, plus legacy `inbox`|`bench`).
    static func parse(_ s: String) -> HomeTab? {
        switch s.lowercased() {
        case "focus", "inbox": return .inbox
        case "projects", "bench": return .bench
        case "crew": return .crew
        default: return nil
        }
    }
}

/// One stacked sidebar pane supplied by the hub (`tabs` in `sidebar.sections` / `shell.sync`): Crew, Focus, Projects.
struct DSideTab: Codable, Equatable, Identifiable {
    var id: String; var title: String; var count: Int; var tone: String
    var open: Bool; var size: Int
    enum CodingKeys: String, CodingKey { case id, title, count, tone, open, size }
    init(id: String, title: String, count: Int = 0, tone: String = "", open: Bool = true, size: Int? = nil) {
        self.id = id; self.title = title; self.count = count; self.tone = tone
        self.open = open; self.size = size ?? (id == "crew" ? 20 : 40)
    }
    init(from d: Decoder) throws {
        let c = try d.container(keyedBy: CodingKeys.self)
        id = (try? c.decode(String.self, forKey: .id)) ?? ""
        title = (try? c.decode(String.self, forKey: .title)) ?? ""
        count = (try? c.decode(Int.self, forKey: .count)) ?? 0
        tone = (try? c.decode(String.self, forKey: .tone)) ?? ""
        open = (try? c.decode(Bool.self, forKey: .open)) ?? true
        size = (try? c.decode(Int.self, forKey: .size)) ?? (id == "crew" ? 20 : 40)
    }
}

/// One span a row can be snoozed for, the hub's (`snooze`): `value` goes back as it came (`sidebar.act` `row-snooze`).
struct DSnoozeOpt: Codable, Equatable, Identifiable {
    var label: String; var value: String
    var id: String { value }
    enum CodingKeys: String, CodingKey { case label, value }
    init(label: String, value: String) { self.label = label; self.value = value }
    init(from d: Decoder) throws {
        let c = try d.container(keyedBy: CodingKeys.self)
        label = (try? c.decode(String.self, forKey: .label)) ?? ""; value = (try? c.decode(String.self, forKey: .value)) ?? ""
    }
}

/// A row's status as a word with an icon: `label` is the hub's English word (the catalog translates it), `tone` one of bad, run, wait, ok.
struct HomePill: Equatable { var label: String; var tone: String; var symbol: String }

/// Minimal project descriptor for pure breadcrumb resolution (shared by threads and swarms without pulling SwiftUI models into HomeModel).
struct ProjectBreadcrumbRef: Equatable { var id: String; var key: String; var title: String }

/// Target for tapping the project breadcrumb in a thread or swarm header: the project's section `key` and display `title`.
struct ProjectBreadcrumbTarget: Equatable { var key: String; var title: String }

enum Home {
    /// The sections of the Focus (Inbox) tab, in the hub's order, when an older hub sends no `tab`.
    static let inbox: Set<String> = ["needs", "running", "recent", "agenda", "chats", "snoozed", "waiting", "stale"]
    /// The place of the chats that belong to no project (the hub's `sidebar::CHATS`): `thread.create` with it starts one, in a folder of its own.
    static let chats = "chats"
    /// Whether Focus says All clear: nothing waits and nothing runs. Recent completions, reminders/tasks, chats, waiting/snoozed and Idle stay listed under it.
    /// A prompt drawn in Needs you (the second-machine prompt, which is no row of the hub's sections) needs the person too.
    static func allClear(_ sections: [String], prompt: Bool = false, conflicts: Int = 0) -> Bool { !prompt && conflicts == 0 && !sections.contains { $0 == "needs" || $0 == "running" } }
    /// The Focus pane's count with such a prompt on show: the hub's count of what needs the person, and the prompt.
    static func needsBadge(_ count: Int, prompt: Bool, conflicts: Int = 0) -> Int { max(0, count) + (prompt ? 1 : 0) + conflicts }
    static func tab(section id: String, kind: String, tab: String = "") -> HomeTab? {
        if let explicit = HomeTab.parse(tab) { return explicit }
        if kind == "bub" { return .crew }
        if inbox.contains(id) { return .inbox }
        return kind == "projects" ? .bench : ((kind == "threads" || kind == "agenda" || kind == "waiting" || kind == "note") ? .inbox : nil)
    }
    /// Whether a section belongs in the Projects (Bench) list: hides an empty `active` (Recent) section unless it is folded with projects inside.
    static func showsInBench(section id: String, kind: String, tab: String = "", rowsEmpty: Bool, fold: Bool, count: Int) -> Bool {
        Self.tab(section: id, kind: kind, tab: tab) == .bench && !(id == "active" && rowsEmpty && !(fold && count > 0))
    }
    /// The hub's `badge` (sections.rs) for a hub that sends no `label`: the same table, so an older hub's rows read alike.
    static func badge(word: String, want: String) -> (label: String, tone: String) {
        switch (word, want) {
        case ("needs", "approval"): return ("Approve", "bad")
        case ("needs", "sign-in"): return ("Sign in", "bad")
        case ("needs", "failed"): return ("Failed", "bad")
        case ("needs", "stopped"): return ("Stopped", "bad")
        case ("needs", _): return ("Input", "bad")
        case ("failed", _): return ("Failed", "bad")
        case ("cut", _), ("interrupted", _): return ("Stopped", "bad")
        case ("running", _): return ("Working", "run")
        case ("monitoring", _): return ("Background", "wait")
        case ("limit", _): return ("Limit", "wait")
        case ("done", _): return ("Done", "ok")
        default: return ("", "")
        }
    }
    /// The SF Symbol beside a status word.
    static func symbol(_ label: String) -> String {
        switch label {
        case "Approve": return "exclamationmark"
        case "Input": return "questionmark"
        case "Sign in": return "key.fill"
        case "Failed": return "xmark"
        case "Stopped": return "stop.fill"
        case "Working": return "arrow.triangle.2.circlepath"
        case "Waiting", "Background", "Limit", "Fab", "Parts", "Print", "Review", "Bench", "Other": return "clock"
        case "Done": return "checkmark"
        default: return "circle"
        }
    }
    /// A row's pill: the hub's `label` and `tone`, else what its `word` and `want` say; nil for a row with nothing to say (idle).
    static func pill(label: String, tone: String, word: String, want: String) -> HomePill? {
        let b = label.isEmpty ? badge(word: word, want: want) : (label: label, tone: tone.isEmpty ? "wait" : tone)
        return b.label.isEmpty ? nil : HomePill(label: b.label, tone: b.tone, symbol: symbol(b.label))
    }
    /// The hub's span value of a row's first snooze option with this suffix ("1h", "tomorrow", "1w"); nil when the row cannot be snoozed.
    static func span(_ opts: [DSnoozeOpt], _ suffix: String) -> String? { opts.first { $0.value.hasSuffix("|" + suffix) }?.value }

    /// Gentle "needs you" cat hop: ~2.5 pt soft upward bounce over the first 45% of a calm 1.6 s cycle, resting quietly the rest of the cycle.
    static let bounceCycleMs: Double = 1600.0
    static let bounceHopFrac: Double = 0.45
    static let bounceAmplitudePt: Double = 2.5
    static func bounceOffset(elapsedMs: Double) -> Double {
        let mod = elapsedMs.truncatingRemainder(dividingBy: bounceCycleMs)
        let phase = (mod < 0 ? mod + bounceCycleMs : mod) / bounceCycleMs
        guard phase < bounceHopFrac else { return 0.0 }
        return -bounceAmplitudePt * sin(Double.pi * (phase / bounceHopFrac))
    }

    /// The faces the top bar's crew pill shows beside Bub, from the other bots' moods in the hub's order: whoever asks ("wait", "error") first,
    /// then whoever works ("work", "talk"), then the rest, at most `max`; how many are left for "+n"; and whether a bot left out asks.
    /// Matches the desktop's crewbar.rs `top_plan` and the web's `crewTopPlan`.
    static func crewTopPlan(moods: [String], max: Int) -> (faces: [Int], more: Int, hiddenAsks: Bool) {
        func rank(_ m: String) -> Int { m == "wait" || m == "error" ? 0 : (m == "work" || m == "talk" ? 1 : 2) }
        let order = moods.indices.sorted { (rank(moods[$0]), $0) < (rank(moods[$1]), $1) }
        let faces = Array(order.prefix(max))
        let hiddenAsks = order.dropFirst(max).contains { rank(moods[$0]) == 0 }
        return (faces, Swift.max(0, moods.count - max), hiddenAsks)
    }

    /// Whether a bot needs the person's attention (open question/approval, failure, or listed in the hub's `needs` section).
    static func botNeedsAttention(threadId: String, threadState: String?, waiting: Int, threadStatus: String = "", needsRowIds: Set<String> = []) -> Bool {
        if !threadId.isEmpty && needsRowIds.contains(threadId) { return true }
        if waiting > 0 { return true }
        if threadState == "asking" || threadState == "needs" || threadState == "failed" { return true }
        if threadStatus == "blocked" || threadStatus == "failed" { return true }
        return false
    }

    /// Live status line and tone ("bad" | "run" | "dim") for a bot row in the Crew dock or Crew tab.
    static func botStatus(note: String, threadId: String, threadState: String?, waiting: Int, threadStatus: String = "", needsRowIds: Set<String> = [], uber: Bool) -> (word: String, tone: String) {
        if !threadId.isEmpty && needsRowIds.contains(threadId) || waiting > 0 || threadState == "asking" || threadState == "needs" || threadStatus == "blocked" {
            return ("Needs you", "bad")
        }
        if threadState == "failed" || threadStatus == "failed" { return ("Failed", "bad") }
        if threadState == "working" || threadStatus == "active" { return ("Working", "run") }
        let trimmed = note.trimmingCharacters(in: .whitespacesAndNewlines)
        if !trimmed.isEmpty { return (trimmed, "dim") }
        // calm, and the hub sent no word: the mood the other clients show for a bot at rest (not its role, which says nothing of how it is)
        return ("resting", "dim")
    }

    /// Resolve a thread or swarm's project id to the project page route `(key, title)`, or `nil` when the hub lacks `sections`,
    /// the thread is a quick chat / scratch / history / bot / unbound thread, or no project with a non-empty key matches.
    /// Supports local (`p1`), remote (`desk~p2`), and hub-qualified (`h|p1`) project ids, with fallback lookup in section rows.
    static func projectBreadcrumb(
        projectId: String,
        history: Bool = false,
        projects: [ProjectBreadcrumbRef],
        sectionProjects: [ProjectBreadcrumbRef] = [],
        hasSections: Bool
    ) -> ProjectBreadcrumbTarget? {
        guard hasSections, !history else { return nil }
        func rawOf(_ id: String) -> String { id.split(separator: "|", omittingEmptySubsequences: false).last.map(String.init) ?? id }
        let raw = rawOf(projectId)
        guard !raw.isEmpty, raw != chats, raw != "scratch" else { return nil }
        let proj = projects.first { $0.id == projectId || rawOf($0.id) == raw }
        let sec = sectionProjects.first { $0.id == projectId || rawOf($0.id) == raw || (proj != nil && !$0.key.isEmpty && $0.key == proj?.key) }
        let key = !(proj?.key.isEmpty ?? true) ? proj!.key : (sec?.key ?? "")
        let title = !(proj?.title.isEmpty ?? true) ? proj!.title : (sec?.title ?? "")
        guard !key.isEmpty, !title.isEmpty else { return nil }
        return ProjectBreadcrumbTarget(key: key, title: title)
    }
}
