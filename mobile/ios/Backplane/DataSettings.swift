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

// MARK: - Reusable Settings Card & Row Primitives

/// Clean rounded card container for a logical group of settings rows.
struct DSettingsCard<Content: View>: View {
    let title: String?
    var danger: Bool = false
    @ViewBuilder let content: () -> Content

    init(_ title: String? = nil, danger: Bool = false, @ViewBuilder content: @escaping () -> Content) {
        self.title = title
        self.danger = danger
        self.content = content
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            if let title, !title.isEmpty {
                Text(title.uppercased())
                    .dmono(11, bold: true)
                    .foregroundStyle(danger ? BackplaneDesign.bad : BackplaneDesign.faint)
                    .padding(.horizontal, 4)
            }
            VStack(alignment: .leading, spacing: 0) {
                content()
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(BackplaneDesign.panel, in: RoundedRectangle(cornerRadius: DRadius.card))
            .overlay(
                RoundedRectangle(cornerRadius: DRadius.card)
                    .strokeBorder(danger ? BackplaneDesign.bad.opacity(0.4) : BackplaneDesign.line, lineWidth: 1)
            )
        }
    }
}

/// Consistent settings row with left-aligned label/subtitle and right-aligned control.
/// Automatically stacks vertically at accessibility Dynamic Type sizes so text never truncates or clips.
struct DSettingsRow<Control: View>: View {
    @Environment(\.dynamicTypeSize) private var typeSize
    let title: String
    var subtitle: String? = nil
    var highlighted: Bool = false
    @ViewBuilder let control: () -> Control

    var body: some View {
        Group {
            if typeSize.isAccessibilitySize {
                VStack(alignment: .leading, spacing: 8) {
                    labelBlock
                    control()
                }
            } else {
                HStack(alignment: .center, spacing: 12) {
                    labelBlock
                    Spacer(minLength: 8)
                    control()
                }
            }
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 12)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(highlighted ? BackplaneDesign.accent.opacity(0.14) : Color.clear)
        .overlay(
            RoundedRectangle(cornerRadius: 8)
                .strokeBorder(highlighted ? BackplaneDesign.accent : Color.clear, lineWidth: 1.5)
                .padding(2)
        )
    }

    private var labelBlock: some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(title)
                .dui(15, weight: .medium)
                .foregroundStyle(BackplaneDesign.text)
                .fixedSize(horizontal: false, vertical: true)
            if let subtitle, !subtitle.isEmpty {
                Text(subtitle)
                    .dui(12)
                    .foregroundStyle(BackplaneDesign.dim)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
    }
}

/// Consistent stacked settings row for segmented/choice controls or multi-part widgets inside a card.
struct DSettingsBlockRow<Content: View>: View {
    let title: String?
    var subtitle: String? = nil
    var highlighted: Bool = false
    @ViewBuilder let content: () -> Content

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            if let title, !title.isEmpty {
                VStack(alignment: .leading, spacing: 2) {
                    Text(title)
                        .dui(15, weight: .medium)
                        .foregroundStyle(BackplaneDesign.text)
                        .fixedSize(horizontal: false, vertical: true)
                    if let subtitle, !subtitle.isEmpty {
                        Text(subtitle)
                            .dui(12)
                            .foregroundStyle(BackplaneDesign.dim)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                }
            }
            content()
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 12)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(highlighted ? BackplaneDesign.accent.opacity(0.14) : Color.clear)
        .overlay(
            RoundedRectangle(cornerRadius: 8)
                .strokeBorder(highlighted ? BackplaneDesign.accent : Color.clear, lineWidth: 1.5)
                .padding(2)
        )
    }
}

