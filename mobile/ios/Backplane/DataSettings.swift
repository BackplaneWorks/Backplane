import SwiftUI

// Settings: unified IA matching GPUI, Web, iOS, and Android (SettingsModel.swift).
// Every AppSettings key, hub RPC, legacy DSettingsPage route, and accessibility identifier is preserved.

/// Legacy & canonical page enum for Settings navigation (kept backward-compatible for deep links & tests).
enum DSettingsPage: String, CaseIterable {
    // Canonical slugs
    case general = "settings.general"
    case enterprise = "settings.enterprise"
    case notifications = "settings.notifications"
    case agents = "settings.agents"
    case voice = "settings.voice"
    case machines = "settings.machines"
    case editors = "settings.editors"
    case labs = "settings.labs"
    case about = "settings.about"
    // Legacy aliases (routed to their canonical section)
    case permissions = "settings.permissions"
    case hubs = "settings.hubs"
    case ring = "settings.ring"
    case appearance = "settings.appearance"
    case updates = "settings.updates"
    case browser = "settings.browser"

    var canonicalSection: SettingsSectionId {
        SettingsSectionId.canonical(from: rawValue) ?? .general
    }

    var defaultHighlightRow: String? {
        switch self {
        case .permissions: "permissions"
        case .ring: "ring"
        case .browser: "browser"
        case .updates: "updates"
        default: nil
        }
    }
}

/// Parses `settings.<slug>#<rowId>` or legacy page names into a canonical section + optional highlighted row.
struct DSettingsDestination {
    let section: SettingsSectionId
    let highlightRow: String?

    static func parse(_ pageName: String) -> DSettingsDestination? {
        let parts = pageName.split(separator: "#", maxSplits: 1).map(String.init)
        let base = parts[0]
        let explicitRow = parts.count > 1 && !parts[1].isEmpty ? parts[1] : nil
        if let legacy = DSettingsPage(rawValue: base) {
            return DSettingsDestination(section: legacy.canonicalSection, highlightRow: explicitRow ?? legacy.defaultHighlightRow)
        }
        guard base.hasPrefix("settings."), let section = SettingsSectionId.canonical(from: base) else { return nil }
        return DSettingsDestination(section: section, highlightRow: explicitRow)
    }
}

// MARK: - Settings Sub-Page Screen

struct DataSettingsPageView: View {
    @Bindable var client: DataClient
    let section: SettingsSectionId
    let highlightRow: String?
    @Bindable private var settings = AppSettings.shared
    @State private var forgetKey: String?
    @State private var activeHighlight: String?
    @State private var codeMode = false
    @State private var codeSupported = false
    @State private var codeSaving = false
    @State private var codeNote = "Loading…"
    @State private var bloodroute: BloodrouteReply? = nil
    @State private var bloodrouteSaving = false
    @State private var bloodrouteError = ""
    @State private var bloodOffer: BloodOffer? = nil
    @State private var bloodBusy = false
    @State private var bloodError = ""
    @State private var bloodConfirm: (version: String, note: String, label: String)? = nil
    @State private var bloodPending: BloodPending = .none
    @State private var bloodPollEpoch = 0
    @State private var edaBackend: String = "auto"
    @State private var tscircuitCli: String = ""
    @State private var edaSaving = false
    @State private var edaError = ""
    @State private var enterpriseAdvOpen: Bool = {
        #if DEBUG
        return ProcessInfo.processInfo.environment["BACKPLANE_SETTINGS_ADV"] == "1"
        #else
        return false
        #endif
    }()
    @State private var aboutAdvOpen: Bool = {
        #if DEBUG
        return ProcessInfo.processInfo.environment["BACKPLANE_SETTINGS_ADV"] == "1"
        #else
        return false
        #endif
    }()

    init(client: DataClient, page: DSettingsPage) {
        self.client = client
        self.section = page.canonicalSection
        self.highlightRow = page.defaultHighlightRow
    }

    init(client: DataClient, section: SettingsSectionId, highlightRow: String? = nil) {
        self.client = client
        self.section = section
        self.highlightRow = highlightRow
    }

    private func isLit(_ rowId: String) -> Bool {
        activeHighlight == rowId
    }

