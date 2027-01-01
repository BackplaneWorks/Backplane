import Foundation
#if !TESTING
import SwiftUI
#endif

// Settings → Notifications (iOS):
// Hub-synced 3-section Notifications & Push Diagnostics page driven by `push.status`,
// `notify.page.act`, and `push.test` (with fallback to `notify.page` on older hubs).
// All user-facing copy goes through `Tr.k` / `Tr.push_ui_*` so ES/JA never leak English.

struct PushCategoryDef: Identifiable, Equatable {
    let key: String
    let titleKey: String
    let defaultOn: Bool
    var id: String { key }
}

struct PushActiveSession: Decodable, Equatable {
    var kind: String = "desktop"
    var focused: Bool = false
    var thread: String = ""
    var active: Bool = false
    var idle_s: Int = 0

    enum CodingKeys: String, CodingKey { case kind, focused, thread, active, idle_s }
    init(kind: String = "desktop", focused: Bool = false, thread: String = "", active: Bool = false, idle_s: Int = 0) {
        self.kind = kind; self.focused = focused; self.thread = thread; self.active = active; self.idle_s = idle_s
    }
    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        kind = try c.decodeIfPresent(String.self, forKey: .kind) ?? "desktop"
        focused = try c.decodeIfPresent(Bool.self, forKey: .focused) ?? false
        thread = try c.decodeIfPresent(String.self, forKey: .thread) ?? ""
        active = try c.decodeIfPresent(Bool.self, forKey: .active) ?? false
        idle_s = try c.decodeIfPresent(Int.self, forKey: .idle_s) ?? 0
    }
}

struct PushDeviceDiag: Decodable, Identifiable, Equatable {
    var handle: String = ""
    var name: String = ""
    var platform: String = "ios"
    var env: String = "production"
    var bundle: String = ""
    var mute: Bool = false
    var registered_at: Int = 0
    var last_status: String = "none"
    var last_error: String = ""
    var last_error_hint: String = ""
    var last_raw_code: String = ""
    var last_at: Int = 0
    var id: String { handle }

    enum CodingKeys: String, CodingKey {
        case handle, name, platform, env, bundle, mute, registered_at, last_status, last_error, last_error_hint, last_raw_code, last_at
    }
    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        handle = try c.decodeIfPresent(String.self, forKey: .handle) ?? ""
        name = try c.decodeIfPresent(String.self, forKey: .name) ?? ""
        platform = try c.decodeIfPresent(String.self, forKey: .platform) ?? "ios"
        env = try c.decodeIfPresent(String.self, forKey: .env) ?? "production"
        bundle = try c.decodeIfPresent(String.self, forKey: .bundle) ?? ""
        mute = try c.decodeIfPresent(Bool.self, forKey: .mute) ?? false
        registered_at = try c.decodeIfPresent(Int.self, forKey: .registered_at) ?? 0
        last_status = try c.decodeIfPresent(String.self, forKey: .last_status) ?? "none"
        last_error = try c.decodeIfPresent(String.self, forKey: .last_error) ?? ""
        last_error_hint = try c.decodeIfPresent(String.self, forKey: .last_error_hint) ?? ""
        last_raw_code = try c.decodeIfPresent(String.self, forKey: .last_raw_code) ?? ""
        last_at = try c.decodeIfPresent(Int.self, forKey: .last_at) ?? 0
    }
}

struct PushLastDelivery: Decodable, Equatable {
    var status: String = "none"
    var fires_in_s: Int? = nil
    var reason_code: String = ""

    enum CodingKeys: String, CodingKey { case status, fires_in_s, reason_code }
    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        status = try c.decodeIfPresent(String.self, forKey: .status) ?? "none"
        fires_in_s = try c.decodeIfPresent(Int.self, forKey: .fires_in_s)
        reason_code = try c.decodeIfPresent(String.self, forKey: .reason_code) ?? ""
    }
}

