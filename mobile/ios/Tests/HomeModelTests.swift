import Foundation

// Standalone swiftc test. The app's section types live in a SwiftUI screen.
// Only the input fields read by HomeFeed are needed here.
struct DSecFolder { var open: Bool; var threads: [DSecRow] }
struct DSecRow {
    var id: String
    var unread = false, folded = false
    var threads: [DSecRow] = []
    var shownFolders: [DSecFolder] = []
}
struct DSection {
    var id: String
    var rows: [DSecRow] = []
    var kind = "threads", tab = ""
    var fold = false, count = 0
}
struct DThread {
    var id: String
    var updatedAt = 0, waiting = 0
    var state = "idle", status = "", swarm = ""
    var settled = false, archived = false, history = false
}
struct DBot { var thread: String }
struct DataClient {
    var sections: [DSection], threads: [DThread], bots: [DBot]
    func has(_ feature: String) -> Bool { feature == "swarm" }
}

func row(_ number: Int) -> DSecRow { DSecRow(id: "t\(number)") }
var threads = (0..<300).map { DThread(id: "t\($0)", updatedAt: $0) }
threads[2].waiting = 1
threads[5].state = "failed"
threads[6].swarm = "room"
threads[7].archived = true
threads[8].history = true
threads[9].settled = true
threads[10].settled = true
threads[297].updatedAt = 299
threads.append(DThread(id: "remote~t1", updatedAt: 400))
threads.append(DThread(id: "t1", updatedAt: 500))
threads.append(DThread(id: ""))
let bots = [1, 2, 2, 4, 5].map { DBot(thread: "t\($0)") } + [DBot(thread: "")]
let sections = [
    DSection(id: "running", rows: [2, 1, 3, 3, 0].map(row)),
    DSection(id: "needs", rows: [row(1), row(1), DSecRow(id: "room"), DSecRow(id: "")]),
    DSection(id: "recent", rows: [DSecRow(id: "t10", unread: true), DSecRow(id: "t11", unread: true), row(12)]),
    DSection(id: "snoozed", rows: [row(13)]),
    DSection(id: "pinned", kind: "projects"),
    DSection(id: "active", kind: "projects"),
    DSection(id: "group", kind: "projects", fold: true, count: 4),
    DSection(id: "quiet", kind: "projects")
]
let feed = HomeFeed(sections: sections, threads: threads, bots: bots, hasSwarm: true)
precondition(feed.needs.map(\.id) == ["t1", "room"])
precondition(feed.waitingBots.map(\.thread) == ["t2", "t5"])
precondition(feed.running.map(\.id) == ["t3", "t0"])
precondition(feed.projects.map(\.id) == ["pinned", "group", "quiet"])
precondition(feed.threadsByID.count == 301 && feed.threadsByID["t1"]?.updatedAt == 1)
precondition(feed.unreadIDs == ["t10", "t11"])
precondition(feed.recent.prefix(6).map(\.id) == ["t11", "t10", "remote~t1", "t297", "t299", "t298"])
let ids = feed.recent.map(\.id)
precondition(ids.count == 290 && Set(ids).count == ids.count)
precondition(Set(ids).isDisjoint(with: (0...9).map { row($0).id } + ["t13"]))
// Rows hidden by a closed folder, folded project or section limit still need a route.
let card = DSecRow(id: "project", threads: [row(1)], shownFolders: [
    DSecFolder(open: true, threads: [row(2)]),
    DSecFolder(open: false, threads: [row(3)])
])
let folded = DSecRow(id: "folded", folded: true, threads: [row(4)])
let bench = HomeFeed(sections: [
    DSection(id: "running", rows: [5, 1, 4, 2, 3].map(row)),
    DSection(id: "active", rows: [card, folded], kind: "projects")
], threads: [], bots: [], hasSwarm: true)
precondition(bench.runningOutsideProjects.map(\.id) == ["t5", "t4", "t3"])
precondition(feed.runningOutsideProjects.map(\.id) == ["t3", "t0"])
let legacy = HomeFeed(sections: [], threads: threads, bots: [], hasSwarm: false)
precondition(legacy.recent.contains { $0.id == "t6" })
precondition(legacy.recent.first?.id == "remote~t1")
precondition(HomeFeed(sections: [], threads: [], bots: [], hasSwarm: true).recent.isEmpty)
// Two hubs can have the same thread ID. Redaction must preserve the exact Stop destination.
for mask in 0..<8 {
    var first = Glance(), second = Glance()
    first.streamer = mask & 1 != 0
    second.streamer = mask & 2 != 0
    first.threads = [Glance.Row(thread: "same", title: "Local", state: "running")]
    second.threads = [Glance.Row(thread: "same", title: "Remote", project: "Board", bot: "Tester", state: "running", doing: "Capture trace")]
    let overview = Overview(hubs: [
        HubGlance(key: "a", name: "Local", glance: first, live: true),
        HubGlance(key: "b", name: "Lab", glance: second, live: true)
    ])
    let entry = overview.working[1]
    let shown = overview.homeRun(entry, streamer: mask & 4 != 0, hiddenTitle: "Hidden", running: "Running")
    precondition(shown.hub == "b" && shown.row.thread == "same" && shown.id == entry.id)
    if mask == 0 { precondition(shown == entry) }
    else {
        precondition(shown.hubName.isEmpty && shown.row.owner.isEmpty && shown.row.project.isEmpty)
        precondition(shown.row.title == "Hidden" && shown.row.doing == "Running")
    }
}
print("Home feed passed with 300 threads, retained duplicates and a remote thread")
