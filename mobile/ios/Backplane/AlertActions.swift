import CryptoKit
import Foundation
import UIKit
import UserNotifications

// The buttons on a notification (native/host/src/push/mod.rs `treat` names the category). They work from the Lock Screen and with the app not running: iOS starts it in the
// background and the answer goes over a socket of its own. A press the hub refused comes back as a notification that says so, with the same buttons.
@MainActor
enum AlertActions {
    static let allow = "ALLOW", deny = "DENY", review = "REVIEW", reply = "REPLY", open = "OPEN_THREAD", mute = "MUTE"

    static func register() {
        let allowed = UNNotificationAction(identifier: allow, title: Tr.t("Allow"), options: [.authenticationRequired], icon: UNNotificationActionIcon(systemImageName: "checkmark"))
        let denied = UNNotificationAction(identifier: deny, title: Tr.t("Deny"), options: [.authenticationRequired], icon: UNNotificationActionIcon(systemImageName: "xmark"))
        let reviewed = UNNotificationAction(identifier: review, title: Tr.t("Review"), options: [.foreground], icon: UNNotificationActionIcon(systemImageName: "doc.text.magnifyingglass"))
        let opened = UNNotificationAction(identifier: open, title: Tr.k("surface.open.thread"), options: [.foreground], icon: UNNotificationActionIcon(systemImageName: "arrow.up.right"))
        let replied = UNTextInputNotificationAction(identifier: reply, title: Tr.t("Reply"), options: [.authenticationRequired], icon: UNNotificationActionIcon(systemImageName: "arrowshape.turn.up.left"), textInputButtonTitle: Tr.t("Send"), textInputPlaceholder: Tr.t("Message"))
        let muted = UNNotificationAction(identifier: mute, title: Tr.k("surface.mute.hour"), options: [], icon: UNNotificationActionIcon(systemImageName: "bell.slash"))
        func c(_ id: String, _ a: [UNNotificationAction]) -> UNNotificationCategory { UNNotificationCategory(identifier: id, actions: a, intentIdentifiers: [], options: []) }
        UNUserNotificationCenter.current().setNotificationCategories([
            c("APPROVAL_ASK", [allowed, denied, reviewed]), c("APPROVAL_REVIEW", [reviewed, denied]), c("THREAD_REPLY", [replied, opened, muted]), c("THREAD_DONE", [replied, opened, muted]), c("OPEN", [opened])
        ])
    }

    /// Do what was pressed. False when it is a plain tap (or an Open), which the app follows.
    static func take(_ action: String, text: String, content: UNNotificationContent) async -> Bool {
        guard [allow, deny, reply, mute].contains(action) else { return false }
        let time = UIApplication.shared.beginBackgroundTask(withName: "alert.action")
        defer { UIApplication.shared.endBackgroundTask(time) }
        let info = content.userInfo, t = PushTarget.parse(userInfo: info)
        let center = SurfaceCenter.shared, hub = center.key(of: t.hub)
        var why: String?
        switch action {
        case allow, deny:
            let ok = await center.answer(hub, thread: t.thread, ask: t.ask, action == allow ? "accept" : "decline", quick: info["quick"] as? String)
            if !ok { why = center.problem[t.ask] ?? Tr.k("surface.offline") }
        case reply:
            // the id is the notification's: pressing Send again after a failure can never send the words twice
            do {
                if t.ask.isEmpty { try await SurfaceHubs.send(hub, thread: t.thread, text, id: "alert-" + SHA256.hash(data: Data(((info["key"] as? String ?? "") + "|" + text).utf8)).prefix(12).map { String(format: "%02x", $0) }.joined()) }
                else { try await SurfaceHubs.answer(hub, thread: t.thread, ask: t.ask, text) }
            } catch { why = SurfaceError.text(error) }
        default:
            do { try await mute(hub, thread: t.thread, seconds: 3600) } catch { why = SurfaceError.text(error) }
        }
        guard let why else { center.toastGone(ask: t.ask, thread: t.thread); return true }
        let n = UNMutableNotificationContent()
        n.title = Tr.k("surface.not.sent"); n.body = why + (text.isEmpty ? "" : "\n" + text); n.subtitle = content.title
        n.filterCriteria = FocusRule.criteria(needs: true, hidden: center.focus.hide)
        n.userInfo = info; n.categoryIdentifier = content.categoryIdentifier; n.threadIdentifier = content.threadIdentifier; n.interruptionLevel = .timeSensitive; n.sound = .default
        try? await UNUserNotificationCenter.current().add(UNNotificationRequest(identifier: info["key"] as? String ?? UUID().uuidString, content: n, trigger: nil))
        return true
    }
    /// Hiding names takes every alert with a name off the Lock Screen; what waits is still said, without one.
    static func remind(_ n: Int) {
        let c = UNMutableNotificationContent()
        c.title = Tr.k("surface.needs.you"); c.body = Tr.surface_needs_waiting(n: n); c.categoryIdentifier = "OPEN"; c.interruptionLevel = .passive
        c.filterCriteria = FocusRule.criteria(needs: true, hidden: true); c.userInfo = ["key": "surface-hidden", "url": SurfaceRoute.url("needs").absoluteString]
        UNUserNotificationCenter.current().add(UNNotificationRequest(identifier: "surface-hidden", content: c, trigger: nil))
    }
    static func mute(_ hub: String, thread: String, seconds: Int) async throws { _ = try await HubWire.call(try SurfaceHubs.hub(hub).socket, "push.mute", ["thread": thread, "seconds": seconds]) }
}
