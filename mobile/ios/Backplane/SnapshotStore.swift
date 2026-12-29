import Foundation

/// Preserved scroll position for a thread across cold launch, background/foreground, and delta reconnects.
struct ScrollAnchor: Codable, Equatable, Sendable {
    var entryId: String?
    var atEnd: Bool
}

/// Fast-to-decode per-hub shell snapshot for instant (<15 ms) cold-launch first paint.
/// Strictly keyed by `hub` to prevent cross-hub leaks.
struct ShellSnapshot<Section: Codable & Equatable, GroupTo: Codable & Equatable, Swarm: Codable & Equatable>: Codable, Equatable {
    var version: Int = 2
    var hub: String
    var epoch: String = ""
    var seq: UInt64 = 0
    var projects: [DProject]
    var threads: [DThread]
    var sections: [Section]
    var groupsTo: [GroupTo]
    var sideTabs: [DSideTab]
    var bots: [DBot]
    var rooms: [DRoom]
    var swarms: [Swarm]
    var features: [String]
    var home: DHome?
    var shellHashes: [String: String]
    var activeThreadId: String?
    var scrollAnchors: [String: ScrollAnchor] = [:]
    /// The machine switcher's rows; nil in a snapshot written before they were kept.
    var chips: [DChip]?
}

/// The open thread and the places read to: the part of the shell snapshot the hub does not know and cannot send again. Kept beside it while the
/// shell is held back (ShellHold), so that part is never older than a moment; writing the shell takes it away.
struct SavedPlace: Codable, Equatable {
    var hub: String
    var activeThreadId: String?
    var scrollAnchors: [String: ScrollAnchor]
}

/// When the shell snapshot may be written again: the first change after a start (or another hub) at once, then one write every `every` seconds.
struct ShellHold {
    static let every: TimeInterval = 10
    private var last: TimeInterval?
    /// Seconds until the next write; 0: now.
    func wait(now: TimeInterval) -> TimeInterval { last.map { max(0, $0 + Self.every - now) } ?? 0 }
    mutating func wrote(now: TimeInterval) { last = now }
}

/// Per-thread entry snapshot stored independently so cold launch only decodes the active thread (zero 20-thread JSON stall).
struct ThreadSnapshot: Codable, Equatable {
    var version: Int = 2
    var hub: String
    var threadId: String
    var epoch: String = ""
    var seq: UInt64 = 0
    var entries: [DEntry]
    var older: String?
    var hashes: [String: String]
    var ids: [String]
    /// `older` is the cursor right before the first entry kept. Not so (or a file from before this was kept): it says nothing, and the next open asks.
    var exact: Bool?
}

/// Split, hub-isolated, atomic disk snapshot store.
/// Reads of `shell.json` and the single active thread are tiny and synchronous for zero-flash first paint;
/// all writes encode and flush atomically on a dedicated background serial queue (zero main-thread I/O stalls).
final class SnapshotStore: @unchecked Sendable {
    /// Maximum committed entries persisted per conversation window across launches (#2432).
    static let maxSavedEntriesPerThread = 128
    /// Maximum total bytes retained across cached thread snapshot files per hub (#2432).
    static let maxTotalThreadBytes = 12 * 1024 * 1024

    private let baseDir: URL
    private let ioQueue = DispatchQueue(label: "dev.backplane.snapshot-store", qos: .utility)

