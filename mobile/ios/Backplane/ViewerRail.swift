import Foundation

// The phone viewer's horizontal strip driven by the hub's `viewer.rail` reply (feature `rail`, docs/PHONE-DATA.md).
// Pure filter, mapping, state-reconciliation, and ordered watch-replacement rules (mirrors Android `ViewerRail.kt`).

struct DViewerRailBadge: Decodable, Equatable {
    var text: String
    var tone: String
    var isDot: Bool { text.isEmpty }
    enum CodingKeys: String, CodingKey { case text, tone }
    init(text: String = "", tone: String = "accent") {
        self.text = text.trimmingCharacters(in: .whitespacesAndNewlines)
        self.tone = tone.isEmpty ? "accent" : tone
    }
    init(from d: Decoder) throws {
        let c = try d.container(keyedBy: CodingKeys.self)
        let rawText = (try? c.decode(String.self, forKey: .text)) ?? ""
        let rawTone = (try? c.decode(String.self, forKey: .tone)) ?? "accent"
        text = rawText.trimmingCharacters(in: .whitespacesAndNewlines)
        tone = rawTone.isEmpty ? "accent" : rawTone
    }
}

struct DViewerRailEntry: Decodable, Equatable {
    var id: String
    var label: String
    var group: String
    var state: String
    var why: String
    var fold: Bool
    var under: String
    var badge: DViewerRailBadge?
    enum CodingKeys: String, CodingKey { case id, label, group, state, why, fold, under, badge }
    init(id: String, label: String, group: String, state: String, why: String = "", fold: Bool = false, under: String = "", badge: DViewerRailBadge? = nil) {
        self.id = id; self.label = label; self.group = group; self.state = state; self.why = why; self.fold = fold; self.under = under; self.badge = badge
    }
    init(from d: Decoder) throws {
        let c = try d.container(keyedBy: CodingKeys.self)
        func s(_ k: CodingKeys, _ def: String = "") -> String { (try? c.decode(String.self, forKey: k)) ?? def }
        id = s(.id); label = s(.label); group = s(.group); state = s(.state, "off"); why = s(.why)
        fold = (try? c.decode(Bool.self, forKey: .fold)) ?? false
        under = s(.under)
        badge = try? c.decodeIfPresent(DViewerRailBadge.self, forKey: .badge)
    }
}

/// Authoritative design-source presence from `viewer.rail`'s `has` object (independent of `page`).
struct DViewerRailHas: Decodable, Equatable {
    var board: Bool
    var schematic: Bool
    var mech: Bool
    var gerbers: Bool
    var system: Bool
    enum CodingKeys: String, CodingKey { case board, schematic, mech, gerbers, system }
    init(board: Bool, schematic: Bool, mech: Bool, gerbers: Bool, system: Bool = false) {
        self.board = board; self.schematic = schematic; self.mech = mech; self.gerbers = gerbers; self.system = system
    }
    init(from d: Decoder) throws {
        let c = try d.container(keyedBy: CodingKeys.self)
        board = (try? c.decode(Bool.self, forKey: .board)) ?? false
        schematic = (try? c.decode(Bool.self, forKey: .schematic)) ?? false
        mech = (try? c.decode(Bool.self, forKey: .mech)) ?? false
        gerbers = (try? c.decode(Bool.self, forKey: .gerbers)) ?? false
        system = (try? c.decode(Bool.self, forKey: .system)) ?? false
    }
    func available(_ tab: String) -> Bool {
        switch tab {
        case "Board", "3D": return board
        case "Schematic": return schematic
        case "Split": return board && schematic
        case "Mech": return mech
        case "Gerbers": return gerbers
        case "System": return system
        default: return true
        }
    }
}