struct PushStatusReply: Decodable, Equatable {
    var transport: String = "unconfigured"
    var transport_source: String = ""
    var timeout_s: Int = 60
    var all_off: Bool = false
    var deferred_count: Int = 0
    var next_deferred_in_s: Int? = nil
    var any_active: Bool = false
    var active_sessions: [PushActiveSession] = []
    var settings: [String: String] = [:]
    var devices: [PushDeviceDiag] = []
    var last_delivery: PushLastDelivery? = nil

    enum CodingKeys: String, CodingKey {
        case transport, transport_source, timeout_s, all_off, deferred_count, next_deferred_in_s, any_active, active_sessions, settings, devices, last_delivery
    }
    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        transport = try c.decodeIfPresent(String.self, forKey: .transport) ?? "unconfigured"
        transport_source = try c.decodeIfPresent(String.self, forKey: .transport_source) ?? ""
        timeout_s = try c.decodeIfPresent(Int.self, forKey: .timeout_s) ?? 60
        all_off = try c.decodeIfPresent(Bool.self, forKey: .all_off) ?? false
        deferred_count = try c.decodeIfPresent(Int.self, forKey: .deferred_count) ?? 0
        last_delivery = try c.decodeIfPresent(PushLastDelivery.self, forKey: .last_delivery)
        next_deferred_in_s = try c.decodeIfPresent(Int.self, forKey: .next_deferred_in_s) ?? last_delivery?.fires_in_s
        any_active = try c.decodeIfPresent(Bool.self, forKey: .any_active) ?? false
        active_sessions = try c.decodeIfPresent([PushActiveSession].self, forKey: .active_sessions) ?? []
        settings = try c.decodeIfPresent([String: String].self, forKey: .settings) ?? [:]
        devices = try c.decodeIfPresent([PushDeviceDiag].self, forKey: .devices) ?? []
    }
}

struct PushTestDeviceOutcome: Decodable, Identifiable, Equatable {
    var handle: String = ""
    var name: String = ""
    var platform: String = "ios"
    var env: String = "production"
    var status: String = "error"
    var raw_code: String = ""
    var reason_code: String = ""
    var reason: String = ""
    var hint: String = ""
    var id: String { handle + ":" + status }

    enum CodingKeys: String, CodingKey { case handle, name, platform, env, status, raw_code, reason_code, reason, hint }
    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        handle = try c.decodeIfPresent(String.self, forKey: .handle) ?? ""
        name = try c.decodeIfPresent(String.self, forKey: .name) ?? ""
        platform = try c.decodeIfPresent(String.self, forKey: .platform) ?? "ios"
        env = try c.decodeIfPresent(String.self, forKey: .env) ?? "production"
        status = try c.decodeIfPresent(String.self, forKey: .status) ?? "error"
        raw_code = try c.decodeIfPresent(String.self, forKey: .raw_code) ?? ""
        reason_code = try c.decodeIfPresent(String.self, forKey: .reason_code) ?? ""
        reason = try c.decodeIfPresent(String.self, forKey: .reason) ?? ""
        hint = try c.decodeIfPresent(String.self, forKey: .hint) ?? ""
    }
}

struct PushTestReply: Decodable, Equatable {
    var status: String = "error"
    var suppressed: Bool = false
    var transport: String = "unconfigured"
    var sent: Int = 0
    var failed: Int = 0
    var raw_code: String = ""
    var reason_code: String = ""
    var reason: String = ""
    var hint: String = ""
    var results: [PushTestDeviceOutcome] = []

    enum CodingKeys: String, CodingKey { case status, suppressed, transport, sent, failed, raw_code, reason_code, reason, hint, results }
    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        status = try c.decodeIfPresent(String.self, forKey: .status) ?? "error"
        suppressed = try c.decodeIfPresent(Bool.self, forKey: .suppressed) ?? false
        transport = try c.decodeIfPresent(String.self, forKey: .transport) ?? "unconfigured"
        sent = try c.decodeIfPresent(Int.self, forKey: .sent) ?? 0
        failed = try c.decodeIfPresent(Int.self, forKey: .failed) ?? 0
        raw_code = try c.decodeIfPresent(String.self, forKey: .raw_code) ?? ""
        reason_code = try c.decodeIfPresent(String.self, forKey: .reason_code) ?? ""
        reason = try c.decodeIfPresent(String.self, forKey: .reason) ?? ""
        hint = try c.decodeIfPresent(String.self, forKey: .hint) ?? ""
        results = try c.decodeIfPresent([PushTestDeviceOutcome].self, forKey: .results) ?? []
    }
}