/// Clean collapsible Advanced disclosure card.
struct DSettingsAdvancedCard<Content: View>: View {
    let title: String
    let count: Int?
    let id: String
    @Binding var isOpen: Bool
    @ViewBuilder let content: () -> Content

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            Button {
                withAnimation(.easeInOut(duration: 0.18)) { isOpen.toggle() }
            } label: {
                HStack(spacing: 8) {
                    Image(systemName: isOpen ? "chevron.down" : "chevron.right")
                        .font(.system(size: 11, weight: .semibold))
                        .foregroundStyle(BackplaneDesign.dim)
                        .frame(width: 14)
                    Text(title)
                        .dui(14, weight: .medium)
                        .foregroundStyle(BackplaneDesign.text)
                    if let count, count > 0 {
                        Text(verbatim: streamed("\(count)"))
                            .dmono(11)
                            .foregroundStyle(BackplaneDesign.dim)
                            .padding(.horizontal, 6)
                            .padding(.vertical, 2)
                            .background(BackplaneDesign.raised, in: Capsule())
                    }
                    Spacer()
                }
                .padding(.horizontal, 14)
                .frame(minHeight: 48)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityIdentifier(id)

            if isOpen {
                DLine()
                content()
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(BackplaneDesign.panel, in: RoundedRectangle(cornerRadius: DRadius.card))
        .overlay(
            RoundedRectangle(cornerRadius: DRadius.card)
                .strokeBorder(BackplaneDesign.line, lineWidth: 1)
        )
    }
}

// MARK: - Settings Index Screen

struct DataSettingsView: View {
    @Bindable var client: DataClient
    @Bindable private var settings = AppSettings.shared
    @ScaledMetric(relativeTo: .body) private var searchIconSize: CGFloat = 14
    @ScaledMetric(relativeTo: .body) private var rowIconSize: CGFloat = 15
    @ScaledMetric(relativeTo: .body) private var rowIconBox: CGFloat = 30
    @State private var query: String = {
        #if DEBUG
        return ProcessInfo.processInfo.environment["BACKPLANE_SETTINGS_QUERY"] ?? ""
        #else
        return ""
        #endif
    }()
    @State private var accounts: DAccountsPage?

