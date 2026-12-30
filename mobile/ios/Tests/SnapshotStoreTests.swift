import Foundation

func expect(_ cond: Bool, _ msg: String) {
    if !cond {
        fputs("FAIL: \(msg)\n", stderr)
        exit(1)
    }
}

func makeEntry(_ id: String, kind: String = "assistant", text: String = "hello", at: Int = 1000, live: Bool = false, replaces: String? = nil, clientId: String? = nil, h: String = "", sending: Bool = false) -> DEntry {
    var e = DEntry(id: id, kind: kind, text: text, at: at, clientId: clientId, live: live)
    e.replaces = replaces
    e.h = h
    e.sending = sending
    return e
}

let tmpDir = FileManager.default.temporaryDirectory.appendingPathComponent("bp-snapshot-tests-\(UUID().uuidString)", isDirectory: true)
defer { try? FileManager.default.removeItem(at: tmpDir) }

let store = SnapshotStore(baseDir: tmpDir)

// 1. Per-hub isolation & full shell/thread round-trip
let hubA = "hub-a.ts.net:3799"
let hubB = "hub-b.ts.net:3799"
let homeA = try JSONDecoder().decode(DHome.self, from: Data(#"{"kind":"local","id":"m1","name":"Workstation","online":true,"queuedCount":0,"canMoveHere":false}"#.utf8))
let sideTab = try JSONDecoder().decode(DSideTab.self, from: Data(#"{"id":"focus","title":"Focus","count":2,"tone":"bad","open":true}"#.utf8))
let bot = try JSONDecoder().decode(DBot.self, from: Data(#"{"id":"bub","name":"Bub","thread":"t-mailroom","uber":true}"#.utf8))
let threadA = try JSONDecoder().decode(DThread.self, from: Data(#"{"id":"t-active","project":"p1","title":"Active Thread","state":"idle","updatedAt":1700000100000,"pinned":false,"pinOrder":0,"settled":false,"settledAt":0,"archived":false,"provider":"claude","model":"opus","preview":"latest","waiting":0,"parent":""}"#.utf8))
let projA = try JSONDecoder().decode(DProject.self, from: Data(#"{"id":"p1","title":"Backplane","root":"/home/user/bp","origin":"github.com/o/r","threadCount":1,"updatedAt":1700000100000,"waiting":0}"#.utf8))

struct StubSection: Codable, Equatable { var id: String }
struct StubGroup: Codable, Equatable { var id: String }
struct StubSwarm: Codable, Equatable { var id: String }

let shellA = ShellSnapshot<StubSection, StubGroup, StubSwarm>(
    hub: hubA,
    epoch: "ep-1",
    seq: 420,
    projects: [projA],
    threads: [threadA],
    sections: [StubSection(id: "needs")],
    groupsTo: [StubGroup(id: "g1")],
    sideTabs: [sideTab],
    bots: [bot],
    rooms: [],
    swarms: [],
    features: ["shell", "open", "seqDelta", "sections"],
    home: homeA,
    shellHashes: ["@sections": "abc123", "@open": "def456"],
    activeThreadId: "t-active",
    scrollAnchors: ["t-active": ScrollAnchor(entryId: "m-25", atEnd: false)],
    chips: try JSONDecoder().decode([DChip].self, from: Data(#"[{"value":"","label":"All","on":true},{"value":"alex-cloud-hub-2","label":"cloud-hub-2","away":true}]"#.utf8))
)
store.saveShellAsync(shellA)
let entriesA = (1...40).map { i in makeEntry("m-\(i)", text: "Message body \(i) with realistic content", at: 1000 + i, h: "h\(i)") }
let snapA = ThreadSnapshot(
    hub: hubA,
    threadId: "t-active",
    epoch: "ep-1",
    seq: 420,
    entries: entriesA,
    older: "cursor-40",
    hashes: ["@thread": "th1", "@ids": "id1", "@work": "w1", "@queue": "q1"],
    ids: entriesA.map(\.id)
)
store.saveThreadsAsync(hubKey: hubA, snapshots: [snapA], keepIds: ["t-active", "t-mailroom"])
store.flushForTesting()

let loadedA = store.loadShell(hubKey: hubA, as: ShellSnapshot<StubSection, StubGroup, StubSwarm>.self)
expect(loadedA == shellA, "shell snapshot round-trip matches exactly (including sideTabs, home, activeThreadId, scrollAnchors, epoch, seq)")
expect(loadedA?.chips?.map(\.label) == ["All", "cloud-hub-2"] && loadedA?.chips?.last?.away == true, "the machine switcher keeps its rows: a hub that says unchanged sends none")
var olderShell = try JSONSerialization.jsonObject(with: JSONEncoder().encode(shellA)) as! [String: Any]
olderShell["chips"] = nil
let olderA = try JSONDecoder().decode(ShellSnapshot<StubSection, StubGroup, StubSwarm>.self, from: JSONSerialization.data(withJSONObject: olderShell))
expect(olderA.chips == nil && olderA.sections == shellA.sections, "a snapshot from before the machines were kept still loads, with none")
expect(store.loadShell(hubKey: hubB, as: ShellSnapshot<StubSection, StubGroup, StubSwarm>.self) == nil, "cross-hub shell load returns nil")
let loadedThreadA = store.loadThread(hubKey: hubA, threadId: "t-active")
expect(loadedThreadA == snapA, "thread snapshot round-trip matches exactly (including hashes, ids, older, entry.h)")
expect(store.loadThread(hubKey: hubB, threadId: "t-active") == nil, "cross-hub thread load returns nil")

// 2. Smart pinning: active thread & Mailroom/bot thread never evicted even outside top 20
let recent30 = (1...30).map { "t-\($0)" }
let pinned = SnapshotReconcile.pinnedThreadIds(activeThreadId: "t-old-active", botThreadIds: ["t-mailroom"], recentThreadIds: recent30, limit: 20)
expect(pinned.contains("t-old-active"), "active thread is pinned")
expect(pinned.contains("t-mailroom"), "Mailroom/bot thread is pinned")
expect(pinned.contains("t-1") && pinned.contains("t-20") && !pinned.contains("t-25"), "top 20 recent threads pinned, older evicted")

// 3. mergeThreadOpen: unchanged fast-path preserves entries and older cursor verbatim
let unchangedRes = SnapshotReconcile.mergeThreadOpen(
    existing: entriesA,
    existingOlder: "cursor-older-page",
    existingIds: entriesA.map(\.id),
    replyEntries: [],
    replyIds: nil,
    hasNext: false,
    replyNext: nil,
    unchanged: true
)
expect(unchangedRes.entries == entriesA && unchangedRes.older == "cursor-older-page", "unchanged fast-path preserves everything")

// 4. mergeThreadOpen: preserves loaded older pages on reconnect when new entry arrives at tail
let olderPage = [makeEntry("m-0a", text: "old 1"), makeEntry("m-0b", text: "old 2")]
let withOlder = olderPage + entriesA
let newTail = makeEntry("m-41", text: "arrived while offline", h: "h41")
let newWindowIds = Array(entriesA.dropFirst().map(\.id)) + ["m-41"]
let mergedOlder = SnapshotReconcile.mergeThreadOpen(
    existing: withOlder,
    existingOlder: "cursor-page-2",
    existingIds: entriesA.map(\.id),
    replyEntries: [newTail],
    replyIds: newWindowIds,
    hasNext: true,
    replyNext: "cursor-page-1",
    unchanged: false
)
expect(mergedOlder.entries.first?.id == "m-0a", "older page entry m-0a preserved")
expect(mergedOlder.entries.contains(where: { $0.id == "m-1" }), "boundary entry m-1 preserved")
expect(mergedOlder.entries.last?.id == "m-41", "new tail entry m-41 appended")
expect(mergedOlder.older == "cursor-page-2", "older cursor preserved when older pages are loaded")

// 5. mergeThreadOpen: streaming live:true -> final replaces entry settles cleanly with no duplicate and no stale partial overwrite
let streamingExisting = [makeEntry("m-1", text: "hi"), makeEntry("live:t1", text: "partial...", live: true)]
let finalCommitted = makeEntry("m-2", text: "partial... complete!", live: false, replaces: "live:t1", h: "h2")
let mergedStream = SnapshotReconcile.mergeThreadOpen(
    existing: streamingExisting,
    existingOlder: nil,
    existingIds: ["m-1", "live:t1"],
    replyEntries: [finalCommitted],
    replyIds: ["m-1", "m-2"],
    hasNext: false,
    replyNext: nil,
    unchanged: false
)
expect(mergedStream.entries.map(\.id) == ["m-1", "m-2"], "live entry replaced cleanly in place")
expect(mergedStream.entries[1].text == "partial... complete!" && !mergedStream.entries[1].live, "final committed text preserved")

// Guard: stale live partial cannot overwrite committed non-live entry
let staleLive = makeEntry("m-2", text: "stale partial", live: true)
let mergedNoRegress = SnapshotReconcile.mergeThreadOpen(
    existing: mergedStream.entries,
    existingOlder: nil,
    existingIds: ["m-1", "m-2"],
    replyEntries: [staleLive],
    replyIds: ["m-1", "m-2"],
    hasNext: false,
    replyNext: nil,
    unchanged: false
)
expect(mergedNoRegress.entries[1].text == "partial... complete!" && !mergedNoRegress.entries[1].live, "committed entry not overwritten by stale live partial")

// 6. mergeThreadOpen: outbox clientId dedup
let pendingLocal = makeEntry("local:cid-1", kind: "user", text: "queued offline", clientId: "cid-1", sending: true)
let committedEcho = makeEntry("m-42", kind: "user", text: "queued offline", clientId: "cid-1", h: "h42")
let mergedDedup = SnapshotReconcile.mergeThreadOpen(
    existing: [makeEntry("m-1"), pendingLocal],
    existingOlder: nil,
    existingIds: ["m-1"],
    replyEntries: [committedEcho],
    replyIds: ["m-1", "m-42"],
    hasNext: false,
    replyNext: nil,
    unchanged: false
)
expect(mergedDedup.entries.map(\.id) == ["m-1", "m-42"], "outbox clientId deduplicated cleanly")

// 6b. 25 s without an answer: "Not sent". Then the hub's entry comes after all: one row, however it comes and whether the hub still knows the clientId
func notSent(_ cid: String) -> DEntry { var e = makeEntry("local:" + cid, kind: "user", text: "photo", clientId: cid); e.failed = true; return e }
let heldRows = [makeEntry("m-1"), notSent("c1"), notSent("c2")]
for known in ["c1", nil] as [String?] {
    let echo = makeEntry("c1", kind: "user", text: "photo", clientId: known)
    expect(SnapshotReconcile.pushed(heldRows, echo)?.map(\.id) == ["m-1", "c1", "local:c2"], "a pushed entry ends its Not sent row")
    expect(SnapshotReconcile.pushed([makeEntry("m-1"), echo] + heldRows.dropFirst(), echo)?.map(\.id) == ["m-1", "c1", "local:c2"], "also beside a copy that is there")
    expect(SnapshotReconcile.unsent(heldRows, in: [makeEntry("m-1"), echo]).map(\.id) == ["local:c2"], "a page read again ends it")
    let opened = SnapshotReconcile.mergeThreadOpen(existing: heldRows, existingOlder: nil, existingIds: ["m-1"], replyEntries: [echo], replyIds: ["m-1", "c1"], hasNext: false, replyNext: nil, unchanged: false)
    expect(opened.entries.map(\.id) == ["m-1", "c1", "local:c2"], "opening the thread ends it")
}
expect(SnapshotReconcile.waiting([makeEntry("c1", kind: "user", clientId: "c1")], "c1") == nil, "a late error does not mark the delivered message")
expect(SnapshotReconcile.waiting([makeEntry("m-1"), pendingLocal], "cid-1") == 1, "the one that waits is marked")

// 7. advanceCursor: monotonic seq & epoch change reset
let c1 = SnapshotReconcile.advanceCursor(currentEpoch: "e1", currentSeq: 100, incomingEpoch: "e1", incomingSeq: 120)
expect(c1.epoch == "e1" && c1.seq == 120 && !c1.epochChanged, "monotonic advance")
let c2 = SnapshotReconcile.advanceCursor(currentEpoch: "e1", currentSeq: 120, incomingEpoch: "e1", incomingSeq: 110)
expect(c2.seq == 120 && !c2.epochChanged, "seq never moves backward in same epoch")
let c3 = SnapshotReconcile.advanceCursor(currentEpoch: "e1", currentSeq: 120, incomingEpoch: "e2", incomingSeq: 5)
expect(c3.epoch == "e2" && c3.seq == 5 && c3.epochChanged, "epoch mismatch resets seq")

// 8. Interrupted catch-up: shell advances to seq 500, disconnect before thread.open, cold relaunch keeps thread at seq 420
let advancedShell = ShellSnapshot<StubSection, StubGroup, StubSwarm>(
    hub: hubA, epoch: "ep-1", seq: 500,
    projects: [projA], threads: [threadA], sections: [StubSection(id: "needs")], groupsTo: [StubGroup(id: "g1")],
    sideTabs: [sideTab], bots: [bot], rooms: [], swarms: [],
    features: ["shell", "open", "seqDelta", "sections"], home: homeA,
    shellHashes: ["@sections": "abc999", "@open": "def456"],
    activeThreadId: "t-active", scrollAnchors: ["t-active": ScrollAnchor(entryId: "m-25", atEnd: false)]
)
store.saveShellAsync(advancedShell)
store.flushForTesting()
let relaunchedShell = store.loadShell(hubKey: hubA, as: ShellSnapshot<StubSection, StubGroup, StubSwarm>.self)
let relaunchedThread = store.loadThread(hubKey: hubA, threadId: "t-active")
expect(relaunchedShell?.seq == 500, "shell cursor persisted at 500")
expect(relaunchedThread?.seq == 420, "thread cursor remains at 420 (never paired with newer shell cursor)")

// 9. isThreadRemovedByShell: only removes when parent project is removed (never falsely closes settled/bot threads omitted from top-25)
expect(SnapshotReconcile.isThreadRemovedByShell(threadId: "t-active", removedProjectIds: ["p1"], updatedProjectIds: [], updatedThreads: [], knownThreads: [threadA]), "removed project marks thread deleted")
expect(!SnapshotReconcile.isThreadRemovedByShell(threadId: "t-active", removedProjectIds: [], updatedProjectIds: ["p1"], updatedThreads: [], knownThreads: [threadA]), "updated project omitting settled/bot thread must NOT falsely delete active thread")
expect(!SnapshotReconcile.isThreadRemovedByShell(threadId: "t-active", removedProjectIds: [], updatedProjectIds: ["p1"], updatedThreads: [threadA], knownThreads: [threadA]), "present thread not deleted")

// 9. Cold load latency check (shell + 1 active thread)
let t0 = DispatchTime.now().uptimeNanoseconds
let _ = store.loadShell(hubKey: hubA, as: ShellSnapshot<StubSection, StubGroup, StubSwarm>.self)
let _ = store.loadThread(hubKey: hubA, threadId: "t-active")
let loadMs = Double(DispatchTime.now().uptimeNanoseconds - t0) / 1e6
expect(loadMs < 50.0, "cold split snapshot load should be fast (<50ms), got \(loadMs)ms")

// 10. Window persistence up to 128 entries + clean boundary trimming + total byte cap (#2432)
let entries120 = (1...120).map { i in makeEntry("h-\(i)", text: "Loaded history \(i)", at: 2000 + i) }
let kept120 = SnapshotReconcile.trimWindowForDisk(entries: entries120, older: "81", boundaries: [], limit: SnapshotStore.maxSavedEntriesPerThread)
expect(kept120.entries.count == 120 && kept120.older == "81", "3 loaded pages (120 <= 128) persist verbatim with resume cursor")

let entries160 = (1...160).map { i in makeEntry("h-\(i)", text: "Loaded history \(i)", at: 2000 + i) }
let boundaries = [
    SnapshotReconcile.PageBoundary(firstEntryId: "h-121", cursorBefore: "121"),
    SnapshotReconcile.PageBoundary(firstEntryId: "h-81", cursorBefore: "81"),
    SnapshotReconcile.PageBoundary(firstEntryId: "h-41", cursorBefore: "41"),
    SnapshotReconcile.PageBoundary(firstEntryId: "h-1", cursorBefore: "1"),
]
let trimmed160 = SnapshotReconcile.trimWindowForDisk(entries: entries160, older: "1", boundaries: boundaries, limit: SnapshotStore.maxSavedEntriesPerThread)
expect(trimmed160.entries.count == 120 && trimmed160.entries.first?.id == "h-41" && trimmed160.older == "41", "4 pages (160 > 128) snap cleanly to earliest boundary within 128 with exact cursor, got count=\(trimmed160.entries.count) first=\(trimmed160.entries.first?.id ?? "nil") older=\(trimmed160.older ?? "nil")")

// The cursor of an untrimmed window never goes with a trimmed one: that hid what lies between for good.
let noStart = SnapshotReconcile.trimWindowForDisk(entries: entries160, older: nil, boundaries: [], limit: 128)
expect(noStart.entries.count == 128 && noStart.older == nil && !noStart.exact, "no page start in the window: the cursor is unknown, not the beginning")
let long = (1...960).map { i in makeEntry("h-\(i)", text: "x", at: 2000 + i) }   // read to its beginning, 30 pages of 32
let starts = stride(from: 929, through: 1, by: -32).map { SnapshotReconcile.PageBoundary(firstEntryId: "h-\($0)", cursorBefore: $0 == 1 ? nil : "\($0)") }
let deep = SnapshotReconcile.trimWindowForDisk(entries: long, older: nil, boundaries: starts, limit: 128)
expect(deep.exact && deep.entries.first?.id == "h-833" && deep.older == "833", "read to the beginning and saved: what is kept goes on from its own start, got \(deep.entries.first?.id ?? "nil") \(deep.older ?? "nil")")
func reopen(_ unknown: Bool) -> SnapshotReconcile.ThreadMergeResult {
    SnapshotReconcile.mergeThreadOpen(existing: Array(entries160.suffix(128)), existingOlder: nil, existingIds: nil, replyEntries: [],
                                      replyIds: (129...160).map { "h-\($0)" }, hasNext: true, replyNext: "129", unchanged: false, olderUnknown: unknown)
}
expect(reopen(true).older == "129" && reopen(true).entries.first?.id == "h-129" && reopen(true).entries.count == 32, "a kept window with no certain cursor goes on from the page's")
expect(reopen(false).older == nil && reopen(false).entries.count == 128, "one that has its beginning keeps it")
// the newest page can be all activity that is not shown: ids [], and a cursor. What was read above it stays only while it is that same page
expect(SnapshotReconcile.sameEmptyPage(replyIds: [], page: "200", last: "200"), "an empty newest page, the same: nothing new")
expect(!SnapshotReconcile.sameEmptyPage(replyIds: [], page: "260", last: "200"), "rows were added: there may be entries between")
expect(!SnapshotReconcile.sameEmptyPage(replyIds: [], page: "200", last: nil), "not known, as after a restart")
expect(!SnapshotReconcile.sameEmptyPage(replyIds: [], page: nil, last: nil), "the whole thread shows nothing")
let emptied = SnapshotReconcile.mergeThreadOpen(existing: entries160, existingOlder: "100", existingIds: [], replyEntries: [], replyIds: [], hasNext: true, replyNext: "260", unchanged: false)
expect(emptied.entries.isEmpty && emptied.older == "260", "the entries let go are never skipped: the page's own cursor leads back to them")
let kept = SnapshotReconcile.mergeThreadOpen(existing: entries160, existingOlder: "100", existingIds: [], replyEntries: [], replyIds: [], hasNext: true, replyNext: "200", unchanged: true)
expect(kept.entries.count == 160 && kept.older == "100" && kept.ids.isEmpty, "the same page: all of it stays, with the reader's cursor")
let oldFile = try JSONDecoder().decode(ThreadSnapshot.self, from: Data(#"{"version":2,"hub":"h","threadId":"t","epoch":"","seq":0,"entries":[],"hashes":{},"ids":[]}"#.utf8))
expect(oldFile.exact == nil, "a file from before this was kept loads, its cursor not trusted")

let capHub = "hub-cap.ts.net:3799"
let bigText = String(repeating: "x", count: 4000)
let sOld = ThreadSnapshot(hub: capHub, threadId: "t-old", epoch: "e1", seq: 1, entries: [makeEntry("a1", text: bigText)], older: nil, hashes: [:], ids: ["a1"])
let sMid = ThreadSnapshot(hub: capHub, threadId: "t-mid", epoch: "e1", seq: 2, entries: [makeEntry("b1", text: bigText)], older: nil, hashes: [:], ids: ["b1"])
let sPin = ThreadSnapshot(hub: capHub, threadId: "t-pin", epoch: "e1", seq: 3, entries: [makeEntry("c1", text: bigText)], older: nil, hashes: [:], ids: ["c1"])
store.saveThreadsAsync(hubKey: capHub, snapshots: [sOld], keepIds: ["t-old", "t-mid", "t-pin"], pinnedIds: ["t-pin"], maxTotalBytes: 100_000)
store.flushForTesting()
Thread.sleep(forTimeInterval: 0.05)
store.saveThreadsAsync(hubKey: capHub, snapshots: [sMid], keepIds: ["t-old", "t-mid", "t-pin"], pinnedIds: ["t-pin"], maxTotalBytes: 100_000)
store.flushForTesting()
Thread.sleep(forTimeInterval: 0.05)
store.saveThreadsAsync(hubKey: capHub, snapshots: [sPin], keepIds: ["t-old", "t-mid", "t-pin"], pinnedIds: ["t-pin"], maxTotalBytes: 9_000)
store.flushForTesting()
expect(store.loadThread(hubKey: capHub, threadId: "t-pin") != nil, "pinned active thread survives total byte cap")
expect(store.loadThread(hubKey: capHub, threadId: "t-old") == nil, "oldest non-pinned thread evicted when over total byte cap")

// the list is one file, rewritten whole: a change 350 ms after the last one, for a minute, writes it once every ten seconds and not 170 times
var hold = ShellHold(), writes: [Double] = []
for i in 0..<171 { let now = 5 + Double(i) * 0.35; if hold.wait(now: now) == 0 { hold.wrote(now: now); writes.append(now) } }
expect(writes.first == 5, "the first change after a start is saved at once")
expect(writes.count == 6 && zip(writes, writes.dropFirst()).allSatisfy { $1 - $0 >= 10 && $1 - $0 < 10.4 }, "then one write every ten seconds, not \(writes)")
expect(hold.wait(now: writes.last! + 4) == 6, "a change in between waits for the rest of the ten")
expect(hold.wait(now: writes.last! + 3600) == 0 && ShellHold().wait(now: 9) == 0, "after a quiet hour, or with another hub, at once")

// while the list waits, the open thread and the places read to are on disk at once, and an older list never brings back an older place
typealias StubShell = ShellSnapshot<StubSection, StubGroup, StubSwarm>
func places() -> (String?, [String: ScrollAnchor])? { store.flushForTesting(); return store.loadShell(hubKey: hubA, as: StubShell.self).map { ($0.activeThreadId, $0.scrollAnchors) } }
var listed = shellA; listed.activeThreadId = "t-list"; listed.scrollAnchors = [:]
store.saveShellAsync(listed)
expect(places()?.0 == "t-list", "the list alone")
let there = ["t-new": ScrollAnchor(entryId: "m-9", atEnd: false)]
store.savePlaceAsync(SavedPlace(hub: hubA, activeThreadId: "t-new", scrollAnchors: there))
expect(places()?.0 == "t-new" && places()?.1 == there, "a place saved after the list wins")
store.savePlaceAsync(SavedPlace(hub: hubA, activeThreadId: nil, scrollAnchors: there))
expect(places() != nil && places()?.0 == nil, "also when no thread is open any more")
listed.activeThreadId = "t-later"; store.saveShellAsync(listed)
expect(places()?.0 == "t-later" && places()?.1 == [:], "the next list has the newer place, and the file beside it is gone")
expect(store.loadShell(hubKey: hubB, as: StubShell.self) == nil, "and no other hub sees it")

// MARK: the predicted next prompt (data/1 `suggest`): kept with its thread's row, and put away until the hub says another
do {
    let row = try JSONDecoder().decode(DThread.self, from: Data(#"{"id":"t1","suggest":"run the tests"}"#.utf8))
    expect(row.suggest == "run the tests", "a row's predicted prompt is read")
    expect(try JSONDecoder().decode(DThread.self, from: JSONEncoder().encode(row)).suggest == "run the tests", "and kept in the cache")
    expect(try JSONDecoder().decode(DThread.self, from: Data(#"{"id":"t1"}"#.utf8)).suggest.isEmpty, "none is none")
    var away = SuggestAway()
    expect(away.offer("t1", "run the tests", draft: "") == "run the tests", "shown over an empty box")
    expect(away.offer("t1", "run the tests", draft: "x").isEmpty, "a draft hides it")
    away.put("t1", "run the tests"); away.heard("t1", "run the tests", running: false)
    expect(away.offer("t1", "run the tests", draft: "").isEmpty && away.offer("t2", "run the tests", draft: "") == "run the tests", "put away in its own thread")
    expect(away.offer("t1", "commit it", draft: "") == "commit it", "the next one shows")
    away.heard("t1", "", running: true)
    expect(away.offer("t1", "run the tests", draft: "") == "run the tests", "the same words again, after another turn")
    expect(away.offer("t1", "run the tests", draft: "", running: true).isEmpty, "a running turn hides it")
    away.sent("t1", ""); away.heard("t1", "about the turn before", running: false)
    expect(away.offer("t1", "about the turn before", draft: "").isEmpty, "it came after a message was sent")
    away.heard("t1", "", running: true); away.heard("t1", "commit it", running: false)
    expect(away.offer("t1", "commit it", draft: "") == "commit it", "the sent message's turn has run")
    away.sent("t1", "commit it", now: Date(timeIntervalSinceNow: -11)); away.heard("t1", "commit it", running: false)
    expect(away.offer("t1", "commit it", draft: "").isEmpty, "the message still waits for its machine")
    away.heard("t1", "run the tests", running: false)
    expect(away.offer("t1", "run the tests", draft: "") == "run the tests", "its turn ran while another thread was on show")
}

// MARK: Crew reconnect repair pushes (issue #3247): finished bot chats clear stale "Working" without moving shellSeq
do {
    let staleA = DThread(id: "ta", project: "", title: "Bot A", state: "working", updatedAt: 2000)
    let staleB = DThread(id: "tb", project: "", title: "Bot B", state: "working", updatedAt: 1900)
    let projRow = DThread(id: "t-proj", project: "p1", title: "Proj", state: "idle", updatedAt: 1800)
    let cached = [staleA, staleB, projRow]
    expect(Home.botStatus(note: "", threadId: "ta", threadState: staleA.state, waiting: 0, uber: false) == ("Working", "run"), "cached bot starts working")

    let freshA = DThread(id: "ta", project: "", title: "Bot A", state: "idle", updatedAt: 2100)
    let freshB = DThread(id: "tb", project: "", title: "Bot B", state: "working", updatedAt: 1900)
    let m1 = SnapshotReconcile.mergePushedThreads(existing: cached, pushed: [freshA, freshB])
    expect(m1.changed, "repaired bot thread marks list changed")
    let rowA = m1.threads.first { $0.id == "ta" }!
    let rowB = m1.threads.first { $0.id == "tb" }!
    expect(Home.botStatus(note: "", threadId: "ta", threadState: rowA.state, waiting: rowA.waiting, threadStatus: rowA.status, uber: false) == ("resting", "dim"), "finished bot clears stale Working to resting")
    expect(Home.botStatus(note: "", threadId: "tb", threadState: rowB.state, waiting: rowB.waiting, threadStatus: rowB.status, uber: false) == ("Working", "run"), "still-running bot stays Working")

    let m2 = SnapshotReconcile.mergePushedThreads(existing: m1.threads, pushed: [freshA, freshB])
    expect(!m2.changed, "identical crew repair rows on warm reconnect are a no-op")

    let unsorted = [projRow, freshA, freshB]
    let m3 = SnapshotReconcile.mergePushedThreads(existing: unsorted, pushed: [freshA, freshB])
    expect(!m3.changed && m3.threads == unsorted, "identical pushes never report changed solely by sorting an existing unsorted list")

    let cur = SnapshotReconcile.advanceCursor(currentEpoch: "ep-1", currentSeq: 420, incomingEpoch: "ep-1", incomingSeq: nil)
    expect(cur.seq == 420 && !cur.epochChanged, "seq-less crew repair rows leave shellSeq untouched")
}

// A project's rooms are under its row, the rest in Crew; an older hub names no project and every room stays in Crew.
do {
    let json = #"[{"id":"r1","name":"Layout","project":"p1"},{"id":"hub1|r2","name":"Bots","project":""},{"id":"r3","name":"Old hub"}]"#
    let rooms = try! JSONDecoder().decode([DRoom].self, from: Data(json.utf8))
    expect(rooms.map(\.id) == ["r1", "r2", "r3"], "a sections row's id drops its hub")
    expect(DRoom.crew(rooms).map(\.id) == ["r2", "r3"], "Crew has the rooms of no one project")
}

print(String(format: "SnapshotStoreTests: PASS (cold split load=%.2f ms)", loadMs))
