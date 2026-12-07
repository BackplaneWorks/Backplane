import SwiftUI

// Settings: a top-level page of groups, each opening its own page (Accounts & Usage, Hubs, Agents, Machines & devices, Notifications, Appearance, Updates,
// Improvements), and a search over every setting's name that opens the page it is on. Every setting of this phone keeps its key (AppSettings) and its
// accessibility id; only where it is drawn moved. Accounts & Usage is the accounts page (DataAccounts.swift) with a bar a limit window.

/// A page under Settings (DPage name); Accounts & Usage and Improvements are pages of their own ("accounts", "improvements").
enum DSettingsPage: String, CaseIterable {
    case permissions = "settings.permissions"
    case hubs = "settings.hubs", agents = "settings.agents", ring = "settings.ring", machines = "settings.machines", notifications = "settings.notifications",
         appearance = "settings.appearance", updates = "settings.updates", browser = "settings.browser"
}

/// One row of the top level: where it goes, its icon, its title, and whether this hub has it.
private struct DSettingsGroup: Identifiable {
    let id: String; let icon: String; let title: String; let page: DPage
}

/// One setting by name, for the search: its words and the page it is on.
private struct DSettingsEntry: Identifiable {
    let title: String; let page: DPage; let group: String
    var id: String { page.name + "/" + title }
}

struct DataSettingsView: View {
    @Bindable var client: DataClient
    @Bindable private var settings = AppSettings.shared
    @State private var query = ""
    @State private var accounts: DAccountsPage?

