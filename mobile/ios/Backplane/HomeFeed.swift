import Foundation

/// A remote run can outlive a change to Streamer Mode. Retain only its
/// destination when either the current client or a paired hub hides names.
extension Overview {
    func homeRun(_ entry: RowAt, streamer local: Bool, hiddenTitle: String, running: String) -> RowAt {
        guard local || streamer else { return entry }
        return RowAt(hub: entry.hub, hubName: "",
                     row: Glance.Row(thread: entry.row.thread, title: hiddenTitle, state: "running", doing: running))
    }
}

/// One projection per home render. Keep the hub's actionable rows intact, including
/// swipe values and swarm routes. Only the cross-project thread list is ordered here.
struct HomeFeed {
    let needs: [DSecRow]
    let waitingBots: [DBot]
    let running: [DSecRow]
    let projects: [DSection]
    let threadsByID: [String: DThread]
    let unreadIDs: Set<String>
    let recent: [DThread]

    /// A project key doesn't guarantee a row. The hub can fold a project,
    /// omit children beyond its limit, or send its running section first.
    var runningOutsideProjects: [DSecRow] {
        guard !running.isEmpty else { return [] }
        var visible = Set<String>()
        for section in projects {
            for project in section.rows where !project.folded {
                for row in project.threads { visible.insert(row.id) }
                for folder in project.shownFolders where folder.open {
                    for row in folder.threads { visible.insert(row.id) }
                }
            }
        }
        return running.filter { !visible.contains($0.id) }
    }

    @MainActor init(client: DataClient) {
        self.init(sections: client.sections, threads: client.threads, bots: client.bots,
                  hasSwarm: client.has("swarm"))
    }

    init(sections: [DSection], threads: [DThread], bots: [DBot], hasSwarm: Bool) {
        projects = sections.filter {
            Home.showsInBench(section: $0.id, kind: $0.kind, tab: $0.tab,
                              rowsEmpty: $0.rows.isEmpty, fold: $0.fold, count: $0.count)
        }

        // A shell refresh can overlap retained pages. First occurrence wins, just
        // as in the old first(where:) lookup. Keep machine-qualified IDs intact.
        var index = [String: DThread](minimumCapacity: threads.count)
        var order = [Int]()
        order.reserveCapacity(threads.count)
        for i in threads.indices {
            let id = threads[i].id
            guard !id.isEmpty, index[id] == nil else { continue }
            index[id] = threads[i]
            order.append(i)
        }
        threadsByID = index

        var seen: Set<String> = [""]
        func take(_ section: String) -> [DSecRow] {
            sections.first { $0.id == section }?.rows.filter { seen.insert($0.id).inserted } ?? []
        }
        needs = take("needs")
        waitingBots = bots.filter { bot in
            guard !seen.contains(bot.thread), let t = index[bot.thread],
                  Home.botNeedsAttention(threadId: t.id, threadState: t.state,
                                         waiting: t.waiting, threadStatus: t.status) else { return false }
            return seen.insert(t.id).inserted
        }
        running = take("running")

        // Unread is a hub decision, not implied by a thread being finished.
        let unread = Set(sections.first { $0.id == "recent" }?.rows.compactMap {
            $0.unread && !$0.id.isEmpty ? $0.id : nil
        } ?? [])
        unreadIDs = unread
        seen.formUnion(bots.map(\.thread))
        seen.formUnion(sections.first { $0.id == "snoozed" }?.rows.map(\.id) ?? [])

        // Sort indices, not full thread values. Stable ties retain the hub order.
        var replies = [Int](), others = [Int]()
        for i in order {
            let t = threads[i]
            guard !seen.contains(t.id), !t.archived, !t.history, !hasSwarm || t.swarm.isEmpty else { continue }
            if unread.contains(t.id) { replies.append(i) }
            else if !t.settled { others.append(i) }
        }
        replies.sort { threads[$0].updatedAt > threads[$1].updatedAt }
        others.sort { threads[$0].updatedAt > threads[$1].updatedAt }
        recent = (replies + others).map { threads[$0] }
    }
}