    init(baseDir: URL? = nil) {
        if let baseDir {
            self.baseDir = baseDir
        } else {
            let appSupport = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0]
            self.baseDir = appSupport.appendingPathComponent("snapshots-v2", isDirectory: true)
        }
    }

    static func safeName(_ raw: String) -> String {
        let mapped = String(raw.map { $0.isASCII && ($0.isLetter || $0.isNumber || $0 == "." || $0 == "-") ? $0 : "_" })
        return mapped.isEmpty ? "_" : mapped
    }

    func hubDir(for hubKey: String) -> URL {
        baseDir.appendingPathComponent(Self.safeName(hubKey), isDirectory: true)
    }

    func shellURL(for hubKey: String) -> URL {
        hubDir(for: hubKey).appendingPathComponent("shell.json")
    }

    func placeURL(for hubKey: String) -> URL {
        hubDir(for: hubKey).appendingPathComponent("place.json")
    }

    func threadsDir(for hubKey: String) -> URL {
        hubDir(for: hubKey).appendingPathComponent("threads", isDirectory: true)
    }

    func threadURL(for hubKey: String, threadId: String) -> URL {
        threadsDir(for: hubKey).appendingPathComponent("\(Self.safeName(threadId)).json")
    }

    /// Synchronous read of the small shell snapshot for instant first paint.
    /// Verifies `snapshot.hub == hubKey` to guarantee zero cross-hub leaks.
    func loadShell<S: Codable & Equatable, G: Codable & Equatable, W: Codable & Equatable>(
        hubKey: String,
        as type: ShellSnapshot<S, G, W>.Type = ShellSnapshot<S, G, W>.self
    ) -> ShellSnapshot<S, G, W>? {
        guard !hubKey.isEmpty else { return nil }
        let url = shellURL(for: hubKey)
        guard let data = try? Data(contentsOf: url),
              var snap = try? JSONDecoder().decode(ShellSnapshot<S, G, W>.self, from: data),
              snap.hub == hubKey else { return nil }
        if let d = try? Data(contentsOf: placeURL(for: hubKey)), let place = try? JSONDecoder().decode(SavedPlace.self, from: d), place.hub == hubKey {
            snap.activeThreadId = place.activeThreadId; snap.scrollAnchors = place.scrollAnchors
        }
        return snap
    }

    /// Synchronous read of a single thread snapshot (active thread on launch, or on-demand when opening a thread).
    /// Verifies both `hub` and `threadId` match.
    func loadThread(hubKey: String, threadId: String) -> ThreadSnapshot? {
        guard !hubKey.isEmpty, !threadId.isEmpty else { return nil }
        let url = threadURL(for: hubKey, threadId: threadId)
        guard let data = try? Data(contentsOf: url),
              let snap = try? JSONDecoder().decode(ThreadSnapshot.self, from: data),
              snap.hub == hubKey, snap.threadId == threadId else { return nil }
        return snap
    }

    /// Atomic background write of the shell snapshot.
    func saveShellAsync<S: Codable & Equatable, G: Codable & Equatable, W: Codable & Equatable>(
        _ snapshot: ShellSnapshot<S, G, W>,
        onComplete: (@Sendable () -> Void)? = nil
    ) {
        let dir = hubDir(for: snapshot.hub)
        let url = shellURL(for: snapshot.hub), place = placeURL(for: snapshot.hub)
        ioQueue.async {
            try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
            if let data = try? JSONEncoder().encode(snapshot), (try? data.write(to: url, options: .atomic)) != nil {
                try? FileManager.default.removeItem(at: place) // the shell has it, and newer
            }
            onComplete?()
        }
    }

    func savePlaceAsync(_ place: SavedPlace, onComplete: (@Sendable () -> Void)? = nil) {
        let dir = hubDir(for: place.hub), url = placeURL(for: place.hub)
        ioQueue.async {
            try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
            if let data = try? JSONEncoder().encode(place) { try? data.write(to: url, options: .atomic) }
            onComplete?()
        }
    }

    /// Atomic background write of one or more thread snapshots, plus pruning of stale thread files
    /// and enforcement of a total storage cap (`maxTotalBytes`, evicting oldest non-pinned files first).
    func saveThreadsAsync(
        hubKey: String,
        snapshots: [ThreadSnapshot],
        keepIds: Set<String>,
        pinnedIds: Set<String> = [],
        maxTotalBytes: Int = SnapshotStore.maxTotalThreadBytes,
        onComplete: (@Sendable () -> Void)? = nil
    ) {
        let dir = threadsDir(for: hubKey)
        let items: [(URL, ThreadSnapshot)] = snapshots.map { (threadURL(for: hubKey, threadId: $0.threadId), $0) }
        let keepFiles = Set(keepIds.map { "\(Self.safeName($0)).json" })
        let pinnedFiles = Set(pinnedIds.map { "\(Self.safeName($0)).json" })
        ioQueue.async {
            let fm = FileManager.default
            try? fm.createDirectory(at: dir, withIntermediateDirectories: true)
            let enc = JSONEncoder()
            for (url, snap) in items {
                if let data = try? enc.encode(snap) {
                    try? data.write(to: url, options: .atomic)
                }
            }
            if !keepFiles.isEmpty, let existing = try? fm.contentsOfDirectory(atPath: dir.path) {
                for file in existing where file.hasSuffix(".json") && !keepFiles.contains(file) {
                    try? fm.removeItem(at: dir.appendingPathComponent(file))
                }
            }
            if maxTotalBytes > 0, let urls = try? fm.contentsOfDirectory(
                at: dir,
                includingPropertiesForKeys: [.fileSizeKey, .contentModificationDateKey],
                options: [.skipsHiddenFiles]
            ) {
                var records: [(url: URL, name: String, size: Int, mtime: Date)] = []
                var total = 0
                for url in urls where url.pathExtension == "json" {
                    let vals = try? url.resourceValues(forKeys: [.fileSizeKey, .contentModificationDateKey])
                    let sz = vals?.fileSize ?? 0
                    let mt = vals?.contentModificationDate ?? .distantPast
                    total += sz
                    records.append((url, url.lastPathComponent, sz, mt))
                }
                if total > maxTotalBytes {
                    let evictable = records
                        .filter { !pinnedFiles.contains($0.name) }
                        .sorted { a, b in
                            if a.mtime != b.mtime { return a.mtime < b.mtime }
                            return a.name < b.name
                        }
                    for rec in evictable where total > maxTotalBytes {
                        if (try? fm.removeItem(at: rec.url)) != nil {
                            total -= rec.size
                        }
                    }
                }
            }
            onComplete?()
        }
    }

    /// Removes a single deleted thread's snapshot off the main thread.
    func removeThreadAsync(hubKey: String, threadId: String) {
        let url = threadURL(for: hubKey, threadId: threadId)
        ioQueue.async {
            try? FileManager.default.removeItem(at: url)
        }
    }

    /// Removes all snapshots for a forgotten hub.
    func removeHub(_ hubKey: String) {
        let dir = hubDir(for: hubKey)
        ioQueue.async {
            try? FileManager.default.removeItem(at: dir)
        }
    }

    /// Waits for any queued background writes to finish (for tests or background task completion).
    func flushForTesting() {
        ioQueue.sync {}
    }
}