    private func groups() -> [[DSettingsGroup]] {
        var top: [DSettingsGroup] = []
        if client.has("accounts") { top.append(DSettingsGroup(id: "settings.accounts", icon: "person.2", title: Tr.t("Accounts & Usage"), page: DPage(name: "accounts"))) }
        top.append(DSettingsGroup(id: "settings.hubs", icon: "server.rack", title: Tr.t("Hubs"), page: DPage(name: DSettingsPage.hubs.rawValue)))
        var work: [DSettingsGroup] = []
        if client.has("mcpsettings") || client.has("voice") || client.has("cats") || client.bots.contains(where: { $0.delete }) { work.append(DSettingsGroup(id: "settings.agents", icon: "cpu", title: Tr.t("Agents"), page: DPage(name: DSettingsPage.agents.rawValue))) }
        if client.has("approvalcards") {
            work.append(DSettingsGroup(id: "settings.permissions", icon: "lock.shield", title: Tr.k("approval.grants.head"), page: DPage(name: DSettingsPage.permissions.rawValue)))
        }
        if client.has("ring") { work.append(DSettingsGroup(id: "settings.ring", icon: "waveform.circle", title: Tr.t("Ring"), page: DPage(name: DSettingsPage.ring.rawValue))) }
        if client.has("browserstart") { work.append(DSettingsGroup(id: "settings.browser", icon: "globe", title: Tr.t("Browser"), page: DPage(name: DSettingsPage.browser.rawValue))) }
        if client.has("machines") || client.has("devices") { work.append(DSettingsGroup(id: "settings.machines", icon: "desktopcomputer", title: Tr.t("Machines & devices"), page: DPage(name: DSettingsPage.machines.rawValue))) }
        let phone = [DSettingsGroup(id: "settings.notifications", icon: "bell", title: Tr.t("Notifications"), page: DPage(name: DSettingsPage.notifications.rawValue)),
                     DSettingsGroup(id: "settings.appearance", icon: "textformat", title: Tr.t("Appearance"), page: DPage(name: DSettingsPage.appearance.rawValue))]
        let about = [DSettingsGroup(id: "settings.updates", icon: "arrow.down.circle", title: Tr.t("Updates"), page: DPage(name: DSettingsPage.updates.rawValue)),
                     DSettingsGroup(id: "settings.improve", icon: "lightbulb", title: Tr.t("Improvements"), page: DPage(name: "improvements"))]
        return [top, work, phone, about].filter { !$0.isEmpty }
    }
    /// Every setting by name, on the page it is drawn on.
    private func entries() -> [DSettingsEntry] {
        let g = Dictionary(groups().flatMap { $0 }.map { ($0.page.name, $0.title) }, uniquingKeysWith: { a, _ in a })
        func e(_ t: String, _ p: String) -> DSettingsEntry? { g[p].map { DSettingsEntry(title: t, page: DPage(name: p), group: $0) } }
        let (hubs, agents, machines, notify, look, updates) = (DSettingsPage.hubs.rawValue, DSettingsPage.agents.rawValue, DSettingsPage.machines.rawValue,
                                                               DSettingsPage.notifications.rawValue, DSettingsPage.appearance.rawValue, DSettingsPage.updates.rawValue)
        var all: [DSettingsEntry?] = [
            e(Tr.t("Accounts"), "accounts"), e(Tr.t("Usage"), "accounts"),
            e(Tr.k("approval.grants.head"), DSettingsPage.permissions.rawValue),
            e(Tr.t("Hubs"), hubs), e(Tr.t("Hub"), hubs), e(Tr.t("Add a hub"), hubs), e(Tr.t("Reconnect"), hubs), e(Tr.k("mobile.enterprise.title"), hubs), e(Tr.k("mobile.enterprise.hubs"), hubs),
            e(Tr.t("Alerts on this phone"), notify), e(Tr.t("Alert sound"), notify), e(Tr.t("Haptics"), notify), e(Tr.t("Quiet hours"), notify),
            e(Tr.k("settings.lang"), look), e(Tr.t("Appearance"), look), e(Tr.t("Text size"), look), e(Tr.k("ios.viewerbg"), look),
            e(Tr.t("Updates"), updates), e(Tr.t("Improvements"), "improvements"),
        ]
        if client.has("notifysettings") { all.append(e(Tr.t("Notifications"), notify)) }
        if client.has("ring") {
            let ring = DSettingsPage.ring.rawValue
            all += [e(Tr.t("Ring"), ring), e(Tr.t("Pebble Index ring"), ring), e(Tr.t("Recordings"), ring)]
        }
        if client.has("cats") { all += [e(Tr.t("Your uberbot"), agents), e(Tr.t("Name"), agents), e(Tr.t("Colour"), agents), e(Tr.t("Cat"), agents)] }
        if client.bots.contains(where: { $0.delete }) { all += [e(Tr.k("bots.settings.head"), agents), e(Tr.t("Delete bot"), agents)] }
        if client.has("mcpsettings") { all.append(e(Tr.t("MCP servers"), agents)) }
        if client.has("voice") { all.append(e(Tr.t("Voice"), agents)) }
        if client.has("machines") { all.append(e(Tr.t("Machines"), machines)) }
        if client.has("devices") { all.append(e(Tr.t("Devices"), machines)) }
        if client.has("browserstart") { all += [e(Tr.t("Browser"), DSettingsPage.browser.rawValue), e(Tr.t("Start page"), DSettingsPage.browser.rawValue)] }
        return all.compactMap { $0 }
    }
    private var found: [DSettingsEntry] {
        let q = query.trimmingCharacters(in: .whitespaces)
        return q.isEmpty ? [] : entries().filter { $0.title.localizedCaseInsensitiveContains(q) || $0.group.localizedCaseInsensitiveContains(q) }
    }
    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 18) {
                HStack(spacing: 8) {
                    Image(systemName: "magnifyingglass").font(.system(size: 13)).foregroundStyle(BackplaneDesign.faint)
                    TextField(Tr.t("Search settings"), text: $query).dui(15).textInputAutocapitalization(.never).autocorrectionDisabled().accessibilityIdentifier("settings.search")
                    if !query.isEmpty { Button { query = "" } label: { Image(systemName: "xmark").font(.system(size: 11)).foregroundStyle(BackplaneDesign.faint) }.accessibilityLabel(Tr.t("Clear")) }
                }.padding(.horizontal, 10).frame(height: 40).dbox().dChromeCap()
                if !query.trimmingCharacters(in: .whitespaces).isEmpty {
                    let f = found
                    if f.isEmpty { Text(Tr.t("No matches")).dui(14).foregroundStyle(BackplaneDesign.faint) }
                    VStack(spacing: 0) {
                        ForEach(f) { x in
                            NavigationLink(value: x.page) {
                                HStack { Text(x.title).dui(15).foregroundStyle(BackplaneDesign.text); Spacer(); Text(x.group).dmono(11).foregroundStyle(BackplaneDesign.faint)
                                    Image(systemName: "chevron.right").font(.system(size: 11)).foregroundStyle(BackplaneDesign.faint) }
                                    .padding(.horizontal, 12).frame(minHeight: 44).contentShape(Rectangle())
                            }.buttonStyle(.plain).accessibilityIdentifier("settings.found." + x.id)
                            if x.id != f.last?.id { DLine() }
                        }
                    }.dbox(radius: DRadius.card)
                } else {
                    ForEach(Array(groups().enumerated()), id: \.offset) { _, rows in
                        VStack(spacing: 0) {
                            ForEach(rows) { r in
                                NavigationLink(value: r.page) { row(r) }.buttonStyle(.plain).accessibilityIdentifier(r.id)
                                if r.id != rows.last?.id { DLine().padding(.leading, 52) }
                            }
                        }.dbox(radius: DRadius.card)
                    }
                    let i = Bundle.main.infoDictionary
                    Text(Tr.ios_version(version: i?["CFBundleShortVersionString"] as? String ?? "?", build: i?["CFBundleVersion"] as? String ?? "?")).dmono(11).foregroundStyle(BackplaneDesign.faint)
                        .frame(maxWidth: .infinity)
                }
            }.padding(16)
        }
        .scrollDismissesKeyboard(.immediately)
        .background(BackplaneDesign.background)
        .dataBar(Tr.t("Settings"))
        .task(id: client.conn) { if client.has("accounts") { accounts = try? await client.call("accounts.page") } }
    }
    private func row(_ r: DSettingsGroup) -> some View {
        HStack(spacing: 12) {
            Image(systemName: r.icon).font(.system(size: 14)).foregroundStyle(BackplaneDesign.accent).frame(width: 28, height: 28).background(BackplaneDesign.raised, in: RoundedRectangle(cornerRadius: 8))
            VStack(alignment: .leading, spacing: 4) {
                Text(r.title).dui(15).foregroundStyle(BackplaneDesign.text)
                summary(r)
            }
            Spacer(minLength: 6)
            Image(systemName: "chevron.right").font(.system(size: 11)).foregroundStyle(BackplaneDesign.faint)
        }.padding(.horizontal, 12).padding(.vertical, 10).frame(minHeight: 52).contentShape(Rectangle())
    }
    /// A row's one line of what it holds now: the fullest window of any account, the hub in use, this phone's choices.
    @ViewBuilder private func summary(_ r: DSettingsGroup) -> some View {
        switch r.id {
        case "settings.accounts":
            if let p = accounts {
                let rows = (p.own ?? []) + p.providers.flatMap { $0.accounts }
                let all = p.people.map { $0.flatMap { $0.logins.flatMap { $0.bars } } } ?? rows.flatMap { $0.bars ?? [] }
                if let b = all.max(by: { $0.used < $1.used }) { DUsageBar(bar: b, compact: true) }
                else { Text(Tr.ios_settings_accounts_n(n: p.people?.count ?? rows.count)).dui(12).foregroundStyle(BackplaneDesign.faint) }
            }
        case "settings.hubs":
            Text(client.hubDisplayName + " · " + Tr.t(client.conn.rawValue)).dui(12).foregroundStyle(BackplaneDesign.faint).lineLimit(1)
        case "settings.notifications":
            Text(Tr.t(settings.alerts ? "Alerts on" : "Alerts off")).dui(12).foregroundStyle(BackplaneDesign.faint)
        default: EmptyView()
        }
    }
}