struct DViewerRailReply: Decodable, Equatable {
    var rail: [DViewerRailEntry]
    var has: DViewerRailHas?
    var mode: String
    var host: String
    enum CodingKeys: String, CodingKey { case rail, has, mode, host }
    init(rail: [DViewerRailEntry], has: DViewerRailHas? = nil, mode: String = "", host: String = "") {
        self.rail = rail; self.has = has; self.mode = mode; self.host = host
    }
    init(from d: Decoder) throws {
        let c = try d.container(keyedBy: CodingKeys.self)
        rail = (try? c.decode([DViewerRailEntry].self, forKey: .rail)) ?? []
        has = try? c.decodeIfPresent(DViewerRailHas.self, forKey: .has)
        mode = (try? c.decode(String.self, forKey: .mode)) ?? ""
        host = (try? c.decode(String.self, forKey: .host)) ?? ""
    }
}

struct DViewerRailTab: Equatable, Identifiable {
    var id: String
    var tab: String
    var label: String
    var group: String = ""
    var disabled: Bool
    var on: Bool
    var why: String
    var badge: DViewerRailBadge? = nil
}

/// Gerbers header toggle state derived from the hub's folded `gerbers` (`under == "board"`) entry / `has.gerbers`.
struct DViewerGerbersToggle: Equatable {
    var available: Bool
    var active: Bool
    var visible: Bool
}

/// Split layout toggle state derived from the hub's `group == "layout"` (`id == "split"`) rail entry.
struct DViewerSplitToggle: Equatable {
    var available: Bool
    var active: Bool
    var visible: Bool
    var why: String = ""
}

enum ViewerRailStatus: Equatable { case noFeature, loading, loaded, failed }

struct ViewerRailRequest: Equatable {
    var threadId: String
    var requestSeq: Int
    var localSelectionSeq: Int
}

struct ViewerRailTapOutcome: Equatable {
    var state: ViewerRailState
    var tab: String
    var tabChanged: Bool
    var shouldWatch: Bool
    var stopWatch: Bool
}

struct ViewerRailReconcileOutcome: Equatable {
    var state: ViewerRailState
    var tab: String
    var stopWatch: Bool
    var accepted: Bool
    var refetch: Bool = false
}

/// Pure phone rail state machine: distinguishes no-feature, loading, failure, and authoritative empty replies;
/// ties replies to (threadId, requestSeq, localSelectionSeq); reconciles active tab against `has` + entries;
/// orders watch replacement so stopWatch only runs when moving from a watch-owning tab to a non-watch tab.
struct ViewerRailState: Equatable {
    var status: ViewerRailStatus = .noFeature
    var entries: [DViewerRailEntry] = []
    var has: DViewerRailHas? = nil
    var hasGood = false
    var threadId = ""
    var requestSeq = 0
    var localSelectionSeq = 0
    var disabledWhy = ""

    func strip(hasRail: Bool, gerbersSupported: Bool) -> [DViewerRailTab] {
        if !hasRail { return ViewerRail.fallbackTabs }
        switch status {
        case .noFeature, .loading:
            return hasGood ? ViewerRail.phoneTabs(entries, gerbersSupported: gerbersSupported) : []
        case .loaded:
            return ViewerRail.phoneTabs(entries, gerbersSupported: gerbersSupported)
        case .failed:
            return hasGood ? ViewerRail.phoneTabs(entries, gerbersSupported: gerbersSupported) : ViewerRail.fallbackTabs
        }
    }

    func onFeatureChanged(hasRail: Bool) -> ViewerRailState {
        var next = self
        if !hasRail {
            next.status = .noFeature
            next.entries = []
            next.has = nil
            next.hasGood = false
            next.requestSeq += 1
            next.disabledWhy = ""
            return next
        }
        if next.status == .noFeature { next.status = .loading }
        return next
    }