/// Pure reconciliation helpers for delta `sinceSeq` catch-up, older-page preservation,
/// streaming `live:true`/`replaces` transitions, outbox `clientId` dedup, and deleted-thread races.
enum SnapshotReconcile {
    struct ThreadMergeResult: Equatable {
        let entries: [DEntry]
        let older: String?
        let ids: [String]
    }

    /// A known page start and the hub `before` cursor immediately preceding it, so trimming a
    /// long in-memory conversation window down to `maxSavedEntriesPerThread` snaps cleanly to a
    /// valid pagination boundary without losing intermediate entries.
    struct PageBoundary: Equatable, Sendable {
        let firstEntryId: String
        let cursorBefore: String?
    }

    /// Trims a committed conversation window to at most `limit` newest entries while keeping
    /// a consistent `older` resume cursor (#2432). With no page start in that window there is no such cursor: `exact` is false
    /// and `older` nil, never the cursor of the untrimmed window, which would hide the entries between for good.
    static func trimWindowForDisk(
        entries: [DEntry],
        older: String?,
        boundaries: [PageBoundary] = [],
        limit: Int = SnapshotStore.maxSavedEntriesPerThread
    ) -> (entries: [DEntry], older: String?, exact: Bool) {
        guard limit > 0 else { return ([], nil, false) }
        guard entries.count > limit else { return (entries, older, true) }
        var indexById: [String: Int] = [:]
        indexById.reserveCapacity(entries.count)
        for (i, e) in entries.enumerated() {
            if indexById[e.id] == nil { indexById[e.id] = i }
        }
        var best: (idx: Int, cursor: String?)? = nil
        for b in boundaries {
            guard let idx = indexById[b.firstEntryId], entries.count - idx <= limit else { continue }
            if best == nil || idx < best!.idx {
                best = (idx, b.cursorBefore)
            }
        }
        if let best {
            return (Array(entries[best.idx...]), best.cursor, true)
        }
        return (Array(entries.suffix(limit)), nil, false)
    }

