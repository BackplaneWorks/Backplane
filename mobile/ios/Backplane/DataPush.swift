import Foundation
#if !TESTING
import SwiftUI
import UIKit
import UserNotifications
import WidgetKit
#endif

// The app's side of phone push (native/host/src/push). The hub decides everything: what is sent, when, the badge and what clears. This takes a token, opens what is tapped,
// and takes away what the hub says was dealt with.
// Accurate APNs environment detection: reads `aps-environment` from `embedded.mobileprovision`
// when present (catching dev-signed Release builds or prod-signed Debug builds), and falls back
// to `#if DEBUG` for App Store / TestFlight / Simulator builds that carry no provisioning profile.
enum APNsEnv {
    static func detect(provisionData: Data?, isDebugBuild: Bool) -> String {
        if let data = provisionData, let env = parseApsEnvironment(from: data) {
            return env
        }
        return isDebugBuild ? "sandbox" : "production"
    }

    static func parseApsEnvironment(from data: Data) -> String? {
        guard let startTag = "<plist".data(using: .utf8),
              let endTag = "</plist>".data(using: .utf8),
              let start = data.range(of: startTag),
              let end = data.range(of: endTag, in: start.lowerBound..<data.endIndex) else {
            return nil
        }
        let plistData = data[start.lowerBound..<end.upperBound]
        guard let obj = try? PropertyListSerialization.propertyList(from: plistData, options: [], format: nil),
              let dict = obj as? [String: Any],
              let entitlements = dict["Entitlements"] as? [String: Any],
              let apsEnv = entitlements["aps-environment"] as? String else {
            return nil
        }
        switch apsEnv.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() {
        case "development", "sandbox": return "sandbox"
        case "production": return "production"
        default: return nil
        }
    }

    static func current() -> String {
        let data = Bundle.main.url(forResource: "embedded", withExtension: "mobileprovision")
            .flatMap { try? Data(contentsOf: $0) }
        #if DEBUG
        return detect(provisionData: data, isDebugBuild: true)
        #else
        return detect(provisionData: data, isDebugBuild: false)
        #endif
    }
}

/// Pure deep-link target parsed from APNs `userInfo`, local socket notifications, or `backplane://` URLs.
struct PushTarget: Equatable {
    var thread: String = ""
    var ask: String = ""
    var sub: String = ""
    var room: String = ""
    var account: String = ""
    var settings: String = ""
    var link: String = ""
    var hub: String = ""

    static func parse(url raw: String) -> PushTarget {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        var out = PushTarget()
        guard let scheme = ["backplane://", "bpgpui://", "backplane-gpui://"].first(where: { trimmed.hasPrefix($0) }) else {
            return out
        }
        out.link = trimmed
        let rest = String(trimmed.dropFirst(scheme.count))
        let withoutFrag = rest.split(separator: "#", maxSplits: 1, omittingEmptySubsequences: false).first.map(String.init) ?? rest
        let parts = withoutFrag.split(separator: "?", maxSplits: 1, omittingEmptySubsequences: false)
        let path = String(parts[0])
        if parts.count > 1 {
            for pair in parts[1].split(separator: "&") {
                let kv = pair.split(separator: "=", maxSplits: 1)
                guard kv.count == 2 else { continue }
                let k = String(kv[0])
                let v = String(kv[1]).removingPercentEncoding ?? String(kv[1])
                if k == "ask" && !v.isEmpty { out.ask = v }
                else if k == "sub" && !v.isEmpty { out.sub = v }
                else if k == "thread" && !v.isEmpty { out.thread = v }
                else if k == "room" && !v.isEmpty { out.room = v }
            }
        }
        let stripSlash: (String) -> String = { s in
            var r = s
            while r.hasSuffix("/") { r.removeLast() }
            return r.removingPercentEncoding ?? r
        }
        if path.hasPrefix("thread/") {
            let id = stripSlash(String(path.dropFirst("thread/".count)))
            if !id.isEmpty { out.thread = id }
        } else if path.hasPrefix("room/") {
            let id = stripSlash(String(path.dropFirst("room/".count)))
            if !id.isEmpty { out.room = id }
        } else if path.hasPrefix("account/") {
            let id = stripSlash(String(path.dropFirst("account/".count)))
            if !id.isEmpty { out.account = id }
        } else if path.hasPrefix("settings/") {
            let page = stripSlash(String(path.dropFirst("settings/".count)))
            if !page.isEmpty { out.settings = page }
        }
        return out
    }