    func beginRequest(threadId: String, hasRail: Bool) -> (ViewerRailState, ViewerRailRequest) {
        var next = self
        if !hasRail {
            next.status = .noFeature
            next.entries = []
            next.has = nil
            next.hasGood = false
            next.threadId = threadId
            next.disabledWhy = ""
        } else if threadId != self.threadId {
            next.status = .loading
            next.entries = []
            next.has = nil
            next.hasGood = false
            next.threadId = threadId
            next.localSelectionSeq = 0
            next.disabledWhy = ""
        } else if !next.hasGood {
            next.status = .loading
        }
        next.requestSeq += 1
        let req = ViewerRailRequest(threadId: threadId, requestSeq: next.requestSeq, localSelectionSeq: next.localSelectionSeq)
        return (next, req)
    }

    func onLocalSelect() -> ViewerRailState {
        var next = self
        next.localSelectionSeq += 1
        next.disabledWhy = ""
        return next
    }

    func tap(_ item: DViewerRailTab, currentTab: String) -> ViewerRailTapOutcome {
        if item.disabled {
            var next = self
            next.disabledWhy = item.why
            return ViewerRailTapOutcome(state: next, tab: currentTab, tabChanged: false, shouldWatch: false, stopWatch: false)
        }
        let changed = item.tab != currentTab
        let destWatches = ViewerRail.watchesPlot(item.tab)
        return ViewerRailTapOutcome(
            state: onLocalSelect(),
            tab: item.tab,
            tabChanged: changed,
            shouldWatch: changed && destWatches,
            stopWatch: changed && ViewerRail.watchesPlot(currentTab) && !destWatches
        )
    }

    func gerbersToggle(hasRail: Bool, gerbersSupported: Bool, currentTab: String) -> DViewerGerbersToggle {
        let active = currentTab == "Gerbers"
        guard gerbersSupported else { return DViewerGerbersToggle(available: false, active: active, visible: active) }
        let entry = entries.first { $0.id == "gerbers" }
        let available: Bool
        if !hasRail || (status == .failed && !hasGood) {
            available = false
        } else if let entry {
            available = entry.state != "disabled" && (has?.available("Gerbers") ?? true)
        } else if let has {
            available = has.available("Gerbers")
        } else {
            available = false
        }
        let visible = active || (available && currentTab == "Board")
        return DViewerGerbersToggle(available: available, active: active, visible: visible)
    }

    func toggleGerbers(currentTab: String) -> ViewerRailTapOutcome {
        let target = currentTab == "Gerbers" ? "Board" : "Gerbers"
        let changed = target != currentTab
        return ViewerRailTapOutcome(
            state: onLocalSelect(),
            tab: target,
            tabChanged: changed,
            shouldWatch: changed && ViewerRail.watchesPlot(target),
            stopWatch: false
        )
    }

    func splitToggle(hasRail: Bool, currentTab: String) -> DViewerSplitToggle {
        let active = currentTab == "Split"
        let entry = entries.first { $0.id == "split" }
        let available: Bool
        if !hasRail || (status == .failed && !hasGood) {
            available = true
        } else if let entry {
            available = entry.state != "disabled" && (has?.available("Split") ?? true)
        } else if let has {
            available = has.available("Split")
        } else {
            available = false
        }
        let visible = active || (available && ViewerRail.isSplitDesignTab(currentTab))
        return DViewerSplitToggle(available: available, active: active, visible: visible, why: entry?.why ?? "")
    }

    func toggleSplit(currentTab: String, lastDesignTab: String) -> ViewerRailTapOutcome {
        let fallback = ViewerRail.isSplitDesignTab(lastDesignTab) ? lastDesignTab : "Board"
        let target = currentTab == "Split" ? fallback : "Split"
        let changed = target != currentTab
        return ViewerRailTapOutcome(
            state: onLocalSelect(),
            tab: target,
            tabChanged: changed,
            shouldWatch: changed && ViewerRail.watchesPlot(target),
            stopWatch: false
        )
    }