    var body: some View {
        ScrollViewReader { proxy in
            SettingsPage {
                    switch section {
                    case .general: SettingsGeneralPage(client: client, settings: settings, lit: isLit)
                    case .accounts: DataAccountsView(client: client)
                    case .enterprise: enterprisePage
                    case .notifications: notificationsPage
                    case .agents: agentsPage
                    case .voice: voicePage
                    case .machines: machinesPage
                    case .editors: editorsPage
                    case .labs: labsPage
                    case .about: aboutPage
                    }
            }
            .settingsBar(Tr.t(section.pageHeader))
            .refreshable { if section == .voice && client.has("ring") { await client.ring.load() } }
            .onAppear {
                let target: String? = {
                    if let h = highlightRow, !h.isEmpty { return h }
                    #if DEBUG
                    let envH = ProcessInfo.processInfo.environment["BACKPLANE_SETTINGS_HIGHLIGHT"] ?? ""
                    return envH.isEmpty ? nil : envH
                    #else
                    return nil
                    #endif
                }()
                if let target {
                    if target == "diagnostics" {
                        enterpriseAdvOpen = true
                        aboutAdvOpen = true
                    }
                    activeHighlight = target
                    DispatchQueue.main.asyncAfter(deadline: .now() + 0.15) {
                        withAnimation(.easeInOut(duration: 0.25)) {
                            proxy.scrollTo(target, anchor: .center)
                        }
                    }
                    #if DEBUG
                    let hold = !(ProcessInfo.processInfo.environment["BACKPLANE_SETTINGS_HIGHLIGHT"] ?? "").isEmpty
                    #else
                    let hold = false
                    #endif
                    if !hold {
                        DispatchQueue.main.asyncAfter(deadline: .now() + 2.6) {
                            withAnimation(.easeOut(duration: 0.35)) {
                                if activeHighlight == target { activeHighlight = nil }
                            }
                        }
                    }
                }
            }
            #if DEBUG
            .onChange(of: client.notify.status != nil) { _, ready in
                guard ready, section == .notifications else { return }
                let env = ProcessInfo.processInfo.environment
                if let target = env["BACKPLANE_SCROLL"], !target.isEmpty {
                    Task { @MainActor in
                        try? await Task.sleep(nanoseconds: 250_000_000)
                        proxy.scrollTo(target, anchor: .top)
                    }
                }
                if env["BACKPLANE_TEST_PUSH"] == "1" {
                    Task { @MainActor in
                        await client.notify.sendTest(force: false)
                        if let target = env["BACKPLANE_SCROLL"], !target.isEmpty {
                            try? await Task.sleep(nanoseconds: 150_000_000)
                            proxy.scrollTo(target, anchor: .top)
                        }
                    }
                }
            }
            #endif
        }
        .confirmationDialog(
            Tr.ios_hub_forget_ask(hub: forgetKey ?? Tr.t("this hub")),
            isPresented: Binding(get: { forgetKey != nil }, set: { if !$0 { forgetKey = nil } }),
            titleVisibility: .visible
        ) {
            Button(Tr.t("Forget"), role: .destructive) {
                if let k = forgetKey { client.forgetHub(k) }
                forgetKey = nil
            }
            Button(Tr.t("Cancel"), role: .cancel) {}
        } message: {
            Text(Tr.t("This phone's saved copy of its threads is removed. Pair again to come back."))
        }
    }

    // MARK: 3. Enterprise & Cloud

    @ViewBuilder private var enterprisePage: some View {
        let keys = client.links.compactMap { Pairing.key($0) }

        DSettingsCard(Tr.t("Hubs")) {
            if keys.isEmpty {
                DSettingsBlockRow(title: Tr.t("Not paired"), highlighted: isLit("hubs")) {
                    EmptyView()
                }
                .id("hubs")
            } else {
                ForEach(keys.indices, id: \.self) { i in
                    let k = keys[i]
                    let on = k == client.usingKey
                    let name = on ? client.hubDisplayName : client.hubLabel(k)
                    DSettingsRow(
                        title: name,
                        subtitle: k == client.homeKey ? Tr.t("Home") : (i == 0 && client.onHome ? Tr.t("Cannot be reached") : nil),
                        highlighted: isLit("hubs") && i == 0
                    ) {
                        HStack(spacing: 8) {
                            if on {
                                KitStatusLabel(status: client.conn == .online ? .done : client.conn == .connecting ? .waiting : .failed, word: Tr.t(client.conn.rawValue))
                                .accessibilityIdentifier("settings.hub.state.\(k)")
                            } else if i > 0 {
                                Button(Tr.t("Use")) { client.useHub(k) }
                                    .buttonStyle(.kitTinted)
                                    .accessibilityIdentifier("settings.hub.use.\(k)")
                            }
                        }
                    }
                    .id(i == 0 ? "hubs" : "hub.\(k)")
                    if i < keys.count - 1 { SettingsLine() }
                }
            }

            if !client.failure.isEmpty, client.conn != .online {
                SettingsLine()
                HStack(alignment: .center, spacing: 10) {
                    Text(SettingsCopy.cleanOfflineError(Tr.t(client.failure)))
                        .font(Kit.TypeRole.detail)
                        .foregroundStyle(Kit.bad)
                        .fixedSize(horizontal: false, vertical: true)
                    Spacer(minLength: 8)
                    Button(Tr.t("Reconnect")) { client.connect() }
                        .buttonStyle(.kitTinted)
                }
                .settingsRow()
            }

            SettingsLine()
            Button { client.pairingError = ""; client.adding = true } label: {
                Label(Tr.t("Add a hub"), systemImage: "plus").font(Kit.TypeRole.row).foregroundStyle(Kit.accent).settingsRow().contentShape(Rectangle())
            }
            .buttonStyle(KitRowPress())
            .accessibilityIdentifier("settings.hub.add")
        }

        DSettingsCard(nil) {
            DSettingsBlockRow(title: nil, highlighted: isLit("enterprise")) {
                EnterpriseAccountView(client: client)
            }
            .id("enterprise")
        }

        DSettingsAdvancedCard(title: Tr.k("mobile.settings.advanced"), count: 2, id: "settings.enterprise.adv", isOpen: $enterpriseAdvOpen) {
            SettingsLink(page: "hub", symbol: "stethoscope", tint: SettingsSectionId.machines.tint, title: Tr.t("Hub"), value: client.usingKey.isEmpty ? Tr.t("Not paired") : client.hubLabel(client.usingKey), highlighted: isLit("diagnostics"), id: "settings.hub")
            .id("diagnostics")
            SettingsLine()
            DSettingsRow(title: Tr.t("Hubs")) {
                Text(verbatim: streamed("\(keys.count)")).font(Kit.TypeRole.meta).monospacedDigit().foregroundStyle(Kit.secondary)
            }
        }

        // Separated danger zone at page bottom (never mid-list)
        if !keys.isEmpty {
            DSettingsCard(Tr.k("delivery.action.remove"), danger: true) {
                ForEach(keys.indices, id: \.self) { i in
                    let k = keys[i]
                    let name = k == client.usingKey ? client.hubDisplayName : client.hubLabel(k)
                    DSettingsRow(title: name, highlighted: isLit("forget") && i == 0) {
                        Button(Tr.t("Forget"), role: .destructive) { forgetKey = k }
                            .buttonStyle(KitButton(destructive: true))
                            .accessibilityIdentifier("settings.hub.forget.\(k)")
                    }
                    .id(i == 0 ? "forget" : "forget.\(k)")
                    if i < keys.count - 1 { SettingsLine() }
                }
            }
        }
    }