/// Settings, Agents: Bots. This hub's bots the hub offers Delete bot for (`bots.list` rows with `delete`; never the uberbot), each with Delete bot,
/// asked first with the hub's words (`ask`: the bot by name, what goes with it).
struct DataBotsSection: View {
    @Bindable var client: DataClient
    @State private var ask: DBot?
    var body: some View {
        let bots = client.bots.filter { $0.delete }
        VStack(alignment: .leading, spacing: 10) {
            if !bots.isEmpty {
                DHeading(text: Tr.k("bots.settings.head"))
                ForEach(bots) { b in
                    HStack(spacing: 8) {
                        Text(b.name).dmono(13).lineLimit(1)
                        Spacer()
                        Button(Tr.t("Delete bot"), role: .destructive) { ask = b }.buttonStyle(DButton()).accessibilityIdentifier("settings.bot.delete.\(b.id)")
                    }
                }
                DLine()
            }
        }
        .task(id: client.conn) { if client.conn == .online { await client.loadBots() } }
        .botDeleteDialog(client: client, bot: $ask)
    }
}

extension View {
    /// Delete bot's confirm (a long press on a bot row, or Settings' Bots): the hub's words, then `bot.delete`.
    func botDeleteDialog(client: DataClient, bot: Binding<DBot?>) -> some View {
        let a = bot.wrappedValue.map(DBotAsk.of)
        return confirmationDialog(a?.title ?? "", isPresented: Binding(get: { bot.wrappedValue != nil }, set: { if !$0 { bot.wrappedValue = nil } }), titleVisibility: .visible) {
            Button(a?.yes ?? Tr.t("Delete bot"), role: .destructive) { if let b = bot.wrappedValue { Task { await client.botDelete(b.id) } } }
            Button(Tr.t("Cancel"), role: .cancel) {}
        } message: { if let body = a?.body, !body.isEmpty { Text(body) } }
    }
}

