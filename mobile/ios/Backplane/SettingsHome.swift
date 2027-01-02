import SwiftUI

// Settings, the first page: search, which hub this phone is on, and every section with what is set there now.

/// One section on the first page.
struct SettingsItem: Identifiable {
    let page: String
    let accessId: String
    let title: String
    let symbol: String
    let tint: Color
    /// What is set there now, in a word or two.
    var value = ""
    /// The fullest usage window, for Accounts.
    var bar: DAccBar? = nil
    var id: String { page }
}

/// The sections' colours. White on each is at least 3:1, and they are only for finding a page again: none of them means a state.
private enum SettingsTint {
    static let grey = BackplaneDesign.color(0x6a6f78, 0x6a6f78), blue = BackplaneDesign.color(0x1f6fd1, 0x2b7de0), teal = BackplaneDesign.color(0x1b7f86, 0x1f8f97)
    static let red = BackplaneDesign.color(0xc93434, 0xcf4040), violet = BackplaneDesign.color(0x6b4fc0, 0x7a5fd0), green = BackplaneDesign.color(0x1c8550, 0x1f8f57)
    static let orange = BackplaneDesign.color(0xb8590f, 0xc06318), pink = BackplaneDesign.color(0xb23a78, 0xbd4785), ink = BackplaneDesign.color(0x3a3f47, 0x4a505a)

    static func of(_ s: SettingsSectionId) -> Color {
        switch s {
        case .general: grey
        case .accounts: green
        case .enterprise: blue
        case .notifications: red
        case .agents: violet
        case .voice: pink
        case .machines: teal
        case .editors: orange
        case .labs: violet
        case .about: grey
        }
    }
}

extension SettingsSectionId {
    /// The filled shape of its symbol, for the tile.
    var tileSymbol: String {
        switch self {
        case .general: "gearshape.fill"
        case .accounts: "person.2.fill"
        case .enterprise: "building.2.fill"
        case .notifications: "bell.fill"
        case .agents: "cpu.fill"
        case .voice: "waveform"
        case .machines: "desktopcomputer"
        case .editors: "wrench.and.screwdriver.fill"
        case .labs: "flask.fill"
        case .about: "info"
        }
    }
    var tint: Color { SettingsTint.of(self) }
}

struct DataSettingsView: View {
    @Bindable var client: DataClient
    @Bindable private var settings = AppSettings.shared
    @State private var query = SettingsDebug.query
    @State private var accounts: DAccountsPage?

    private var capabilities: SettingsCapabilities {
        SettingsCapabilities(
            accounts: client.has("accounts"),
            mcpsettings: client.has("mcpsettings"),
            approvalcards: client.has("approvalcards"),
            sandbox: client.has("sandbox"),
            cats: client.has("cats"),
            hasDeletableBots: client.bots.contains(where: { $0.delete || !$0.mode.isEmpty }),
            voice: client.has("voice"),
            ring: client.has("ring"),
            machines: client.has("machines"),
            devices: client.has("devices"),
            hasHome: client.home != nil,
            browserstart: client.has("browserstart"),
            notifysettings: client.has("notifysettings"),
            push: client.has("push"),
            editors: client.conn == .online
        )
    }

    var body: some View {
        let cap = capabilities
        SettingsPage {
            if !query.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                SettingsFound(hits: SettingsCatalog.search(query, in: SettingsCatalog.searchEntries(for: cap), shown: { Tr.t($0) }), query: query)
            } else {
                let groups = SettingsCatalog.groupedSections(for: cap).map { $0.map(item) } + [phone]
                switch SettingsDebug.look {
                case "b": SettingsHomeAtHand(client: client, settings: settings, groups: groups)
                case "c": SettingsHomeTiles(client: client, groups: groups)
                default: SettingsHomeList(client: client, groups: groups)
                }
            }
        }
        .settingsBar(Tr.t("Settings"), large: true)
        .searchable(text: $query, prompt: Text(Tr.t("Search settings")))
        .textInputAutocapitalization(.never).autocorrectionDisabled()
        .task(id: client.conn) {
            if client.has("accounts") { accounts = try? await client.call("accounts.page") }
        }
    }

    private func item(_ s: SettingsSectionId) -> SettingsItem {
        var i = SettingsItem(page: s.pageName, accessId: s.accessibilityId, title: Tr.t(s.navLabel), symbol: s.tileSymbol, tint: s.tint)
        switch s {
        case .general:
            i.value = settings.appearance == "light" ? Tr.t("Light") : settings.appearance == "dark" ? Tr.t("Dark") : Tr.t("System")
        case .accounts:
            if let p = accounts {
                let rows = (p.own ?? []) + p.providers.flatMap { $0.accounts }
                let all = p.people.map { $0.flatMap { $0.logins.flatMap { $0.bars } } } ?? rows.flatMap { $0.bars ?? [] }
                i.bar = all.max { $0.used < $1.used }
                if i.bar == nil { i.value = Tr.ios_settings_accounts_n(n: p.people?.count ?? rows.count) }
            }
        case .notifications: i.value = Tr.k(settings.alerts ? "settings.lang.on" : "settings.lang.off")
        case .about:
            let info = Bundle.main.infoDictionary
            i.value = Tr.ios_version(version: info?["CFBundleShortVersionString"] as? String ?? "?", build: info?["CFBundleVersion"] as? String ?? "?")
        default: break
        }
        return i
    }

    private var phone: [SettingsItem] {
        [SettingsItem(page: "surfaces", accessId: "settings.surfaces", title: Tr.k("surface.set.title"), symbol: "button.horizontal.top.press.fill", tint: SettingsTint.ink),
         SettingsItem(page: "widgets", accessId: "settings.widgets", title: Tr.k("surface.studio"), symbol: "square.grid.2x2.fill", tint: SettingsTint.blue)]
    }
}