    func onReply(
        _ token: ViewerRailRequest,
        entries: [DViewerRailEntry],
        has: DViewerRailHas? = nil,
        hasRail: Bool,
        gerbersSupported: Bool,
        currentTab: String,
        hasFileLink: Bool,
        openedTab: String = ""
    ) -> ViewerRailReconcileOutcome {
        guard hasRail, token.threadId == threadId, token.requestSeq == requestSeq else {
            return ViewerRailReconcileOutcome(state: self, tab: currentTab, stopWatch: false, accepted: false, refetch: false)
        }
        // Drop a reply carrying an older local-selection sequence and request a fresh read instead of reconciling stale page state.
        if token.localSelectionSeq < localSelectionSeq {
            return ViewerRailReconcileOutcome(state: self, tab: currentTab, stopWatch: false, accepted: false, refetch: true)
        }
        let tabs = ViewerRail.phoneTabs(entries, gerbersSupported: gerbersSupported)
        func isAvailable(_ t: DViewerRailTab) -> Bool { !t.disabled && (has == nil || has!.available(t.tab)) }
        let splitEntry = entries.first { $0.id == "split" }
        let splitAvailable: Bool = {
            if let splitEntry { return splitEntry.state != "disabled" && (has == nil || has!.available("Split")) }
            return has != nil && has!.available("Split")
        }()
        let gerbersEntry = entries.first { $0.id == "gerbers" }
        let gerbersAvailable: Bool = gerbersSupported && {
            if let gerbersEntry { return gerbersEntry.state != "disabled" && (has == nil || has!.available("Gerbers")) }
            return has != nil && has!.available("Gerbers")
        }()
        let currentEntry = tabs.first { $0.tab == currentTab }
        // `openedTab`: the tab that shows a file the person opened (from Files, a link or the System page). It holds that file even in a
        // project with no board or part of its own, so a refresh leaves it on show.
        let opened = !openedTab.isEmpty && openedTab == currentTab
        let currentValid: Bool = {
            if opened { return true }
            if currentTab == "Split" { return splitAvailable }
            if currentTab == "Gerbers" { return gerbersAvailable }
            // the shell is the app's own tab, in no hub's list: once the person opened it, a refresh leaves it on show
            if currentTab == "Terminal" && localSelectionSeq > 0 { return true }
            return currentEntry != nil && isAvailable(currentEntry!)
        }()
        let hubOnTab = tabs.first { $0.on && isAvailable($0) }?.tab
            ?? ((splitEntry?.state == "on" && splitAvailable) ? "Split" : nil)
            ?? ((gerbersEntry?.state == "on" && gerbersAvailable) ? "Gerbers" : nil)
        let nextTab: String
        if !currentValid {
            nextTab = hubOnTab
                ?? tabs.first { isAvailable($0) }?.tab
                ?? ""
        } else if hasFileLink || opened || localSelectionSeq > 0 {
            nextTab = currentTab
        } else {
            nextTab = hubOnTab ?? currentTab
        }
        var next = self
        next.status = .loaded
        next.entries = entries
        next.has = has
        next.hasGood = true
        if !tabs.contains(where: { $0.disabled && $0.why == next.disabledWhy }) { next.disabledWhy = "" }
        // Ordered watch replacement: only explicitly stop when moving from a watch-owning tab to a non-watch tab.
        let needsStop = nextTab != currentTab && ViewerRail.watchesPlot(currentTab) && !ViewerRail.watchesPlot(nextTab)
        return ViewerRailReconcileOutcome(state: next, tab: nextTab, stopWatch: needsStop, accepted: true, refetch: false)
    }

    func onFailure(_ token: ViewerRailRequest, hasRail: Bool) -> ViewerRailState {
        guard hasRail, token.threadId == threadId, token.requestSeq == requestSeq else { return self }
        var next = self
        next.status = .failed
        return next
    }
}

