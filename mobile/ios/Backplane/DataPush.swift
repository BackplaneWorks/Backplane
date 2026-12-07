import Foundation
#if !TESTING
import SwiftUI
import UIKit
import UserNotifications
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

#if !TESTING
final class PushDelegate: NSObject, UIApplicationDelegate, UNUserNotificationCenterDelegate {
    func application(_ app: UIApplication, didFinishLaunchingWithOptions o: [UIApplication.LaunchOptionsKey: Any]? = nil) -> Bool {
        UNUserNotificationCenter.current().delegate = self
        return true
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
        guard !keys.isEmpty || badge != nil else { done(.noData); return }
        nonisolated(unsafe) let finish = done   // UIKit's closure, called once, on the main actor below
        Task { @MainActor in await DataClient.shared.cleared(keys, badge: badge); finish(.newData) }
    }
    // in front: quiet for the thread on screen. Completion-handler forms, finished on the main thread: UIKit asserts that its completion runs there, and the async forms
    // run off it (a tapped alert crashed the app with "Call must be made on main thread")
    nonisolated func userNotificationCenter(_ c: UNUserNotificationCenter, willPresent n: UNNotification, withCompletionHandler done: @escaping (UNNotificationPresentationOptions) -> Void) {
        let thread = n.request.content.userInfo["thread"] as? String ?? ""
        DispatchQueue.main.async { MainActor.assumeIsolated { done(DataClient.shared.viewing == thread ? [] : [.banner, .list]) } }
    }
    nonisolated func userNotificationCenter(_ c: UNUserNotificationCenter, didReceive r: UNNotificationResponse, withCompletionHandler done: @escaping () -> Void) {
        let i = r.notification.request.content.userInfo
        let (thread, ask, link, hub) = (i["thread"] as? String ?? "", i["ask"] as? String ?? "", i["link"] as? String ?? "", i["hub"] as? String ?? "")
        DispatchQueue.main.async { MainActor.assumeIsolated { DataClient.shared.openPush(thread: thread, ask: ask, link: link, hub: hub); done() } }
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
