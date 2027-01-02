import Foundation

// Unit tests for HomePreviewFixtures.swift: verifies 300-thread stress dataset integrity,
// determinism, full state coverage (approvals, failures, CJK/ES, bots, rooms, search, entries),
// and zero PII / zero personal paths (BRIEF.md Rule 6).
var failed = 0
var passed = 0
func check(_ ok: Bool, _ name: String, _ got: Any = "") {
    if ok { passed += 1 }
    else { failed += 1; print("FAIL \(name): got \(got)") }
}

let ds = HomePreviewFixtures.make(threadCount: 300)
let ds2 = HomePreviewFixtures.make(threadCount: 300)

// 1. Scale & determinism
check(ds.threads.count == 300, "exact 300 threads", ds.threads.count)
check(Set(ds.threads.map(\.id)).count == 300, "all 300 thread ids unique", Set(ds.threads.map(\.id)).count)
check(ds.projects.count == 8, "8 projects", ds.projects.count)
check(ds.bots.count == 6, "6 persistent bots", ds.bots.count)
check(ds.rooms.count == 5, "5 rooms", ds.rooms.count)
check(ds.threads == ds2.threads, "threads deterministic across calls")
check(ds.projects == ds2.projects, "projects deterministic across calls")
check(ds.sectionsJSON == ds2.sectionsJSON, "sectionsJSON deterministic across calls")

// 2. Compact dataset respects minimum & requested count
let small = HomePreviewFixtures.make(threadCount: 24)
check(small.threads.count == 24, "compact dataset has 24 threads", small.threads.count)

// 3. Status & stress coverage
let states = Set(ds.threads.map(\.state))
check(states.contains("asking"), "has asking threads", states)
check(states.contains("working"), "has working threads", states)
check(states.contains("failed"), "has failed threads", states)
check(states.contains("idle"), "has idle threads", states)

let maxTitleLen = ds.threads.map(\.title.count).max() ?? 0
check(maxTitleLen >= 90, "has long stress titles (>= 90 chars)", maxTitleLen)
check(ds.threads.contains { $0.id == "t-need-ja" && $0.title.contains("USB-C") }, "has Japanese stress title")
check(ds.threads.contains { $0.id == "t-need-es" && $0.title.contains("Verificar") }, "has Spanish stress title")
check(ds.threads.contains { !$0.swarm.isEmpty }, "has swarm member threads for filtering tests")
check(ds.threads.contains { !$0.parent.isEmpty }, "has subthreads for filtering tests")
check(ds.threads.contains { $0.project == Home.chats }, "has project-free scratch chats")

// 4. Bots & Rooms (Rule 2: persistent bots have looks; rooms split between crew and project)
check(ds.bots.contains { $0.uber && $0.name == "Bub" }, "has Bub uberbot")
check(DRoom.crew(ds.rooms).count == 2, "2 crew rooms", DRoom.crew(ds.rooms).count)
check(ds.rooms.filter { !$0.project.isEmpty }.count == 3, "3 project rooms")

// 5. Sections JSON structure (valid JSON with Focus & Projects sections)
let secObj = (try? JSONSerialization.jsonObject(with: ds.sectionsJSON)) as? [String: Any]
let secList = (secObj?["sections"] as? [[String: Any]]) ?? []
let secIds = secList.compactMap { $0["id"] as? String }
for required in ["needs", "running", "waiting", "recent", "agenda", "chats", "snoozed", "pinned", "quiet"] {
    check(secIds.contains(required), "sections includes \(required)", secIds)
}

let running = secList.first { $0["id"] as? String == "running" }
let runRows = running?["rows"] as? [[String: Any]] ?? []
let runIDs = ds.threads.filter { $0.id.hasPrefix("t-run-") }.map(\.id)
check(runIDs.count == 12 && runRows.compactMap { $0["nav"] as? String } == runIDs,
      "all twelve local runs have a route in seed order", runRows.count)
check(running?["count"] as? Int == runIDs.count && running?["more"] as? Int == 0,
      "running count matches the available rows")
let needs = secList.first { $0["id"] as? String == "needs" }?["rows"] as? [[String: Any]] ?? []
check(needs.contains { $0["nav"] as? String == "t-need-approval" }, "approval opens its thread")
check(needs.contains { $0["nav"] as? String == "@room:r-fixture-swarm-1" }, "swarm opens its room")

// 6. Search fixtures
let searchHit = HomePreviewFixtures.search(query: "impedance", in: ds)
check(!searchHit.threads.isEmpty, "search finds impedance thread", searchHit.threads.count)
check(!searchHit.messages.isEmpty, "search returns message hits", searchHit.messages.count)
let emptySearch = HomePreviewFixtures.search(query: "   ", in: ds)
check(emptySearch.threads.isEmpty && emptySearch.projects.isEmpty && emptySearch.messages.isEmpty, "empty query returns empty search")

// 7. Sample thread entries (approval + tool + markdown table/code)
let entries = HomePreviewFixtures.sampleEntries(for: "t-need-approval")
check(entries.count == 4, "4 sample entries", entries.count)
check(entries.contains { $0.kind == "ask" && $0.ask?.isOpen == true }, "sample entries include open approval ask")
check(entries.contains { $0.kind == "tool" && $0.tool?.state == "done" }, "sample entries include completed tool call")

// 8. Rule 6 PII / public-repo guard
let allPayloads = [ds.projectsJSON, ds.threadsJSON, ds.directoryJSON, ds.sectionsJSON, HomePreviewFixtures.sampleEntriesJSON(for: "t-need-approval")]
    .map { String(decoding: $0, as: UTF8.self).lowercased() }
    .joined(separator: "\n")
for banned in ["helmut", "/home/h/", "@gmail.com", "hs-mac-mini", "backplane-win"] {
    check(!allPayloads.contains(banned), "no banned personal/local string: \(banned)")
}

print("HomePreviewFixturesTests: \(passed) passed, \(failed) failed")
exit(failed == 0 ? 0 : 1)