enum PushNotifyHelpers {
    static func others(_ rows: [DVoiceRow]) -> [DVoiceRow] { rows.filter { $0.buttons.contains { NotifyRows.other($0.action, $0.value) } } }
    static let categories: [PushCategoryDef] = [
        PushCategoryDef(key: "notify.needs", titleKey: "push.ui.cat.needs.title", defaultOn: true),
        PushCategoryDef(key: "notify.mailroom", titleKey: "push.ui.cat.mailroom.title", defaultOn: true),
        PushCategoryDef(key: "notify.turns", titleKey: "push.ui.cat.turns.title", defaultOn: false),
        PushCategoryDef(key: "notify.swarm", titleKey: "push.ui.cat.swarm.title", defaultOn: true),
        PushCategoryDef(key: "notify.system", titleKey: "push.ui.cat.system.title", defaultOn: true),
        PushCategoryDef(key: "notify.reminders", titleKey: "push.ui.cat.reminders.title", defaultOn: true),
    ]

    static let timeoutPresets: [(value: String, key: String)] = [
        ("30", "push.ui.timeout.s30"),
        ("60", "push.ui.timeout.s60"),
        ("120", "push.ui.timeout.s120"),
        ("300", "push.ui.timeout.s300"),
        ("0", "push.ui.timeout.s0"),
    ]

    static func isCategoryOn(_ settings: [String: String], _ def: PushCategoryDef) -> Bool {
        switch settings[def.key] {
        case "on": return true
        case "off": return false
        default: return def.defaultOn
        }
    }

    static func areAllOff(_ settings: [String: String]) -> Bool {
        categories.allSatisfy { !isCategoryOn(settings, $0) }
    }

    static func normalizeTimeout(_ seconds: Int) -> String {
        if seconds <= 0 { return "0" }
        if seconds <= 30 { return "30" }
        if seconds <= 60 { return "60" }
        if seconds <= 120 { return "120" }
        return "300"
    }

    static func errorKey(forRawCode code: String) -> String {
        switch code {
        case "BadDeviceToken": return "push.ui.err.baddevicetoken"
        case "Unregistered": return "push.ui.err.unregistered"
        case "DeviceTokenNotForTopic": return "push.ui.err.devicetokennotfortopic"
        case "InvalidProviderToken": return "push.ui.err.invalidprovidertoken"
        case "ExpiredProviderToken": return "push.ui.err.expiredprovidertoken"
        case "TopicDisallowed": return "push.ui.err.topicdisallowed"
        case "BadTopic": return "push.ui.err.badtopic"
        case "ApnsUnconfigured": return "push.ui.err.apnsunconfigured"
        case "TooManyRequests": return "push.ui.err.toomanyrequests"
        case "BadCollapseId": return "push.ui.err.badcollapseid"
        case "EnterpriseAuthExpired": return "push.ui.err.enterpriseauthexpired"
        case "EnterpriseRateLimited": return "push.ui.err.enterpriseratelimited"
        case "EnterpriseDeliveryFailed": return "push.ui.err.enterprisedeliveryfailed"
        case "NetworkError": return "push.ui.err.networkerror"
        default: return "push.ui.err.unknown"
        }
    }

    static func statusKey(for status: String) -> String {
        switch status {
        case "ok": return "push.ui.status.ok"
        case "error": return "push.ui.status.error"
        case "dead": return "push.ui.status.dead"
        case "suppressed": return "push.ui.status.suppressed"
        case "deferred": return "push.ui.status.deferred"
        case "no_devices": return "push.ui.status.no.devices"
        default: return "push.ui.status.none"
        }
    }

    static func envKey(for env: String) -> String {
        switch env {
        case "sandbox": return "push.ui.env.sandbox"
        case "fcm": return "push.ui.env.fcm"
        default: return "push.ui.env.production"
        }
    }

