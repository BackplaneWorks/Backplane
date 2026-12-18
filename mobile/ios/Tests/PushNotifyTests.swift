// Standalone Swift unit tests for APNsEnv + PushNotifyHelpers (DataPush.swift + DataNotify.swift + Tr.swift + TrCatalog.swift).
import Foundation

@main
enum PushNotifyTestsMain {
    static func main() {
        var passed = 0
        var failed = 0

        func check(_ ok: Bool, _ name: String, _ got: Any = "") {
            if ok {
                passed += 1
            } else {
                failed += 1
                print("FAIL \(name): got \(got)")
            }
        }

        // 1. APNs environment detection
        let devProfile = """
        junk-cms-header
        <plist version="1.0"><dict><key>Entitlements</key><dict><key>aps-environment</key><string>development</string></dict></dict></plist>
        junk-cms-footer
        """.data(using: .utf8)!
        let prodProfile = """
        <plist version="1.0"><dict><key>Entitlements</key><dict><key>aps-environment</key><string>production</string></dict></dict></plist>
        """.data(using: .utf8)!

        check(APNsEnv.detect(provisionData: devProfile, isDebugBuild: false) == "sandbox", "dev profile in release -> sandbox", APNsEnv.detect(provisionData: devProfile, isDebugBuild: false))
        check(APNsEnv.detect(provisionData: prodProfile, isDebugBuild: true) == "production", "prod profile in debug -> production", APNsEnv.detect(provisionData: prodProfile, isDebugBuild: true))
        check(APNsEnv.detect(provisionData: nil, isDebugBuild: true) == "sandbox", "nil profile debug -> sandbox")
        check(APNsEnv.detect(provisionData: nil, isDebugBuild: false) == "production", "nil profile release -> production")
        check(APNsEnv.detect(provisionData: Data("corrupt".utf8), isDebugBuild: false) == "production", "corrupt profile release -> production")

        // 2. Category defaults & all-off detection
        let empty: [String: String] = [:]
        for cat in PushNotifyHelpers.categories {
            let expected = (cat.key != "notify.turns")
            check(PushNotifyHelpers.isCategoryOn(empty, cat) == expected, "default \(cat.key)", PushNotifyHelpers.isCategoryOn(empty, cat))
        }
        check(!PushNotifyHelpers.areAllOff(empty), "empty is not all-off")
        var allOff: [String: String] = [:]
        for cat in PushNotifyHelpers.categories { allOff[cat.key] = "off" }
        check(PushNotifyHelpers.areAllOff(allOff), "all-off detected")

        // 3. Closed raw_code i18n mapping
        let codes = [
            "BadDeviceToken", "Unregistered", "DeviceTokenNotForTopic",
            "InvalidProviderToken", "ExpiredProviderToken", "TopicDisallowed",
            "BadTopic", "ApnsUnconfigured", "TooManyRequests", "BadCollapseId",
            "EnterpriseAuthExpired", "EnterpriseRateLimited", "EnterpriseDeliveryFailed",
            "NetworkError",
        ]
        for code in codes {
            let key = PushNotifyHelpers.errorKey(forRawCode: code)
            check(key != "push.ui.err.unknown", "raw_code mapped \(code)", key)
            check(Tr.k(key) != key, "catalog has \(key)", Tr.k(key))
        }
        check(PushNotifyHelpers.errorKey(forRawCode: "Other") == "push.ui.err.unknown", "unknown code fallback")

        // 4. Timeout normalization, reason_code, countdown & unnamed device fallback
        check(PushNotifyHelpers.normalizeTimeout(0) == "0", "timeout 0")
        check(PushNotifyHelpers.normalizeTimeout(30) == "30", "timeout 30")
        check(PushNotifyHelpers.normalizeTimeout(60) == "60", "timeout 60")
        check(PushNotifyHelpers.normalizeTimeout(120) == "120", "timeout 120")
        check(PushNotifyHelpers.normalizeTimeout(300) == "300", "timeout 300")
        check(PushNotifyHelpers.reasonKey(for: "suppressed_active_session") == "push.ui.reason.active", "reason active")
        check(PushNotifyHelpers.reasonKey(for: "suppressed_viewing_thread") == "push.ui.reason.viewing", "reason viewing")
        check(PushNotifyHelpers.reasonKey(for: "suppressed_category_off") == "push.ui.reason.catoff", "reason catoff")
        check(PushNotifyHelpers.reasonKey(for: "deferred_active_session") == "push.ui.reason.deferred", "reason deferred")
        check(PushNotifyHelpers.displayDeviceName("Alex's iPhone") == "Alex's iPhone", "named device preserved")
        check(PushNotifyHelpers.displayDeviceName("   ") != "", "unnamed device has fallback")

        // 5. PushTarget deep-link parsing (thread, ask, sub-chat, room, account, settings)
        let subTarget = PushTarget.parse(userInfo: ["thread": "t1", "ask": "a7", "sub": "call_2", "hub": "https://hub.example"])
        check(subTarget.thread == "t1" && subTarget.ask == "a7" && subTarget.sub == "call_2" && subTarget.hub == "https://hub.example", "sub-chat + approval userInfo", subTarget)

        let urlTarget = PushTarget.parse(userInfo: ["url": "backplane://thread/t9?ask=a11&sub=sub_4"])
        check(urlTarget.thread == "t9" && urlTarget.ask == "a11" && urlTarget.sub == "sub_4", "deep-link URL fallback", urlTarget)

        let roomTarget = PushTarget.parse(userInfo: ["room": "r42"])
        check(roomTarget.room == "r42", "swarm room target", roomTarget)

        let acctTarget = PushTarget.parse(userInfo: ["link": "account:claude-1"])
        check(acctTarget.account == "claude-1", "account link target", acctTarget)

        let setTarget = PushTarget.parse(url: "backplane://settings/notifications")
        check(setTarget.settings == "notifications", "settings deep link", setTarget)

        print("PushNotifyTests: \(passed) passed, \(failed) failed")
        exit(failed == 0 ? 0 : 1)
    }
}