/// A page under Settings: the same sections as before, grouped.
struct DataSettingsPageView: View {
    @Bindable var client: DataClient
    let page: DSettingsPage
    @Bindable private var settings = AppSettings.shared
    @State private var forgetKey: String?

    private func onOff(_ title: String, _ on: Binding<Bool>, id: String) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            DHeading(text: title)
            DChoices(options: [(label: Tr.t("On"), value: true), (label: Tr.t("Off"), value: false)], value: on).accessibilityIdentifier(id)
        }
    }
    private var title: String {
        switch page {
        case .permissions: Tr.k("approval.grants.head")
        case .hubs: Tr.t("Hubs")
        case .agents: Tr.t("Agents")
        case .ring: Tr.t("Ring")
        case .machines: Tr.t("Machines & devices")
        case .notifications: Tr.t("Notifications")
        case .appearance: Tr.t("Appearance")
        case .updates: Tr.t("Updates")
        case .browser: Tr.t("Browser")
        }
    }
    var body: some View {
        ScrollViewReader { proxy in
        ScrollView {
            VStack(alignment: .leading, spacing: 14) {
                switch page {
                case .appearance: appearance
                case .notifications: notifications
                case .permissions: DataPermissionsSection(client: client)
                case .hubs: hubs
                case .agents:
                    if client.has("cats") { DataUberSection(client: client); if client.has("mcpsettings") || client.has("voice") { DLine() } }
                    DataBotsSection(client: client)
                    if client.has("mcpsettings") { NavigationLink(value: DPage(name: "mcp")) { Text(Tr.t("MCP servers")) }.buttonStyle(DButton()).accessibilityIdentifier("settings.mcp") }
                    if client.has("voice") { if client.has("mcpsettings") { DLine() }; DataVoiceSection(client: client) }
                case .ring: DataRingSection(client: client)
                case .machines:
                    if let h = client.home {
                        VStack(alignment: .leading, spacing: 6) {
                            DHeading(text: Tr.k("home.machine"))
                            let whereText = h.kind == "local" ? "\(h.name.isEmpty ? "This machine" : h.name) (this machine)" : (h.kind == "boat" ? "\(h.name.isEmpty ? "Cloud VM" : h.name) (Cloud VM)" : (h.name.isEmpty ? "Linked machine" : h.name))
                            Text(client.presence?.whereText ?? whereText).dmono(13)
                            if let away = client.presence != nil ? client.presence?.line() : h.awayLine() {
                                Text(away.text).dmono(11).foregroundStyle(away.isError ? BackplaneDesign.bad : BackplaneDesign.dim)
                            }
                            // the machines' versions, calm or not: here is where a person looks for it
                            if let f = client.fleet?.line() { Text(f.text).dmono(11).foregroundStyle(f.attention ? BackplaneDesign.warn : BackplaneDesign.dim).accessibilityIdentifier("settings.home.fleet") }
                            if client.presenceStale { Text(Tr.k("presence.stale")).dmono(11).foregroundStyle(BackplaneDesign.dim).accessibilityIdentifier("settings.home.stale") }
                            // what may be pressed is what the hub offers on the presence (an older hub: the home's own flag)
                            // and only once: when the Machines rows under this are there and offer the same move (`machine-home`), theirs is the button
                            if client.presence?.offers("move_here") ?? h.canMoveHere, !DataMachinesSection.movesHome(client) {
                                Button(client.presence.map { Tr.presence_act_move_here(bot: $0.name) } ?? Tr.k("home.move.here")) { Task { await client.moveHomeHere() } }
                                    .buttonStyle(DButton(primary: true)).accessibilityIdentifier("settings.home.move")
                            }
                        }
                        DLine()
                    }
                    if client.has("machines") { DataMachinesSection(client: client) }
                    if client.has("devices") { if client.has("machines") { DLine() }; DataDevicesSection(client: client) }
                case .updates: DataUpdateSection(client: client)
                case .browser: DataBrowserStartSection(client: client)
                }
            }.padding(16).frame(maxWidth: .infinity, alignment: .leading)
        }
        #if DEBUG
        .onChange(of: client.notify.status != nil) { _, ready in
            guard ready, page == .notifications else { return }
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
        .background(BackplaneDesign.background)
        .dataBar(title)
        .refreshable { if page == .ring { await client.ring.load() } }
        .confirmationDialog(Tr.ios_hub_forget_ask(hub: forgetKey ?? Tr.t("this hub")), isPresented: Binding(get: { forgetKey != nil }, set: { if !$0 { forgetKey = nil } }), titleVisibility: .visible) {
            Button(Tr.t("Forget"), role: .destructive) { if let k = forgetKey { client.forgetHub(k) }; forgetKey = nil }
        } message: { Text(Tr.t("This phone's saved copy of its threads is removed. Pair again to come back.")) }
    }
    @ViewBuilder private var appearance: some View {
        DHeading(text: Tr.k("settings.lang"))
        DChoices(options: [(label: Tr.k("settings.lang.auto"), value: "auto"), (label: Tr.k("settings.lang.en"), value: "en"), (label: Tr.k("settings.lang.ja"), value: "ja"), (label: Tr.k("settings.lang.es"), value: "es")], value: $settings.lang).accessibilityIdentifier("settings.lang")
        Text(Tr.k("settings.lang.note")).dui(13).foregroundStyle(BackplaneDesign.dim)
        DHeading(text: Tr.t("Appearance"))
        DChoices(options: [(label: Tr.t("System"), value: "system"), (label: Tr.t("Light"), value: "light"), (label: Tr.t("Dark"), value: "dark")], value: $settings.appearance)
        DHeading(text: Tr.t("Text size"))
        let useSystemSize = Binding<Bool>(get: { settings.textSize == "system" }, set: { on in settings.textSize = on ? "system" : "m" })
        let stepIdx = Binding<Double>(
            get: { Double(AppSettings.textSteps.firstIndex(where: { $0.tag == settings.textSize }) ?? 2) },
            set: { v in
                let i = max(0, min(AppSettings.textSteps.count - 1, Int(v.rounded())))
                settings.textSize = AppSettings.textSteps[i].tag
            }
        )
        VStack(alignment: .leading, spacing: 12) {
            Toggle(isOn: useSystemSize) {
                Text(Tr.t("System")).dui(15).foregroundStyle(BackplaneDesign.text)
            }
            .toggleStyle(.switch)
            .tint(BackplaneDesign.accent)
            if settings.textSize != "system" {
                HStack(spacing: 12) {
                    Text(verbatim: "A").font(.system(size: 12, weight: .medium)).foregroundStyle(BackplaneDesign.dim)
                    Slider(value: stepIdx, in: 0...Double(AppSettings.textSteps.count - 1), step: 1)
                        .tint(BackplaneDesign.accent)
                    Text(verbatim: "A").font(.system(size: 20, weight: .medium)).foregroundStyle(BackplaneDesign.dim)
                }
            }
        }
        .accessibilityIdentifier("settings.textsize")
        DLine()
        DataViewerBackgroundSection(settings: settings)
    }
    @ViewBuilder private var notifications: some View {
        DHeading(text: Tr.k("push.ui.scope.phone"))
        Toggle(isOn: $settings.alerts) {
            Text(Tr.t("Alerts on this phone")).dui(15).foregroundStyle(BackplaneDesign.text)
        }
        .toggleStyle(.switch)
        .tint(BackplaneDesign.accent)
        .accessibilityIdentifier("settings.alerts")
        .onChange(of: settings.alerts) { _, on in Task { if on { await client.enablePush(ask: true) }; await client.pushMute(); if client.has("notifysettings") { await client.notify.load() } } }
        if settings.alerts {
            Toggle(isOn: $settings.alertSound) {
                Text(Tr.t("Alert sound")).dui(15).foregroundStyle(BackplaneDesign.text)
            }
            .toggleStyle(.switch)
            .tint(BackplaneDesign.accent)
            .accessibilityIdentifier("settings.sound")
        }
        Toggle(isOn: $settings.haptics) {
            Text(Tr.t("Haptics")).dui(15).foregroundStyle(BackplaneDesign.text)
        }
        .toggleStyle(.switch)
        .tint(BackplaneDesign.accent)
        .accessibilityIdentifier("settings.haptics")
        Text(Tr.k("push.ui.scope.phone.note")).dui(12).foregroundStyle(BackplaneDesign.dim).fixedSize(horizontal: false, vertical: true)
        // an older hub has no Notifications page: its quiet hours and urgent switch are drawn here
        if client.has("push") && !client.has("notifysettings") { DLine(); DataQuietSection(client: client) }
        if client.has("notifysettings") {
            DLine()
            DHeading(text: Tr.k("push.ui.scope.all"))
            DataNotifySection(client: client)
        }
    }
    @ViewBuilder private var hubs: some View {
        let keys = client.links.compactMap { Pairing.key($0) }
        ForEach(keys.indices, id: \.self) { i in
            let k = keys[i]
            // the hub connected to now: the one in use, or the home hub while that one cannot be reached
            let on = k == client.usingKey
            HStack(spacing: 8) {
                Text(client.hubLabel(k)).dmono(13).lineLimit(1)
                if k == client.homeKey { Text(Tr.t("Home")).dmono(11).foregroundStyle(BackplaneDesign.dim).accessibilityIdentifier("settings.hub.home.\(k)") }
                Spacer()
                // its state as the app's small pill, on the address's line
                if on { DStatusPill(pill: HomePill(label: client.conn.rawValue, tone: client.conn == .online ? "ok" : client.conn == .connecting ? "wait" : "bad",
                                                   symbol: client.conn == .online ? "checkmark" : client.conn == .connecting ? "clock" : "xmark")).accessibilityIdentifier("settings.hub.state.\(k)") }
                else if i == 0, client.onHome { Text(Tr.t("Cannot be reached")).dmono(11).foregroundStyle(BackplaneDesign.dim) }
                else if i > 0 { Button(Tr.t("Use")) { client.useHub(k) }.buttonStyle(DButton()).accessibilityIdentifier("settings.hub.use.\(k)") }
                Button(Tr.t("Forget")) { forgetKey = k }.buttonStyle(DButton(danger: true)).accessibilityIdentifier("settings.hub.forget.\(k)")
            }
        }
        if client.links.isEmpty { Text(Tr.t("Not paired")).dui(15) }
        if !client.failure.isEmpty, client.conn != .online { Text(Tr.t(client.failure)).dmono(11).foregroundStyle(BackplaneDesign.dim) }
        HStack(spacing: 6) {
            Button(Tr.t("Reconnect")) { client.connect() }.buttonStyle(DButton())
            Button(Tr.t("Add a hub")) { client.pairingError = ""; client.adding = true }.buttonStyle(DButton()).accessibilityIdentifier("settings.hub.add")
        }
        NavigationLink(value: DPage(name: "hub")) { Text(Tr.t("Hub")) }.buttonStyle(DButton()).accessibilityIdentifier("settings.hub")
        DLine()
        EnterpriseAccountView(client: client)
    }
}

/// A limit window as a bar: its name, the share used filled in its tone, and the hub's words (used, when it resets). `compact`: one line, for the Settings row.
struct DUsageBar: View {
    let bar: DAccBar
    var compact = false
    var body: some View {
        let tone = dTone(bar.tone)
        let fill = GeometryReader { g in
            ZStack(alignment: .leading) {
                Rectangle().fill(BackplaneDesign.raised)
                Rectangle().fill(tone).frame(width: g.size.width * min(max(bar.used, 0), 100) / 100)
            }
        }.frame(height: compact ? 4 : 6).overlay(Rectangle().strokeBorder(BackplaneDesign.line, lineWidth: compact ? 0 : 1))
        if compact {
            HStack(spacing: 8) { Text(bar.name).dmono(11).foregroundStyle(BackplaneDesign.faint); fill.frame(maxWidth: 120); Text(verbatim: "\(Int(bar.used.rounded()))%").dmono(11).foregroundStyle(tone) }
        } else {
            VStack(alignment: .leading, spacing: 4) {
                HStack { Text(bar.name).dmono(11, bold: true).foregroundStyle(BackplaneDesign.dim); Spacer(); Text(Tr.t(bar.text)).dmono(11).foregroundStyle(bar.tone == "ok" ? BackplaneDesign.faint : tone).lineLimit(1) }
                fill
            }.accessibilityElement(children: .combine)
        }
    }
}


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
        VStack(alignment: .leading, spacing: 12) {
            Text(Tr.k("approval.grants.note")).dui(14).foregroundStyle(BackplaneDesign.dim)
            if let failureMessage {
                Text(failureMessage).dui(14).foregroundStyle(BackplaneDesign.bad)
                if grants == nil {
                    Button(Tr.k("gpui.c.kicad.try.again")) { Task { await update() } }
                        .buttonStyle(DButton(compact: true)).disabled(busy || client.conn != .online)
                }
            }
            if let grants {
                if grants.isEmpty {
                    Text(Tr.k("approval.grants.empty")).dui(14)
                }
                ForEach(grants) { grant in
                    DLine()
                    VStack(alignment: .leading, spacing: 5) {
                        Text(grant.tool).dui(15, weight: .semibold)
                        if !grant.context.isEmpty { Text(grant.context).dui(14) }
                        if let status = grant.statusLabel { Text(status).dui(13).foregroundStyle(BackplaneDesign.dim) }
                        if let duration = grant.duration { Text(duration).dui(13).foregroundStyle(BackplaneDesign.dim) }
                        if grant.status == "active" {
                            HStack {
                                Button(Tr.k(confirming == grant.id ? "approval.grants.confirm" : "approval.grants.revoke")) {
                                    if confirming == grant.id { Task { await update(revoke: grant.id) } }
                                    else { confirming = grant.id }
                                }.buttonStyle(DButton(compact: true)).disabled(busy || client.conn != .online)
                                if confirming == grant.id {
                                    Button(Tr.k("common.cancel")) { confirming = nil }
                                        .buttonStyle(DButton(compact: true)).disabled(busy)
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