    static func transportKey(for transport: String) -> String {
        switch transport {
        case "apns": return "push.ui.transport.apns"
        case "enterprise": return "push.ui.transport.enterprise"
        case "sink": return "push.ui.transport.sink"
        default: return "push.ui.transport.unconfigured"
        }
    }

    static func reasonKey(for code: String) -> String? {
        switch code {
        case "suppressed_active_session": return "push.ui.reason.active"
        case "suppressed_viewing_thread": return "push.ui.reason.viewing"
        case "suppressed_category_off": return "push.ui.reason.catoff"
        case "deferred_active_session": return "push.ui.reason.deferred"
        default: return nil
        }
    }

    static func countdown(_ secs: Int) -> String {
        let s = max(0, secs)
        if s < 60 { return Tr.f("push.ui.in.secs", ["n": String(s)]) }
        return Tr.f("push.ui.in.mins", ["n": String((s + 59) / 60)])
    }

    static func displayDeviceName(_ name: String) -> String {
        let trimmed = name.trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.isEmpty ? Tr.k("push.ui.device.unnamed") : trimmed
    }

    static func relativeTime(epoch: Int, now: Int = Int(Date().timeIntervalSince1970)) -> String {
        guard epoch > 0 else { return Tr.k("push.ui.time.never") }
        let diff = max(0, now - epoch)
        if diff < 60 { return Tr.k("push.ui.time.justnow") }
        let mins = diff / 60
        if mins < 60 { return Tr.push_ui_time_mins(n: String(mins)) }
        let hrs = mins / 60
        if hrs < 48 { return Tr.push_ui_time_hours(n: String(hrs)) }
        return Tr.push_ui_time_days(n: String(hrs / 24))
    }
}

#if !TESTING
@MainActor
@Observable
final class NotifyModel {
    private(set) var rows: [DVoiceRow] = []
    private(set) var status: PushStatusReply? = nil
    private(set) var loadError = ""
    private(set) var testBusy = false
    private(set) var testResult: PushTestReply? = nil
    private(set) var testError = ""
    @ObservationIgnored weak var client: DataClient?

    func load() async {
        guard let client else { return }
        if let st: PushStatusReply = try? await client.call("push.status") {
            status = st
            loadError = ""
        }
        if let r: DVoicePage = try? await client.call("notify.page") {
            rows = DVoiceRow.parse(r.rows)
        }
    }

    /// A press on a row's button; returns the hub's error for the row, if any.
    func act(action: String, value: String, fields: [String: String] = [:]) async -> String {
        if action == "notify-sound-test" {
            NotifySound.play(force: true, volume: client?.notifySoundVolume ?? 100)
            return ""
        }
        guard let client else { return "" }
        do {
            _ = try await client.call("notify.page.act", ["action": action, "value": value, "fields": fields], as: DEmpty.self)
            // this phone's own row is its Alerts switch too: keep the switch in step, or the next connect (registerPush -> pushMute) would undo the press
            if action == "notify-mute", let eq = value.firstIndex(of: "="), !client.pushHandle.isEmpty, String(value[..<eq]) == client.pushHandle {
                AppSettings.shared.alerts = value[value.index(after: eq)...] == "off"
            }
            if action == "setting", value.hasPrefix("notify.sound=") {
                let on = value != "notify.sound=off"
                client.notifySoundEnabled = on
                AppSettings.shared.alertSound = on
            }
            if action == "setting", value.hasPrefix("notify.sound.volume=") {
                let raw = String(value.dropFirst("notify.sound.volume=".count))
                if let n = Int(raw) {
                    client.notifySoundVolume = max(0, min(100, n))
                }
            }
            await load()
            return ""
        } catch {
            await load()
            return error.localizedDescription
        }
    }

    func sendTest(force: Bool = true) async {
        guard let client, !testBusy else { return }
        testBusy = true
        testError = ""
        defer { testBusy = false }
        do {
            testResult = try await client.call("push.test", ["force": force], as: PushTestReply.self)
        } catch {
            testResult = nil
            testError = error.localizedDescription
        }
        await load()
    }
}

struct DataNotifySection: View {
    @Bindable var client: DataClient
    @State private var refusal: String?
    @State private var pickTick = 0
    @Environment(\.dynamicTypeSize) private var typeSize