    /// Computes the set of thread IDs whose snapshots should be retained on disk:
    /// active thread + all bot/Mailroom threads + top `limit` recent threads.
    static func pinnedThreadIds(
        activeThreadId: String?,
        botThreadIds: [String],
        recentThreadIds: [String],
        limit: Int = 20
    ) -> Set<String> {
        var keep = Set(recentThreadIds.prefix(limit))
        if let active = activeThreadId, !active.isEmpty { keep.insert(active) }
        for b in botThreadIds where !b.isEmpty { keep.insert(b) }
        return keep
    }

    /// Whether an open's reply says nothing new of a newest page that shows no entry at all (activity that is not shown; its ids are then []): the
    /// page starts at the same cursor as last time. What is held is above it, whole, and stays. Otherwise there may be entries between the two,
    /// and only the page's own cursor leads to them.
    static func sameEmptyPage(replyIds: [String]?, page: String?, last: String?) -> Bool { replyIds?.isEmpty == true && page != nil && page == last }

    /// Merges a `thread.open` reply into existing cached/loaded entries without:
    /// - wiping older pages the user already loaded (`loadOlder`),
    /// - duplicating or dropping a streaming `live:true` entry when its final `replaces` entry arrives,
    /// - losing local `sending`/`failed` outbox entries whose `clientId` has not yet been committed.
    static func mergeThreadOpen(
        existing: [DEntry],
        existingOlder: String?,
        existingIds: [String]?,
        replyEntries: [DEntry],
        replyIds: [String]?,
        hasNext: Bool,
        replyNext: String?,
        unchanged: Bool,
        olderUnknown: Bool = false
    ) -> ThreadMergeResult {
        if unchanged {
            return ThreadMergeResult(
                entries: existing,
                older: existingOlder,
                ids: existingIds ?? existing.filter { !$0.sending && !$0.failed }.map(\.id)
            )
        }

        // Build lookup map: start from existing committed entries, apply reply updates.
        // Never allow an older `live:true` cached partial entry to overwrite a committed non-live entry.
        var byId: [String: DEntry] = [:]
        byId.reserveCapacity(existing.count + replyEntries.count)
        for e in existing where !e.sending && !e.failed {
            byId[e.id] = e
        }
        var replacedIds = Set<String>()
        for e in replyEntries {
            if let rep = e.replaces, !rep.isEmpty {
                replacedIds.insert(rep)
                byId.removeValue(forKey: rep)
            }
            if let cur = byId[e.id], !cur.live, e.live {
                // Guard against stale live partial overwriting committed final reply.
                continue
            }
            byId[e.id] = e
        }

        let targetIds = replyIds ?? existingIds ?? replyEntries.map(\.id)
        let freshSet = Set(targetIds)
        let fresh: [DEntry] = targetIds.compactMap { byId[$0] }

        // Preserve older pages already loaded above the newest page window.
        var olderPrefix: [DEntry] = []
        var preservedOlderCursor = false
        // (entries kept with no certain cursor are dropped above the page: its own cursor is the one to go on from)
        if !olderUnknown && !existing.isEmpty && !freshSet.isEmpty {
            let committedExisting = existing.filter { !$0.sending && !$0.failed && !replacedIds.contains($0.id) }
            if let firstOverlap = committedExisting.firstIndex(where: { freshSet.contains($0.id) }), firstOverlap > 0 {
                olderPrefix = Array(committedExisting[..<firstOverlap])
                preservedOlderCursor = true
            }
        }

        let committed = olderPrefix + fresh
        let pending = unsent(existing, in: committed)

        let nextOlder: String?
        if preservedOlderCursor {
            nextOlder = existingOlder
        } else if hasNext {
            nextOlder = replyNext
        } else {
            nextOlder = existingOlder
        }

        return ThreadMergeResult(entries: committed + pending, older: nextOlder, ids: targetIds)
    }