enum SettingsDebug {
    static var query: String {
        #if DEBUG
        return ProcessInfo.processInfo.environment["BACKPLANE_SETTINGS_QUERY"] ?? ""
        #else
        return ""
        #endif
    }
    /// Round 1 only: which of the three directions is drawn.
    static var look: String {
        #if DEBUG
        return ProcessInfo.processInfo.environment["BACKPLANE_SETTINGS_LOOK"] ?? "a"
        #else
        return "a"
        #endif
    }
}

// MARK: pieces of the first page

/// The hub this phone is on and whether it answers. Offline it says so, and brings the way back with it.
private struct SettingsHubCard: View {
    @Bindable var client: DataClient
    private var status: KitStatus { client.conn == .online ? .done : client.conn == .connecting ? .waiting : .failed }
    var body: some View {
        DSettingsCard {
            NavigationLink(value: DPage(name: SettingsSectionId.enterprise.pageName)) {
                HStack(spacing: Kit.Space.medium) {
                    BrandMark(size: 40).accessibilityHidden(true)
                    VStack(alignment: .leading, spacing: Kit.Space.tight) {
                        Text(client.hubDisplayName).font(Kit.TypeRole.title).foregroundStyle(Kit.ink).lineLimit(2)
                        KitStatusLabel(status: status, word: Tr.t(client.conn.rawValue))
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                    Image(systemName: "chevron.forward").font(.footnote.weight(.semibold)).foregroundStyle(Kit.tertiary).accessibilityHidden(true)
                }
                .multilineTextAlignment(.leading).padding(.vertical, Kit.Space.tight)
                .settingsRow().contentShape(Rectangle())
            }
            .buttonStyle(KitRowPress())
            .accessibilityIdentifier(SettingsSectionId.enterprise.accessibilityId)
            if client.conn != .online, !client.failure.isEmpty {
                SettingsLine()
                VStack(alignment: .leading, spacing: Kit.Space.small) {
                    Text(SettingsCopy.cleanOfflineError(Tr.t(client.failure))).font(Kit.TypeRole.detail).foregroundStyle(Kit.secondary).fixedSize(horizontal: false, vertical: true)
                    Button(Tr.t("Reconnect")) { client.connect() }.buttonStyle(.kitFilled)
                }
                .settingsRow()
            }
        }
    }
}

private struct SettingsUsageLine: View {
    let bar: DAccBar
    private var tint: Color { bar.tone == "bad" ? Kit.bad : bar.tone == "warn" ? Kit.warn : Kit.good }
    var body: some View {
        let used = min(max(bar.used, 0), 100)
        VStack(alignment: .leading, spacing: Kit.Space.tight) {
            HStack(spacing: Kit.Space.small) {
                Text(Tr.t(bar.name)).foregroundStyle(Kit.secondary)
                Spacer(minLength: Kit.Space.small)
                Text(verbatim: streamed("\(Int(bar.used.rounded()))%")).fontWeight(.semibold).monospacedDigit().foregroundStyle(tint)
            }
            .font(Kit.TypeRole.meta)
            GeometryReader { g in
                ZStack(alignment: .leading) {
                    Capsule().fill(Kit.well)
                    Capsule().fill(tint).frame(width: max(4, g.size.width * used / 100))
                }
            }
            .frame(height: 4).accessibilityHidden(true)
        }
        .accessibilityElement(children: .combine)
    }
}

private struct SettingsGroup: View {
    let items: [SettingsItem]
    var body: some View {
        DSettingsCard {
            ForEach(items) { i in
                SettingsLink(page: i.page, symbol: i.symbol, tint: i.tint, title: i.title, value: i.value, id: i.accessId) {
                    if let bar = i.bar { SettingsUsageLine(bar: bar) }
                }
                if i.id != items.last?.id { SettingsLine(inset: SettingsMetric.side + SettingsMetric.tile + Kit.Space.medium) }
            }
        }
    }
}

// MARK: direction A, the system's own list

private struct SettingsHomeList: View {
    let client: DataClient
    let groups: [[SettingsItem]]
    var body: some View {
        SettingsHubCard(client: client)
        ForEach(Array(groups.enumerated()), id: \.offset) { _, g in
            // the hub's card above is the Enterprise page's own link
            SettingsGroup(items: g.filter { $0.page != SettingsSectionId.enterprise.pageName })
        }
    }
}

// MARK: direction B, what is changed most is changed here

private struct SettingsHomeAtHand: View {
    @Bindable var client: DataClient
    @Bindable var settings: AppSettings
    let groups: [[SettingsItem]]
    var body: some View {
        SettingsHubCard(client: client)
        DSettingsCard {
            DSettingsBlockRow(title: Tr.t("Appearance")) { SettingsThemeChoice(settings: settings) }
            SettingsLine()
            DSettingsBlockRow(title: Tr.t("Text size")) { SettingsTextSizeChoice(settings: settings) }
            SettingsLine()
            SettingsToggle(title: Tr.t("Alerts on this phone"), id: "settings.alerts", on: SettingsAlerts.binding(client, settings))
            SettingsLine()
            SettingsToggle(title: Tr.k("gpui.streamer.mode"), id: "settings.streamer", on: Binding(get: { client.streamerOwn }, set: { client.setStreamer($0) }))
        }
        SettingsGroup(items: groups.flatMap { $0 }.filter { $0.page != SettingsSectionId.enterprise.pageName })
    }
}

// MARK: direction C, everything in one look

private struct SettingsHomeTiles: View {
    let client: DataClient
    let groups: [[SettingsItem]]
    @Environment(\.dynamicTypeSize) private var size
    var body: some View {
        SettingsHubCard(client: client)
        let items = groups.flatMap { $0 }.filter { $0.page != SettingsSectionId.enterprise.pageName }
        LazyVGrid(columns: [GridItem(.adaptive(minimum: size.isAccessibilitySize ? 300 : 150), spacing: Kit.Space.medium)], spacing: Kit.Space.medium) {
            ForEach(items) { i in
                NavigationLink(value: DPage(name: i.page)) {
                    VStack(alignment: .leading, spacing: Kit.Space.small) {
                        SettingsTile(symbol: i.symbol, tint: i.tint)
                        Spacer(minLength: 0)
                        Text(i.title).font(Kit.TypeRole.rowStrong).foregroundStyle(Kit.ink).multilineTextAlignment(.leading)
                        if let bar = i.bar { SettingsUsageLine(bar: bar) } else if !i.value.isEmpty { Text(i.value).font(Kit.TypeRole.meta).foregroundStyle(Kit.secondary) }
                    }
                    .frame(maxWidth: .infinity, minHeight: 92, maxHeight: .infinity, alignment: .topLeading)
                    .kitCard(padding: Kit.Space.medium)
                }
                .buttonStyle(.plain)
                .accessibilityIdentifier(i.accessId)
            }
        }
    }
}

@MainActor enum SettingsAlerts {
    /// The switch for this phone's alerts, and what goes with it: asking the system, and telling the hub.
    static func binding(_ client: DataClient, _ settings: AppSettings) -> Binding<Bool> {
        Binding(get: { settings.alerts }, set: { on in
            guard settings.alerts != on else { return }
            settings.alerts = on
            Task {
                if on { await client.enablePush(ask: true) }
                await client.pushMute()
                if client.has("notifysettings") { await client.notify.load() }
            }
        })
    }
}

// MARK: search

private struct SettingsFound: View {
    let hits: [SettingsSearchHit]
    let query: String
    var body: some View {
        if hits.isEmpty {
            ContentUnavailableView.search(text: query).padding(.top, Kit.Space.section)
        } else {
            DSettingsCard {
                ForEach(hits) { hit in
                    let e = hit.entry
                    let why = hit.matchedKeyword.map { Tr.gpui_settings_matches(q: $0) } ?? Tr.t(e.subtitle)
                    SettingsLink(page: e.target, symbol: symbol(e), tint: e.section.tint, title: Tr.t(e.title), id: "settings.found.\(hit.id)") {
                        Text([e.page == nil ? Tr.t(e.section.navLabel) : "", why].filter { !$0.isEmpty }.joined(separator: " · "))
                            .font(Kit.TypeRole.meta).foregroundStyle(Kit.secondary).fixedSize(horizontal: false, vertical: true)
                    }
                    if hit.id != hits.last?.id { SettingsLine(inset: SettingsMetric.side + SettingsMetric.tile + Kit.Space.medium) }
                }
            }
        }
    }
    private func symbol(_ e: SettingsSearchEntry) -> String {
        switch e.page { case "surfaces": "button.horizontal.top.press.fill"; case "widgets": "square.grid.2x2.fill"; default: e.section.tileSymbol }
    }
}