    static func parse(userInfo i: [AnyHashable: Any]) -> PushTarget {
        let str: (String) -> String = { (i[$0] as? String ?? "").trimmingCharacters(in: .whitespacesAndNewlines) }
        let url = str("url")
        let link = str("link")
        var t = PushTarget.parse(url: !url.isEmpty ? url : link)
        if !str("thread").isEmpty { t.thread = str("thread") }
        if !str("ask").isEmpty { t.ask = str("ask") }
        if !str("sub").isEmpty { t.sub = str("sub") }
        if !str("room").isEmpty { t.room = str("room") }
        if !str("hub").isEmpty { t.hub = str("hub") }
        if !link.isEmpty {
            t.link = link
            if t.account.isEmpty && link.hasPrefix("account:") {
                t.account = String(link.dropFirst("account:".count)).trimmingCharacters(in: .whitespacesAndNewlines)
            }
        }
        return t
    }
}

#if !TESTING
final class PushDelegate: NSObject, UIApplicationDelegate, UNUserNotificationCenterDelegate {
    func application(_ app: UIApplication, didFinishLaunchingWithOptions o: [UIApplication.LaunchOptionsKey: Any]? = nil) -> Bool {
        UNUserNotificationCenter.current().delegate = self
        // before the first window, and in a launch with none: a notification's button, a Live Activity's, Siri and the car all act through it
        MainActor.assumeIsolated { SurfaceCenter.shared.start() }
        return true
    }
    /// The car's scene as Info.plist has it; the phone's stays SwiftUI's, with a delegate that hears the icon's menu.
    func application(_ app: UIApplication, configurationForConnecting s: UISceneSession, options: UIScene.ConnectionOptions) -> UISceneConfiguration {
        if s.role == .carTemplateApplication { return UISceneConfiguration(name: "CarPlay", sessionRole: s.role) }
        let c = UISceneConfiguration(name: nil, sessionRole: s.role)
        if s.role == .windowApplication { c.delegateClass = PhoneScene.self }
        return c
    }
    func application(_ app: UIApplication, didRegisterForRemoteNotificationsWithDeviceToken token: Data) {
        let hex = token.map { String(format: "%02x", $0) }.joined()
        MainActor.assumeIsolated { DataClient.shared.tokenGot(hex) }
    }
    func application(_ app: UIApplication, didFailToRegisterForRemoteNotificationsWithError error: Error) { NSLog("push: %@", error.localizedDescription) }
    // the silent clear or badge-only sync. The completion-handler form, finished on the main actor like the alert tap: the async form ran off it (UIKit asserts its completion runs there)
    nonisolated func application(_ app: UIApplication, didReceiveRemoteNotification info: [AnyHashable: Any], fetchCompletionHandler done: @escaping (UIBackgroundFetchResult) -> Void) {
        let keys = info["clear"] as? [String] ?? []
        let badge = (info["aps"] as? [String: Any])?["badge"] as? Int
        let ask = info["dismiss_ask"] as? String ?? "", thread = info["dismiss_thread"] as? String ?? "", widgets = !(info["widgets"] as? [String] ?? []).isEmpty
        let all = info["all"] as? Bool ?? false, hub = info["hub"] as? String ?? ""
        guard !keys.isEmpty || badge != nil || !ask.isEmpty || !thread.isEmpty || widgets else { done(.noData); return }
        nonisolated(unsafe) let finish = done   // UIKit's closure, called once, on the main actor below
        Task { @MainActor in
            if widgets { WidgetCenter.shared.reloadAllTimelines() }
            if !keys.isEmpty || badge != nil || !ask.isEmpty || !thread.isEmpty { await DataClient.shared.cleared(keys, badge: badge, ask: ask, thread: thread, all: all, hub: hub) }
            finish(.newData)
        }
    }
    // in front: quiet for the thread on screen. Completion-handler forms, finished on the main thread: UIKit asserts that its completion runs there, and the async forms
    // run off it (a tapped alert crashed the app with "Call must be made on main thread")
    nonisolated func userNotificationCenter(_ c: UNUserNotificationCenter, willPresent n: UNNotification, withCompletionHandler done: @escaping (UNNotificationPresentationOptions) -> Void) {
        let c = n.request.content, target = PushTarget.parse(userInfo: c.userInfo), title = c.title, body = c.body, category = c.categoryIdentifier
        nonisolated(unsafe) let info = c.userInfo
        // the car has no such card: iOS shows its own there
        DispatchQueue.main.async {
            MainActor.assumeIsolated {
                guard !CarPlayScene.connected else { done([.banner, .list]); return }
                let quietHere = !target.thread.isEmpty && DataClient.shared.viewing == target.thread
                    && target.sub.isEmpty && target.room.isEmpty && target.account.isEmpty && target.settings.isEmpty
                // for another thread: a card over the app (never for a question or a request: SurfaceCenter.toast), and the alert kept in Notification Center
                if !quietHere { SurfaceCenter.shared.toast(SurfaceToast(info: info, title: title, body: body, category: category)) }
                done(quietHere ? [] : [.list])
            }
        }
    }
    nonisolated func userNotificationCenter(_ c: UNUserNotificationCenter, didReceive r: UNNotificationResponse, withCompletionHandler done: @escaping () -> Void) {
        nonisolated(unsafe) let content = r.notification.request.content, finish = done
        let target = PushTarget.parse(userInfo: content.userInfo), action = r.actionIdentifier, text = (r as? UNTextInputNotificationResponse)?.userText ?? ""
        Task { @MainActor in
            if await !AlertActions.take(action, text: text, content: content), action != UNNotificationDismissActionIdentifier { DataClient.shared.openPush(target) }
            finish()
        }
    }
}

