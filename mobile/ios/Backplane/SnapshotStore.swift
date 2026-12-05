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
}

/// Split, hub-isolated, atomic disk snapshot store.
/// Reads of `shell.json` and the single active thread are tiny and synchronous for zero-flash first paint;
/// all writes encode and flush atomically on a dedicated background serial queue (zero main-thread I/O stalls).
final class SnapshotStore: @unchecked Sendable {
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
              let snap = try? JSONDecoder().decode(ShellSnapshot<S, G, W>.self, from: data),
              snap.hub == hubKey else { return nil }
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
        let url = shellURL(for: snapshot.hub)
        ioQueue.async {
            try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
            if let data = try? JSONEncoder().encode(snapshot) {
                try? data.write(to: url, options: .atomic)
            }
            onComplete?()
        }
    }

    /// Atomic background write of one or more thread snapshots, plus pruning of stale thread files.
    /// Always pins `pinnedThreadIds` (e.g. active thread + Mailroom/bot threads) so they are never evicted.
    func saveThreadsAsync(
        hubKey: String,
        snapshots: [ThreadSnapshot],
        keepIds: Set<String>,
        onComplete: (@Sendable () -> Void)? = nil
    ) {
        let dir = threadsDir(for: hubKey)
        let items: [(URL, ThreadSnapshot)] = snapshots.map { (threadURL(for: hubKey, threadId: $0.threadId), $0) }
        let keepFiles = Set(keepIds.map { "\(Self.safeName($0)).json" })
        ioQueue.async {
            try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
            let enc = JSONEncoder()
            for (url, snap) in items {
                if let data = try? enc.encode(snap) {
                    try? data.write(to: url, options: .atomic)
                }
            }
            if !keepFiles.isEmpty, let existing = try? FileManager.default.contentsOfDirectory(atPath: dir.path) {
                for file in existing where file.hasSuffix(".json") && !keepFiles.contains(file) {
                    try? FileManager.default.removeItem(at: dir.appendingPathComponent(file))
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
        unchanged: Bool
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
        if !existing.isEmpty && !freshSet.isEmpty {
            let committedExisting = existing.filter { !$0.sending && !$0.failed && !replacedIds.contains($0.id) }
            if let firstOverlap = committedExisting.firstIndex(where: { freshSet.contains($0.id) }), firstOverlap > 0 {
                olderPrefix = Array(committedExisting[..<firstOverlap])
                preservedOlderCursor = true
            }
        }

        let committed = olderPrefix + fresh
        let committedClientIds = Set(committed.compactMap(\.clientId))
        let committedIds = Set(committed.map(\.id))
        let pending = existing.filter { ($0.sending || $0.failed) && !($0.clientId.map(committedClientIds.contains) ?? false) && !committedIds.contains($0.id) }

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

    /// Returns true if `activeThreadId` was removed by a `shell.sync` update (either its project was removed
    /// or its project was refreshed and no longer contains the thread).
    static func isThreadRemovedByShell(
        threadId: String,
        removedProjectIds: Set<String>,
        updatedProjectIds: Set<String>,
        updatedThreads: [DThread],
        knownThreads: [DThread]
    ) -> Bool {
        guard !threadId.isEmpty else { return false }
        guard let existing = knownThreads.first(where: { $0.id == threadId }) else { return false }
        if removedProjectIds.contains(existing.project) { return true }
        if updatedProjectIds.contains(existing.project) {
            return !updatedThreads.contains(where: { $0.id == threadId })
        }
        return false
    }
}
