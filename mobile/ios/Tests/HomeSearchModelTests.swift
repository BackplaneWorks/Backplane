import Foundation

// Pure Foundation unit tests for HomeSearchModel against the 300-thread fixture dataset.
var failed = 0
var passed = 0
func check(_ ok: Bool, _ name: String, _ got: Any = "") {
    if ok { passed += 1 }
    else { failed += 1; print("FAIL \(name): got \(got)") }
}

let ds = HomePreviewFixtures.make(threadCount: 300)

// 1. Empty / whitespace query returns empty state
let blank = HomeSearchModel.instantLocal(query: "   \n ", projects: ds.projects, threads: ds.threads)
check(blank.isEmpty && blank.totalCount == 0, "blank query is empty", blank.totalCount)

// 2. Multi-word instant local search finds matching project + threads on 300-thread dataset
let power = HomeSearchModel.instantLocal(query: "PowerBoard", projects: ds.projects, threads: ds.threads)
check(power.isLocalPreview, "local search marks isLocalPreview")
check(power.projects.count == 1 && power.projects[0].id == "p-power-revc", "finds PowerBoard project", power.projects.map(\.id))
check(power.projects[0].canOpen && !power.projects[0].key.isEmpty, "project hit has route key for tap navigation")
check(!power.threads.isEmpty, "finds threads belonging to PowerBoard", power.threads.count)

// 3. Multi-token query matches across title + preview
let impedance = HomeSearchModel.instantLocal(query: "connector impedance", projects: ds.projects, threads: ds.threads)
check(impedance.threads.contains { $0.id == "t-need-approval" }, "multi-word query finds approval thread", impedance.threads.map(\.id))

// 4. CJK and Spanish queries work
let ja = HomeSearchModel.instantLocal(query: "差動インピーダンス", projects: ds.projects, threads: ds.threads)
check(ja.threads.contains { $0.id == "t-need-ja" }, "Japanese query finds CJK stress thread", ja.threads.map(\.id))
let es = HomeSearchModel.instantLocal(query: "holgura regulador", projects: ds.projects, threads: ds.threads)
check(es.threads.contains { $0.id == "t-need-es" }, "Spanish query finds ES stress thread", es.threads.map(\.id))

// 5. Server projection preserves hub order & populates messages
let srv = HomePreviewFixtures.search(query: "impedance", in: ds)
let state = HomeSearchModel.fromServer(srv, projects: ds.projects)
check(!state.isLocalPreview, "server state is not local preview")
check(!state.threads.isEmpty, "server state has threads", state.threads.count)
check(!state.messages.isEmpty, "server state has message hits", state.messages.count)
check(state.threads.map(\.id) == srv.threads.filter { !$0.history }.map(\.id), "preserves hub thread order")

// 6. Scope filtering & counts
let onlyMsgs = state.filtered(by: .messages)
check(onlyMsgs.projects.isEmpty && onlyMsgs.threads.isEmpty && onlyMsgs.messages.count == state.messages.count, "messages scope isolates messages")
let onlyThreads = state.filtered(by: .threads)
check(onlyThreads.projects.isEmpty && onlyThreads.messages.isEmpty && onlyThreads.threads.count == state.threads.count, "threads scope isolates threads")
check(state.count(for: .all) == state.totalCount, "all scope count matches total")

// 7. Localized message metadata formatting (no hardcoded English role strings)
let metaUser = HomeSearchModel.messageMeta(
    role: "user",
    threadTitle: "Check clearance",
    projectTitle: "PowerBoard Rev C",
    ago: "2m",
    youLabel: "あなた",
    agentLabel: "エージェント",
    fallbackThread: "スレッド"
)
check(metaUser == "あなた · Check clearance · PowerBoard Rev C · 2m", "localized user meta", metaUser)

let metaFallback = HomeSearchModel.messageMeta(
    role: "assistant",
    threadTitle: "",
    projectTitle: "",
    ago: "5m",
    youLabel: "You",
    agentLabel: "Agent",
    fallbackThread: "Threads"
)
check(metaFallback == "Agent · Threads · 5m", "fallback thread title meta", metaFallback)

print("HomeSearchModelTests: \(passed) passed, \(failed) failed")
exit(failed == 0 ? 0 : 1)