    // MARK: 4. Notifications (cleanly extensible for sibling notifications swarm)

    @ViewBuilder private var notificationsPage: some View {
        DSettingsCard(Tr.k("push.ui.scope.phone")) {
            SettingsToggle(title: Tr.t("Alerts on this phone"), highlighted: isLit("alerts"), id: "settings.alerts", on: SettingsAlerts.binding(client, settings))
                .id("alerts")
            // the phone's own sound switch only where the hub has none on this page
            if settings.alerts && !client.has("notifysettings") {
                SettingsLine()
                SettingsToggle(title: Tr.t("Alert sound"), highlighted: isLit("sound"), id: "settings.sound", on: $settings.alertSound).id("sound")
            }
            SettingsLine()
            SettingsToggle(title: Tr.t("Haptics"), highlighted: isLit("haptics"), id: "settings.haptics", on: $settings.haptics).id("haptics")
        }

        // Hub-driven notification rules (extensible container for sibling notifications swarm)
        if client.has("push") && !client.has("notifysettings") {
            DSettingsCard(Tr.t("Quiet hours")) {
                DSettingsBlockRow(title: nil, highlighted: isLit("quiet")) {
                    DataQuietSection(client: client)
                }
                .id("quiet")
            }
        }
        if client.has("notifysettings") {
            Text(Tr.k("push.ui.scope.all")).font(Kit.TypeRole.detail.weight(.semibold)).foregroundStyle(Kit.secondary).padding(.horizontal, SettingsMetric.side).accessibilityAddTraits(.isHeader)
            DataNotifySection(client: client, highlighted: isLit("rules") || isLit("quiet") || isLit("sound"))
                .id("rules")
        }
    }

    // MARK: 5. Agents & Permissions

    @ViewBuilder private var agentsPage: some View {
        let hasAssistant = client.has("cats") && client.bots.contains(where: { $0.uber })
        if hasAssistant {
            DSettingsCard(Tr.t("Agents")) {
                DSettingsBlockRow(title: nil, highlighted: isLit("assistant")) {
                    DataUberSection(client: client).id(client.usingKey)
                }
                .id("assistant")
            }
        }

        if client.bots.contains(where: { $0.delete || !$0.mode.isEmpty }) {
            DSettingsCard(Tr.k("bots.settings.head")) {
                DSettingsBlockRow(title: nil, highlighted: isLit("bots")) {
                    DataBotsSection(client: client)
                }
                .id("bots")
            }
        }

        if client.has("mcpsettings") {
            DSettingsCard(nil) {
                SettingsLink(page: "mcp", symbol: "puzzlepiece.extension.fill", tint: SettingsSectionId.agents.tint, title: Tr.t("MCP servers"), highlighted: isLit("mcp"), id: "settings.mcp")
                .id("mcp")
            }
        }

        DataFocusSettingsCard(client: client).id(client.usingKey)

        if client.has("sandbox") {
            DSettingsCard(Tr.t("Sandbox")) {
                DSettingsBlockRow(title: nil, highlighted: isLit("sandbox")) {
                    DataSandboxSection(client: client)
                }
                .id("sandbox")
            }
        }

        if client.has("approvalcards") {
            DSettingsCard(Tr.k("approval.grants.head")) {
                DSettingsBlockRow(title: nil, highlighted: isLit("permissions")) {
                    DataPermissionsSection(client: client)
                }
                .id("permissions")
            }
        }
        Text(Tr.k("settings.skills.managed.title"))
            .font(Kit.TypeRole.meta)
            .foregroundStyle(Kit.secondary)
            .padding(.horizontal, 4)
    }