/// Injectable transport for crossing reducer reconciliation with ordered watch/stop calls in tests.
protocol ViewerRailTransport: AnyObject {
    func fetchRail(threadId: String, page: String, diff: Bool) -> DViewerRailReply?
    func watch(threadId: String, kind: String)
    func stopWatch(threadId: String)
}

/// Coordinates `ViewerRailState` with ordered watch replacement over a `ViewerRailTransport`.
final class ViewerRailController {
    let transport: ViewerRailTransport
    var state: ViewerRailState
    var tab: String
    init(transport: ViewerRailTransport, state: ViewerRailState = ViewerRailState(), tab: String = "Files") {
        self.transport = transport; self.state = state; self.tab = tab
    }

    func selectLocal(_ nextTab: String) {
        let prev = tab
        state = state.onLocalSelect()
        if nextTab != prev && ViewerRail.watchesPlot(prev) && !ViewerRail.watchesPlot(nextTab) {
            transport.stopWatch(threadId: state.threadId)
        }
        tab = nextTab
        if nextTab != prev && ViewerRail.watchesPlot(nextTab) {
            transport.watch(threadId: state.threadId, kind: ViewerRail.idForTab(nextTab))
        }
    }

    @discardableResult
    func applyReply(
        _ token: ViewerRailRequest,
        reply: DViewerRailReply,
        hasRail: Bool,
        gerbersSupported: Bool,
        hasFileLink: Bool = false
    ) -> ViewerRailReconcileOutcome {
        let prev = tab
        let out = state.onReply(
            token,
            entries: reply.rail,
            has: reply.has,
            hasRail: hasRail,
            gerbersSupported: gerbersSupported,
            currentTab: prev,
            hasFileLink: hasFileLink
        )
        if out.refetch {
            let (nextState, nextReq) = state.beginRequest(threadId: state.threadId, hasRail: hasRail)
            state = nextState
            if let fresh = transport.fetchRail(threadId: state.threadId, page: ViewerRail.idForTab(tab), diff: tab == "Diff") {
                return applyReply(nextReq, reply: fresh, hasRail: hasRail, gerbersSupported: gerbersSupported, hasFileLink: hasFileLink)
            }
            state = state.onFailure(nextReq, hasRail: hasRail)
            return out
        }
        guard out.accepted else { return out }
        state = out.state
        if out.stopWatch {
            transport.stopWatch(threadId: state.threadId)
        }
        tab = out.tab
        if out.tab != prev && ViewerRail.watchesPlot(out.tab) {
            transport.watch(threadId: state.threadId, kind: ViewerRail.idForTab(out.tab))
        }
        return out
    }
}

enum ViewerRail {
    private static let idToTab: [String: String] = [
        "board": "Board",
        "schematic": "Schematic",
        "3d": "3D",
        "gerbers": "Gerbers",
        "split": "Split",
        "mech": "Mech",
        "system": "System",
        "files": "Files",
        "diff": "Diff",
        "review": "Review",
        "browser": "Browser",
    ]
    private static let tabToId: [String: String] = Dictionary(uniqueKeysWithValues: idToTab.map { ($0.value, $0.key) })
    private static let watchTabs: Set<String> = ["Board", "Schematic", "3D", "Gerbers", "Split", "Mech"]
    private static let splitDesignTabs: Set<String> = ["Board", "Schematic", "3D"]

    static let projectHomePrefix = "project-home-"
    private static let ensuredThreadTabs: Set<String> = ["Diff", "Browser", "Terminal"]

    static func projectId(fromThreadId tid: String) -> String? {
        guard tid.hasPrefix(projectHomePrefix) else { return nil }
        let rest = String(tid.dropFirst(projectHomePrefix.count))
        return rest.isEmpty ? nil : rest
    }

    static func isProjectHome(_ tid: String) -> Bool { projectId(fromThreadId: tid) != nil }

    /// Tabs that need a real host thread (`viewer.rail {project, ensure: true}`) when the project currently has only `project-home-<id>`.
    static func needsEnsuredThread(tab: String) -> Bool { ensuredThreadTabs.contains(tab) }

