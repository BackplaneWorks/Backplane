import Foundation

/// Both folder pickers can have more than one dirs.list in flight.
struct FolderRead {
    private var serial = 0
    var edited = false
    mutating func begin() -> Int {
        serial += 1; edited = false
        return serial
    }
    func accepts(_ request: Int) -> Bool { request == serial }
    func fillsPath(_ request: Int) -> Bool { accepts(request) && !edited }
}

/// Pure connection-lifecycle and startup/resume recovery decisions for `DataClient`.
/// Kept free of SwiftUI/UIKit/Network so unit tests can verify every cold-launch and foreground-resume race.
enum ConnectLifecycle {
    /// Maximum seconds to wait for an initial WebSocket handshake + `hello` before retrying (was 40s).
    static let connectTimeoutSeconds: TimeInterval = 10
    /// Watchdog poll interval while connecting.
    static let connectingPollSeconds: TimeInterval = 2
    /// Maximum seconds of silence on an online WebSocket before declaring it dead.
    static let onlineSilenceSeconds: TimeInterval = 40
    /// Watchdog poll interval while online.
    static let onlinePollSeconds: TimeInterval = 10
    /// Grace window during which `foreground()` will NOT tear down an in-flight cold-launch handshake.
    static let inFlightConnectGraceSeconds: TimeInterval = 5
    /// Minimum age of an in-flight connect before an `NWPathMonitor` interface change replaces it.
    static let networkChangeConnectGraceSeconds: TimeInterval = 2
    /// Silence threshold on foreground resume beyond which we replace the socket immediately instead of pinging.
    static let foregroundStaleSeconds: TimeInterval = 20
    /// How long a ping on coming back may stay unanswered before the socket is replaced.
    static let pingSeconds: TimeInterval = 1.2
    /// The same while a dictation records or still sends its last words: the hub ends it with the socket, and a line that only stood still goes on and
    /// loses nothing. As long as the upload itself goes on with no way through (`VoiceUpload.Patience.deaf`).
    static let pingDictatingSeconds: TimeInterval = 5

    /// A command answer may replace only the draft it ran, including after reopening the thread.
    static func ownsDraft(_ sent: String, visible: String, saved: String?) -> Bool {
        visible == sent && saved == sent
    }

    enum ForegroundAction: Equatable {
        /// Keychain returned no links yet (e.g. prewarm before unlock); retry reading `PairingStore`.
        case reloadPairing
        /// No action (e.g. token requires re-pair).
        case none
        /// Fresh connect handshake is already in flight; let it complete instead of cancelling it.
        case waitInFlight
        /// Close any stale socket and open a fresh WebSocket immediately (resetting backoff).
        case reconnect
        /// Socket is online and healthy, but initial `shell.sync` / `lists` subscription never completed.
        case resync
        /// Socket looks online and synced; send a ping (`answers`) to detect half-open TCP.
        case ping
    }

    static func acceptsSearch(_ requested: String, current: String, cancelled: Bool) -> Bool {
        !cancelled && requested == current
    }

    enum WatchdogAction: Equatable {
        case stop
        case sleep(seconds: TimeInterval)
        case timeout(reason: String)
    }

    enum NetworkChangeAction: Equatable {
        case none
        case reconnect
        case verifyOnline
    }

    static func foregroundAction(
        hasLink: Bool,
        explicitlyUnpaired: Bool,
        conn: String,
        needsRepair: Bool,
        hasTask: Bool,
        hasSyncedLists: Bool,
        secondsSinceConnectStart: TimeInterval?,
        secondsSinceHeard: TimeInterval,
        dictating: Bool = false
    ) -> ForegroundAction {
        if !hasLink {
            return explicitlyUnpaired ? .none : .reloadPairing
        }
        if needsRepair {
            return .none
        }
        switch conn {
        case "connecting":
            if hasTask, let elapsed = secondsSinceConnectStart, elapsed >= 0, elapsed < inFlightConnectGraceSeconds {
                return .waitInFlight
            }
            return .reconnect
        case "online":
            guard hasTask else { return .reconnect }
            if secondsSinceHeard > foregroundStaleSeconds { return dictating ? .ping : .reconnect }
            if !hasSyncedLists { return .resync }
            return .ping
        default:
            return .reconnect
        }
    }