    // MARK: 6. Voice & Audio

    @ViewBuilder private var voicePage: some View {
        if client.has("voice") {
            DataVoiceSection(client: client, highlightRow: activeHighlight)
                .id("dictation")
        }
        if client.has("ring") {
            DSettingsCard(Tr.t("Ring")) {
                DSettingsBlockRow(title: nil, highlighted: isLit("ring")) {
                    DataRingSection(client: client)
                }
                .id("ring")
            }
        }
    }

    // MARK: 7. Machines & Pairing

    @ViewBuilder private var machinesPage: some View {
        let machinesHasSelf = client.has("machines") && client.machines.rows.contains {
            let l = $0.label.lowercased()
            return l.contains("this computer") || l.contains("home")
        }
        if let h = client.home, !machinesHasSelf {
            DSettingsCard(Tr.k("home.machine")) {
                DSettingsBlockRow(title: nil, highlighted: isLit("home")) {
                    VStack(alignment: .leading, spacing: 8) {
                        let whereText = h.kind == "local"
                            ? "\(h.name.isEmpty ? "This machine" : h.name) (this machine)"
                            : (h.kind == "boat"
                                ? "\(h.name.isEmpty ? "Cloud VM" : h.name) (Cloud VM)"
                                : (h.name.isEmpty ? "Linked machine" : h.name))
                        Text(client.presence?.whereText ?? whereText)
                            .font(Kit.TypeRole.row)
                            .foregroundStyle(Kit.ink)
                            .fixedSize(horizontal: false, vertical: true)
                        if let away = client.presence != nil ? client.presence?.line() : h.awayLine() {
                            Text(away.text)
                                .font(Kit.TypeRole.meta).monospacedDigit()
                                .foregroundStyle(away.isError ? Kit.bad : Kit.secondary)
                                .fixedSize(horizontal: false, vertical: true)
                            if let prog = client.presence?.moveProgress ?? h.moving?.progress {
                                GeometryReader { g in
                                    ZStack(alignment: .leading) {
                                        Capsule().fill(Kit.hairline)
                                        Capsule().fill(Kit.accent).frame(width: g.size.width * prog)
                                    }
                                }
                                .frame(height: 3)
                            }
                        }
                        if let f = client.fleet?.line() {
                            Text(f.text)
                                .font(Kit.TypeRole.meta).monospacedDigit()
                                .foregroundStyle(f.attention ? Kit.warn : Kit.secondary)
                                .fixedSize(horizontal: false, vertical: true)
                                .accessibilityIdentifier("settings.home.fleet")
                        }
                        if client.presenceStale {
                            Text(Tr.k("presence.stale"))
                                .font(Kit.TypeRole.meta).monospacedDigit()
                                .foregroundStyle(Kit.secondary)
                                .accessibilityIdentifier("settings.home.stale")
                        }
                        if client.presence?.offers("move_here") ?? h.canMoveHere, !DataMachinesSection.movesHome(client) {
                            Button(streamed(client.presence.map { Tr.presence_act_move_here(bot: $0.name) } ?? Tr.k("home.move.here"))) {
                                Task { await client.moveHomeHere() }
                            }
                            .buttonStyle(.kitFilled)
                            .accessibilityIdentifier("settings.home.move")
                        }
                    }
                }
                .id("home")
            }
        }
        if client.has("machines") {
            DataMachinesSection(client: client, highlighted: isLit("machines") || isLit("home"))
                .id("machines")
        }
        if client.has("devices") {
            DataDevicesSection(client: client)
                .id("devices")
        }
    }

    // MARK: 8. Hardware & Editors

    private struct LabsReply: Decodable {
        var kicadCode: Bool?
        var kicadCodeSupported: Bool?
        var blood: BloodOffer?
        var bloodroute: BloodrouteReply?
    }

    /// Labs: the second router, as the hub says it stands. Absent from older hubs.
    private struct BloodrouteReply: Decodable {
        var supported: Bool?
        var on: Bool?
        var note: String?
    }

    @discardableResult
    private func reloadLabs(pending: BloodPending? = nil, elapsedMs: Int = 0) async -> BloodRowState? {
        let activePending = pending ?? bloodPending
        do {
            let reply: LabsReply = try await client.call("limits.get", ["labs": true])
            codeSupported = reply.kicadCodeSupported == true
            codeMode = reply.kicadCode == true
            codeNote = codeSupported ? Self.codeDetail : Tr.k("mobile.kicad.code.linux")
            bloodroute = reply.bloodroute
            let s = reconcileBloodOffer(previous: bloodOffer, incoming: reply.blood, pending: activePending, elapsedMs: elapsedMs)
            bloodOffer = s.shown
            if s.settled && activePending != .none {
                bloodPending = .none
                bloodBusy = false
            }
            return s
        } catch {
            codeNote = error.localizedDescription
            return nil
        }
    }