    private func press(action: String, value: String) {
        let hub = client.usingKey
        Task {
            guard hub == client.usingKey else { return }
            let error = await client.notify.act(action: action, value: value)
            if let message = NotifyRows.refusal(error, from: hub, current: client.usingKey) { refusal = message }
        }
    }
    var highlighted: Bool = false

    var body: some View {
        VStack(alignment: .leading, spacing: Kit.Space.large) {
            if let st = client.notify.status {
                categoriesGroup(st)
                desktopActiveGroup(st)

                // the hub's rows this page has no control of its own for: sounds, quiet hours and urgent asks
                DPageRows(title: "", idPrefix: "notify", rows: PushNotifyHelpers.others(client.notify.rows), highlighted: highlighted) { _, b, fields in
                    await client.notify.act(action: b.action, value: b.value, fields: fields)
                }

                volumeGroup(st)
                devicesGroup(st)
                testSection(st)
            } else {
                // Fallback for older hubs that only expose notify.page
                DPageRows(title: Tr.t("Notifications"), idPrefix: "notify", rows: client.notify.rows, empty: Tr.t("Not connected")) { _, b, fields in
                    await client.notify.act(action: b.action, value: b.value, fields: fields)
                }
            }

            // the Enterprise account: a hub with no APNs key of its own sends this phone's alerts through it
            EnterpriseAccountView(client: client, showHubs: false)
        }
        .kitHaptic(.pick, trigger: pickTick)
        .task(id: client.conn) { if client.conn == .online { await client.notify.load() } }
        .alert(Tr.t("Notifications"), isPresented: Binding(get: { refusal != nil }, set: { if !$0 { refusal = nil } })) {
            Button(Tr.k("common.close"), role: .cancel) { refusal = nil }
        } message: { Text(Tr.t(refusal ?? "")) }
    }

    // MARK: - 1. Categories

    @ViewBuilder
    private func categoriesGroup(_ st: PushStatusReply) -> some View {
        VStack(alignment: .leading, spacing: Kit.Space.medium) {
            if st.all_off || PushNotifyHelpers.areAllOff(st.settings) {
                DCalloutBanner(
                    tone: .warn,
                    symbol: "bell.slash.fill",
                    title: Tr.k("push.ui.all.off.title")
                )
                .accessibilityIdentifier("notify.all.off")
            }

            DInsetGroup(header: Tr.k("push.ui.sec.categories")) {
                ForEach(Array(PushNotifyHelpers.categories.enumerated()), id: \.element.id) { idx, cat in
                    if idx > 0 { DInsetDivider() }
                    let isOn = PushNotifyHelpers.isCategoryOn(st.settings, cat)
                    let catKey = cat.key
                    let setAction = "setting"
                    Toggle(isOn: Binding(
                        get: { isOn },
                        set: { v in
                            pickTick += 1
                            press(action: setAction, value: "\(catKey)=\(v ? "on" : "off")")
                        }
                    )) {
                        Text(Tr.k(cat.titleKey))
                            .font(Kit.TypeRole.row)
                            .foregroundStyle(Kit.ink)
                    }
                    .toggleStyle(.switch)
                    .tint(Kit.accent)
                    .padding(.horizontal, Kit.Space.gutter)
                    .padding(.vertical, Kit.Space.small + 2)
                    .frame(minHeight: Kit.touch)
                    .accessibilityIdentifier("notify.cat.\(cat.key)")
                }
            }
        }
    }

    // MARK: - 2. Active on desktop / web