    /// Local projects support `viewer.rail {project}`; linked-machine (`link~id`) and quick chats (`chats`) keep the `card.boards` fallback.
    static func canUseProjectRail(projectId: String) -> Bool {
        !projectId.isEmpty && !projectId.contains("~") && projectId != "chats"
    }

    /// Selects `{project: pid}` only when the hub advertises `rail.project` and the id is a local `project-home-<pid>`;
    /// older hubs that advertise `rail` without `rail.project` continue receiving `{thread: "project-home-<pid>"}`.
    static func railTarget(threadId: String, hasProjectRail: Bool) -> ViewerRailTarget {
        if hasProjectRail, let pid = projectId(fromThreadId: threadId), canUseProjectRail(projectId: pid) {
            return .project(pid)
        }
        return .thread(threadId)
    }

    static func fallbackProjectTabs(hasBoards: Bool) -> [DViewerRailTab] {
        let pairs: [(String, String)] = (hasBoards ? [("board", "design"), ("schematic", "design"), ("3d", "design")] : []) + [("files", "work")]
        return pairs.map { id, group in
            let tab = idToTab[id]!
            return DViewerRailTab(id: id, tab: tab, label: tab, group: group, disabled: false, on: false, why: "")
        }
    }

    static func watchesPlot(_ tab: String) -> Bool { watchTabs.contains(tab) }
    static func isSplitDesignTab(_ tab: String) -> Bool { splitDesignTabs.contains(tab) }

    /// Lighting rule: a drawn tab is lit when it is the active tab OR any folded sub-view with `under == item.id` is active (e.g. Gerbers keeps Board lit).
    static func isTabLit(_ item: DViewerRailTab, currentTab: String, entries: [DViewerRailEntry]) -> Bool {
        if item.disabled { return false }
        if item.tab == currentTab { return true }
        let currentId = idForTab(currentTab)
        if entries.contains(where: { $0.under == item.id && ($0.id == currentId || $0.state == "on") }) {
            return true
        }
        return item.id == "board" && currentTab == "Gerbers"
    }

    static let fallbackTabs: [DViewerRailTab] = [
        ("board", "design"), ("schematic", "design"), ("3d", "design"), ("mech", "design"),
        ("files", "work"), ("diff", "work"), ("review", "work"), ("browser", "work"),
    ].map { id, group in
        let tab = idToTab[id]!
        return DViewerRailTab(id: id, tab: tab, label: tab, group: group, disabled: false, on: false, why: "")
    }

    static func idForTab(_ tab: String) -> String { tabToId[tab] ?? tab.lowercased() }

    /// Filter and map the hub's ordered `viewer.rail` entries to the phone strip.
    /// Preserves hub order, drops `fold == true`, `group == "tools"`, `group == "layout"` (Split lives in the header layout toggle),
    /// and unsupported ids (`simulation`, `gerbers` unless supported).
    /// Does NOT substitute `fallbackTabs` when empty: an authoritative empty reply stays empty.
    static func phoneTabs(_ entries: [DViewerRailEntry], gerbersSupported: Bool) -> [DViewerRailTab] {
        entries.compactMap { e in
            if e.fold { return nil }
            if e.group == "tools" || e.group == "layout" || e.id == "split" { return nil }
            if e.id == "gerbers" && !gerbersSupported { return nil }
            guard let tab = idToTab[e.id] else { return nil }
            let isDisabled = e.state == "disabled"
            return DViewerRailTab(
                id: e.id,
                tab: tab,
                label: e.label.isEmpty ? tab : e.label,
                group: e.group,
                disabled: isDisabled,
                on: e.state == "on",
                why: e.why,
                badge: isDisabled ? nil : e.badge
            )
        }
    }
}

enum ViewerRailTarget: Equatable {
    case project(String)
    case thread(String)
}