    private var bloodPollKey: String {
        "\(bloodPending)-\(bloodPollEpoch)-\(bloodNeedsPoll(bloodOffer))"
    }

    @ViewBuilder private var labsPage: some View {
        Group {
            if let offer = bloodOffer {
                let act = bloodAction(offer)
                let title = offer.label.isEmpty ? Tr.k("settings.kicad.blood.label") : offer.label
                let sub = bloodError.isEmpty ? offer.note : bloodError
                let disabled = bloodBusy || bloodPending != .none
                DSettingsCard {
                    DSettingsBlockRow(title: title, subtitle: sub, highlighted: isLit("kicad-blood")) {
                        if let act {
                            let btnLabel: String = {
                                switch act {
                                case .engine(let l, let e):
                                    if e == "auto" { return Tr.k("settings.kicad.blood.use") }
                                    if e == "legacy", l.hasPrefix("Go back to ") {
                                        return Tr.settings_kicad_blood_back(version: String(l.dropFirst("Go back to ".count)))
                                    }
                                    return l
                                case .install(let l, _, _, _):
                                    return l
                                }
                            }()
                            Button {
                                guard !disabled else { return }
                                switch act {
                                case .install(_, let ver, let cNote, let cLabel):
                                    bloodConfirm = (ver, cNote, cLabel)
                                case .engine(_, let eng):
                                    bloodBusy = true; bloodError = ""
                                    let nextPending: BloodPending = eng == "legacy" ? .switchToLegacy : .switchToBlood
                                    Task {
                                        do {
                                            let _: DEmpty = try await client.call("limits.set", ["key": "kicad.engine", "value": eng])
                                            bloodPending = nextPending
                                            bloodPollEpoch &+= 1
                                            let s = await reloadLabs(pending: nextPending, elapsedMs: 0)
                                            if s?.settled == true { bloodBusy = false }
                                        } catch {
                                            bloodError = error.localizedDescription
                                            await reloadLabs(pending: BloodPending.none, elapsedMs: 0)
                                            bloodBusy = false
                                        }
                                    }
                                }
                            } label: {
                                Text(btnLabel)
                            }
                            .buttonStyle(.kitFilled)
                            .disabled(disabled)
                            .accessibilityIdentifier("kicad.blood.action")
                        }
                    }.id("kicad-blood")
                }
            }
            DSettingsCard {
                DSettingsBlockRow(title: Tr.k("mobile.kicad.code.title"), subtitle: codeNote, highlighted: isLit("kicad-code")) {
                    HStack {
                        Text(Tr.k("settings.channel.beta")).font(Kit.TypeRole.meta.weight(.medium)).padding(.horizontal, 8).padding(.vertical, 3)
                            .foregroundStyle(Kit.accent).background(Kit.well, in: Capsule())
                        Spacer()
                        Toggle(Tr.k("mobile.kicad.code.title"), isOn: Binding(get: { codeMode }, set: { next in
                            codeSaving = true
                            Task {
                                defer { codeSaving = false }
                                do {
                                    let _: DEmpty = try await client.call("limits.set", ["key": "labs.kicad_code", "value": next ? "on" : "off"])
                                    codeMode = next
                                    codeNote = Self.codeDetail
                                } catch { codeNote = error.localizedDescription }
                            }
                        })).labelsHidden().disabled(!codeSupported || codeSaving)
                    }
                }.id("kicad-code")
            }
            if let br = bloodroute {
                DSettingsCard {
                    DSettingsBlockRow(title: "Bloodroute", subtitle: bloodrouteError.isEmpty ? (br.note ?? "") : bloodrouteError, highlighted: isLit("bloodroute")) {
                        HStack {
                            Text(Tr.k("settings.channel.beta")).dui(12, weight: .medium).padding(.horizontal, 8).padding(.vertical, 3)
                                .foregroundStyle(BackplaneDesign.accent).background(BackplaneDesign.raised, in: Capsule())
                            Spacer()
                            Toggle("Bloodroute", isOn: Binding(get: { br.on == true }, set: { next in
                                bloodrouteSaving = true
                                bloodrouteError = ""
                                Task {
                                    defer { bloodrouteSaving = false }
                                    do {
                                        let _: DEmpty = try await client.call("limits.set", ["key": "labs.bloodroute", "value": next ? "on" : "off"])
                                        await reloadLabs()
                                    } catch { bloodrouteError = error.localizedDescription }
                                }
                            })).labelsHidden().disabled(br.supported != true || bloodrouteSaving)
                                .accessibilityIdentifier("labs.bloodroute")
                        }
                    }.id("bloodroute")
                }
            }
        }
        .task(id: client.conn) {
            codeSupported = false
            await reloadLabs(pending: bloodPending, elapsedMs: 0)
        }
        .alert(Tr.k("settings.kicad.blood.try.ask"), isPresented: Binding(get: { bloodConfirm != nil }, set: { if !$0 { bloodConfirm = nil } })) {
            Button(Tr.k("common.cancel"), role: .cancel) { bloodConfirm = nil }
            if let pending = bloodConfirm {
                Button(pending.label) {
                    bloodConfirm = nil
                    guard !bloodBusy, bloodPending == .none else { return }
                    bloodBusy = true; bloodError = ""
                    Task {
                        do {
                            let _: DEmpty = try await client.call("kicad.blood.install", ["version": pending.version, "consent": true])
                            bloodPending = .install
                            bloodPollEpoch &+= 1
                            let s = await reloadLabs(pending: .install, elapsedMs: 0)
                            if s?.settled == true { bloodBusy = false }
                        } catch {
                            bloodError = error.localizedDescription
                            await reloadLabs(pending: BloodPending.none, elapsedMs: 0)
                            bloodBusy = false
                        }
                    }
                }
            }
        } message: {
            if let pending = bloodConfirm {
                Text("\(pending.note)\n\n\(Tr.k("settings.kicad.blood.hub.note"))")
            }
        }
        .task(id: bloodPollKey) {
            let activePending = bloodPending
            guard activePending != .none || bloodNeedsPoll(bloodOffer) else { return }
            var gapStart = Date()
            var nextDelayMs = bloodOffer?.running == true ? bloodPollSlowMs : bloodPollFastMs
            while !Task.isCancelled {
                try? await Task.sleep(nanoseconds: UInt64(nextDelayMs) * 1_000_000)
                if Task.isCancelled { break }
                let elapsedMs = Int(Date().timeIntervalSince(gapStart) * 1000)
                guard let s = await reloadLabs(pending: activePending, elapsedMs: elapsedMs) else {
                    if elapsedMs >= bloodWaitTimeoutMs {
                        bloodPending = .none
                        bloodBusy = false
                        break
                    }
                    nextDelayMs = bloodPollSlowMs
                    continue
                }
                if s.shown?.running == true {
                    gapStart = Date()
                }
                if !s.keepPolling { break }
                nextDelayMs = s.nextDelayMs
            }
        }
    }
    private static var codeDetail: String { Tr.k("mobile.kicad.code.detail") }