    @ViewBuilder
    private func desktopActiveGroup(_ st: PushStatusReply) -> some View {
        let curTimeout = PushNotifyHelpers.normalizeTimeout(st.timeout_s)
        let timeoutBinding = Binding<String>(
            get: { curTimeout },
            set: { v in
                pickTick += 1
                press(action: "setting", value: "notify.desk.timeout.s=\(v)")
            }
        )
        VStack(alignment: .leading, spacing: Kit.Space.medium) {
            DInsetGroup(
                header: Tr.k("push.ui.timeout.label"),
                footer: curTimeout == "0" ? Tr.k("push.ui.timeout.off.note") : Tr.k("push.ui.timeout.note"),
                contentPadding: Kit.Space.medium
            ) {
                if typeSize.isAccessibilitySize {
                    FlowRow(spacing: Kit.Space.small) {
                        ForEach(PushNotifyHelpers.timeoutPresets, id: \.value) { preset in
                            Button(streamed(Tr.k(preset.key))) {
                                timeoutBinding.wrappedValue = preset.value
                            }
                            .buttonStyle(KitButton(kind: curTimeout == preset.value ? .filled : .tinted))
                            .accessibilityAddTraits(curTimeout == preset.value ? .isSelected : [])
                        }
                    }
                } else {
                    Picker(Tr.k("push.ui.timeout.label"), selection: timeoutBinding) {
                        ForEach(PushNotifyHelpers.timeoutPresets, id: \.value) { preset in
                            Text(Tr.k(preset.key)).tag(preset.value)
                        }
                    }
                    .pickerStyle(.segmented)
                }
            }
            .id("notify.timeout")
            .accessibilityIdentifier("notify.timeout")

            if (st.any_active && curTimeout != "0") || st.deferred_count > 0 {
                activeSummary(st, curTimeout: curTimeout)
            }
        }
    }

    private func activeSummary(_ st: PushStatusReply, curTimeout: String) -> some View {
        let kind = st.active_sessions.first(where: { $0.active })?.kind ?? st.active_sessions.first?.kind ?? "desktop"
        let kindWord = kind == "web" ? Tr.k("push.ui.kind.web") : Tr.k("push.ui.kind.desktop")
        let timeoutLbl = PushNotifyHelpers.timeoutPresets.first(where: { $0.value == curTimeout }).map { Tr.k($0.key) } ?? "\(curTimeout)s"
        var parts: [String] = []
        if st.any_active && curTimeout != "0" { parts.append(Tr.push_ui_active_now(kind: kindWord, timeout: timeoutLbl)) }
        if st.deferred_count > 0 {
            if let inS = st.next_deferred_in_s, inS > 0 {
                parts.append(Tr.f("push.ui.active.deferred.in", ["count": String(st.deferred_count), "in": PushNotifyHelpers.countdown(inS)]))
            } else {
                parts.append(Tr.f("push.ui.active.deferred", ["count": String(st.deferred_count)]))
            }
        }
        return DCalloutBanner(
            tone: .accent,
            symbol: kind == "web" ? "globe" : "desktopcomputer",
            title: parts.joined(separator: " · ")
        )
    }

    // MARK: - Volume

    @ViewBuilder
    private func volumeGroup(_ st: PushStatusReply) -> some View {
        let storedVol = Int(st.settings["notify.sound.volume"] ?? "") ?? client.notifySoundVolume
        let curVol = max(0, min(100, storedVol))
        DInsetGroup(contentPadding: Kit.Space.gutter) {
            VStack(alignment: .leading, spacing: Kit.Space.small) {
                HStack(alignment: .firstTextBaseline) {
                    Text(Tr.k("settings.notify.volume"))
                        .font(Kit.TypeRole.row)
                        .foregroundStyle(Kit.ink)
                    Spacer()
                    Text("\(client.notifySoundVolume)%")
                        .dmono(12, bold: true)
                        .foregroundStyle(Kit.secondary)
                        .monospacedDigit()
                }
                HStack(spacing: Kit.Space.medium) {
                    Image(systemName: "speaker.fill")
                        .font(.footnote)
                        .foregroundStyle(Kit.tertiary)
                        .accessibilityHidden(true)
                    Slider(
                        value: Binding(
                            get: { Double(client.notifySoundVolume) },
                            set: { v in client.notifySoundVolume = max(0, min(100, Int((v / 5.0).rounded() * 5))) }
                        ),
                        in: 0...100,
                        step: 5,
                        onEditingChanged: { editing in
                            if !editing {
                                let v = client.notifySoundVolume
                                press(action: "setting", value: "notify.sound.volume=\(v)")
                            }
                        }
                    )
                    .tint(Kit.accent)
                    .accessibilityIdentifier("notify.sound.volume")
                    Image(systemName: "speaker.wave.3.fill")
                        .font(.footnote)
                        .foregroundStyle(Kit.tertiary)
                        .accessibilityHidden(true)
                }
            }
            .onAppear { client.notifySoundVolume = curVol }
            .onChange(of: curVol) { _, v in client.notifySoundVolume = v }
        }
    }

