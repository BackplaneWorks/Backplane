import AVFoundation
import Foundation
import UserNotifications

/// Custom notification sound (`backplane_notify.caf`) for iOS local/push alerts and in-app "Needs you" chimes.
/// Coalesces bursts with a 3-second cooldown and never chimes on initial hydration/reconnect.
struct NeedsSoundTracker {
    private var hydrated = false
    private var seen = Set<String>()
    private var lastPlayed: TimeInterval = -.infinity
    let cooldown: TimeInterval

    init(cooldown: TimeInterval = 3.0) {
        self.cooldown = cooldown
    }

    mutating func reset() {
        hydrated = false
        seen.removeAll()
    }

    /// Observe current `"needs"` row IDs. Returns true iff hydrated, a new ID arrived, and cooldown allows.
    mutating func observe(_ ids: [String], enabled: Bool, now: TimeInterval = Date().timeIntervalSinceReferenceDate) -> Bool {
        let next = Set(ids.filter { !$0.isEmpty })
        if !hydrated {
            hydrated = true
            seen = next
            return false
        }
        let added = next.contains { !seen.contains($0) }
        seen = next
        guard added else { return false }
        return takeSlot(enabled: enabled, now: now)
    }

    mutating func takeSlot(enabled: Bool, now: TimeInterval = Date().timeIntervalSinceReferenceDate) -> Bool {
        guard enabled, now - lastPlayed >= cooldown else { return false }
        lastPlayed = now
        return true
    }
}

@MainActor
enum NotifySound {
    static let fileName = "backplane_notify.caf"
    static var notificationSound: UNNotificationSound {
        UNNotificationSound(named: UNNotificationSoundName(rawValue: fileName))
    }

    private static var player: AVAudioPlayer?
    private static var lastPlayed: TimeInterval = -.infinity
    private static let cooldown: TimeInterval = 3.0

    /// Play the bundled chime in-app (ambient mix-with-others so user audio is never interrupted).
    static func play(force: Bool = false) {
        let now = Date().timeIntervalSinceReferenceDate
        if !force {
            guard now - lastPlayed >= cooldown else { return }
        }
        lastPlayed = now
        guard let url = Bundle.main.url(forResource: "backplane_notify", withExtension: "caf") else { return }
        do {
            try AVAudioSession.sharedInstance().setCategory(.ambient, options: [.mixWithOthers])
            try AVAudioSession.sharedInstance().setActive(true)
            let p = try AVAudioPlayer(contentsOf: url)
            p.prepareToPlay()
            p.play()
            player = p
        } catch {
            // Audio session unavailable (e.g. simulator or background lock) — ignore gracefully.
        }
    }
}