struct ProjectRailRequest: Equatable {
    var projectId: String
    var requestSeq: Int
    var prefer: String
}

struct ProjectRailTapTarget: Equatable {
    var threadId: String
    var tab: String
    var needsEnsure: Bool
}

/// Pure project-page rail state machine: calls `viewer.rail {project, prefer}` with sticky host stability,
/// exposes hub-ordered tabs + live badges, and resolves tap targets (`host` vs `project-home-<id>` + `ensure: true` for Diff/Browser).
struct ProjectRailState: Equatable {
    var status: ViewerRailStatus = .noFeature
    var projectId = ""
    var host = ""
    var entries: [DViewerRailEntry] = []
    var has: DViewerRailHas? = nil
    var hasGood = false
    var requestSeq = 0

    func strip(hasRail: Bool, gerbersSupported: Bool, hasBoards: Bool) -> [DViewerRailTab] {
        if !hasRail || !ViewerRail.canUseProjectRail(projectId: projectId) {
            return ViewerRail.fallbackProjectTabs(hasBoards: hasBoards)
        }
        switch status {
        case .loaded:
            return ViewerRail.phoneTabs(entries, gerbersSupported: gerbersSupported)
        case .noFeature, .loading, .failed:
            return hasGood
                ? ViewerRail.phoneTabs(entries, gerbersSupported: gerbersSupported)
                : ViewerRail.fallbackProjectTabs(hasBoards: hasBoards)
        }
    }

    func beginRequest(projectId: String, hasRail: Bool) -> (ProjectRailState, ProjectRailRequest) {
        var next = self
        if !hasRail || !ViewerRail.canUseProjectRail(projectId: projectId) {
            next.status = .noFeature
            next.projectId = projectId
            next.host = ""
            next.entries = []
            next.has = nil
            next.hasGood = false
        } else if projectId != self.projectId {
            next.status = .loading
            next.projectId = projectId
            next.host = ""
            next.entries = []
            next.has = nil
            next.hasGood = false
        } else if !next.hasGood {
            next.status = .loading
        }
        next.requestSeq += 1
        let req = ProjectRailRequest(projectId: projectId, requestSeq: next.requestSeq, prefer: next.host)
        return (next, req)
    }

    func onReply(_ token: ProjectRailRequest, reply: DViewerRailReply, hasRail: Bool) -> ProjectRailState {
        guard hasRail, token.projectId == projectId, token.requestSeq == requestSeq else { return self }
        var next = self
        next.status = .loaded
        next.entries = reply.rail
        next.has = reply.has
        next.hasGood = true
        next.host = reply.host.isEmpty ? (ViewerRail.projectHomePrefix + projectId) : reply.host
        return next
    }

    func onFailure(_ token: ProjectRailRequest, hasRail: Bool) -> ProjectRailState {
        guard hasRail, token.projectId == projectId, token.requestSeq == requestSeq else { return self }
        var next = self
        next.status = .failed
        return next
    }

    func acceptsHost(_ id: String, for project: String) -> Bool {
        projectId == project && !id.isEmpty && !ViewerRail.isProjectHome(id)
    }

    func applyEnsuredHost(_ newHost: String) -> ProjectRailState {
        guard !newHost.isEmpty else { return self }
        var next = self
        next.host = newHost
        return next
    }

    func targetForTap(_ item: DViewerRailTab) -> ProjectRailTapTarget? {
        if item.disabled { return nil }
        let resolved = host.isEmpty ? (ViewerRail.projectHomePrefix + projectId) : host
        let needsEnsure = ViewerRail.canUseProjectRail(projectId: projectId)
            && ViewerRail.isProjectHome(resolved)
            && ViewerRail.needsEnsuredThread(tab: item.tab)
        return ProjectRailTapTarget(threadId: resolved, tab: item.tab, needsEnsure: needsEnsure)
    }
}