    // MARK: - 3. Devices & delivery

    @ViewBuilder
    private func devicesGroup(_ st: PushStatusReply) -> some View {
        let transportStatus: KitStatus = st.transport == "unconfigured" ? .waiting : .done
        VStack(alignment: .leading, spacing: Kit.Space.medium) {
            if st.transport == "unconfigured" {
                DCalloutBanner(
                    tone: .warn,
                    symbol: "exclamationmark.triangle.fill",
                    title: Tr.k("push.ui.err.apnsunconfigured")
                )
                .accessibilityIdentifier("notify.transport.unconfigured")
            }

            DInsetGroup(
                header: Tr.k("push.ui.sec.devices"),
                count: st.devices.isEmpty ? nil : st.devices.count,
                trailingStatus: transportStatus,
                trailingWord: Tr.k(PushNotifyHelpers.transportKey(for: st.transport)),
                trailingId: "notify.transport"
            ) {
                if st.devices.isEmpty {
                    DStateView(
                        symbol: "iphone.slash",
                        title: Tr.k("push.ui.devices.empty.mobile.title"),
                        detail: Tr.k("push.ui.devices.empty.mobile.note"),
                        compact: true
                    )
                    .accessibilityIdentifier("notify.devices.empty")
                } else {
                    ForEach(Array(st.devices.enumerated()), id: \.element.id) { idx, dev in
                        if idx > 0 { DInsetDivider() }
                        deviceRow(dev)
                    }
                }
            }
            .id("notify.devices")
        }
    }

    @ViewBuilder
    private func deviceRow(_ dev: PushDeviceDiag) -> some View {
        let hasErr = dev.last_status == "error" || dev.last_status == "dead" || !dev.last_raw_code.isEmpty
        let regStr = Tr.push_ui_device_registered(time: PushNotifyHelpers.relativeTime(epoch: dev.registered_at))
        let lastStr = dev.last_at > 0
            ? Tr.push_ui_device_last_push(
                status: Tr.k(PushNotifyHelpers.statusKey(for: dev.last_status)),
                time: PushNotifyHelpers.relativeTime(epoch: dev.last_at)
            )
            : Tr.k("push.ui.device.last.none")
        VStack(alignment: .leading, spacing: Kit.Space.small) {
            HStack(alignment: .top, spacing: Kit.Space.medium) {
                Image(systemName: dev.platform == "android" ? "smartphone" : "iphone")
                    .font(.body.weight(.medium))
                    .foregroundStyle(hasErr ? Kit.bad : Kit.secondary)
                    .frame(width: 24, alignment: .center)
                    .padding(.top, 2)
                    .accessibilityHidden(true)

                VStack(alignment: .leading, spacing: Kit.Space.tight) {
                    Text(PushNotifyHelpers.displayDeviceName(dev.name))
                        .font(Kit.TypeRole.rowStrong)
                        .foregroundStyle(Kit.ink)
                        .fixedSize(horizontal: false, vertical: true)
                    HStack(spacing: Kit.Space.small) {
                        Text(dev.platform == "android" ? Tr.k("push.ui.platform.android") : Tr.k("push.ui.platform.ios"))
                            .font(Kit.TypeRole.meta)
                            .foregroundStyle(Kit.secondary)
                        Text(Tr.k(PushNotifyHelpers.envKey(for: dev.env)))
                            .dmono(11)
                            .foregroundStyle(dev.env == "sandbox" ? Kit.warn : Kit.tertiary)
                        if dev.mute {
                            KitStatusLabel(status: .waiting, word: Tr.k("push.ui.device.muted"))
                        }
                    }
                    Text("\(regStr) · \(lastStr)")
                        .font(Kit.TypeRole.meta)
                        .foregroundStyle(Kit.tertiary)
                        .fixedSize(horizontal: false, vertical: true)
                }
                .frame(maxWidth: .infinity, alignment: .leading)

                Button(streamed(dev.mute ? Tr.k("push.ui.device.unmute.btn") : Tr.k("push.ui.device.mute.btn"))) {
                    pickTick += 1
                    press(action: "notify-mute", value: "\(dev.handle)=\(dev.mute ? "off" : "on")")
                }
                .buttonStyle(.kitTinted)
            }

            if hasErr {
                DCalloutBanner(
                    tone: .bad,
                    symbol: "xmark.octagon.fill",
                    title: Tr.k(PushNotifyHelpers.errorKey(forRawCode: dev.last_raw_code)),
                    detail: dev.last_raw_code.isEmpty ? "" : Tr.push_ui_err_code(code: dev.last_raw_code)
                )
            }
        }
        .padding(.horizontal, Kit.Space.gutter)
        .padding(.vertical, Kit.Space.medium)
        .accessibilityIdentifier("notify.device.\(dev.handle)")
    }