    /// The rows of `held` still to be sent (or given up as "Not sent"), without those whose message stands in `page`: the hub's entry carries the
    /// sender's clientId only while the hub remembers the send, but its id is that clientId always.
    static func unsent(_ held: [DEntry], in page: [DEntry]) -> [DEntry] {
        let there = Set(page.map(\.id)).union(page.compactMap(\.clientId))
        return held.filter { ($0.sending || $0.failed) && !there.contains($0.id) && !($0.clientId.map(there.contains) ?? false) }
    }

    /// One pushed `entry` put into a thread's rows; nil when it changes nothing (an old partial of a finished entry).
    static func pushed(_ held: [DEntry], _ e: DEntry) -> [DEntry]? {
        var l = held
        // my own message, also one already given up as "Not sent": the hub had it all the same
        let mine = l.firstIndex { ($0.sending || $0.failed) && ($0.clientId == e.clientId && e.clientId != nil || $0.clientId == e.id) }
        let same = l.firstIndex { $0.id == e.id }
        if let i = mine {
            if let s = same, s != i { l[s] = e; l.remove(at: i) } else { l[i] = e }
        } else if let r = e.replaces, let i = l.firstIndex(where: { $0.id == r }) {
            // the stream ended: the final message takes the live entry's place (and drops any other copy of itself)
            l[i] = e
            var seen = false
            l = l.filter { x in if x.id == e.id { if seen { return false }; seen = true }; return true }
        } else if let i = same {
            // Guard against stale live partial overwriting a committed non-live entry.
            if !l[i].live && e.live { return nil }
            l[i] = e
        } else { l.append(e) }
        return l
    }

    /// Where the message of `clientId` still waits for its answer; nil when the hub's own entry took its place meanwhile (then no error is shown).
    static func waiting(_ held: [DEntry], _ clientId: String) -> Int? { held.firstIndex { $0.sending && $0.clientId == clientId } }

    /// Advances the hub-scoped `(epoch, seq)` cursor monotonically.
    /// If `epoch` changes (hub restart), resets `seq` to the new epoch's value.
    static func advanceCursor(
        currentEpoch: String,
        currentSeq: UInt64,
        incomingEpoch: String?,
        incomingSeq: UInt64?
    ) -> (epoch: String, seq: UInt64, epochChanged: Bool) {
        let nextEpoch = (incomingEpoch?.isEmpty == false) ? incomingEpoch! : currentEpoch
        if !currentEpoch.isEmpty && !nextEpoch.isEmpty && nextEpoch != currentEpoch {
            return (nextEpoch, incomingSeq ?? 0, true)
        }
        let nextSeq: UInt64
        if let s = incomingSeq {
            nextSeq = max(currentSeq, s)
        } else {
            nextSeq = currentSeq
        }
        return (nextEpoch, nextSeq, false)
    }

    /// Returns true only when `threadId`'s parent project was explicitly removed by `shell.sync`.
    /// Individual thread deletion is authoritative via `thread.open` ("unknown thread") or `thread.removed`,
    /// because `shell.sync` caps settled threads at 25 per project and omits bot/Mailroom threads.
    static func isThreadRemovedByShell(
        threadId: String,
        removedProjectIds: Set<String>,
        updatedProjectIds: Set<String>,
        updatedThreads: [DThread],
        knownThreads: [DThread]
    ) -> Bool {
        guard !threadId.isEmpty, !removedProjectIds.isEmpty else { return false }
        guard let existing = knownThreads.first(where: { $0.id == threadId }) else { return false }
        return removedProjectIds.contains(existing.project)
    }

    /// Merge pushed `thread` rows (including seq-less reconnect repairs for bot chats) into `existing`,
    /// returning the sorted list and whether any thread row was added or changed.
    static func mergePushedThreads(existing: [DThread], pushed: [DThread]) -> (threads: [DThread], changed: Bool) {
        guard !pushed.isEmpty else { return (existing, false) }
        var ts = existing
        var at = Dictionary(ts.enumerated().map { ($1.id, $0) }, uniquingKeysWith: { a, _ in a })
        var mutated = false
        for t in pushed {
            if let i = at[t.id] {
                if ts[i] != t { ts[i] = t; mutated = true }
            } else {
                at[t.id] = ts.count; ts.append(t); mutated = true
            }
        }
        guard mutated else { return (existing, false) }
        return (ts.sorted { $0.updatedAt > $1.updatedAt }, true)
    }
}