    private struct DLimitsReply: Decodable {
        var edaBackend: String
        var tscircuitCli: String
        enum CodingKeys: String, CodingKey { case edaBackend, tscircuitCli }
        init(from d: Decoder) throws {
            let c = try d.container(keyedBy: CodingKeys.self)
            edaBackend = c.str(.edaBackend)
            tscircuitCli = c.str(.tscircuitCli)
        }
    }

    @ViewBuilder private var editorsPage: some View {
        DSettingsCard(Tr.k("eda.backend")) {
            DSettingsBlockRow(title: Tr.k("eda.backend"), highlighted: isLit("eda-backend")) {
                SettingsChoice(options: [(Tr.k("eda.auto"), "auto"), (streamed("KiCad"), "kicad"), (streamed("tscircuit"), "tscircuit")],
                               value: Binding(get: { edaBackend.isEmpty ? "auto" : edaBackend }, set: chooseEda), disabled: edaSaving, optionId: { "settings.eda." + $0 })
                if !edaError.isEmpty { Text(edaError).font(Kit.TypeRole.meta).foregroundStyle(Kit.bad).accessibilityIdentifier("settings.eda.error") }
            }
            .id("eda-backend")
            SettingsLine()
            DSettingsRow(title: Tr.t("tscircuit CLI")) {
                Text(tscircuitCli.isEmpty ? "…" : tscircuitCli)
                    .font(Kit.TypeRole.meta).monospacedDigit()
                    .foregroundStyle(Kit.secondary)
                    .lineLimit(2)
                    .multilineTextAlignment(.trailing)
            }
        }
        .task(id: client.conn) { if client.conn == .online { await loadEditors() } }
    }
    /// The choice is shown once the hub has it; a refusal is said, and what the hub holds is read again.
    private func chooseEda(_ value: String) {
        guard !edaSaving, value != (edaBackend.isEmpty ? "auto" : edaBackend) else { return }
        edaSaving = true; edaError = ""
        Task {
            do {
                let _: DEmpty = try await client.call("limits.set", ["key": "eda.backend", "value": value])
                edaBackend = value
            } catch { edaError = error.localizedDescription; await loadEditors() }
            edaSaving = false
        }
    }
    private func loadEditors() async {
        guard let r: DLimitsReply = try? await client.call("limits.get", ["editors": true]) else { return }
        edaBackend = r.edaBackend.isEmpty ? "auto" : r.edaBackend
        tscircuitCli = r.tscircuitCli
    }

    // MARK: 9. About & System