    private var capabilities: SettingsCapabilities {
        SettingsCapabilities(
            accounts: client.has("accounts"),
            mcpsettings: client.has("mcpsettings"),
            approvalcards: client.has("approvalcards"),
            sandbox: client.has("sandbox"),
            cats: client.has("cats"),
            hasDeletableBots: client.bots.contains(where: { $0.delete }),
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

    private var groupedSections: [[SettingsSectionId]] {
        SettingsCatalog.groupedSections(for: capabilities)
    }

    private var searchHits: [SettingsSearchHit] {
        SettingsCatalog.search(query, in: SettingsCatalog.searchEntries(for: capabilities))
    }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 18) {
                searchBar
                if !query.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                    searchResultsView
                } else {
                    ForEach(Array(groupedSections.enumerated()), id: \.offset) { _, sections in
                        VStack(spacing: 0) {
                            ForEach(sections) { section in
                                NavigationLink(value: DPage(name: section.pageName)) {
                                    sectionRow(section)
                                }
                                .buttonStyle(.plain)
                                .accessibilityIdentifier(section.accessibilityId)
                                if section != sections.last {
                                    DLine().padding(.leading, 56)
                                }
                            }
                        }
                        .background(BackplaneDesign.panel, in: RoundedRectangle(cornerRadius: DRadius.card))
                        .overlay(
                            RoundedRectangle(cornerRadius: DRadius.card)
                                .strokeBorder(BackplaneDesign.line, lineWidth: 1)
                        )
                    }
                    SurfaceSettingsRows()
                    versionFooter
                }
            }
            .padding(.horizontal, 16)
            .padding(.top, 12)
            .padding(.bottom, 32)
        }
        .scrollDismissesKeyboard(.immediately)
        .background(BackplaneDesign.background)
        .dataBar(Tr.t("Settings"))
        .task(id: client.conn) {
            if client.has("accounts") { accounts = try? await client.call("accounts.page") }
        }
    }

    private var searchBar: some View {
        HStack(spacing: 8) {
            Image(systemName: "magnifyingglass")
                .font(.system(size: min(searchIconSize, 24)))
                .foregroundStyle(BackplaneDesign.faint)
            TextField(Tr.t("Search settings"), text: $query)
                .dui(15)
                .textInputAutocapitalization(.never)
                .autocorrectionDisabled()
                .accessibilityIdentifier("settings.search")
            if !query.isEmpty {
                Button { query = "" } label: {
                    Image(systemName: "xmark.circle.fill")
                        .font(.system(size: min(searchIconSize, 22)))
                        .foregroundStyle(BackplaneDesign.faint)
                        .frame(width: 44, height: 44).contentShape(Rectangle())
                }
                .buttonStyle(.plain).padding(.vertical, -8).padding(.trailing, -10)
                .accessibilityLabel(Tr.t("Clear"))
            }
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 8)
        .frame(minHeight: 48)
        .background(BackplaneDesign.panel, in: RoundedRectangle(cornerRadius: DRadius.card))
        .overlay(
            RoundedRectangle(cornerRadius: DRadius.card)
                .strokeBorder(BackplaneDesign.line, lineWidth: 1)
        )
    }

    @ViewBuilder
    private var searchResultsView: some View {
        let hits = searchHits
        if hits.isEmpty {
            VStack(spacing: 6) {
                Text(Tr.t("No matches"))
                    .dui(15, weight: .medium)
                    .foregroundStyle(BackplaneDesign.dim)
            }
            .frame(maxWidth: .infinity)
            .padding(.vertical, 28)
        } else {
            VStack(spacing: 0) {
                ForEach(hits) { hit in
                    let targetName = hit.entry.section == .accounts
                        ? "accounts"
                        : "\(hit.entry.section.pageName)#\(hit.entry.rowId)"
                    NavigationLink(value: DPage(name: targetName)) {
                        HStack(alignment: .center, spacing: 10) {
                            Image(systemName: hit.entry.section.icon)
                                .font(.system(size: 13))
                                .foregroundStyle(BackplaneDesign.accent)
                                .frame(width: 26, height: 26)
                                .background(BackplaneDesign.raised, in: RoundedRectangle(cornerRadius: 7))
                            VStack(alignment: .leading, spacing: 2) {
                                Text(Tr.t(hit.entry.title))
                                    .dui(15, weight: .medium)
                                    .foregroundStyle(BackplaneDesign.text)
                                    .fixedSize(horizontal: false, vertical: true)
                                if let kw = hit.matchedKeyword {
                                    Text(Tr.gpui_settings_matches(q: kw))
                                        .dmono(11)
                                        .foregroundStyle(BackplaneDesign.accent)
                                } else if !hit.entry.subtitle.isEmpty {
                                    Text(Tr.t(hit.entry.subtitle))
                                        .dui(12)
                                        .foregroundStyle(BackplaneDesign.dim)
                                        .lineLimit(2)
                                }
                            }
                            Spacer(minLength: 8)
                            Text(Tr.t(hit.entry.section.navLabel))
                                .dmono(11)
                                .foregroundStyle(BackplaneDesign.faint)
                                .lineLimit(1)
                            Image(systemName: "chevron.right")
                                .font(.system(size: 11, weight: .semibold))
                                .foregroundStyle(BackplaneDesign.faint)
                        }
                        .padding(.horizontal, 14)
                        .padding(.vertical, 11)
                        .frame(minHeight: 50)
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityIdentifier("settings.found.\(hit.id)")
                    if hit.id != hits.last?.id {
                        DLine().padding(.leading, 50)
                    }
                }
            }
            .background(BackplaneDesign.panel, in: RoundedRectangle(cornerRadius: DRadius.card))
            .overlay(
                RoundedRectangle(cornerRadius: DRadius.card)
                    .strokeBorder(BackplaneDesign.line, lineWidth: 1)
            )
        }
    }

    private func sectionRow(_ section: SettingsSectionId) -> some View {
        let box = min(rowIconBox, 44)
        return HStack(spacing: 12) {
            Image(systemName: section.icon)
                .font(.system(size: min(rowIconSize, 22), weight: .medium))
                .foregroundStyle(BackplaneDesign.accent)
                .frame(width: box, height: box)
                .background(BackplaneDesign.raised, in: RoundedRectangle(cornerRadius: 8))
            VStack(alignment: .leading, spacing: 3) {
                Text(Tr.t(section.navLabel))
                    .dui(15, weight: .medium)
                    .foregroundStyle(BackplaneDesign.text)
                    .fixedSize(horizontal: false, vertical: true)
                sectionSummary(section)
            }
            Spacer(minLength: 8)
            Image(systemName: "chevron.right")
                .font(.system(size: 11, weight: .semibold))
                .foregroundStyle(BackplaneDesign.faint)
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 11)
        .frame(minHeight: 54)
        .contentShape(Rectangle())
    }

    @ViewBuilder
    private func sectionSummary(_ section: SettingsSectionId) -> some View {
        switch section {
        case .general:
            if settings.appearance == "light" || settings.appearance == "dark" {
                Text(settings.appearance == "light" ? Tr.t("Light") : Tr.t("Dark"))
                    .dui(12)
                    .foregroundStyle(BackplaneDesign.faint)
                    .lineLimit(1)
            }
        case .accounts:
            if let p = accounts {
                let rows = (p.own ?? []) + p.providers.flatMap { $0.accounts }
                let all = p.people.map { $0.flatMap { $0.logins.flatMap { $0.bars } } } ?? rows.flatMap { $0.bars ?? [] }
                if let b = all.max(by: { $0.used < $1.used }) {
                    DUsageBar(bar: b, compact: true)
                } else {
                    Text(Tr.ios_settings_accounts_n(n: p.people?.count ?? rows.count))
                        .dui(12)
                        .foregroundStyle(BackplaneDesign.faint)
                        .lineLimit(1)
                }
            }
        case .enterprise:
            HStack(spacing: 5) {
                Circle()
                    .fill(client.conn == .online ? BackplaneDesign.ok : client.conn == .connecting ? BackplaneDesign.warn : BackplaneDesign.bad)
                    .frame(width: 6, height: 6)
                Text(client.hubDisplayName + " · " + Tr.t(client.conn.rawValue))
                    .dui(12)
                    .foregroundStyle(BackplaneDesign.faint)
                    .lineLimit(1)
            }
        case .notifications:
            Text(Tr.t(settings.alerts ? "Alerts on" : "Alerts off"))
                .dui(12)
                .foregroundStyle(BackplaneDesign.faint)
                .lineLimit(1)
        default:
            EmptyView()
        }
    }

    private var versionFooter: some View {
        let info = Bundle.main.infoDictionary
        return Text(Tr.ios_version(
            version: info?["CFBundleShortVersionString"] as? String ?? "?",
            build: info?["CFBundleVersion"] as? String ?? "?"
        ))
        .dmono(11)
        .foregroundStyle(BackplaneDesign.faint)
        .frame(maxWidth: .infinity)
        .padding(.top, 4)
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
            ScrollView {
                VStack(alignment: .leading, spacing: 18) {
                    switch section {
                    case .general: generalPage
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
                .padding(.horizontal, 16)
                .padding(.top, 12)
                .padding(.bottom, 32)
                .frame(maxWidth: .infinity, alignment: .leading)
            }
            .background(BackplaneDesign.background)
            .dataBar(Tr.t(section.pageHeader))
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

    // MARK: 1. General

    @ViewBuilder private var generalPage: some View {
        DSettingsCard(Tr.k("settings.privacy")) {
            DSettingsRow(title: Tr.k("gpui.streamer.mode"), subtitle: Tr.k("mobile.streamer.note") + "\n" + Tr.k("ios.streamer.activity") + (client.focusHides ? "\n" + Tr.k("surface.focus.hides.note") : "")) {
                Toggle(Tr.k("gpui.streamer.mode"), isOn: Binding(get: { client.streamerOwn }, set: { client.setStreamer($0) }))
                    .labelsHidden().tint(BackplaneDesign.warn).accessibilityIdentifier("settings.streamer")
            }
        }
        DSettingsCard(Tr.t("Appearance")) {
            DSettingsBlockRow(title: Tr.t("Theme"), highlighted: isLit("theme")) {
                FlowRow(spacing: 8) {
                    ForEach([(label: Tr.t("System"), value: "system"), (label: Tr.t("Light"), value: "light"), (label: Tr.t("Dark"), value: "dark")], id: \.value) { opt in
                        Button(streamed(opt.label)) { settings.appearance = opt.value }
                            .buttonStyle(DButton(primary: settings.appearance == opt.value))
                            .accessibilityAddTraits(settings.appearance == opt.value ? .isSelected : [])
                    }
                }
                .accessibilityIdentifier("settings.appearance.mode")
            }
            .id("theme")
            DLine()
            DSettingsBlockRow(title: Tr.k("settings.lang"), highlighted: isLit("language")) {
                FlowRow(spacing: 8) {
                    ForEach([
                        (label: Tr.k("settings.lang.auto"), value: "auto"),
                        (label: Tr.k("settings.lang.en"), value: "en"),
                        (label: Tr.k("settings.lang.ja"), value: "ja"),
                        (label: Tr.k("settings.lang.es"), value: "es")
                    ], id: \.value) { opt in
                        Button(streamed(opt.label)) { settings.lang = opt.value }
                            .buttonStyle(DButton(primary: settings.lang == opt.value))
                            .accessibilityAddTraits(settings.lang == opt.value ? .isSelected : [])
                    }
                }
                .accessibilityIdentifier("settings.lang")
            }
            .id("language")
            DLine()
            textSizeRow
                .id("textsize")
        }

        DSettingsCard(Tr.k("android.viewerbg")) {
            DSettingsBlockRow(title: nil, highlighted: isLit("viewerbg")) {
                DataViewerBackgroundSection(settings: settings)
            }
            .id("viewerbg")
        }

        if !client.streamer && client.has("browserstart") {
            DataBrowserStartSection(client: client, highlighted: isLit("browser"))
                .id("browser")
        }
    }

    private var textSizeRow: some View {
        let presets: [(label: String, value: String)] = [
            (Tr.t("System"), "system"),
            ("S", "s"),
            ("M", "m"),
            ("L", "l"),
            ("XL", "xl")
        ]
        return DSettingsBlockRow(title: Tr.t("Text size"), highlighted: isLit("textsize")) {
            FlowRow(spacing: 8) {
                ForEach(presets, id: \.value) { opt in
                    Button(streamed(opt.label)) { settings.textSize = opt.value }
                        .buttonStyle(DButton(primary: settings.textSize == opt.value))
                        .accessibilityAddTraits(settings.textSize == opt.value ? .isSelected : [])
                }
            }
            .accessibilityIdentifier("settings.textsize")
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
                                DStatusPill(pill: HomePill(
                                    label: Tr.t(client.conn.rawValue),
                                    tone: client.conn == .online ? "ok" : client.conn == .connecting ? "wait" : "bad",
                                    symbol: client.conn == .online ? "checkmark" : client.conn == .connecting ? "clock" : "xmark"
                                ))
                                .accessibilityIdentifier("settings.hub.state.\(k)")
                            } else if i > 0 {
                                Button(Tr.t("Use")) { client.useHub(k) }
                                    .buttonStyle(DButton())
                                    .accessibilityIdentifier("settings.hub.use.\(k)")
                            }
                        }
                    }
                    .id(i == 0 ? "hubs" : "hub.\(k)")
                    if i < keys.count - 1 { DLine() }
                }
            }

            if !client.failure.isEmpty, client.conn != .online {
                DLine()
                HStack(alignment: .center, spacing: 10) {
                    Text(SettingsCopy.cleanOfflineError(Tr.t(client.failure)))
                        .dui(13)
                        .foregroundStyle(BackplaneDesign.bad)
                        .fixedSize(horizontal: false, vertical: true)
                    Spacer(minLength: 8)
                    Button(Tr.t("Reconnect")) { client.connect() }
                        .buttonStyle(DButton())
                }
                .padding(.horizontal, 14)
                .padding(.vertical, 10)
            }

            DLine()
            FlowRow(spacing: 8) {
                Button(Tr.t("Add a hub")) { client.pairingError = ""; client.adding = true }
                    .buttonStyle(DButton(primary: true))
                    .accessibilityIdentifier("settings.hub.add")
            }
            .padding(.horizontal, 14)
            .padding(.vertical, 12)
        }

        DSettingsCard(nil) {
            DSettingsBlockRow(title: nil, highlighted: isLit("enterprise")) {
                EnterpriseAccountView(client: client)
            }
            .id("enterprise")
        }

        DSettingsAdvancedCard(title: Tr.k("mobile.settings.advanced"), count: 2, id: "settings.enterprise.adv", isOpen: $enterpriseAdvOpen) {
            DSettingsRow(title: Tr.t("Hub"), subtitle: client.usingKey.isEmpty ? Tr.t("Not paired") : client.hubLabel(client.usingKey), highlighted: isLit("diagnostics")) {
                NavigationLink(value: DPage(name: "hub")) {
                    Text(Tr.k("mobile.plan.details"))
                }
                .buttonStyle(DButton())
                .accessibilityIdentifier("settings.hub")
            }
            .id("diagnostics")
            DLine()
            DSettingsRow(title: Tr.t("Hubs")) {
                Text(verbatim: streamed("\(keys.count)")).dmono(12).foregroundStyle(BackplaneDesign.dim)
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
                            .buttonStyle(DButton(danger: true))
                            .accessibilityIdentifier("settings.hub.forget.\(k)")
                    }
                    .id(i == 0 ? "forget" : "forget.\(k)")
                    if i < keys.count - 1 { DLine() }
                }
            }
        }
    }

    // MARK: 4. Notifications (cleanly extensible for sibling notifications swarm)

    @ViewBuilder private var notificationsPage: some View {
        DSettingsCard(Tr.k("push.ui.scope.phone")) {
            DSettingsRow(
                title: Tr.t("Alerts on this phone"),
                highlighted: isLit("alerts")
            ) {
                Toggle("", isOn: $settings.alerts)
                    .labelsHidden()
                    .tint(BackplaneDesign.accent)
                    .accessibilityIdentifier("settings.alerts")
                    .onChange(of: settings.alerts) { _, on in
                        Task {
                            if on { await client.enablePush(ask: true) }
                            await client.pushMute()
                            if client.has("notifysettings") { await client.notify.load() }
                        }
                    }
            }
            .id("alerts")

            // Only show local Alert sound when hub does not already provide Notification sounds on this page
            if settings.alerts && !client.has("notifysettings") {
                DLine()
                DSettingsRow(
                    title: Tr.t("Alert sound"),
                    highlighted: isLit("sound")
                ) {
                    Toggle("", isOn: $settings.alertSound)
                        .labelsHidden()
                        .tint(BackplaneDesign.accent)
                        .accessibilityIdentifier("settings.sound")
                }
                .id("sound")
            }

            DLine()
            DSettingsRow(
                title: Tr.t("Haptics"),
                highlighted: isLit("haptics")
            ) {
                Toggle("", isOn: $settings.haptics)
                    .labelsHidden()
                    .tint(BackplaneDesign.accent)
                    .accessibilityIdentifier("settings.haptics")
            }
            .id("haptics")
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
            DHeading(text: Tr.k("push.ui.scope.all"))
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
                NavigationLink(value: DPage(name: "mcp")) {
                    HStack(spacing: 12) {
                        Image(systemName: "puzzlepiece.extension")
                            .font(.system(size: 14))
                            .foregroundStyle(BackplaneDesign.accent)
                            .frame(width: 28, height: 28)
                            .background(BackplaneDesign.raised, in: RoundedRectangle(cornerRadius: 7))
                        Text(Tr.t("MCP servers")).dui(15, weight: .medium).foregroundStyle(BackplaneDesign.text)
                        Spacer()
                        Image(systemName: "chevron.right").font(.system(size: 11, weight: .semibold)).foregroundStyle(BackplaneDesign.faint)
                    }
                    .padding(.horizontal, 14)
                    .padding(.vertical, 12)
                    .background(isLit("mcp") ? BackplaneDesign.accent.opacity(0.14) : Color.clear)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityIdentifier("settings.mcp")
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
            .dui(12)
            .foregroundStyle(BackplaneDesign.dim)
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
                            .dui(15, weight: .medium)
                            .foregroundStyle(BackplaneDesign.text)
                            .fixedSize(horizontal: false, vertical: true)
                        if let away = client.presence != nil ? client.presence?.line() : h.awayLine() {
                            Text(away.text)
                                .dmono(12)
                                .foregroundStyle(away.isError ? BackplaneDesign.bad : BackplaneDesign.dim)
                                .fixedSize(horizontal: false, vertical: true)
                            if let prog = client.presence?.moveProgress ?? h.moving?.progress {
                                GeometryReader { g in
                                    ZStack(alignment: .leading) {
                                        Capsule().fill(BackplaneDesign.line)
                                        Capsule().fill(BackplaneDesign.accent).frame(width: g.size.width * prog)
                                    }
                                }
                                .frame(height: 3)
                            }
                        }
                        if let f = client.fleet?.line() {
                            Text(f.text)
                                .dmono(12)
                                .foregroundStyle(f.attention ? BackplaneDesign.warn : BackplaneDesign.dim)
                                .fixedSize(horizontal: false, vertical: true)
                                .accessibilityIdentifier("settings.home.fleet")
                        }
                        if client.presenceStale {
                            Text(Tr.k("presence.stale"))
                                .dmono(12)
                                .foregroundStyle(BackplaneDesign.dim)
                                .accessibilityIdentifier("settings.home.stale")
                        }
                        if client.presence?.offers("move_here") ?? h.canMoveHere, !DataMachinesSection.movesHome(client) {
                            Button(streamed(client.presence.map { Tr.presence_act_move_here(bot: $0.name) } ?? Tr.k("home.move.here"))) {
                                Task { await client.moveHomeHere() }
                            }
                            .buttonStyle(DButton(primary: true))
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
                                    .dmono(12)
                                    .foregroundStyle(BackplaneDesign.onAccent)
                                    .padding(.horizontal, 12)
                                    .padding(.vertical, 6)
                                    .background(BackplaneDesign.accent, in: RoundedRectangle(cornerRadius: 6))
                            }
                            .disabled(disabled)
                            .accessibilityIdentifier("kicad.blood.action")
                        }
                    }.id("kicad-blood")
                }
            }
            DSettingsCard {
                DSettingsBlockRow(title: Tr.k("mobile.kicad.code.title"), subtitle: codeNote, highlighted: isLit("kicad-code")) {
                    HStack {
                        Text(Tr.k("settings.channel.beta")).dui(12, weight: .medium).padding(.horizontal, 8).padding(.vertical, 3)
                            .foregroundStyle(BackplaneDesign.accent).background(BackplaneDesign.raised, in: Capsule())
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
                HStack(spacing: 6) {
                    ForEach([("auto", Tr.k("eda.auto")), ("kicad", "KiCad"), ("tscircuit", "tscircuit")], id: \.0) { value, label in
                        let on = (edaBackend.isEmpty ? "auto" : edaBackend) == value
                        Button {
                            guard !edaSaving, !on else { return }
                            edaSaving = true; edaError = ""
                            Task {
                                // the choice is shown once the hub has it; a refusal is said, and what the hub holds is read again
                                do {
                                    let _: DEmpty = try await client.call("limits.set", ["key": "eda.backend", "value": value])
                                    edaBackend = value
                                } catch { edaError = error.localizedDescription; await loadEditors() }
                                edaSaving = false
                            }
                        } label: {
                            Text(label)
                                .dmono(12)
                                .foregroundStyle(on ? BackplaneDesign.onAccent : BackplaneDesign.text)
                                .padding(.horizontal, 10)
                                .padding(.vertical, 6)
                                .background(on ? BackplaneDesign.accent : BackplaneDesign.raised, in: RoundedRectangle(cornerRadius: DRadius.pill))
                        }
                        .buttonStyle(.plain)
                        .disabled(edaSaving)
                        .accessibilityIdentifier("settings.eda.\(value)")
                    }
                }
                if !edaError.isEmpty { Text(edaError).dui(12).foregroundStyle(BackplaneDesign.bad).accessibilityIdentifier("settings.eda.error") }
            }
            .id("eda-backend")
            DLine()
            DSettingsRow(title: Tr.t("tscircuit CLI")) {
                Text(tscircuitCli.isEmpty ? "…" : tscircuitCli)
                    .dmono(12)
                    .foregroundStyle(BackplaneDesign.dim)
                    .lineLimit(2)
                    .multilineTextAlignment(.trailing)
            }
        }
        .task(id: client.conn) { if client.conn == .online { await loadEditors() } }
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
            NavigationLink(value: DPage(name: "improvements")) {
                HStack(spacing: 12) {
                    Image(systemName: "lightbulb")
                        .font(.system(size: 14))
                        .foregroundStyle(BackplaneDesign.accent)
                        .frame(width: 28, height: 28)
                        .background(BackplaneDesign.raised, in: RoundedRectangle(cornerRadius: 7))
                    Text(Tr.t("Improvements")).dui(15, weight: .medium).foregroundStyle(BackplaneDesign.text)
                    Spacer()
                    Image(systemName: "chevron.right").font(.system(size: 11, weight: .semibold)).foregroundStyle(BackplaneDesign.faint)
                }
                .padding(.horizontal, 14)
                .padding(.vertical, 12)
                .background(isLit("improvements") ? BackplaneDesign.accent.opacity(0.14) : Color.clear)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityIdentifier("settings.improve")
            .id("improvements")
        }

        DSettingsAdvancedCard(title: Tr.k("mobile.settings.advanced"), count: 2, id: "settings.about.adv", isOpen: $aboutAdvOpen) {
            DSettingsRow(title: Tr.k("bots.tab.status"), subtitle: client.hubDisplayName, highlighted: isLit("diagnostics")) {
                Text(Tr.t(client.conn.rawValue)).dmono(12).foregroundStyle(BackplaneDesign.dim)
            }
            .id("diagnostics")
            DLine()
            DSettingsRow(title: Tr.t("Hubs")) {
                Text(verbatim: streamed("\(client.links.count)")).dmono(12).foregroundStyle(BackplaneDesign.dim)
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
                        .buttonStyle(DButton(danger: true))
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
                    Text(b.name).dui(15, weight: .medium).foregroundStyle(BackplaneDesign.text).lineLimit(2)
                    Spacer()
                    if b.delete {
                        Button(Tr.t("Delete bot"), role: .destructive) { ask = b }
                            .buttonStyle(DButton(danger: true))
                            .accessibilityIdentifier("settings.bot.delete.\(b.id)")
                    }
                }
                if !b.mode.isEmpty {
                    Toggle(isOn: Binding(get: { b.mode == "coordinator" }, set: { on in Task { await client.botMode(b.id, own: on) } })) {
                        Text(Tr.k("bots.mode.do.own")).dui(13).foregroundStyle(BackplaneDesign.dim)
                    }.accessibilityIdentifier("settings.bot.mode.\(b.id)")
                }
                if b.id != bots.last?.id { DLine() }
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
                RoundedRectangle(cornerRadius: 3).fill(BackplaneDesign.raised)
                RoundedRectangle(cornerRadius: 3).fill(tone).frame(width: g.size.width * min(max(bar.used, 0), 100) / 100)
            }
        }.frame(height: compact ? 4 : 6)
        if compact {
            HStack(spacing: 8) {
                Text(bar.name).dmono(11).foregroundStyle(BackplaneDesign.faint)
                fill.frame(maxWidth: 120)
                Text(verbatim: streamed("\(Int(bar.used.rounded()))%")).dmono(11).foregroundStyle(tone)
            }
        } else {
            VStack(alignment: .leading, spacing: 4) {
                // side by side, or the words under the name at a text size where they do not fit
                let name = Text(Tr.t(bar.name)).dmono(11, bold: true).foregroundStyle(BackplaneDesign.dim), words = Text(Tr.t(bar.text)).dmono(11).foregroundStyle(bar.tone == "ok" ? BackplaneDesign.faint : tone)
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
                Text(failureMessage).dui(13).foregroundStyle(BackplaneDesign.bad)
                if grants == nil {
                    Button(Tr.k("gpui.c.kicad.try.again")) { Task { await update() } }
                        .buttonStyle(DButton()).disabled(busy || client.conn != .online)
                }
            }
            if let grants {
                if grants.isEmpty {
                    Text(Tr.k("approval.grants.empty")).dui(14).foregroundStyle(BackplaneDesign.dim)
                }
                ForEach(grants) { grant in
                    DLine()
                    VStack(alignment: .leading, spacing: 5) {
                        Text(grant.tool).dui(15, weight: .semibold)
                        if !grant.context.isEmpty { Text(grant.context).dui(13).foregroundStyle(BackplaneDesign.dim) }
                        if let status = grant.statusLabel { Text(status).dmono(11).foregroundStyle(BackplaneDesign.dim) }
                        if let duration = grant.duration { Text(duration).dmono(11).foregroundStyle(BackplaneDesign.dim) }
                        if grant.status == "active" {
                            HStack(spacing: 8) {
                                Button(streamed(Tr.k(confirming == grant.id ? "approval.grants.confirm" : "approval.grants.revoke"))) {
                                    if confirming == grant.id { Task { await update(revoke: grant.id) } }
                                    else { confirming = grant.id }
                                }.buttonStyle(DButton(danger: true)).disabled(busy || client.conn != .online)
                                if confirming == grant.id {
                                    Button(Tr.k("common.cancel")) { confirming = nil }
                                        .buttonStyle(DButton()).disabled(busy)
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