    // MARK: - Send test notification

    @ViewBuilder
    private func testSection(_ st: PushStatusReply) -> some View {
        VStack(alignment: .leading, spacing: Kit.Space.medium) {
            Button(streamed(client.notify.testBusy ? Tr.k("push.ui.test.sending") : Tr.k("push.ui.test.btn"))) {
                Task { await client.notify.sendTest(force: false) }
            }
            .buttonStyle(KitButton(kind: st.devices.isEmpty ? .tinted : .filled, wide: true))
            .disabled(client.notify.testBusy || st.devices.isEmpty)
            .accessibilityIdentifier("notify.test.btn")
            .id("notify.test")

            if st.devices.isEmpty {
                Text(Tr.k("push.ui.test.disabled.nodevices"))
                    .font(Kit.TypeRole.meta)
                    .foregroundStyle(Kit.secondary)
                    .padding(.horizontal, Kit.Space.tight)
            }

            if !client.notify.testError.isEmpty {
                DCalloutBanner(tone: .bad, symbol: "xmark.octagon.fill", title: client.notify.testError)
            } else if let res = client.notify.testResult {
                testResultView(res)
            }
        }
    }

    @ViewBuilder
    private func testResultView(_ res: PushTestReply) -> some View {
        VStack(alignment: .leading, spacing: Kit.Space.small) {
            if res.suppressed {
                let supMsg = PushNotifyHelpers.reasonKey(for: res.reason_code).map { Tr.k($0) } ?? Tr.k("push.ui.test.suppressed")
                DCalloutBanner(
                    tone: .warn,
                    symbol: "bell.slash.fill",
                    title: supMsg,
                    actionLabel: Tr.k("push.ui.test.anyway"),
                    onAction: { Task { await client.notify.sendTest(force: true) } }
                )
            } else {
                let summary: String = {
                    if res.sent > 0 && res.failed > 0 {
                        return Tr.f("push.ui.test.mixed", ["sent": String(res.sent), "failed": String(res.failed)])
                    } else if res.failed > 0 {
                        return Tr.f("push.ui.test.failed", ["count": String(res.failed)])
                    } else {
                        return Tr.f("push.ui.test.sent", ["count": String(res.sent)])
                    }
                }()
                VStack(alignment: .leading, spacing: Kit.Space.small) {
                    KitStatusLabel(status: res.failed > 0 ? .failed : .done, word: summary)
                    ForEach(res.results) { r in
                        let base = "\(PushNotifyHelpers.displayDeviceName(r.name)): \(Tr.k(PushNotifyHelpers.statusKey(for: r.status)))"
                        let line = r.raw_code.isEmpty
                            ? base
                            : "\(base) — \(Tr.k(PushNotifyHelpers.errorKey(forRawCode: r.raw_code))) (\(Tr.push_ui_err_code(code: r.raw_code)))"
                        Text(line)
                            .dmono(11)
                            .foregroundStyle(Kit.secondary)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                }
                .kitCard()
            }
        }
        .accessibilityIdentifier("notify.test.result")
    }
}
#endif