    @ViewBuilder private var aboutPage: some View {
        DSettingsCard(Tr.t("Updates")) {
            DSettingsBlockRow(title: nil, highlighted: isLit("updates")) {
                DataUpdateSection(client: client)
            }
            .id("updates")
        }

        DSettingsCard(nil) {
            SettingsLink(page: "improvements", symbol: "lightbulb.fill", tint: SettingsSectionId.editors.tint, title: Tr.t("Improvements"), highlighted: isLit("improvements"), id: "settings.improve")
            .id("improvements")
        }

        DSettingsAdvancedCard(title: Tr.k("mobile.settings.advanced"), count: 2, id: "settings.about.adv", isOpen: $aboutAdvOpen) {
            DSettingsRow(title: Tr.k("bots.tab.status"), subtitle: client.hubDisplayName, highlighted: isLit("diagnostics")) {
                Text(Tr.t(client.conn.rawValue)).font(Kit.TypeRole.meta).monospacedDigit().foregroundStyle(Kit.secondary)
            }
            .id("diagnostics")
            SettingsLine()
            DSettingsRow(title: Tr.t("Hubs")) {
                Text(verbatim: streamed("\(client.links.count)")).font(Kit.TypeRole.meta).monospacedDigit().foregroundStyle(Kit.secondary)
            }
        }

        // Danger zone at bottom
        if !client.usingKey.isEmpty {
            let key = client.usingKey
            DSettingsCard(Tr.k("delivery.action.remove"), danger: true) {
                DSettingsRow(
                    title: Tr.k("android.unpair"),
                    highlighted: isLit("unpair")
                ) {
                    Button(Tr.k("native.pair.unpair"), role: .destructive) { forgetKey = key }
                        .buttonStyle(KitButton(destructive: true))
                        .accessibilityIdentifier("settings.unpair")
                }
                .id("unpair")
            }
        }
    }
}

// MARK: - Bots Section

struct DataBotsSection: View {
    @Bindable var client: DataClient
    @State private var ask: DBot?
    var body: some View {
        let bots = client.bots.filter { $0.delete || !$0.mode.isEmpty }
        VStack(alignment: .leading, spacing: 10) {
            ForEach(bots) { b in
                HStack(spacing: 8) {
                    Text(b.name).font(Kit.TypeRole.row).foregroundStyle(Kit.ink).lineLimit(2)
                    Spacer()
                    if b.delete {
                        Button(Tr.t("Delete bot"), role: .destructive) { ask = b }
                            .buttonStyle(KitButton(destructive: true))
                            .accessibilityIdentifier("settings.bot.delete.\(b.id)")
                    }
                }
                if !b.mode.isEmpty {
                    Toggle(isOn: Binding(get: { b.mode == "coordinator" }, set: { on in Task { await client.botMode(b.id, own: on) } })) {
                        Text(Tr.k("bots.mode.do.own")).font(Kit.TypeRole.detail).foregroundStyle(Kit.secondary)
                    }.tint(Kit.accentFill).frame(minHeight: Kit.touch).accessibilityIdentifier("settings.bot.mode.\(b.id)")
                }
                if b.id != bots.last?.id { SettingsLine() }
            }
        }
        .task(id: client.conn) { if client.conn == .online { await client.loadBots() } }
        .botDeleteDialog(client: client, bot: $ask)
    }
}

extension View {
    func botDeleteDialog(client: DataClient, bot: Binding<DBot?>) -> some View {
        let a = bot.wrappedValue.map(DBotAsk.of)
        return confirmationDialog(a?.title ?? "", isPresented: Binding(get: { bot.wrappedValue != nil }, set: { if !$0 { bot.wrappedValue = nil } }), titleVisibility: .visible) {
            Button(streamed(a?.yes ?? Tr.t("Delete bot")), role: .destructive) { if let b = bot.wrappedValue { Task { await client.botDelete(b.id) } } }
            Button(Tr.t("Cancel"), role: .cancel) {}
        } message: { if let body = a?.body, !body.isEmpty { Text(body) } }
    }
}

// MARK: - Usage Bar

struct DUsageBar: View {
    let bar: DAccBar
    var compact = false
    /// its line in the usage charts, drawn instead of the bar
    var line: (UGroup, USeries)?
    var body: some View {
        let tone = dTone(bar.tone)
        let fill = GeometryReader { g in
            ZStack(alignment: .leading) {
                RoundedRectangle(cornerRadius: 3).fill(Kit.well)
                RoundedRectangle(cornerRadius: 3).fill(tone).frame(width: g.size.width * min(max(bar.used, 0), 100) / 100)
            }
        }.frame(height: compact ? 4 : 6)
        if compact {
            HStack(spacing: 8) {
                Text(bar.name).font(Kit.TypeRole.meta).monospacedDigit().foregroundStyle(Kit.tertiary)
                fill.frame(maxWidth: 120)
                Text(verbatim: streamed("\(Int(bar.used.rounded()))%")).font(Kit.TypeRole.meta).monospacedDigit().foregroundStyle(tone)
            }
        } else {
            VStack(alignment: .leading, spacing: 4) {
                // side by side, or the words under the name at a text size where they do not fit
                let name = Text(Tr.t(bar.name)).font(Kit.TypeRole.meta).foregroundStyle(Kit.secondary), words = Text(Tr.t(bar.text)).font(Kit.TypeRole.meta).monospacedDigit().foregroundStyle(bar.tone == "ok" ? Kit.tertiary : tone)
                ViewThatFits(in: .horizontal) {
                    HStack { name.lineLimit(1); Spacer(minLength: 8); words.lineLimit(1) }
                    VStack(alignment: .leading, spacing: 2) { name; words }
                }
                if let line { UsageSpark(group: line.0, series: line.1) } else { fill }
            }.accessibilityElement(children: .combine)
        }
    }
}

