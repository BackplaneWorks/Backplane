import Foundation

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
        /// Socket looks online and synced; send a fast 1.2s ping to detect half-open TCP.
        case ping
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
        secondsSinceHeard: TimeInterval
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
            if secondsSinceHeard > foregroundStaleSeconds { return .reconnect }
            if !hasSyncedLists { return .resync }
            return .ping
        default:
            return .reconnect
        }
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

    /// Whether `closeThread(closingId)` should clear `open` and unsubscribe `threadSub`.
    /// Prevents a delayed `onDisappear` from an older thread from killing the newly opened thread's subscription.
    static func shouldCloseActiveThread(closingId: String, currentOpenId: String?) -> Bool {
        guard !closingId.isEmpty, let current = currentOpenId else { return false }
        return closingId == current
    }
}