// the hub's quiet hours; they hold for every phone
struct DataQuietSection: View {
    @Bindable var client: DataClient
    private var on: Bool { client.quiet != "off" && !client.quiet.isEmpty }
    private func parts() -> (Date, Date) {
        let f = client.quiet.split(separator: "-").map(String.init)
        return (Self.date(f.first ?? "22:00"), Self.date(f.count > 1 ? f[1] : "07:00"))
    }
    private static func date(_ s: String) -> Date {
        let p = s.split(separator: ":").compactMap { Int($0) }
        return Calendar.current.date(bySettingHour: p.first ?? 0, minute: p.count > 1 ? p[1] : 0, second: 0, of: Date()) ?? Date()
    }
    private static func text(_ d: Date) -> String { let c = Calendar.current.dateComponents([.hour, .minute], from: d); return String(format: "%02d:%02d", c.hour ?? 0, c.minute ?? 0) }
    private func set(_ a: Date, _ b: Date) { Task { await client.setQuiet(Self.text(a) + "-" + Self.text(b)) } }
    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            DHeading(text: Tr.t("Quiet hours"))
            DChoices(options: [(label: Tr.t("on"), value: true), (label: Tr.t("off"), value: false)], value: Binding(get: { on }, set: { v in Task { await client.setQuiet(v ? "22:00-07:00" : "off") } })).accessibilityIdentifier("settings.quiet")
            if on {
                DatePicker(Tr.t("From"), selection: Binding(get: { parts().0 }, set: { set($0, parts().1) }), displayedComponents: .hourAndMinute).dmono(13)
                DatePicker(Tr.t("To"), selection: Binding(get: { parts().1 }, set: { set(parts().0, $0) }), displayedComponents: .hourAndMinute).dmono(13)
            }
            DHeading(text: Tr.t("Urgent asks come through"))
            DChoices(options: [(label: Tr.t("on"), value: true), (label: Tr.t("off"), value: false)], value: Binding(get: { client.quietUrgent }, set: { v in Task { await client.setQuietUrgent(v) } })).accessibilityIdentifier("settings.urgent")
            Text(Tr.t("In your time zone, on every phone. Held alerts arrive as one when quiet hours end.")).dmono(11).foregroundStyle(BackplaneDesign.dim)
        }
    }
}
#endif