// MARK: - Permissions Section

private struct DataPermissionsSection: View {
    struct Grant: Decodable, Identifiable {
        let id: String
        let tool: String
        let scope: String
        let status: String
        let thread_title: String?
        let project_name: String?
        let expires_at_ms: Double?
        let until_revoked: Bool

        var context: String {
            let thread = thread_title?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
            let project = project_name?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
            switch scope {
            case "this_project":
                return project.isEmpty ? Tr.k("approval.grants.project.scope") : Tr.approval_grants_project_named(project: project)
            case "session", "until_time":
                return thread.isEmpty ? Tr.k("approval.grants.thread.scope") : Tr.approval_grants_thread_named(thread: thread)
            default:
                return thread
            }
        }

        var statusLabel: String? {
            switch status {
            case "active": Tr.k("approval.grants.active")
            case "expired": Tr.k("approval.grants.expired")
            case "revoked": Tr.k("approval.grants.revoked")
            default: nil
            }
        }

        var duration: String? {
            if let expires_at_ms, expires_at_ms > 0 {
                return Tr.approval_scope_until(until: Tr.dateTime(ms: expires_at_ms))
            }
            return until_revoked ? Tr.k("approval.grants.until.revoked") : nil
        }
    }

    struct Reply: Decodable { let grants: [Grant] }

    let client: DataClient
    @State private var grants: [Grant]?
    @State private var confirming: String?
    @State private var busy = false
    @State private var failureMessage: String?

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            if let failureMessage {
                Text(failureMessage).font(Kit.TypeRole.detail).foregroundStyle(Kit.bad)
                if grants == nil {
                    Button(Tr.k("gpui.c.kicad.try.again")) { Task { await update() } }
                        .buttonStyle(.kitTinted).disabled(busy || client.conn != .online)
                }
            }
            if let grants {
                if grants.isEmpty {
                    Text(Tr.k("approval.grants.empty")).font(Kit.TypeRole.detail).foregroundStyle(Kit.secondary)
                }
                ForEach(grants) { grant in
                    SettingsLine()
                    VStack(alignment: .leading, spacing: 5) {
                        Text(grant.tool).font(Kit.TypeRole.rowStrong)
                        if !grant.context.isEmpty { Text(grant.context).font(Kit.TypeRole.detail).foregroundStyle(Kit.secondary) }
                        if let status = grant.statusLabel { Text(status).font(Kit.TypeRole.meta).monospacedDigit().foregroundStyle(Kit.secondary) }
                        if let duration = grant.duration { Text(duration).font(Kit.TypeRole.meta).monospacedDigit().foregroundStyle(Kit.secondary) }
                        if grant.status == "active" {
                            HStack(spacing: 8) {
                                Button(streamed(Tr.k(confirming == grant.id ? "approval.grants.confirm" : "approval.grants.revoke"))) {
                                    if confirming == grant.id { Task { await update(revoke: grant.id) } }
                                    else { confirming = grant.id }
                                }.buttonStyle(KitButton(destructive: true)).disabled(busy || client.conn != .online)
                                if confirming == grant.id {
                                    Button(Tr.k("common.cancel")) { confirming = nil }
                                        .buttonStyle(.kitTinted).disabled(busy)
                                }
                            }
                        }
                    }
                }
            } else if failureMessage == nil {
                ProgressView()
            }
        }
        .id(client.usingKey)
        .task(id: "\(client.usingKey):\(client.conn.rawValue)") {
            grants = nil
            confirming = nil
            failureMessage = nil
            guard client.conn == .online else {
                failureMessage = Tr.k("approval.grants.load.failed")
                return
            }
            await update()
        }
    }

    private func update(revoke id: String? = nil) async {
        let hub = client.usingKey
        busy = true
        failureMessage = nil
        defer { if client.usingKey == hub { busy = false } }
        do {
            let reply: Reply
            if let id { reply = try await client.call("approval.grants.revoke", ["id": id]) }
            else { reply = try await client.call("approval.grants.get") }
            guard !Task.isCancelled, client.usingKey == hub else { return }
            grants = reply.grants
            confirming = nil
        } catch {
            guard !Task.isCancelled, client.usingKey == hub else { return }
            failureMessage = Tr.k(id == nil ? "approval.grants.load.failed" : "approval.grants.revoke.failed")
        }
    }
}
