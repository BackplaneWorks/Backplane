import Foundation

// Pure Foundation model for Home search: instant local filtering while the debounced hub search
// is in flight, server result projection preserving hub order, scope filtering, and localized metadata.

enum HomeSearchScope: String, CaseIterable, Identifiable {
    case all
    case projects
    case threads
    case messages

    var id: String { rawValue }
}

struct HomeSearchProjectHit: Equatable, Identifiable {
    let id: String
    let key: String
    let title: String
    let subtitle: String
    let waiting: Int
    let icon: String
    let css: String

    var canOpen: Bool { !key.isEmpty }
}

struct HomeSearchThreadHit: Equatable, Identifiable {
    let id: String
    let title: String
    let projectTitle: String
    let preview: String
    let state: String
    let status: String
    let updatedAt: Int
    let history: Bool
    let pinned: Bool
    let settled: Bool
}

struct HomeSearchResultsState {
    let projects: [HomeSearchProjectHit]
    let threads: [HomeSearchThreadHit]
    let history: [HomeSearchThreadHit]
    let messages: [DHit]
    let isLocalPreview: Bool

    static let empty = HomeSearchResultsState(
        projects: [],
        threads: [],
        history: [],
        messages: [],
        isLocalPreview: false
    )

    var allThreadCount: Int { threads.count + history.count }
    var totalCount: Int { projects.count + threads.count + history.count + messages.count }
    var isEmpty: Bool { totalCount == 0 }

    func count(for scope: HomeSearchScope) -> Int {
        switch scope {
        case .all: return totalCount
        case .projects: return projects.count
        case .threads: return allThreadCount
        case .messages: return messages.count
        }
    }

    func filtered(by scope: HomeSearchScope) -> HomeSearchResultsState {
        switch scope {
        case .all:
            return self
        case .projects:
            return HomeSearchResultsState(projects: projects, threads: [], history: [], messages: [], isLocalPreview: isLocalPreview)
        case .threads:
            return HomeSearchResultsState(projects: [], threads: threads, history: history, messages: [], isLocalPreview: isLocalPreview)
        case .messages:
            return HomeSearchResultsState(projects: [], threads: [], history: [], messages: messages, isLocalPreview: isLocalPreview)
        }
    }
}

enum HomeSearchModel {
    static func normalize(_ query: String) -> String {
        query.trimmingCharacters(in: .whitespacesAndNewlines)
    }

    static func tokens(_ query: String) -> [String] {
        normalize(query)
            .lowercased()
            .split(whereSeparator: { $0.isWhitespace })
            .map(String.init)
            .filter { !$0.isEmpty }
    }

    /// Instant local matches over already-loaded projects and threads so typing feels immediate
    /// on 300+ threads while the 250 ms debounced hub search is in flight.
    static func instantLocal(
        query: String,
        projects: [DProject],
        threads: [DThread],
        limit: Int = 24
    ) -> HomeSearchResultsState {
        let words = tokens(query)
        guard !words.isEmpty else { return .empty }

        let projectTitles = Dictionary(uniqueKeysWithValues: projects.map { ($0.id, $0.title) })

        let matchedProjects: [(Int, DProject)] = projects.compactMap { p in
            let titleLow = p.title.lowercased()
            let rootLow = p.root.lowercased()
            guard words.allSatisfy({ titleLow.contains($0) || rootLow.contains($0) }) else { return nil }
            let rank = words.allSatisfy({ titleLow.hasPrefix($0) }) ? 0 : (words.allSatisfy({ titleLow.contains($0) }) ? 1 : 2)
            return (rank, p)
        }
        .sorted { lhs, rhs in
            if lhs.0 != rhs.0 { return lhs.0 < rhs.0 }
            if lhs.1.updatedAt != rhs.1.updatedAt { return lhs.1.updatedAt > rhs.1.updatedAt }
            return lhs.1.id < rhs.1.id
        }

        let matchedThreads: [(Int, DThread)] = threads.compactMap { t in
            let titleLow = t.title.lowercased()
            let previewLow = t.preview.lowercased()
            let projLow = (projectTitles[t.project] ?? "").lowercased()
            guard words.allSatisfy({ titleLow.contains($0) || previewLow.contains($0) || projLow.contains($0) }) else { return nil }
            let rank: Int
            if words.allSatisfy({ titleLow.contains($0) }) {
                rank = 0
            } else if words.allSatisfy({ projLow.contains($0) || titleLow.contains($0) }) {
                rank = 1
            } else {
                rank = 2
            }
            return (rank, t)
        }
        .sorted { lhs, rhs in
            if lhs.0 != rhs.0 { return lhs.0 < rhs.0 }
            if lhs.1.updatedAt != rhs.1.updatedAt { return lhs.1.updatedAt > rhs.1.updatedAt }
            return lhs.1.id < rhs.1.id
        }

        let projectHits = matchedProjects.prefix(limit).map { _, p in
            projectHit(p)
        }
        let activeHits = matchedThreads.filter { !$0.1.history }.prefix(limit).map { _, t in
            threadHit(t, projectTitle: projectTitles[t.project] ?? "")
        }
        let historyHits = matchedThreads.filter { $0.1.history }.prefix(limit).map { _, t in
            threadHit(t, projectTitle: projectTitles[t.project] ?? "")
        }

        return HomeSearchResultsState(
            projects: projectHits,
            threads: activeHits,
            history: historyHits,
            messages: [],
            isLocalPreview: true
        )
    }

    /// Project the hub's authoritative `DSearch` response without altering hub ordering.
    static func fromServer(_ response: DSearch, projects: [DProject]) -> HomeSearchResultsState {
        let projectTitles = Dictionary(uniqueKeysWithValues: projects.map { ($0.id, $0.title) })
        let projectHits = response.projects.map(projectHit)
        let activeHits = response.threads.filter { !$0.history }.map {
            threadHit($0, projectTitle: projectTitles[$0.project] ?? "")
        }
        let historyHits = response.threads.filter(\.history).map {
            threadHit($0, projectTitle: projectTitles[$0.project] ?? "")
        }
        return HomeSearchResultsState(
            projects: projectHits,
            threads: activeHits,
            history: historyHits,
            messages: response.messages,
            isLocalPreview: false
        )
    }

    /// Localized metadata line for a message hit (no hardcoded English role strings).
    static func messageMeta(
        role: String,
        threadTitle: String,
        projectTitle: String,
        ago: String,
        youLabel: String,
        agentLabel: String,
        fallbackThread: String
    ) -> String {
        let who = role == "user" ? youLabel : agentLabel
        let title = threadTitle.isEmpty ? fallbackThread : threadTitle
        return [who, title, projectTitle, ago]
            .map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
            .filter { !$0.isEmpty }
            .joined(separator: " · ")
    }

    private static func projectHit(_ p: DProject) -> HomeSearchProjectHit {
        let subtitle: String
        if !p.runsOn.isEmpty {
            subtitle = p.runsOn
        } else if !p.also.isEmpty {
            subtitle = p.also
        } else {
            subtitle = ""
        }
        return HomeSearchProjectHit(
            id: p.id,
            key: p.key,
            title: p.title,
            subtitle: subtitle,
            waiting: p.waiting,
            icon: p.icon,
            css: p.css
        )
    }

    private static func threadHit(_ t: DThread, projectTitle: String) -> HomeSearchThreadHit {
        HomeSearchThreadHit(
            id: t.id,
            title: t.title,
            projectTitle: projectTitle,
            preview: t.preview,
            state: t.state,
            status: t.status,
            updatedAt: t.updatedAt,
            history: t.history,
            pinned: t.pinned,
            settled: t.settled
        )
    }
}