    /// Waits for the ping's answer; false: none came in time. `dictating` is asked again and again: once the dictation is over the short wait counts.
    @MainActor static func answers(wait: (TimeInterval) async -> Void, answered: () -> Bool, dictating: () -> Bool) async -> Bool {
        var waited: TimeInterval = 0
        while !answered() {
            if waited >= (dictating() ? pingDictatingSeconds : pingSeconds) { return false }
            let step = waited < pingSeconds ? pingSeconds : 0.2
            await wait(step); waited += step
        }
        return true
    }

    static func watchdogAction(
        conn: String,
        secondsSinceConnectStart: TimeInterval?,
        secondsSinceHeard: TimeInterval
    ) -> WatchdogAction {
        switch conn {
        case "connecting":
            let elapsed = secondsSinceConnectStart ?? secondsSinceHeard
            if elapsed >= connectTimeoutSeconds {
                return .timeout(reason: "The hub did not answer")
            }
            return .sleep(seconds: connectingPollSeconds)
        case "online":
            if secondsSinceHeard > onlineSilenceSeconds {
                return .timeout(reason: "silent")
            }
            return .sleep(seconds: onlinePollSeconds)
        default:
            return .stop
        }
    }

    static func networkChangeAction(
        wasSatisfied: Bool?,
        nowSatisfied: Bool,
        interfaceKeyChanged: Bool,
        conn: String,
        needsRepair: Bool,
        hasLink: Bool,
        secondsSinceConnectStart: TimeInterval?
    ) -> NetworkChangeAction {
        guard hasLink, nowSatisfied, !needsRepair else { return .none }
        switch conn {
        case "offline":
            return .reconnect
        case "connecting":
            if wasSatisfied == false { return .reconnect }
            if interfaceKeyChanged, (secondsSinceConnectStart ?? 999) >= networkChangeConnectGraceSeconds {
                return .reconnect
            }
            return .none
        case "online":
            if wasSatisfied == false || interfaceKeyChanged {
                return .verifyOnline
            }
            return .none
        default:
            return .none
        }
    }

    static func dismissDeleted(_ id: String, open: String?, accepted: Bool) -> Bool {
        accepted && shouldCloseActiveThread(closingId: id, currentOpenId: open)
    }

    /// Whether `closeThread(closingId)` should clear `open` and unsubscribe `threadSub`.
    /// Prevents a delayed `onDisappear` from an older thread from killing the newly opened thread's subscription.
    static func shouldCloseActiveThread(closingId: String, currentOpenId: String?) -> Bool {
        guard !closingId.isEmpty, let current = currentOpenId else { return false }
        return closingId == current
    }

    /// Seconds a call waits for its answer. Review's Checks page runs KiCad's checks, over a minute on a large board. A line that is lost ends every
    /// call at once, whatever is left of this.
    static func callWait(_ m: String, page: String) -> Double { m == "review.page" && page == "checks" ? 180 : 25 }
}

/// Still pictures have no uploading filename. Each picker or paste owns one ticket.
struct PhotoBatch: Equatable {
    private(set) var jobs: Set<UUID> = []
    var failed = false
    var busy: Bool { !jobs.isEmpty }

    mutating func begin() -> UUID {
        if !busy { failed = false }
        let ticket = UUID()
        jobs.insert(ticket)
        return ticket
    }
    mutating func finish(_ ticket: UUID, complete: Bool) -> Bool {
        guard jobs.remove(ticket) != nil else { return false }
        if !complete { failed = true }
        return true
    }
    mutating func expire() {
        jobs.removeAll()
        failed = true
    }

    struct Press: Equatable {
        let hub: String, thread: String, draft: String
        let token = UUID()
        func ready(_ batch: PhotoBatch, hub: String, thread: String, text: String) -> Bool {
            !batch.busy && !batch.failed && self.hub == hub && self.thread == thread && draft == text
        }
    }
}
