import Combine
import GameController
import SwiftUI
import UIKit
import UIKit.UIGestureRecognizerSubclass
import PhotosUI
import UniformTypeIdentifiers
import WidgetKit

// The phone app's screens for data/1 (docs/PHONE-DATA.md): native SwiftUI over typed values from DataClient, drawn as the desktop draws them (DataStyle.swift):
// one list of projects and threads, one thread with its runs folded and the composer under it, this phone's settings. The same screens as the Android app's DataViews.kt.

struct DPage: Hashable { var name: String }

// Keep the clock local to the visible chip, even while the rest of the thread is idle.
private struct ComposerModelLabel: View {
    let label: String
    let resetAt: Int
    var short = false
    @State private var now = Int(Date().timeIntervalSince1970)

    private func name(_ model: Substring, _ use: String) -> some View {
        HStack(spacing: 5) {
            Text(String(model)).dui(13, weight: .medium)
            Text(use).dmono(11).foregroundStyle(BackplaneDesign.dim).layoutPriority(1)
        }
    }

    var body: some View {
        Group {
            if let reset = DThread.chipResetTime(at: resetAt, now: now),
               let separator = label.range(of: " · ", options: .backwards) {
                // one line: the name and what is used, and when that starts again where there is room to say it
                ViewThatFits(in: .horizontal) {
                    if !short { name(label[..<separator.lowerBound], "\(label[separator.upperBound...]) · \(reset)") }
                    name(label[..<separator.lowerBound], String(label[separator.upperBound...]))
                }
                .accessibilityElement(children: .ignore)
                .accessibilityLabel(streamed(Tr.ios_model_label(model: "\(label) · \(Tr.gpui_combo_resets(when: reset))")))
            } else {
                Text(label).dui(13, weight: .medium).accessibilityLabel(streamed(Tr.ios_model_label(model: label)))
            }
        }
        .foregroundStyle(BackplaneDesign.text).lineLimit(1)
        .task(id: resetAt) {
            now = Int(Date().timeIntervalSince1970)
            while resetAt > now {
                do { try await Task.sleep(for: .seconds((resetAt - now - 1) % 60 + 1)) }
                catch { return }
                now = Int(Date().timeIntervalSince1970)
            }
        }
    }
}

struct DataRoot: View {
    @Bindable var client: DataClient
    @Bindable private var settings = AppSettings.shared
    @Environment(\.scenePhase) private var phase
    @Environment(\.isSceneCaptured) private var captured
    @State private var path: NavigationPath
    @State private var demoMode = false
    @State private var enterprise = false
    @State private var deck = DuoDeck()
    /// What the sidebar opens takes the place of what is open beside it.
    private var sidePath: Binding<NavigationPath> {
        Binding(get: { NavigationPath() }, set: { p in guard !p.isEmpty else { return }; path = p; deck.closeDrawer() })
    }

    init(client: DataClient) {
        self.client = client
        var initialPath = NavigationPath()
        #if DEBUG
        let hasOverride = !(ProcessInfo.processInfo.environment["BACKPLANE_SELECT"] ?? "").isEmpty
        #else
        let hasOverride = false
        #endif
        if !hasOverride, let restored = client.consumeRestoredThread(), !restored.isEmpty {
            initialPath.append(restored)
        }
        _path = State(initialValue: initialPath)
    }

    private var rootContent: AnyView {
        AnyView(Group {
            if demoMode && (client.links.isEmpty || client.needsRepair) {
                DemoWorkspaceView { demoMode = false }
            } else if client.links.isEmpty || client.needsRepair {
                NavigationStack {
                    PairView(link: "", status: client.pairingError, repair: client.needsRepair, onDemo: { demoMode = true }, onEnterprise: { enterprise = true }) { client.pair($0) }
                        .sheet(isPresented: $enterprise) { EnterpriseSheet(client: client) }
                        .safeAreaInset(edge: .bottom) {
                            // refused or not, a paired phone can still look at the hub
                            if !client.links.isEmpty {
                                VStack(alignment: .leading, spacing: 6) {
                                    NavigationLink { DataHubView(client: client) } label: { Text(Tr.t("Hub")) }.buttonStyle(DButton()).accessibilityIdentifier("repair.hub")
                                    // revoked here: the other paired hubs are one tap away
                                    ForEach(client.links.dropFirst().compactMap { Pairing.key($0) }, id: \.self) { k in
                                        Button(streamed(Tr.ios_hub_use(hub: k))) { client.useHub(k) }.buttonStyle(DButton()).accessibilityIdentifier("repair.use.\(k)")
                                    }
                                }.padding(12)
                            }
                        }
                }
            } else {
                DuoWorkspace(client: client, deck: deck) {
                    NavigationStack(path: sidePath) { DataThreadsView(client: client, path: sidePath, role: .sidebar) }
                } main: {
                    NavigationStack(path: $path) { DataThreadsView(client: client, path: $path, role: deck.wide ? .detail : .stack) }
                } rail: {
                    NavigationStack(path: sidePath) { DataThreadsView(client: client, path: sidePath, role: .rail) }
                }
                    .onChange(of: path.count, initial: true) { _, n in deck.depth = n }
                    .sheet(isPresented: $client.adding) {
                        NavigationStack {
                            PairView(link: "", status: client.pairingError, adding: true, onEnterprise: { enterprise = true }) { client.pair($0) }
                                .sheet(isPresented: $enterprise) { EnterpriseSheet(client: client) }
                                .toolbar { ToolbarItem(placement: .cancellationAction) { Button(Tr.t("Cancel")) { client.adding = false; client.pairingError = "" }.accessibilityIdentifier("pair.cancel") } }
                        }
                    }
                    .sheet(isPresented: Binding(get: { client.migrationOpen && client.migration.card != nil }, set: { client.migrationOpen = $0 })) { DataMigrationCard(client: client) }
            }
        }
        .overlay { if let l = client.askLink { AskPairView(client: client, link: l) } }
        .tint(BackplaneDesign.accent)
        .preferredColorScheme(settings.colorScheme)
        .modifier(TextSizeModifier(size: settings.dynamicType))
        // the app's language (Settings, Language), for SwiftUI's own controls and dates too; a change draws everything again at once
        .environment(\.locale, Tr.locale)
        .environment(\.backplaneLanguage, Tr.lang)
        .task {
            #if targetEnvironment(simulator)
            if ProcessInfo.processInfo.environment["BP_STACK_CHECK"] == "1" {
                Task { @MainActor in
                    while !Task.isCancelled {
                        try? await Task.sleep(for: .milliseconds(500))
                        guard UIApplication.shared.applicationState == .active else { continue }
                        NSLog("BP stack ready %@", client.links.isEmpty ? "fresh" : "paired")
                    }
                }
            }
            #endif
            if !client.links.isEmpty, client.conn == .offline { client.connect() }
            #if DEBUG
            // a check without hands: BACKPLANE_SELECT opens a thread, or a page by @name
            if let t = ProcessInfo.processInfo.environment["BACKPLANE_SELECT"], !t.isEmpty { if t.hasPrefix("@") { path.append(DPage(name: String(t.dropFirst()))) } else if t.hasPrefix("viewer:") { let id = String(t.dropFirst(7)); path.append(id); path.append(DViewerRoute(id: id)) } else { path.append(t) } }
            // a link as if opened from outside, through the same route as onOpenURL: a simulator cannot answer iOS's own "Open in …?" before it
            if let s = ProcessInfo.processInfo.environment["BACKPLANE_OPEN_URL"], let u = URL(string: s) { try? await Task.sleep(for: .seconds(1)); route(u) }
            // a Focus starting ("hide,urgent,voice,project=<title>") or ending ("off"), through the intent iOS itself runs: a simulator's Settings has no Focus page
            if let f = ProcessInfo.processInfo.environment["BACKPLANE_FOCUS"] {
                try? await Task.sleep(for: .seconds(2))
                let on = f.split(separator: ",").map(String.init), i = BackplaneFocusFilterIntent()
                i.streamerMode = on.contains("hide"); i.urgentOnly = on.contains("urgent"); i.voiceFirst = on.contains("voice")
                i.projects = (try? await ProjectQuery().suggestedEntities())?.filter { on.contains("project=" + $0.title) }
                _ = try? await i.perform()
            }
            // what widgets remember of each computer, made N seconds older, to see their age shown while no computer answers
            if let s = ProcessInfo.processInfo.environment["BACKPLANE_GLANCE_AGE"].flatMap(Int.init) {
                for h in SurfaceVault.share.hubs { if var g = SurfaceVault.remembered(h.key) { g.at = Int(Date.now.timeIntervalSince1970) - s; SurfaceVault.remember(h.key, g) } }
                WidgetCenter.shared.reloadAllTimelines()
            }
            // the Enterprise account without hands (scripts/mobile/ios-enterprise-journey.sh): "<server> <token> [sheet|connect]" signs in with the token,
            // loads the Cloud Hubs, then opens the account's sheet or connects to the first hub that is online (waking a stopped one first)
            if let e = ProcessInfo.processInfo.environment["BACKPLANE_ENTERPRISE"] { await enterpriseJourney(e.split(separator: " ").map(String.init)) }
            #endif
        }
        .task(id: "\(client.usingKey)-\(client.streamer)-\(client.conn.rawValue)") {
            client.restoreStreamerNames()
            await client.loadStreamerNames()
        }
        .onChange(of: captured, initial: true) { _, active in
            if active && !client.streamer { client.setStreamer(true) }
        }
        .overlay {
            if client.streamer && phase != .active {
                Color(uiColor: .systemBackground).ignoresSafeArea()
                    .overlay { Image(systemName: "lock.fill").font(.largeTitle).foregroundStyle(BackplaneDesign.warn) }
            }
        }
        .onChange(of: phase) { _, p in
            #if targetEnvironment(simulator)
            if p == .background, ProcessInfo.processInfo.environment["BP_STACK_CHECK"] == "1" {
                NSLog("BP stack background")
            }
            #endif
            if p == .background { client.setForeground(false); client.backgroundFlush(); client.terms.pause(); client.voice.background(true) }
            if p == .inactive { client.setForeground(false); client.backgroundFlush() }
            if p == .active { client.setForeground(true); client.terms.resume(); client.foreground(); client.voice.background(false) }
        }
        .fullScreenCover(item: Binding(get: { client.terms.fullscreen }, set: { client.terms.fullscreen = $0 })) { route in TermFullView(client: client, route: route).id(route.key) }
        )
    }

    var body: some View {
        rootContent
        .onChange(of: client.pendingThread, initial: true) { _, id in if let id { path.append(id); client.pendingThread = nil } }
        .onChange(of: client.linkTarget) { _, t in if let t { follow(t); client.linkTarget = nil } }
        .safeAreaInset(edge: .top, spacing: 0) { if !client.streamer { DLinkNote(client: client) } }
        .modifier(DFolderAskAlert(client: client))
        .onOpenURL { route($0) }
        .modifier(SurfaceRoot(client: client, path: $path, route: route))
        // the telemetry notice's Settings link: Settings over what is open
        .onChange(of: client.openSettings) { _, v in if v { path.append(DPage(name: "settings")); client.openSettings = false } }
        .onChange(of: client.openAccounts, initial: true) { _, v in if v { path.append(DPage(name: "settings")); path.append(DPage(name: "accounts")); client.openAccounts = false } }
        .onChange(of: client.pushThread, initial: true) { _, t in if !t.isEmpty { var p = NavigationPath(); p.append(t); path = p; client.pushThread = "" } }
        // an alert that a sign-in expired: Settings, Accounts, that account, its sign-in started
        .onChange(of: client.pushAccount, initial: true) { _, a in if !a.isEmpty { var p = NavigationPath(); p.append(DPage(name: "settings")); p.append(DPage(name: "accounts")); p.append(DAccountRoute(id: a, start: true)); path = p; client.pushAccount = "" } }
        // a newly paired (or forgotten) hub starts again on the list
        .onChange(of: client.links.isEmpty) { _, _ in path = NavigationPath() }
        .onChange(of: client.link) { _, _ in path = NavigationPath() }
        // Follow a notification after the hub switch has reset the old navigation stack.
        .onChange(of: client.pushTarget, initial: true) { _, _ in followPush() }
        .onChange(of: client.features) { _, _ in followPush() }
        .onChange(of: client.deletedOpenThread, initial: true) { _, tid in
            if !tid.isEmpty {
                path = NavigationPath()
                client.deletedOpenThread = ""
            }
        }
        .onChange(of: client.restoredThreadId) { _, tid in
            if path.isEmpty, let tid, !tid.isEmpty, let restored = client.consumeRestoredThread(), !restored.isEmpty {
                path.append(restored)
            }
        }
    }

    private func followPush() {
        guard let target = client.pushTarget else { return }
        var p = NavigationPath()
        client.pendingAsk = ""
        if !target.account.isEmpty || !target.settings.isEmpty {
            p.append(DPage(name: "settings"))
            if !target.account.isEmpty || target.settings == "accounts" {
                p.append(DPage(name: "accounts"))
                if !target.account.isEmpty { p.append(DAccountRoute(id: target.account, start: true)) }
            } else if let page = DSettingsPage(rawValue: "settings." + target.settings) {
                p.append(DPage(name: page.rawValue))
            }
        } else if !target.room.isEmpty {
            if Swarm.opensBoard(swarm: false, room: target.room, known: client.swarms) {
                let name = client.swarms.first(where: { $0.id == target.room })?.name ?? ""
                p.append(DSwarmRoute(id: target.room, name: name))
            } else if let u = URL(string: "backplane://room/" + target.room) {
                client.openLink(u, thread: "")
            }
        } else if !target.thread.isEmpty {
            p.append(target.thread)
            if !target.sub.isEmpty {
                if client.features.isEmpty { path = p; return }
                if client.has("subview") { p.append(DSubRoute(thread: target.thread, key: target.sub)) }
            }
            client.pendingAsk = target.ask
        }
        client.pushTarget = nil
        path = p
    }

    /// A link the hub resolved: its screen, inside the app. A thread or file is pushed over what is open; a project is the list at its group; a room is its page.
    private func follow(_ t: DLinkTarget) {
        switch t.kind {
        case .thread: path.append(t.id)
        case .file:
            let route = DViewerRoute(id: t.id, file: t.path, line: t.line)
            // beside the thread the link is in, where there is room for both
            if deck.wide, deck.selected == t.id { deck.show(route) } else { path.append(route) }
        case .project:
            // the project's page in the place of what is open, in one change of the path: emptied here and pushed onto by the list after it (two
            // changes in a row), the page came up empty when a thread was open (Open on a `%project` pill's card)
            var p = NavigationPath()
            if !path.isEmpty || deck.wide, let route = client.projectRoute(t.id) {
                p.append(route); client.focusProjectPaged = true
            }
            path = p; client.focusProject = t.id
        case .settings:
            path.append(DPage(name: "settings"))
            if t.id == "accounts" { path.append(DPage(name: "accounts")) }
            else if t.id == "ring" { path.append(DPage(name: DSettingsPage.ring.rawValue)) }
        case .room:
            // a swarm's room opens its board (the room list holds no swarm): as the hub says, or as the swarm list here knows it
            if Swarm.opensBoard(swarm: t.swarm, room: t.id, known: client.swarms) { path.append(DSwarmRoute(id: t.id, name: t.name)); return }
            Task {
                if !client.rooms.contains(where: { $0.id == t.id }) { await client.loadBots() }
                if let r = client.rooms.first(where: { $0.id == t.id }) { path.append(r) } else { client.say("That room is not on this hub.") }
            }
        }
    }

    /// This app's links, its one handler: backplane://thread/<id> opens that thread, backplane://account/<id> that account's sign-in; any other (a pairing link) asks first (DataClient.opened).
    #if DEBUG
    private func enterpriseJourney(_ a: [String]) async {
        guard a.count >= 2 else { return }
        let ep = EnterprisePush.shared
        let problem = await ep.signIn(urlString: a[0], token: a[1])
        NSLog("BPENT signin %@ email=%@", problem ?? "ok", ep.accountEmail)
        guard problem == nil else { return }
        client.refreshCloudLinks()
        await ep.refreshHubs()
        NSLog("BPENT hubs %@ %@", ep.hubs.map { "\($0.name)=\(EnterpriseLogic.status($0).rawValue)" }.joined(separator: ","), ep.hubsError)
        let what = a.count > 2 ? a[2] : ""
        if what == "sheet" { enterprise = true }
        guard what == "connect" else { return }
        if let h = ep.hubs.first(where: EnterpriseLogic.canWake), !ep.hubs.contains(where: EnterpriseLogic.canConnect) {
            NSLog("BPENT wake %@", h.name)
            await ep.wake(h.id)
            for _ in 0..<60 where !ep.hubs.contains(where: EnterpriseLogic.canConnect) { try? await Task.sleep(for: .seconds(2)) }
        }
        guard let h = ep.hubs.first(where: EnterpriseLogic.canConnect) else { NSLog("BPENT connect none online %@", ep.hubsError); return }
        client.connectCloud(h.id)
        NSLog("BPENT connect %@ key=%@", h.name, client.usingKey)
        for _ in 0..<40 where client.conn != .online { try? await Task.sleep(for: .milliseconds(500)) }
        NSLog("BPENT conn %@ threads=%d %@", client.conn.rawValue, client.threads.count, client.failure)
    }
    #endif
    private func route(_ url: URL) {
        if url.isFileURL { take(url); return }
        guard url.scheme == "backplane" || url.scheme == AppIdentity.scheme else { return }
        if let r = SurfaceRoute(url) { SurfaceCenter.shared.wanted = r; return }
        // (a thread link from outside: the hub says which thread it is, so `desktop~t9` and a link id both open the one on that machine)
        if url.host == "island" {
            let fields = URLComponents(url: url, resolvingAgainstBaseURL: false)?.queryItems ?? []
            func field(_ name: String) -> String { fields.first { $0.name == name }?.value ?? "" }
            let hub = field("hub")
            guard client.links.contains(where: { Pairing.key($0) == hub }) else { return }
            client.openPush(thread: field("thread"), ask: field("ask"), hub: hub)
            return
        }
        if url.host == "thread" {
            let parsed = PushTarget.parse(url: url.absoluteString)
            if !parsed.thread.isEmpty && !parsed.thread.contains("~") && (!parsed.ask.isEmpty || !parsed.sub.isEmpty) {
                client.openPush(parsed)
            } else {
                client.openLink(url, thread: "")
            }
        }
        else if url.host == "room" { client.openLink(url, thread: "") }
        else if url.host == "google" { return }   // the end of a Google sign-in (GoogleLoop): not a pairing link
        else if url.host == "account" { if let id = url.pathComponents.dropFirst().first { client.pushAccount = id } }
        else if url.host == "settings" {
            let sub = url.pathComponents.dropFirst().first
            if sub == "accounts" { client.openAccounts = true }
            else if let sub { client.openPush(PushTarget(settings: sub)) }
            else { client.openSettings = true }
        }
        else { client.opened(url) }
    }
    // a picture or video from another app (Open in / Share, Files): a copy in the app's Inbox, or a file it may read for a moment
    private func take(_ url: URL) {
        let scoped = url.startAccessingSecurityScopedResource()
        defer { if scoped { url.stopAccessingSecurityScopedResource() } }
        if VideoMedia.isVideo(url: url) {
            guard let staged = try? VideoMedia.stageTemporaryCopy(from: url) else { return }
            if url.path.contains("/Inbox/") { try? FileManager.default.removeItem(at: url) }
            client.incomingFiles.append(staged)
            Task { try? await Task.sleep(for: .milliseconds(600)); if !client.incomingFiles.isEmpty { client.say("Picture ready: open a thread to send it.") } }
            return
        }
        guard let d = try? Data(contentsOf: url), UIImage(data: d) != nil else { return }
        if url.path.contains("/Inbox/") { try? FileManager.default.removeItem(at: url) }
        client.incomingImages.append(d)
        // no thread open took it: it waits for the next one
        Task { try? await Task.sleep(for: .milliseconds(600)); if !client.incomingImages.isEmpty { client.say("Picture ready: open a thread to send it.") } }
    }
}

// MARK: threads

/// What a chat's bar does in the list it was opened from.
struct ThreadHome {
    /// The uberbot's New: a thread, a project or a chat.
    let newMenu: () -> AnyView
    /// New thread in this project.
    let newThread: (String) -> Void
    /// The list at what waits for the person, and how many that are.
    let focus: () -> Void
    let waiting: Int
}

struct DataThreadsView: View {
    @Bindable var client: DataClient
    @Binding var path: NavigationPath
    /// The whole list on one column; the list beside an open page; the sidebar's slim form, icons alone; or the page column itself, which opens its
    /// pages and shows a welcome until then.
    @Environment(\.barEdge) private var barEdge
    enum Role { case stack, sidebar, rail, detail }
    var role = Role.stack
    @Environment(DuoDeck.self) private var deck: DuoDeck?
    private var selected: String { deck?.selected ?? "" }
    /// A row's ground: lit in the sidebar while its page is the one open beside it.
    private func openRow(_ page: String, _ fill: Color) -> DuoOpenRow { DuoOpenRow(open: role == .sidebar && !page.isEmpty && page == selected, fill: fill) }
    @State private var addingProject = false
    @State private var newThread: String?       // a project id
    @State private var pickNew: DProject?       // a project on more than one machine: where the new thread starts
    @State private var query = ""
    @State private var renaming: DThread?
    @State private var deleting: DThread?
    @State private var projectMenu: DProject?
    @State private var botDelete: DBot?
    @State private var roomDelete: DRoom?
    @State private var renamingProject: DProject?
    @State private var badgeProject: DProject?
    @State private var projectTitle = ""
    @State private var shut = Set(UserDefaults.standard.stringArray(forKey: "data.projects.shut") ?? [])
    @State private var renamingGroup: String?
    @State private var newGroupFor: String?     // a project key: New group… asks the group's name
    @State private var groupTitle = ""
    @State private var workAll: Set<String> = [] // the bots whose "n more" was pressed
    @State private var treeOpen = Set(UserDefaults.standard.stringArray(forKey: "data.tree.open") ?? []) // parents whose subthreads show
    @State private var flash = ""   // the project a link just opened

    @State private var newSwarm: String?        // a project id: the New swarm sheet
    // Optimistic local overrides for stacked pane folds (`pane-fold`), cleared when hub `sideTabs` refreshes.
    @State private var paneOpenLocal: [String: Bool] = [:]
    @State private var scrollToPane = ""
    // the top bar's crew switcher (crewPill): open, and what a press in it does once it has slid away (a page, New bot)
    @State private var crewSheet = false
    @State private var crewAfter: (() -> Void)?
    @State private var searching = false
    @FocusState private var searchFocus: Bool
    @Environment(\.dynamicTypeSize) private var typeSize
    @Environment(\.duoDense) private var duoDense
    private var dense: Bool { duoDense && !typeSize.isAccessibilitySize }
    /// Where a project's threads begin, under its name.
    private var threadIndent: CGFloat { dense ? 30 : 66 }
    @State private var execFocusEnabled = false
    @State private var execFocusPending = 0
    private var sectioned: Bool { client.has("sections") && !client.sections.isEmpty }
    private var showBanner: Bool {
        if !client.hasCachedSidebar && !client.failure.isEmpty { return true }
        guard client.restartLine != .none else { return false }
        if case .note = client.restartLine { return true }
        return !client.hasCachedSidebar || (client.conn == .offline && client.hasAttemptedConnect)
    }
    private var showReconnectingPill: Bool {
        !showBanner && client.conn != .online && client.hasCachedSidebar
    }
    @ViewBuilder private var sidebarConnStatus: some View {
        if showBanner && client.hasCachedSidebar {
            Button { client.connect() } label: {
                Image(systemName: client.conn == .offline ? "wifi.slash" : "arrow.triangle.2.circlepath")
                    .font(.system(size: 13, weight: .semibold))
                    .foregroundStyle(client.conn == .offline ? BackplaneDesign.bad : BackplaneDesign.warn)
            }
            .accessibilityLabel(streamed(Tr.t(client.conn == .offline ? "Retry" : "Connecting")))
            .accessibilityIdentifier("data.conn.status")
        }
    }
    private var bub: DBot? { client.bots.first { $0.uber && !$0.thread.isEmpty } }
    private var needsRowIds: Set<String> { Set(client.sections.first { $0.id == "needs" }?.rows.map(\.id) ?? []) }
    private func botThread(_ b: DBot) -> DThread? { client.threads.first { $0.id == b.thread } }
    private func botNeeds(_ b: DBot) -> Bool {
        let th = botThread(b)
        return Home.botNeedsAttention(threadId: b.thread, threadState: th?.state, waiting: th?.waiting ?? 0, threadStatus: th?.status ?? "", needsRowIds: needsRowIds)
    }
    private func botStatusInfo(_ b: DBot) -> (word: String, tone: String) {
        let th = botThread(b)
        // the hub's one word for the row (working during a move, asleep or unreachable while its home does not answer): the presence line's own word
        return Home.botStatus(note: b.note, threadId: b.thread, threadState: th?.state, waiting: th?.waiting ?? 0, threadStatus: th?.status ?? "", needsRowIds: needsRowIds, uber: b.uber)
    }
    private func botToneColor(_ tone: String) -> Color {
        switch tone {
        case "bad": return BackplaneDesign.bad
        case "run": return BackplaneDesign.accent
        default: return BackplaneDesign.faint
        }
    }
    private var inboxSections: [DSection] { client.sections.filter { Home.tab(section: $0.id, kind: $0.kind, tab: $0.tab) == .inbox } }
    private var benchSections: [DSection] { client.sections.filter { Home.showsInBench(section: $0.id, kind: $0.kind, tab: $0.tab, rowsEmpty: $0.rows.isEmpty, fold: $0.fold, count: $0.count) } }
    private var needsCount: Int { client.sections.first { $0.id == "needs" }?.count ?? 0 }
    private func sideTab(_ id: String) -> DSideTab? { client.sideTabs.first { $0.id == id } }
    private var focusTabTitle: String { tabTitle("focus", fallback: Tr.t("Focus")) }
    private var projectsTabTitle: String { tabTitle("projects", fallback: Tr.t("Projects")) }
    private var crewTabTitle: String { tabTitle("crew", fallback: Tr.t("Crew")) }
    private func tabTitle(_ id: String, fallback: String) -> String {
        let t = sideTab(id)?.title ?? ""
        return t.isEmpty ? fallback : Tr.t(t)
    }
    private var focusBadge: Int {
        let prompt = client.secondPrompt?.card != nil
        if let t = sideTab("focus"), t.tone == "bad" { return Home.needsBadge(t.count, prompt: prompt, conflicts: client.memoryCards.count) }
        return Home.needsBadge(needsCount, prompt: prompt, conflicts: client.memoryCards.count)
    }
    private var crewBadge: Int {
        let local = client.bots.filter { b in
            !b.thread.isEmpty && (client.threads.first { $0.id == b.thread }?.waiting ?? 0) > 0
        }.count
        return max(sideTab("crew")?.count ?? 0, local)
    }
    /// the threads a project's list leaves out: bots' and, on a hub with swarms, the swarms' members (the swarm's row stands for them)
    private var botThreads: Set<String> {
        let b = Set(client.bots.map(\.thread))
        return client.has("swarm") ? b.union(Swarm.members(client.threads, swarm: \.swarm, id: \.id)) : b
    }
    private func toggle(_ p: DProject) {
        if shut.contains(p.id) { shut.remove(p.id) } else { shut.insert(p.id) }
        UserDefaults.standard.set(Array(shut), forKey: "data.projects.shut")
    }

    @ViewBuilder private var homeContent: some View {
        if role == .detail {
            DuoWelcome(client: client, bub: bub, openBub: { if let b = bub { path.append(b.thread) } }, newThread: { newThread = client.projects.first { $0.id != Home.chats }?.id ?? Home.chats })
                .navigationBarTitleDisplayMode(.inline)
                .barGround()
        } else if role == .rail {
            DuoRail(client: client, bub: sectioned ? bub : nil, bubAsks: bub.map(botNeeds) ?? false, focusTitle: sectioned ? focusTabTitle : "", focusBadge: focusBadge, selected: selected,
                    expand: { deck?.openSidebar(nil) }, openBub: { if let b = bub { path.append(b.thread) } },
                    search: { deck?.openSidebar("search") }, openFocus: { deck?.openSidebar("focus") },
                    openThread: { path.append($0) }, openSettings: { path.append(DPage(name: "settings")) }) { newMenu }
                .toolbar(.hidden, for: .navigationBar)
        } else {
            listContent
                .onChange(of: deck?.sideAsk, initial: true) { _, ask in
                    guard role == .sidebar, let ask else { return }
                    deck?.sideAsk = nil
                    if ask == "search" { searching = true; searchFocus = true } else if ask == "focus" { searching = false; jumpToPane("focus") }
                }
        }
    }
    // (AnyView at every stage, here and in DataThreadView: see threadContent)
    private var listContent: AnyView {
        AnyView(VStack(spacing: 0) {
            homeHead
            DataHubBanner(client: client)
            DataMigrationBanner(client: client)
            DataTelemetryBanner(client: client)
            DataNoProviderBanner(client: client)
            if showBanner && !client.hasCachedSidebar { DataConnectionBanner(client: client) }
            // the sidebar's main actions, each a labelled button of its own; Search puts its field in their place while it is used
            if !searching { if role == .sidebar { sidebarActions } else if !dense && !barAtSide { actionBar } } // (dense: in the head's own row)
            if searching || (!sectioned && client.has("search") && (client.conn == .online || !client.projects.isEmpty)) {
                HStack(spacing: 8) {
                    if client.has("search") {
                        TextField(Tr.t("Search projects and threads"), text: $query).dui(15).textInputAutocapitalization(.never).autocorrectionDisabled()
                            .focused($searchFocus).padding(.horizontal, 12).frame(minHeight: 44).dbox().accessibilityIdentifier("data.search")
                    } else { Spacer() }
                    if sectioned || searching {
                        Button { query = ""; searching = false; searchFocus = false } label: { Image(systemName: "xmark").frame(width: 44, height: 44).contentShape(Rectangle()).foregroundStyle(BackplaneDesign.dim) }
                            .buttonStyle(.plain).accessibilityLabel(Tr.t("Cancel")).accessibilityIdentifier("data.search.cancel")
                    }
                }.padding(.horizontal, 10).padding(.vertical, 8)
            }
            DLine()
            if !client.locks.isEmpty && !sectioned { DataLocksStrip(client: client, path: $path) } // (the sections leave the hub's locks out: backend work)
            if client.has("search"), !query.trimmingCharacters(in: .whitespaces).isEmpty {
                DataSearchResults(client: client, query: query, open: { path.append($0) }, openAt: { path.append($0) })
            } else if !client.hasCachedSidebar && client.conn != .offline {
                DLoading(text: Tr.t(client.conn == .online ? "Loading…" : "Connecting to the hub…"))
            } else if sectioned { tabs } else { list }
            if !searching { NeedsBar() }
            if role == .sidebar { DuoSidebarFoot(selected: selected) { path.append(DPage(name: "settings")) } }
        }
        .background(BackplaneDesign.background)
        .onAppear { client.markFirstPaint("sidebar") }
        .navigationBarTitleDisplayMode(.inline)
        .barGround(title: false)
        .toolbar(barAtSide ? .visible : .hidden, for: .navigationBar) // (homeHead is the bar where the system's would take a row)
        .toolbar { if barAtSide { sideItems } })
    }

    @ViewBuilder private var newMenu: some View {
        if let p = client.projects.first(where: { $0.id != Home.chats }) {
            Button { newThread = p.id } label: { Label(Tr.t("New thread"), systemImage: "text.badge.plus") }.accessibilityIdentifier("data.new.thread")
        }
        Button { addingProject = true } label: { Label(Tr.t("New project…"), systemImage: "folder.badge.plus") }.accessibilityIdentifier("data.project.add")
        Button { newThread = Home.chats } label: { Label(Tr.t("New chat (no project)"), systemImage: "square.and.pencil") }.accessibilityIdentifier("data.home.chat.new")
    }
    private var sidebarActions: some View {
        let asks = bub.map(botNeeds) ?? false, info = bub.map(botStatusInfo)
        return DuoSidebarActions(client: client, bub: sectioned ? bub : nil, bubAsks: asks, bubStatus: info.map { Tr.t($0.word) } ?? "", bubStatusColor: info.map { botToneColor($0.tone) } ?? BackplaneDesign.dim,
                                 focusTitle: focusTabTitle, focusBadge: focusBadge, selected: selected,
                                 openBub: { if let b = bub { path.append(b.thread) } }, search: { searching = true; searchFocus = true }, openFocus: sectioned ? { jumpToPane("focus") } : nil) { newMenu }
    }

    /// Bub, New, Search and Settings under the title bar: icon over label, equal widths, two by two at the accessibility text sizes. The title
    /// bar keeps only the machine and the crew switcher, so nothing there is squeezed on a narrow phone.
    private var actionBar: some View {
        let columns = typeSize.isAccessibilitySize ? 2 : (sectioned && bub != nil ? 4 : 3)
        return LazyVGrid(columns: Array(repeating: GridItem(.flexible(minimum: 0), spacing: 8), count: columns), spacing: 8) {
            if sectioned, let b = bub {
                let asks = botNeeds(b)
                Button { path.append(b.thread) } label: {
                    actionTile(b.name, line: asks ? BackplaneDesign.bad : BackplaneDesign.line) {
                        if client.has("cats") { DBouncingBotCat(client: client, look: b.look, color: b.color, size: 26, bouncing: asks) }
                        else { Text(verbatim: "@").dmono(16, bold: true).foregroundStyle(BackplaneDesign.accent) }
                    }
                }.accessibilityLabel(streamed(b.name)).accessibilityValue(Tr.t(botStatusInfo(b).word)).accessibilityIdentifier("data.home.bub")
            }
            // the one create control
            Menu {
                newMenu
            } label: { actionTile(Tr.t("New")) { actionIcon("plus", BackplaneDesign.accent) } }
                .accessibilityLabel(Tr.t("New")).accessibilityIdentifier("data.new")
            Button { searching = true; searchFocus = true } label: { actionTile(Tr.t("Search")) { actionIcon("magnifyingglass", BackplaneDesign.dim) } }
                .disabled(!client.has("search")).opacity(client.has("search") ? 1 : 0.5)
                .accessibilityLabel(Tr.t("Search")).accessibilityIdentifier("data.home.search")
            Button { path.append(DPage(name: "settings")) } label: { actionTile(Tr.t("Settings")) { actionIcon("gearshape", BackplaneDesign.dim) } }
                .accessibilityLabel(Tr.t("Settings")).accessibilityIdentifier("data.settings")
        }
        .buttonStyle(.plain)
        .padding(.horizontal, 12).padding(.vertical, 8)
        .background(BackplaneDesign.panel)
    }
    /// A dense head: the same four actions as icons beside the machine, in the one row.
    private var headActions: some View {
        HStack(spacing: 0) {
            if sectioned, let b = bub {
                let asks = botNeeds(b)
                Button { path.append(b.thread) } label: {
                    Group {
                        if client.has("cats") { DBouncingBotCat(client: client, look: b.look, color: b.color, size: 26, bouncing: asks) }
                        else { Text(verbatim: "@").dmono(17, bold: true).foregroundStyle(BackplaneDesign.accent) }
                    }
                    .frame(width: 44, height: 44).contentShape(Rectangle())
                    .overlay(alignment: .topTrailing) { if asks { Circle().fill(BackplaneDesign.bad).frame(width: 7, height: 7).padding(7) } }
                }.accessibilityLabel(streamed(b.name)).accessibilityValue(Tr.t(botStatusInfo(b).word)).accessibilityIdentifier("data.home.bub")
            }
            Menu { newMenu } label: { DuoBarIcon(name: "plus", color: BackplaneDesign.accent) }
                .accessibilityLabel(Tr.t("New")).accessibilityIdentifier("data.new")
            Button { searching = true; searchFocus = true } label: { DuoBarIcon(name: "magnifyingglass") }
                .disabled(!client.has("search")).opacity(client.has("search") ? 1 : 0.5)
                .accessibilityLabel(Tr.t("Search")).accessibilityIdentifier("data.home.search")
            Button { path.append(DPage(name: "settings")) } label: { DuoBarIcon(name: "gearshape") }
                .accessibilityLabel(Tr.t("Settings")).accessibilityIdentifier("data.settings")
        }
    }
    /// The cover of a Duo: the four actions in the system's bar at the side, and the machine alone at the head of the list.
    private var barAtSide: Bool { barEdge != nil && role == .stack }
    @ToolbarContentBuilder private var sideItems: some ToolbarContent {
        ToolbarItem(placement: .finishing) { Menu { newMenu } label: { Label(Tr.t("New"), systemImage: "plus") }.accessibilityIdentifier("data.new") }
        if client.has("search") {
            ToolbarItem(placement: .topBarTrailing) { Button { searching = true; searchFocus = true } label: { Label(Tr.t("Search"), systemImage: "magnifyingglass") }.accessibilityIdentifier("data.home.search") }
        }
        if sectioned, let b = bub {
            ToolbarItem(placement: .topBarTrailing) {
                Button { path.append(b.thread) } label: { Label(streamed(b.name), systemImage: botNeeds(b) ? "exclamationmark.bubble" : "bubble.left.and.bubble.right") }
                    .accessibilityValue(Tr.t(botStatusInfo(b).word)).accessibilityIdentifier("data.home.bub")
            }
        }
        ToolbarItem(placement: .topBarTrailing) { Button { path.append(DPage(name: "settings")) } label: { Label(Tr.t("Settings"), systemImage: "gearshape") }.accessibilityIdentifier("data.settings") }
    }
    private func actionIcon(_ name: String, _ color: Color) -> some View {
        Image(systemName: name).font(.system(size: 18, weight: .medium)).foregroundStyle(color)
    }
    /// The icon's box is taller than a cat, so a hopping one stays inside its button and off the label.
    private func actionTile<Icon: View>(_ title: String, line: Color = BackplaneDesign.line, @ViewBuilder icon: () -> Icon) -> some View {
        VStack(spacing: 3) {
            icon().frame(height: 32)
            Text(title).dui(12, weight: .medium).foregroundStyle(BackplaneDesign.text).lineLimit(1).minimumScaleFactor(0.8).dChromeCap()
        }
        .padding(.horizontal, 4).padding(.vertical, 6).frame(maxWidth: .infinity, minHeight: 60)
        .dbox(line, fill: BackplaneDesign.raised).contentShape(RoundedRectangle(cornerRadius: DRadius.control))
    }

    /// The machine and what is done with it.
    private var machineMenu: some View {
        Menu {
            DataMachineItems(client: client)
            if client.links.count > 1 {
                Section(Tr.t("Connect to")) {
                    ForEach(client.links.dropFirst().compactMap { Pairing.key($0) }, id: \.self) { k in
                        Button(streamed(k)) { client.useHub(k) }.accessibilityIdentifier("data.hub.use.\(k)")
                    }
                }
            }
            if client.has("terms") { Button(Tr.t("Terminals")) { path.append(DTermsRoute(project: "")) }.accessibilityIdentifier("data.hub.terms") }
            if sectioned {
                Menu(Tr.t("Tabs")) {
                    Button(streamed(crewTabTitle)) { Task { await client.sidebarAct("tabs-order", "crew,focus,projects") } }
                    Button(streamed(focusTabTitle)) { Task { await client.sidebarAct("tabs-order", "focus,projects,crew") } }
                    Button(streamed(projectsTabTitle)) { Task { await client.sidebarAct("tabs-order", "projects,focus,crew") } }
                }
            }
            Button(Tr.t("Add a hub…")) { client.pairingError = ""; client.adding = true }.accessibilityIdentifier("data.hub.add")
        } label: {
            HStack(spacing: 6) {
                BrandMark(size: 20, conn: client.conn == .online)
                if !client.streamer {
                    Text(client.shownMachine).dui(15, weight: .semibold).foregroundStyle(BackplaneDesign.text).lineLimit(1).truncationMode(.tail)
                }
                Image(systemName: "chevron.down").font(.system(size: 9)).foregroundStyle(BackplaneDesign.dim)
            }.frame(minWidth: 44, minHeight: 44, alignment: .leading).contentShape(Rectangle()).dynamicTypeSize(...DynamicTypeSize.xxLarge)
        }.accessibilityLabel(streamed(client.shownMachine)).accessibilityIdentifier("data.hub")
    }
    /// The list's title row: the machine, the connection, the crew. Not the system's bar: on a sidebar or half a screen that one folds the machine
    /// and the crew away into a "…"; here a long machine name gives way instead.
    private var homeHead: some View {
        HStack(spacing: 8) {
            machineMenu
            Spacer(minLength: 0)
            Group {
                if client.streamer { StreamerBadge(compact: true) }
                sidebarConnStatus.frame(minHeight: 44)
                // (beside an open page Bub's row and the Crew section are always on show)
                if role == .sidebar { DuoSidebarToggle() } else {
                    if dense && !barAtSide { headActions }
                    if sectioned, !dense || barAtSide || (deck?.layout.size.width ?? 0) >= DuoDensity.headWithCrew { crewPill }
                }
            }.fixedSize()
        }
        .buttonStyle(.plain).padding(.leading, dense ? 12 : 16).padding(.trailing, dense ? 10 : 16).frame(minHeight: dense ? 44 : 54)
        .background(BackplaneDesign.panel.ignoresSafeArea(edges: [.top, .horizontal])).barHead()
    }

    private var homeNavigation: AnyView {
        AnyView(homeContent
        .toolbar { if role == .detail, deck?.sidebarShown != true, deck?.railShown != true { ToolbarItem(placement: .topBarLeading) { DuoSidebarToggle() }.dflat() } })
    }

    private var threadHome: ThreadHome {
        ThreadHome(newMenu: { AnyView(newMenu) },
                   newThread: { id in if let p = client.projects.first(where: { $0.id == id }), p.newOn.count > 1 { pickNew = p } else { newThread = id } },
                   focus: { if deck?.wide == true { deck?.openSidebar("focus") } else { path = NavigationPath(); jumpToPane("focus") } },
                   waiting: sectioned ? focusBadge : 0)
    }

    private var homeDestinations: AnyView {
        AnyView(homeNavigation
        .navigationDestination(for: String.self) { DataThreadView(client: client, id: $0, home: threadHome, onOpenProject: { path.append($0) }).duoPage($0, thread: true).id($0).environment(\.dataSubThread, client.has("subview") ? $0 : "") }
        .navigationDestination(for: DSubRoute.self) { DataSubView(client: client, route: $0) }
        .navigationDestination(for: DThreadAt.self) { DataThreadView(client: client, id: $0.id, at: $0.msg, home: threadHome, onOpenProject: { path.append($0) }).duoPage($0.id, thread: true).id($0.id).environment(\.dataSubThread, client.has("subview") ? $0.id : "") }
        .navigationDestination(for: DRoom.self) { DataRoomView(client: client, room: $0).duoPage($0.id).id($0.id) }
        .navigationDestination(for: DSwarmRoute.self) { DataSwarmView(client: client, route: $0, onOpenProject: { path.append($0) }).duoPage($0.id) }
        .navigationDestination(for: DViewerRoute.self) { DViewerPage(client: client, route: $0).duoPage("@viewer") }
        .navigationDestination(for: DPage.self) { p in Group { if p.name == "settings" { DataSettingsView(client: client) } else if p.name == "surfaces" { SurfaceSettingsPage(client: client) } else if p.name == "widgets" { WidgetStudio(client: client) } else if p.name == "focus" { DataFocusView(client: client) } else if let dest = DSettingsDestination.parse(p.name) { DataSettingsPageView(client: client, section: dest.section, highlightRow: dest.highlightRow) } else if p.name == "hub" { DataHubView(client: client) } else if p.name == "accounts" { DataAccountsView(client: client) } else if p.name == "mcp" { DataMcpView(client: client) } else { DataImprovementsView(client: client) } }.duoPage("@" + p.name) }
        .navigationDestination(for: DAccountRoute.self) { DataAccountView(client: client, route: $0) }
        .navigationDestination(for: DTermsRoute.self) { DataTermsView(client: client, project: $0.project) }
        .modifier(DataThreadDialogs(client: client, renaming: $renaming, deleting: $deleting))
        .navigationDestination(for: DProjectRoute.self) { DataProjectPageView(client: client, route: $0, path: $path, onNew: { id in newThread = id }).duoPage("@project:" + $0.key) })
    }

    var body: some View {
        homeDestinations
        .alert(Tr.t("Rename group"), isPresented: Binding(get: { renamingGroup != nil }, set: { if !$0 { renamingGroup = nil } })) {
            TextField(Tr.t("Title"), text: $groupTitle)
            Button(Tr.t("Rename")) { if let g = renamingGroup { Task { await client.rowAct("group-rename", g + "\u{1f}" + groupTitle) } } }
            Button(Tr.t("Cancel"), role: .cancel) {}
        }
        .alert(Tr.t("New group"), isPresented: Binding(get: { newGroupFor != nil }, set: { if !$0 { newGroupFor = nil } })) {
            TextField(Tr.t("Title"), text: $groupTitle)
            Button(Tr.t("Create")) { if let k = newGroupFor, !groupTitle.trimmingCharacters(in: .whitespaces).isEmpty { Task { await client.rowAct("group-move", k + "\u{1f}+" + groupTitle) } } }
            Button(Tr.t("Cancel"), role: .cancel) {}
        }
        .alert(Tr.t("Rename project"), isPresented: Binding(get: { renamingProject != nil }, set: { if !$0 { renamingProject = nil } })) {
            TextField(Tr.t("Title"), text: $projectTitle)
            Button(Tr.t("Rename")) { if let p = renamingProject { Task { await client.projectAct(p.id, "rename", title: projectTitle) } } }
            Button(Tr.t("Cancel"), role: .cancel) {}
        }
        .confirmationDialog(Tr.native_bot_delete_ask(name: streamed(roomDelete?.name ?? "")), isPresented: Binding(get: { roomDelete != nil }, set: { if !$0 { roomDelete = nil } }), titleVisibility: .visible) {
            Button(Tr.t("Delete room"), role: .destructive) { if let r = roomDelete { Task { await client.roomDelete(r.id) } } }
            Button(Tr.t("Cancel"), role: .cancel) {}
        }
        .botDeleteDialog(client: client, bot: $botDelete)
        .confirmationDialog(Tr.sidebar_sections_remove_ask(project: streamed(projectMenu?.title ?? "")), isPresented: Binding(get: { projectMenu != nil }, set: { if !$0 { projectMenu = nil } }), titleVisibility: .visible) {
            Button(Tr.t("Remove project"), role: .destructive) { if let p = projectMenu { Task { await client.projectAct(p.id, "remove") } } }
            Button(Tr.t("Keep it"), role: .cancel) {}
        }
        .confirmationDialog(streamed(pickNew?.title ?? ""), isPresented: Binding(get: { pickNew != nil }, set: { if !$0 { pickNew = nil } }), titleVisibility: .visible) {
            ForEach(pickNew?.newOn ?? [], id: \.value) { n in Button(streamed(n.displayLabel)) { newThread = n.value; pickNew = nil }.accessibilityIdentifier("data.thread.new.on." + n.value) }
        }
        .sheet(isPresented: $addingProject) { DataNewProjectSheet(client: client) }
        .sheet(isPresented: $crewSheet, onDismiss: { let go = crewAfter; crewAfter = nil; go?() }) { crewSwitcher }
        .onChange(of: client.openAddProject) { _, v in if v, role != .sidebar, role != .rail { // (the page column is always there, the sidebar is not)
            client.openAddProject = false; addingProject = true } }
        .sheet(item: Binding(get: { newSwarm.map { Wrapped(id: $0) } }, set: { newSwarm = $0?.id })) { w in
            DataNewSwarmSheet(client: client, project: w.id) { path.append($0) }
        }
        .sheet(item: $badgeProject) { DataBadgeSheet(client: client, project: $0) }
        .sheet(item: Binding(get: { newThread.map { Wrapped(id: $0) } }, set: { newThread = $0?.id })) { w in
            DataNewThreadSheet(client: client, project: w.id) { path.append($0) }
        }
    }

    @ViewBuilder private var reconnectingPill: some View {
        if showReconnectingPill {
            HStack(spacing: 6) {
                DDot(color: BackplaneDesign.warn, size: 6)
                Text(Tr.k("mobile.conn.reconnecting")).dui(12).foregroundStyle(BackplaneDesign.dim)
            }
            .padding(.horizontal, 10).padding(.vertical, 5)
            .background(BackplaneDesign.raised, in: Capsule())
            .overlay(Capsule().strokeBorder(BackplaneDesign.line, lineWidth: 1))
            .padding(.vertical, 6).frame(maxWidth: .infinity).background(BackplaneDesign.background)
            .allowsHitTesting(false)
            .accessibilityIdentifier("data.connection.reconnecting")
        }
    }

    private var list: some View {
        Group {
            if client.projects.isEmpty && !client.listsLoaded && client.conn == .offline {
                VStack(spacing: 12) {
                    Image(systemName: "icloud.slash").font(.system(size: 32)).foregroundStyle(BackplaneDesign.faint)
                    Text(Tr.t("Nothing saved on this phone yet")).dui(15, weight: .medium).foregroundStyle(BackplaneDesign.dim).multilineTextAlignment(.center)
                }
                .padding(32)
                .frame(maxWidth: .infinity, maxHeight: .infinity)
                .background(BackplaneDesign.background)
            } else {
                ScrollViewReader { proxy in listBody
                    .onChange(of: client.focusProject, initial: true) { _, id in
                        guard !id.isEmpty else { return }
                        shut.remove(id); UserDefaults.standard.set(Array(shut), forKey: "data.projects.shut")
                        flash = id; client.focusProject = ""
                        Task { try? await Task.sleep(nanoseconds: 150_000_000); withAnimation { proxy.scrollTo("project." + id, anchor: .top) }; try? await Task.sleep(nanoseconds: 2_500_000_000); if flash == id { flash = "" } }
                    }
                }
            }
        }
        .safeAreaInset(edge: .bottom, spacing: 0) { reconnectingPill }
    }
    private var listBody: some View {
        List {
            noProjects
            bubRows
            awayRow
            // an older hub, with no sections: every project with its threads
            ForEach(client.projects) { p in
                projectHeader(p)
                if !shut.contains(p.id) {
                    if client.has("swarm") { ForEach(Swarm.listed(client.swarms, project: p.id)) { r in DataSwarmRow(row: r) { path.append(DSwarmRoute(id: r.id, name: r.name)) } } }
                    let g = ThreadGroups.splitNested(client.threads, project: p.id, hidden: botThreads)
                    let n = ThreadGroups.count(hub: p.settledCount, loaded: g.settled.count)
                    ForEach(ThreadGroups.tree(g.active, all: g.all, open: treeOpen), id: \.t.id) { treeRow($0) }
                    if g.active.isEmpty && n == 0 && !(client.has("swarm") && !Swarm.listed(client.swarms, project: p.id).isEmpty) { Text(Tr.t("No threads")).dmono(12).foregroundStyle(BackplaneDesign.faint).padding(.leading, 34).frame(height: 32).dataRow() }
                    if n > 0 {
                        let open = client.settledOpen.contains(p.id)
                        Button { client.setSettled(open: !open, p.id) } label: {
                            HStack(spacing: 6) { Image(systemName: open ? "chevron.down" : "chevron.right").font(.system(size: 10)); Text(Tr.t(ThreadGroups.title(n))).dmono(11); Spacer() }
                                .foregroundStyle(BackplaneDesign.faint).padding(.leading, 30).frame(minHeight: 44).contentShape(Rectangle())
                        }.buttonStyle(.plain).dataRow().accessibilityIdentifier("data.settled." + p.id)
                        if open {
                            ForEach(ThreadGroups.tree(g.settled, all: g.all, open: treeOpen), id: \.t.id) { treeRow($0) }
                            if client.settledMore[p.id] != nil {
                                Button { Task { await client.loadSettled(p.id, more: true) } } label: { Text(Tr.t("More")).dmono(12).foregroundStyle(BackplaneDesign.dim).padding(.leading, 34).frame(maxWidth: .infinity, minHeight: 44, alignment: .leading).contentShape(Rectangle()) }
                                    .buttonStyle(.plain).dataRow().accessibilityIdentifier("data.settled.more." + p.id)
                            }
                        }
                    }
                }
            }
            historyRows
            crewRows
        }
        .listStyle(.plain).scrollContentBackground(.hidden).environment(\.defaultMinListRowHeight, 1)
        .background(BackplaneDesign.panel)
        .refreshable { await client.refresh() }
    }

    // MARK: the home's stacked panes (a hub with sections): Crew, Focus, Projects

    /// The three stacked panes matching Desktop & Web in the hub's saved order (`sidebar.tabs`, default `crew,focus,projects`).
    private var orderedTabIds: [String] {
        let valid = ["crew", "focus", "projects"]
        var out = client.sideTabs.map(\.id).filter { valid.contains($0) }
        for v in valid where !out.contains(v) { out.append(v) }
        return out
    }
    private func isPaneOpen(_ id: String) -> Bool {
        paneOpenLocal[id] ?? sideTab(id)?.open ?? true
    }
    private func togglePane(_ id: String) {
        let next = !isPaneOpen(id)
        paneOpenLocal[id] = next
        Task { await client.rowAct("pane-fold", id) }
    }
    private func jumpToPane(_ id: String) {
        if !isPaneOpen(id) { togglePane(id) }
        scrollToPane = id
    }
    private func paneCount(_ id: String) -> (count: Int, tone: String) {
        switch id {
        case "crew":
            let n = crewBadge
            return (n, n > 0 ? (sideTab("crew")?.tone.isEmpty == false ? sideTab("crew")!.tone : "bad") : "")
        case "focus":
            let n = focusBadge
            return (n, n > 0 ? (sideTab("focus")?.tone.isEmpty == false ? sideTab("focus")!.tone : "bad") : "")
        default:
            let t = sideTab("projects")
            return (t?.count ?? 0, t?.tone ?? "")
        }
    }
    private func paneTitle(_ id: String) -> String {
        switch id {
        case "crew": return crewTabTitle
        case "projects": return projectsTabTitle
        default: return focusTabTitle
        }
    }
    private func paneBadgeColor(_ tone: String) -> Color {
        switch tone {
        case "bad": return BackplaneDesign.bad
        case "run": return BackplaneDesign.accent
        case "wait": return BackplaneDesign.warn
        case "ok": return BackplaneDesign.ok
        default: return BackplaneDesign.dim
        }
    }
    @ViewBuilder private func paneHeader(_ id: String) -> some View {
        let open = isPaneOpen(id)
        let info = paneCount(id)
        Button { togglePane(id) } label: {
            HStack(spacing: 8) {
                Text(paneTitle(id))
                    .dui(dense ? 14 : 17, weight: .semibold)
                    .foregroundStyle(BackplaneDesign.text)
                    .lineLimit(1)
                if info.count > 0 {
                    Text("\(info.count)")
                        .dmono(12, bold: true)
                        .foregroundStyle(paneBadgeColor(info.tone))
                        .padding(.horizontal, 7).padding(.vertical, 2)
                        .background(paneBadgeColor(info.tone).opacity(0.14), in: Capsule())
                        .dChromeCap()
                }
                Spacer(minLength: 8)
                Image(systemName: open ? "chevron.down" : "chevron.right")
                    .font(.system(size: 13, weight: .semibold))
                    .foregroundStyle(BackplaneDesign.dim)
                    .frame(width: 20)
            }
            .padding(.horizontal, dense ? 12 : 16).padding(.vertical, dense ? 0 : 6)
            .frame(minHeight: dense ? 44 : 50)
            .background(BackplaneDesign.panel)
            .overlay(alignment: .top) { DLine() }
            .overlay(alignment: .bottom) { DLine() }
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .dataRow(BackplaneDesign.panel)
        .id("pane." + id)
        .accessibilityIdentifier("data.pane.head." + id)
        .contextMenu {
            Button(Tr.t("Move to top")) {
                let rest = orderedTabIds.filter { $0 != id }
                Task { await client.sidebarAct("tabs-order", ([id] + rest).joined(separator: ",")) }
            }
            Button(Tr.t("Move to bottom")) {
                let rest = orderedTabIds.filter { $0 != id }
                Task { await client.sidebarAct("tabs-order", (rest + [id]).joined(separator: ",")) }
            }
        }
    }
    private var tabs: some View {
        ScrollViewReader { proxy in
            List {
                // At most one promo/permission banner at a time: alerts first, star promo only after alerts is resolved.
                if client.alertsAsk && client.conn == .online {
                    DataAlertsBanner(client: client).environment(\.duoDense, dense || role == .sidebar).dataRow(BackplaneDesign.background)
                } else {
                    DataStarBanner(client: client).dataRow(BackplaneDesign.background)
                }
                awayRow
                ForEach(orderedTabIds, id: \.self) { id in
                    paneHeader(id)
                    if isPaneOpen(id) {
                        switch id {
                        case "crew": crewPaneRows
                        case "projects": projectsPaneRows
                        default: focusPaneRows
                        }
                    }
                }
            }
            .listStyle(.plain).scrollContentBackground(.hidden).environment(\.defaultMinListRowHeight, 1)
            .background(BackplaneDesign.background).refreshable { await client.refresh() }
            .accessibilityIdentifier("data.home.panes")
            .safeAreaInset(edge: .bottom, spacing: 0) { reconnectingPill }
            .onChange(of: client.sideTabs) { _, _ in paneOpenLocal = [:] }
            .onChange(of: scrollToPane) { _, id in
                guard !id.isEmpty else { return }
                scrollToPane = ""
                withAnimation { proxy.scrollTo("pane." + id, anchor: .top) }
            }
        }
        #if DEBUG
        // a check without hands: BACKPLANE_TAB opens/scrolls to a pane (crew, focus|inbox, projects|bench)
        .task {
            if let t = ProcessInfo.processInfo.environment["BACKPLANE_TAB"], let h = HomeTab.parse(t) {
                let id = h == .crew ? "crew" : (h == .bench ? "projects" : "focus")
                jumpToPane(id)
            }
        }
        // BACKPLANE_CREW=1 opens the top bar's crew switcher
        .task { if ProcessInfo.processInfo.environment["BACKPLANE_CREW"] == "1" { try? await Task.sleep(nanoseconds: 2_000_000_000); crewSheet = true } }
        #endif
        .task(id: client.conn) {
            guard client.conn == .online else { return }
            if let raw: FocusJSONValue = try? await client.call("focus.get", [:]) {
                let reply = raw.dict
                let obj = (reply["result"] as? [String: Any]) ?? reply
                execFocusEnabled = obj["enabled"] as? Bool ?? false
                execFocusPending = obj["pendingCount"] as? Int ?? 0
            }
        }
        // a project link: unfold Projects and open its page
        .onChange(of: client.focusProject, initial: true) { _, id in
            guard !id.isEmpty else { return }
            client.focusProject = ""; jumpToPane("projects")
            // (a link followed from an open thread has put the page on the path already; else it is pushed here)
            let paged = client.focusProjectPaged; client.focusProjectPaged = false
            if !paged, let route = client.projectRoute(id) { path.append(route) }
        }
    }
    /// Focus pane rows: Needs you, Running, Unread, Agenda, Waiting and Snoozed as the hub lists them.
    @ViewBuilder private var focusPaneRows: some View {
        let prompt = client.secondPrompt?.card
        let conflicts = client.memoryCards
        let count = Home.needsBadge(0, prompt: prompt != nil, conflicts: conflicts.count)
        let hasNeeds = inboxSections.contains { $0.id == "needs" }
        if execFocusEnabled {
            DataFocusHomeEntry(client: client) { path.append(DPage(name: "focus")) }.dataRow(BackplaneDesign.background)
        }
        if Home.allClear(inboxSections.map(\.id), prompt: prompt != nil, conflicts: conflicts.count) && !(execFocusEnabled && execFocusPending > 0) { allClear }
        if count > 0 && !hasNeeds {
            DataPromptHead(count: count).dataRow(BackplaneDesign.background)
            if let prompt { DataSecondPromptCard(client: client, card: prompt).dataRow(BackplaneDesign.background) }
            ForEach(conflicts) { DataMemoryConflictCard(client: client, card: $0).dataRow(BackplaneDesign.background) }
        }
        ForEach(inboxSections) { s in
            if s.kind == "note" {
                DataNoteSection(s: s, onHeadAct: { act in Task { await client.rowAct(act.action, act.value) } }).dataRow(BackplaneDesign.background)
            } else {
                DataSectionHead(s: Home.counted(s, prompt: prompt != nil, conflicts: conflicts.count), onHeadAct: { act in Task { await client.rowAct(act.action, act.value) } }) { client.toggleSection(s.toggle) }.dataRow(BackplaneDesign.background)
                if s.id == "needs", let prompt { DataSecondPromptCard(client: client, card: prompt).dataRow(BackplaneDesign.background) }
                if s.id == "needs" {
                    ForEach(conflicts) { DataMemoryConflictCard(client: client, card: $0).dataRow(BackplaneDesign.background) }
                }
                ForEach(s.rows) { r in
                    if s.kind == "agenda" {
                        DataAgendaRow(r: r) { nav in
                            if nav.hasPrefix("@room:") { path.append(DSwarmRoute(id: String(nav.dropFirst(6)), name: r.title)) }
                            else if !nav.isEmpty { path.append(nav) }
                        }.dataRow(BackplaneDesign.background)
                    } else if s.kind == "waiting" && (r.kind == "project" || !r.key.isEmpty) {
                        Button { path.append(DProjectRoute(key: r.key, title: r.title)) } label: { DataWaitingProjectRow(r: r) }
                            .buttonStyle(.plain).modifier(openRow("@project:" + r.key, BackplaneDesign.background)).accessibilityIdentifier("data.section.waiting." + r.key)
                            .contextMenu { if !r.menu.isEmpty { sectionMenu(r) } }
                            .swipeActions(edge: .trailing, allowsFullSwipe: true) {
                                if !r.wake.isEmpty { Button { Task { await client.rowAct("project-wait", r.wake) } } label: { Label(Tr.t("Resume"), systemImage: "play") }.tint(BackplaneDesign.accent) }
                            }
                    } else {
                        inboxRow(r, sectionId: s.id)
                    }
                }
                if s.more > 0 && !s.toggle.isEmpty {
                    Button { client.toggleSection(s.toggle) } label: {
                        Text(Tr.gpui_mgmt_checks_more(n: s.more)).dmono(11).foregroundStyle(BackplaneDesign.dim)
                            .padding(.leading, 14).frame(maxWidth: .infinity, minHeight: 44, alignment: .leading).contentShape(Rectangle())
                    }.buttonStyle(.plain).dataRow(BackplaneDesign.background)
                }
            }
        }
    }
    @ViewBuilder private func inboxRow(_ r: DSecRow, sectionId: String = "") -> some View {
        let faded = sectionId == "recent" && !r.unread
        let openProj: (() -> Void)? = !r.projectKey.isEmpty ? { path.append(DProjectRoute(key: r.projectKey, title: r.project)) } : nil
        // a swarm that waits on the person opens the swarm's page
        if let room = r.swarmRoom, let n = r.need { DataSwarmNeedRow(client: client, r: r, need: n, room: room, openRoom: { path.append(DSwarmRoute(id: room, name: r.title)) }, openThread: { path.append($0) }).modifier(openRow(room, BackplaneDesign.background)) }
        else if let room = r.swarmRoom { DataSectionThread(r: r, showProject: true, faded: faded, sectionId: sectionId, onOpenProject: openProj) { _ in path.append(DSwarmRoute(id: room, name: r.title)) }.modifier(openRow(room, BackplaneDesign.background)) }
        else if r.kind == "wait" {
            DataSectionThread(r: r, showProject: true, sectionId: sectionId, onAct: { act, val in Task { await client.rowAct(act, val) } }) { _ in
                if !r.projectKey.isEmpty { path.append(DProjectRoute(key: r.projectKey, title: r.title)) }
            }.dataRow(BackplaneDesign.background)
        }
        else { DataSectionThread(r: r, showProject: true, faded: faded, sectionId: sectionId, onOpenProject: openProj) { path.append($0) }.farHide(r, client).rowSwipes(r, client).modifier(openRow(r.nav, BackplaneDesign.background)) }
    }
    @ViewBuilder private var allClear: some View {
        if dense || (role == .sidebar && !typeSize.isAccessibilitySize) {
            // (the projects it would lead to are right under it, Bub is in the head)
            HStack(spacing: 8) {
                Image(systemName: "checkmark").font(.system(size: 12, weight: .bold)).foregroundStyle(BackplaneDesign.ok)
                Text(Tr.t("All clear")).dui(14, weight: .medium).foregroundStyle(BackplaneDesign.dim)
            }.padding(.horizontal, 12).frame(maxWidth: .infinity, minHeight: 40, alignment: .leading).dataRow(BackplaneDesign.background)
                .accessibilityElement(children: .combine).accessibilityIdentifier("data.inbox.clear")
        } else {
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 8) {
                Image(systemName: "checkmark").font(.system(size: 14, weight: .bold)).foregroundStyle(BackplaneDesign.ok)
                Text(Tr.t("All clear")).dui(17, weight: .semibold).foregroundStyle(BackplaneDesign.text)
            }
            Text(Tr.t("Nothing needs you and nothing is running.")).dui(14).foregroundStyle(BackplaneDesign.dim)
            HStack(spacing: 8) {
                if let b = bub { Button(Tr.t("Talk to Bub")) { path.append(b.thread) }.buttonStyle(DButton(primary: true)).accessibilityIdentifier("data.inbox.bub") }
                Button(Tr.t("Open Projects")) { jumpToPane("projects") }.buttonStyle(DButton()).accessibilityIdentifier("data.inbox.bench")
            }.padding(.top, 4)
        }.padding(.horizontal, 14).padding(.vertical, 14).frame(maxWidth: .infinity, alignment: .leading).dataRow(BackplaneDesign.background).accessibilityIdentifier("data.inbox.clear")
        }
    }
    /// Crew pane rows: Bub, the bots and the rooms, then old chats with no project.
    @ViewBuilder private var crewPaneRows: some View {
        let isEmptyCrew = client.bots.allSatisfy({ $0.thread.isEmpty }) && client.rooms.isEmpty && client.history.count == 0
        if isEmptyCrew {
            HStack(spacing: 10) {
                Text(client.listsLoaded ? Tr.t("No bots or rooms yet. The ones you make show here.") : Tr.t("Loading…")).dui(13).foregroundStyle(BackplaneDesign.dim)
                Spacer(minLength: 0)
                if client.listsLoaded {
                    Button(Tr.t("New bot")) { newThread = Home.chats }.buttonStyle(DButton(primary: true)).accessibilityIdentifier("crew.new.bot")
                }
            }
            .padding(.horizontal, 14).padding(.vertical, 12)
            .dataRow(BackplaneDesign.background)
            .accessibilityIdentifier("crew.empty")
        } else {
            if !(role == .sidebar && sidebarHasBub) { bubRows }
            crewRows
            historyRows
        }
    }
    /// Projects pane rows: Pinned, Recent, groups, All projects and Quiet as the hub sections them.
    @ViewBuilder private var projectsPaneRows: some View {
        noProjects
        ForEach(benchSections) { s in
            DataSectionHead(s: s, onHeadAct: { act in Task { await client.rowAct(act.action, act.value) } }) { client.toggleSection(s.toggle) }.dataRow(BackplaneDesign.background)
                .contextMenu { if s.rename { Button(Tr.t("Rename group"), systemImage: "pencil") { groupTitle = s.title; renamingGroup = s.group } } }
            ForEach(s.rows) { r in
                projectRow(r, faded: s.id == "quiet" || s.id == "archived", tall: s.id == "pinned" || s.id == "active")
                // its live swarms (the client's own rows, feature swarm), above its threads; their members have no rows
                if client.has("swarm") && !r.folded { ForEach(Swarm.listed(client.swarms, project: r.id).filter { x in !(client.sections.first { $0.id == "needs" }?.rows.contains { $0.swarmRoom == x.id } ?? false) }) { x in DataSwarmRow(row: x) { path.append(DSwarmRoute(id: x.id, name: x.name)) }.modifier(openRow(x.id, BackplaneDesign.background)) } }
                // its plain rooms, as its swarms: gone while it is folded
                ForEach(r.shownRooms) { x in
                    DataRoomRow(room: x, indent: threadIndent) { path.append(x) }.modifier(openRow(x.id, BackplaneDesign.background))
                        .contextMenu { if x.delete { Button(Tr.t("Delete room"), systemImage: "trash", role: .destructive) { roomDelete = x } } }
                }
                ForEach(r.threads) { t in DataSectionThread(r: t, indent: threadIndent) { path.append($0) }.farHide(t, client).rowSwipes(t, client).modifier(openRow(t.nav, BackplaneDesign.background)) }
                folderRows(r)
                if !r.folded && (r.doneCount > 0 || r.doneOpen) && !r.doneToggle.isEmpty {
                    Button { client.toggleSection(r.doneToggle) } label: {
                        HStack(spacing: 6) {
                            Image(systemName: r.doneOpen ? "chevron.down" : "chevron.right").font(.system(size: 10)).foregroundStyle(BackplaneDesign.faint)
                            Text(Tr.gpui_sections_done(n: r.doneCount)).dmono(11).foregroundStyle(BackplaneDesign.faint)
                            Spacer(minLength: 0)
                        }.padding(.leading, threadIndent).padding(.trailing, 12).frame(minHeight: 44).contentShape(Rectangle())
                    }.buttonStyle(.plain).dataRow(BackplaneDesign.background).accessibilityIdentifier("data.section.done." + r.key)
                    if r.doneOpen {
                        ForEach(r.done) { t in DataSectionThread(r: t, indent: threadIndent) { path.append($0) }.farHide(t, client).rowSwipes(t, client).modifier(openRow(t.nav, BackplaneDesign.background)) }
                    }
                }
            }
        }
    }
    /// A project's folders, each with its threads while it is open.
    @ViewBuilder private func folderRows(_ r: DSecRow) -> some View {
        ForEach(r.shownFolders) { f in
            // open or shut for every device, as a project's own fold
            Button { Task { await client.rowAct("folder-fold", f.id) } } label: {
                HStack(spacing: 6) {
                    Image(systemName: f.open ? "chevron.down" : "chevron.right").font(.system(size: 10)).foregroundStyle(BackplaneDesign.faint)
                    Image(systemName: "folder").font(.system(size: 11)).foregroundStyle(BackplaneDesign.dim)
                    Text(streamed(f.title)).dui(13).foregroundStyle(BackplaneDesign.dim).lineLimit(1)
                    if f.count > 0 { Text(verbatim: "\(f.count)").dmono(11).foregroundStyle(BackplaneDesign.faint) }
                    Spacer(minLength: 0)
                }.padding(.leading, threadIndent).padding(.trailing, 12).frame(minHeight: 44).contentShape(Rectangle())
            }.buttonStyle(.plain).dataRow(BackplaneDesign.background).accessibilityIdentifier("data.section.folder." + f.id)
            ForEach(f.threads) { t in DataSectionThread(r: t, indent: threadIndent + 12, faded: t.faded) { path.append($0) }.farHide(t, client).rowSwipes(t, client).modifier(openRow(t.nav, BackplaneDesign.background)) }
        }
    }
    /// A project row of the Bench (and of the Inbox's Jump back in): a press opens its page, a long press its menu.
    private func projectRow(_ r: DSecRow, faded: Bool = false, tall: Bool = false) -> some View {
        Button { path.append(DProjectRoute(key: r.key, title: r.title)) } label: { DataSectionProject(r: r, faded: faded, tall: tall) { Task { await client.rowAct(r.fold, r.key) } } }
            .buttonStyle(.plain).modifier(openRow("@project:" + r.key, BackplaneDesign.background)).accessibilityIdentifier("data.section.project." + r.key)
            .swipeActions(edge: .leading, allowsFullSwipe: true) {
                if r.settleReady && !r.settle.isEmpty {
                    Button { Task { await client.rowAct(r.settleAction.isEmpty ? "project-archive" : r.settleAction, r.settle) } } label: { Label(Tr.t("Make quiet"), systemImage: "checkmark") }.tint(BackplaneDesign.ok)
                }
            }
            .contextMenu { if !r.menu.isEmpty { sectionMenu(r) } else {
                Button(streamed(Tr.t(r.pinned ? "Unpin project" : "Pin project")), systemImage: "pin") { Task { await client.rowAct("project-pin", r.key) } }
                if let p = client.projects.first(where: { $0.id == r.id }) { Button(Tr.t("Badge"), systemImage: "paintpalette") { badgeProject = p } }
                if client.has("swarm") { Button(streamed(Tr.ios_swarm_new_in(project: r.title)), systemImage: "circle.hexagongrid") { newSwarm = r.id } }
                ForEach(client.groupsTo, id: \.value) { g in Button(streamed(Tr.gpui_sections_move_to(group: g.label))) { Task { await client.rowAct("group-move", r.key + "\u{1f}" + g.value) } } }
            } }
    }

    // MARK: rows both the tabs and an older hub's one list draw

    @ViewBuilder private var noProjects: some View {
        if client.projects.isEmpty && client.listsLoaded {
            VStack(alignment: .leading, spacing: 10) {
                Text(Tr.t("No projects yet")).dui(16, weight: .semibold)
                Text(Tr.t("A project is a folder on your hub's computer. Add one to start a thread.")).dui(14).foregroundStyle(BackplaneDesign.dim)
                Button(Tr.t("New project")) { addingProject = true }.buttonStyle(DButton(primary: true)).accessibilityIdentifier("data.project.add.empty")
            }.padding(14).dataRow(BackplaneDesign.background)
        }
    }
    /// Bub is a row of the sidebar's actions already; with nobody else in the crew he keeps his place there too, so the section is not empty.
    private var sidebarHasBub: Bool { sectioned && bub != nil && (!client.rooms.isEmpty || client.bots.contains { !$0.uber && !$0.thread.isEmpty }) }
    @ViewBuilder private var bubRows: some View { ForEach(client.bots.filter { $0.uber && !$0.thread.isEmpty }) { b in botRow(b) } }
    @ViewBuilder private var awayRow: some View {
        if let away = client.presence != nil ? client.presence?.line() : client.home?.awayLine() {
            let prog = client.presence?.moveProgress ?? client.home?.moving?.progress
            // one contained row: the line, whole, and its × when the hub offers to put it away (a move that did not happen)
            VStack(alignment: .leading, spacing: 5) {
                HStack(alignment: .center, spacing: 8) {
                    Text(away.text).dmono(11).foregroundStyle(away.isError ? BackplaneDesign.bad : BackplaneDesign.dim)
                        .fixedSize(horizontal: false, vertical: true).frame(maxWidth: .infinity, alignment: .leading)
                    if client.presence?.offers("dismiss") == true {
                        Button { Task { await client.presenceAct("dismiss") } } label: { Image(systemName: "xmark").font(.system(size: 11, weight: .semibold)).foregroundStyle(BackplaneDesign.dim).frame(width: 44, height: 44).contentShape(Rectangle()) }
                            .buttonStyle(.plain).accessibilityLabel(Tr.k("presence.act.dismiss")).accessibilityIdentifier("data.home.away.dismiss")
                    }
                }
                if let prog {
                    GeometryReader { g in
                        ZStack(alignment: .leading) {
                            Capsule().fill(BackplaneDesign.line)
                            Capsule().fill(BackplaneDesign.accent).frame(width: g.size.width * prog)
                        }
                    }
                    .frame(height: 3)
                    .accessibilityIdentifier("data.home.away.progress")
                }
            }
            .padding(.horizontal, 12).padding(.vertical, 6).frame(maxWidth: .infinity, alignment: .leading)
            .background(BackplaneDesign.panel)
            .overlay(Rectangle().frame(height: 1).foregroundStyle(BackplaneDesign.line), alignment: .bottom)
            // a container for accessibility: the row keeps its id and the × keeps its own (an id on a plain stack replaces its children's)
            .dataRow().accessibilityElement(children: .contain).accessibilityIdentifier("data.home.away")
        }
    }
    /// Conversation history: the old Scratch chats. Its row opens or shuts the list; a chat that wants attention always has its row; nothing starts here
    @ViewBuilder private var historyRows: some View {
        if client.history.count > 0 {
            let open = client.historyOpen
            Button { client.setHistory(open: !open) } label: {
                HStack(spacing: 8) {
                    Image(systemName: open ? "chevron.down" : "chevron.right").font(.system(size: 11)).foregroundStyle(BackplaneDesign.dim).frame(width: 14)
                    Text(Tr.t(ThreadGroups.historyTitle(client.history.count)).uppercased()).dmono(12).foregroundStyle(BackplaneDesign.dim).lineLimit(1); Spacer(minLength: 0)
                }.padding(.leading, 10).frame(minHeight: 44).contentShape(Rectangle())
            }.buttonStyle(.plain).dataRow().accessibilityIdentifier("data.history")
            ForEach(ThreadGroups.history(live: client.history.live, rows: client.history.threads, open: open)) { threadRow($0) }
            if open && client.history.next != nil {
                Button { Task { await client.loadHistory(more: true) } } label: { Text(Tr.t("More")).dmono(12).foregroundStyle(BackplaneDesign.dim).padding(.leading, 34).frame(maxWidth: .infinity, minHeight: 44, alignment: .leading).contentShape(Rectangle()) }
                    .buttonStyle(.plain).dataRow().accessibilityIdentifier("data.history.more")
            }
        }
    }
    @ViewBuilder private var crewRows: some View {
        let bots = client.bots.filter { !$0.uber && !$0.thread.isEmpty }
        if !bots.isEmpty { DHeading(text: Tr.t("Bots")).padding(.leading, dense ? 12 : 16).padding(.top, dense ? 6 : 12).padding(.bottom, dense ? 2 : 4).dataRow(); ForEach(bots) { botRow($0) } }
        let rooms = DRoom.crew(client.rooms)
        if !rooms.isEmpty {
            DHeading(text: Tr.t("Rooms")).padding(.leading, dense ? 12 : 16).padding(.top, dense ? 6 : 12).padding(.bottom, dense ? 2 : 4).dataRow()
            ForEach(rooms) { r in
                Button { path.append(r) } label: {
                    // a room of a linked machine names its machine, as its threads do
                    crewLine(name: r.name, status: "", machine: r.mark.map { dAway($0.short, $0.away) } ?? "") { Text(verbatim: "#").dmono(17, bold: true).foregroundStyle(BackplaneDesign.accent) }
                }.buttonStyle(.plain).modifier(openRow(r.id, BackplaneDesign.panel)).accessibilityIdentifier("data.room." + r.id)
                    // Delete room (a long press on a room the hub offers it for): asked first, then `room.delete`
                    .contextMenu { if r.delete { Button(Tr.t("Delete room"), systemImage: "trash", role: .destructive) { roomDelete = r } } }
            }
        }
    }

    /// A project row's long press: the hub's menu (SectionMenu.swift), Move to group a submenu of the other groups and New group…; Remove asks
    /// first (the project leaves Backplane's list, its folder and files stay).
    @ViewBuilder private func sectionMenu(_ r: DSecRow) -> some View {
        let proj = client.projects.first(where: { $0.id == r.id })
        ForEach(DMenuItem.phone(r.menu, swarms: client.has("swarm"))) { it in
            switch it.id {
            case "pin": Button(streamed(Tr.t(it.label)), systemImage: "pin") { Task { await client.rowAct("project-pin", it.value) } }
            case "swarm": Button(streamed(Tr.t(it.label)), systemImage: "circle.hexagongrid") { newSwarm = r.id }
            case "rename": if let p = proj { Button(streamed(Tr.t(it.label)), systemImage: "pencil") { projectTitle = p.title; renamingProject = p } }
            case "badge": if let p = proj { Button(streamed(Tr.t(it.label)), systemImage: "paintpalette") { badgeProject = p } }
            case "move": Menu {
                    ForEach(it.sub, id: \.value) { g in
                        let label = SidebarText.groupTarget(g.label, id: g.id, value: g.value)
                        if g.id == "new-group" { Button(streamed(label), systemImage: "plus") { groupTitle = ""; newGroupFor = r.key } }
                        else { Button(streamed(label)) { Task { await client.rowAct("group-move", g.value) } } }
                    }
                } label: { Label(streamed(Tr.t(it.label)), systemImage: "folder") }
            case "new-folder": Button(streamed(Tr.t(it.label)), systemImage: "folder.badge.plus") { client.askFolder(it) }
            case "wait", "wait-more": Menu {
                    ForEach(it.sub) { sub in
                        Button(streamed(Tr.t(sub.label))) { Task { await client.rowAct(sub.action.isEmpty ? "project-wait" : sub.action, sub.value) } }
                    }
                } label: { Label(streamed(Tr.t(it.label)), systemImage: "clock") }
            case "resume": Button(streamed(Tr.t(it.label)), systemImage: "play") { Task { await client.rowAct(it.action.isEmpty ? "project-wait" : it.action, it.value) } }
            // Make quiet / Back to Active (an older hub: Archive)
            case "archive", "quiet": Button(streamed(Tr.t(it.label)), systemImage: "moon") { Task { await client.rowAct("project-archive", it.value) } }
            case "remove": if let p = proj { Button(streamed(Tr.t(it.label)), systemImage: "trash", role: .destructive) { projectMenu = p } }
            default: EmptyView()
            }
        }
    }
    /// The bots the crew pill and its switcher list: Bub first, then the others in the hub's order (a bot with no thread has no page here).
    private var crewBots: [DBot] {
        let all = client.bots.filter { !$0.thread.isEmpty }
        return all.filter(\.uber) + all.filter { !$0.uber }
    }
    /// A bot's mood as the pill ranks it (Home.crewTopPlan): asks, works or neither.
    private func crewMood(_ b: DBot) -> String { botNeeds(b) ? "wait" : (botStatusInfo(b).tone == "run" ? "work" : "idle") }
    /// The title bar's crew switcher: the word, how many bots there are, a red dot while one other than Bub asks, and a chevron; a press slides up
    /// every bot with its cat, name and status. No faces here: Bub's is in the action bar, the others' in the sheet and the Crew pane.
    @ViewBuilder private var crewPill: some View {
        let bots = crewBots
        if !bots.isEmpty {
            let asks = Home.crewTopPlan(moods: bots.filter { !$0.uber }.map(crewMood), max: 0).hiddenAsks
            Button { crewSheet = true } label: {
                HStack(spacing: 5) {
                    Text(Tr.t("Crew")).dui(14, weight: .medium).foregroundStyle(BackplaneDesign.text)
                    Text(verbatim: "\(bots.count)").dmono(12, bold: true).foregroundStyle(BackplaneDesign.dim)
                    if asks { Circle().fill(BackplaneDesign.bad).frame(width: 7, height: 7) }
                    Image(systemName: "chevron.down").font(.system(size: 9, weight: .semibold)).foregroundStyle(BackplaneDesign.dim)
                }
                .lineLimit(1).fixedSize().dynamicTypeSize(...DynamicTypeSize.xxLarge)
                .padding(.leading, 8).frame(minWidth: 44, minHeight: 44).contentShape(Rectangle())
            }
            .accessibilityLabel(Tr.t("Expand crew")).accessibilityValue(asks ? Tr.t("Needs you") : "").accessibilityIdentifier("data.crew.switch")
        }
    }
    /// The crew switcher: every bot on a line of its own, as in the Crew pane; New bot and the Crew pane at its head.
    private var crewSwitcher: some View {
        let bots = crewBots
        return VStack(spacing: 0) {
            VStack(alignment: .leading, spacing: 12) {
                HStack(spacing: 8) {
                    Text(Tr.t("Crew")).dui(20, weight: .semibold).foregroundStyle(BackplaneDesign.text)
                    Text(verbatim: "\(bots.count)").dmono(13, bold: true).foregroundStyle(BackplaneDesign.dim)
                }
                HStack(spacing: 8) {
                    Button { crewAfter = { newThread = Home.chats }; crewSheet = false } label: {
                        Label(Tr.t("New bot"), systemImage: "plus").minimumScaleFactor(0.8).frame(maxWidth: .infinity)
                    }.buttonStyle(DButton(primary: true)).accessibilityIdentifier("data.crew.switch.new")
                    Button { jumpToPane("crew"); crewSheet = false } label: {
                        Label(Tr.t("Crew"), systemImage: "list.bullet").minimumScaleFactor(0.8).frame(maxWidth: .infinity)
                    }.buttonStyle(DButton()).accessibilityIdentifier("data.crew.switch.tab")
                }
            }
            .padding(.horizontal, 16).padding(.top, 24).padding(.bottom, 12).frame(maxWidth: .infinity, alignment: .leading)
            DLine()
            ScrollView {
                VStack(spacing: 0) {
                    ForEach(bots) { b in
                        Button { crewAfter = { path.append(b.thread) }; crewSheet = false } label: { catRow(b) }
                            .buttonStyle(.plain)
                            .accessibilityIdentifier("data.crew.switch.bot." + b.id)
                    }
                }
                .padding(.vertical, 4)
            }
        }
        .background(BackplaneDesign.panel)
        .presentationDetents([.medium, .large])
        .presentationDragIndicator(.visible)
    }

    /// A bot's row: its cat in a column every bot shares (Bub's is larger, the names still line up), the name on a line of its own and, under it,
    /// the status and the machine. A long name or note never pushes the other off the row.
    /// (a tap gesture, not a button: the row it sits in is one)
    private func workFold(_ w: DBotWork) -> some View {
        Image(systemName: w.folded ? "chevron.right" : "chevron.down").font(.system(size: 12, weight: .semibold)).foregroundStyle(BackplaneDesign.faint)
            .frame(width: 44, height: 44).contentShape(Rectangle()).padding(.trailing, -16)
            .highPriorityGesture(TapGesture().onEnded { Task { await client.rowAct("project-fold", w.key) } })
            .accessibilityElement().accessibilityLabel(streamed(Tr.t(w.folded ? "Show" : "Hide"))).accessibilityAddTraits(.isButton).accessibilityIdentifier("data.bot.fold." + w.key)
    }
    /// `fold`: with the chevron over the threads it owns. Folded away, they still say that one asks, failed or works.
    private func catRow(_ b: DBot, fold: Bool = false) -> some View {
        let st = botStatusInfo(b)
        let away = fold && b.work?.folded == true ? b.work : nil
        let word = (away?.needs ?? 0) > 0 ? Tr.t("Needs you") : (away?.failed ?? 0) > 0 ? Tr.t("Failed") : (away?.running ?? 0) > 0 ? Tr.ios_sections_running(n: away?.running ?? 0) : Tr.t(st.word)
        let color = (away?.needs ?? 0) + (away?.failed ?? 0) > 0 ? BackplaneDesign.bad : (away?.running ?? 0) > 0 ? BackplaneDesign.accent : st.tone == "dim" ? BackplaneDesign.dim : botToneColor(st.tone)
        return crewLine(name: b.name, strong: b.uber, status: word, color: color, work: fold ? b.work : nil,
                        // a bot whose machine does not answer: the hub's word for it (asleep, unreachable) stands alone, with no second "away" beside the machine
                        machine: b.mark.map { dAway($0.short, $0.away && b.note.isEmpty) } ?? "") {
            if client.has("cats") { DBouncingBotCat(client: client, look: b.look, color: b.color, size: b.uber ? 40 : 32, bouncing: botNeeds(b)) }
            else { Text(verbatim: "@").dmono(17, bold: true).foregroundStyle(BackplaneDesign.accent) }
        }
    }
    @ViewBuilder private func crewLine<Icon: View>(name: String, strong: Bool = false, status: String, color: Color = BackplaneDesign.dim, work: DBotWork? = nil, machine: String, @ViewBuilder icon: () -> Icon) -> some View {
        if dense {
            // one line: the name, then what it does. In the narrow sidebar a bot at rest has its name alone, for the eye
            let rest = [status, machine].filter { !$0.isEmpty }.joined(separator: " · ")
            HStack(spacing: 8) {
                icon().scaleEffect(0.8).frame(width: 32, height: 40)
                Text(name).dui(15, weight: strong ? .semibold : .medium).foregroundStyle(BackplaneDesign.text).lineLimit(1).truncationMode(.tail)
                Spacer(minLength: 4)
                if !rest.isEmpty, role != .sidebar || color != BackplaneDesign.dim {
                    Text(rest).dui(12).foregroundStyle(color).lineLimit(1).truncationMode(.tail).layoutPriority(role == .sidebar ? 0 : 1)
                }
                if let work { workFold(work) }
            }.padding(.horizontal, 12).frame(minHeight: 44).contentShape(Rectangle())
                .accessibilityElement(children: .ignore).accessibilityLabel(streamed(name)).accessibilityValue(streamed(rest))
        } else { HStack(spacing: 12) {
            icon().frame(width: 44, height: 44)
            VStack(alignment: .leading, spacing: 2) {
                Text(name).dui(16, weight: strong ? .semibold : .medium).foregroundStyle(BackplaneDesign.text).lineLimit(typeSize.isAccessibilitySize ? 3 : 2).multilineTextAlignment(.leading).fixedSize(horizontal: false, vertical: true)
                if !status.isEmpty || !machine.isEmpty {
                    HStack(spacing: 6) {
                        if !status.isEmpty { Text(status).dui(13).foregroundStyle(color).lineLimit(1).layoutPriority(1) }
                        if !status.isEmpty && !machine.isEmpty { Text(verbatim: "·").dui(13).foregroundStyle(BackplaneDesign.faint) }
                        if !machine.isEmpty { Text(machine).dmono(12).foregroundStyle(BackplaneDesign.dim).lineLimit(1) }
                    }
                }
            }
            Spacer(minLength: 0)
            if let work { workFold(work) } else { Image(systemName: "chevron.right").font(.system(size: 12, weight: .semibold)).foregroundStyle(BackplaneDesign.faint) }
        }.padding(.horizontal, 16).padding(.vertical, 6).frame(minHeight: 58).contentShape(Rectangle()) }
    }
    /// A bot's row and, under it, the threads it owns: a project's thread rows, folded by the chevron at its end (the hub keeps the fold, as a project's).
    @ViewBuilder private func botRow(_ b: DBot) -> some View {
        botLine(b)
        if let w = b.work {
            let all = workAll.contains(b.id)
            ForEach(w.shown(all: all)) { t in DataSectionThread(r: t, indent: dense ? 16 : 44, owned: true) { path.append($0) }.farHide(t, client).rowSwipes(t, client).modifier(openRow(t.nav, BackplaneDesign.background)) }
            if w.more > 0 {
                Button { if all { workAll.remove(b.id) } else { workAll.insert(b.id) } } label: {
                    Text(all ? Tr.t("Show fewer") : Tr.web_bots_more(n: String(w.more))).dmono(11).foregroundStyle(BackplaneDesign.faint)
                        .padding(.leading, dense ? 44 : 72).frame(maxWidth: .infinity, minHeight: 44, alignment: .leading).contentShape(Rectangle())
                }.buttonStyle(.plain).dataRow(BackplaneDesign.background).accessibilityIdentifier("data.bot.more." + b.id)
            }
        }
    }
    private func botLine(_ b: DBot) -> some View {
        Button { path.append(b.thread) } label: {
            catRow(b, fold: true)
        }.buttonStyle(.plain).modifier(openRow(b.thread, BackplaneDesign.panel)).accessibilityIdentifier("data.bot." + b.id)
            // Delete bot (a long press on a bot the hub offers it for): asked first, then `bot.delete`
            .contextMenu { if b.delete { Button(Tr.t("Delete bot"), systemImage: "trash", role: .destructive) { botDelete = b } } }
    }
    private func projectHeader(_ p: DProject) -> some View {
        HStack(spacing: 0) {
            Button { toggle(p) } label: {
                HStack(spacing: 8) {
                    Image(systemName: shut.contains(p.id) ? "chevron.right" : "chevron.down").font(.system(size: 11)).foregroundStyle(BackplaneDesign.dim).frame(width: 14)
                    // a project named Backplane: the app's own logo (the hub's `backplane`, which no badge sheet offers)
                    if p.icon == "backplane" { BrandMark(size: 13) } else { Image(systemName: dataBadgeSymbol(p.icon)).font(.system(size: 13)).foregroundStyle(Color(css: p.css) ?? BackplaneDesign.ok) }
                    Text(verbatim: streamed(p.title).uppercased()).dmono(12).foregroundStyle(BackplaneDesign.dim).lineLimit(1)
                    // another machine's project says where it is ("on desktop"); one that is also on a linked machine says so ("also on desktop")
                    let where_ = p.mark.map { dAway(SidebarText.machineLine($0.label), $0.away) } ?? SidebarText.machineLine(p.also)
                    if !where_.isEmpty { Text(where_).dmono(11).foregroundStyle(BackplaneDesign.faint).lineLimit(1).accessibilityIdentifier("data.project.where." + p.id) }
                    if p.waiting > 0 { Text("\(p.waiting)").dmono(11, bold: true).foregroundStyle(BackplaneDesign.bad) }
                    Spacer(minLength: 0)
                }.frame(minHeight: 44).contentShape(Rectangle())
            }.buttonStyle(.plain).accessibilityIdentifier("data.project." + p.id)
            if client.has("terms") {
                Button { path.append(DTermsRoute(project: p.id)) } label: { Image(systemName: "terminal").font(.system(size: 13)).foregroundStyle(BackplaneDesign.dim).frame(width: 44, height: 44).contentShape(Rectangle()) }
                    .buttonStyle(.plain).accessibilityLabel(streamed(Tr.ios_project_terms(project: p.title))).accessibilityIdentifier("data.terms." + p.id)
            }
            if client.has("swarm") && p.mark == nil {
                Button { newSwarm = p.id } label: { Image(systemName: "circle.hexagongrid").font(.system(size: 13)).foregroundStyle(BackplaneDesign.dim).frame(width: 44, height: 44).contentShape(Rectangle()) }
                    .buttonStyle(.plain).accessibilityLabel(streamed(Tr.ios_swarm_new_in(project: p.title))).accessibilityIdentifier("data.swarm.new." + p.id)
            }
            Button { if p.newOn.count > 1 { pickNew = p } else { newThread = p.id } } label: { Image(systemName: "plus").font(.system(size: 14)).foregroundStyle(BackplaneDesign.dim).frame(width: 44, height: 44).contentShape(Rectangle()) }
                .buttonStyle(.plain).accessibilityLabel(streamed(Tr.ios_project_newthread(project: p.title))).accessibilityIdentifier("data.thread.new." + p.id)
        }
        .padding(.leading, 10).padding(.trailing, 2).background(flash == p.id ? BackplaneDesign.accent.opacity(0.18) : Color.clear).id("project." + p.id).dataRow()
        .contextMenu { if client.has("actions") { Button(Tr.t("Rename"), systemImage: "pencil") { projectTitle = p.title; renamingProject = p }; Button(Tr.t("Badge"), systemImage: "paintpalette") { badgeProject = p }; Button(Tr.t("Remove project"), systemImage: "trash", role: .destructive) { projectMenu = p } } }
    }
    private func treeRow(_ r: ThreadGroups.Node<DThread>) -> some View {
        threadRow(r.t, depth: r.depth, kids: r.kids)
    }
    private func threadRow(_ t: DThread, depth: Int = 0, kids: Int = 0) -> some View {
        let on = treeOpen.contains(t.id)
        return Button { path.append(t.id) } label: { DataThreadRow(thread: t, depth: depth, kids: kids, open: on) {
            if on { treeOpen.remove(t.id) } else { treeOpen.insert(t.id) }
            UserDefaults.standard.set(Array(treeOpen), forKey: "data.tree.open")
        } }
            .buttonStyle(.plain).modifier(openRow(t.id, BackplaneDesign.panel))
            .contextMenu { if client.has("actions") { DataThreadActions(client: client, thread: t, renaming: $renaming, deleting: $deleting) } }
            .swipeActions(edge: .trailing, allowsFullSwipe: false) {
                if client.has("actions") {
                    Button(streamed(Tr.t(t.settled ? "Unsettle" : "Settle"))) { Task { await client.threadAct(t.id, t.settled ? "unsettle" : "settle") } }.tint(BackplaneDesign.ok)
                }
            }
            .onAppear { client.prefetch(t.id) }
            .accessibilityIdentifier("data.thread.row." + t.id)
    }
    struct Wrapped: Identifiable { var id: String }
}

// Who holds each lock, on the home list; a tap opens the holder's thread.
struct DataLocksStrip: View {
    @Bindable var client: DataClient
    @Binding var path: NavigationPath
    var body: some View {
        VStack(alignment: .leading, spacing: 3) {
            Text(Tr.t("LOCKS")).dmono(11).foregroundStyle(BackplaneDesign.dim)
            ForEach(client.locks) { l in
                Button { if !l.thread.isEmpty { path.append(l.thread) } } label: {
                    HStack(spacing: 8) { Text(l.name).dmono(12).lineLimit(1); Text(Tr.t(l.line)).dmono(11).foregroundStyle(BackplaneDesign.dim).lineLimit(1); Spacer(); if l.waiting > 0 { Text(Tr.ios_lock_waiting(n: l.waiting)).dmono(11).foregroundStyle(BackplaneDesign.dim) } }
                }.accessibilityIdentifier("data.lock.\(l.name)")
            }
        }.padding(.horizontal, 12).padding(.vertical, 6).background(BackplaneDesign.panel)
    }
}

struct DataConnectionBanner: View {
    let client: DataClient
    var body: some View {
        VStack(spacing: 0) {
            // the hub's words around a restart (HubRestart) in place of the usual look
            if case .note(let text) = client.restartLine {
                HStack(spacing: 8) {
                    DDot(color: BackplaneDesign.warn, size: 8)
                    Text(Tr.t(text)).dui(13).lineLimit(2).accessibilityIdentifier("data.connection.restart")
                    Spacer()
                    NavigationLink(value: DPage(name: "hub")) { Text(Tr.t("Hub")) }.dui(13, weight: .semibold).foregroundStyle(BackplaneDesign.accent).accessibilityIdentifier("conn.hub")
                }.padding(.horizontal, 12).padding(.vertical, 8).background(BackplaneDesign.raised)
            } else {
            HStack(spacing: 8) {
                DDot(color: client.conn == .connecting ? BackplaneDesign.warn : BackplaneDesign.bad, size: 8)
                VStack(alignment: .leading, spacing: 2) {
                    Text(client.conn == .connecting ? Tr.ios_conn_connecting(hub: client.hubDisplayName) : Tr.t("Offline · showing what this phone has saved")).dui(13)
                    if client.conn == .offline, !client.failure.isEmpty { Text(Tr.t(client.failure)).dui(12).foregroundStyle(BackplaneDesign.dim).lineLimit(2) }
                }
                Spacer(minLength: 8)
                HStack(spacing: 12) {
                    NavigationLink(value: DPage(name: "hub")) { Text(Tr.t("Hub")) }.buttonStyle(DButton(compact: true)).accessibilityIdentifier("conn.hub")
                    if client.conn == .offline { Button(Tr.t("Retry")) { client.connect() }.buttonStyle(DButton(primary: true, compact: true)) }
                }
            }.padding(.horizontal, 12).padding(.vertical, 8).background(BackplaneDesign.raised)
            }
            DLine()
        }.accessibilityIdentifier("data.connection.banner")
    }
}

/// The title menu's machines: which one's work the lists show, in the hub's own labels (none with no linked machine).
struct DataMachineItems: View {
    let client: DataClient
    var body: some View {
        if !client.chips.isEmpty {
            Section(Tr.t("Show work on")) {
                ForEach(client.chips) { c in
                    Button { client.pickMachine(c.value) } label: {
                        // a menu row says its second line in words: a machine that does not answer, or the hub's own
                        if c.on { Label(streamed(c.displayLabel), systemImage: "checkmark") } else { Text(streamed(c.displayLabel)) }
                        if c.away { Text(Tr.t("Offline")) } else if c.value == "@here" { Text(Tr.t("This hub")) }
                    }.accessibilityLabel(streamed(c.displayHint)).accessibilityIdentifier("data.machine." + (c.value.isEmpty ? "all" : c.value))
                }
            }
        }
    }
}

struct DataThreadRow: View {
    let thread: DThread
    var depth = 0, kids = 0, open = false
    var toggle: () -> Void = {}
    var body: some View {
        HStack(alignment: .top, spacing: 8) {
            // a parent's chevron (left of its dot) shows or hides its subagents and subthreads; a child sits a step in
            HStack(alignment: .top, spacing: 0) {
                Group {
                    if kids > 0 {
                        Image(systemName: open ? "chevron.down" : "chevron.right").font(.system(size: 10)).foregroundStyle(BackplaneDesign.faint)
                            .frame(width: 22, height: 22).contentShape(Rectangle().inset(by: -11)).highPriorityGesture(TapGesture().onEnded { toggle() })
                            .accessibilityLabel(streamed(open ? Tr.ios_kids_hide(n: kids) : Tr.ios_kids_show(n: kids))).accessibilityAddTraits(.isButton).accessibilityIdentifier("data.thread.kids." + thread.id)
                    } else { Color.clear.frame(width: 22, height: 22) }
                }.padding(.top, -2)
                DStatusDot(thread: thread).padding(.top, 5).frame(width: 14)
            }
            VStack(alignment: .leading, spacing: 2) {
                HStack(spacing: 6) {
                    if thread.pinned { Image(systemName: "pin.fill").font(.system(size: 9)).foregroundStyle(BackplaneDesign.accent) }
                    if !thread.provider.isEmpty { ProviderMark(provider: thread.provider, size: 12) }
                    Text(thread.title.isEmpty ? Tr.t("New thread") : thread.title).dui(15, weight: .medium).foregroundStyle(BackplaneDesign.text).lineLimit(2).multilineTextAlignment(.leading)
                }
                if !thread.preview.isEmpty { Text(thread.preview.replacingOccurrences(of: "**", with: "").replacingOccurrences(of: "`", with: "")).dui(13).foregroundStyle(BackplaneDesign.dim).lineLimit(1) }
            }
            Spacer(minLength: 0)
            if kids > 0 && !open { Text("\(kids)").dmono(11).foregroundStyle(BackplaneDesign.faint) }
            if thread.waiting > 0 { Text("\(thread.waiting)").dmono(11, bold: true).foregroundStyle(BackplaneDesign.bad) }
            // another machine's thread: its machine's short name before the age, quiet; dimmer with "away" when that machine did not answer
            if let m = thread.mark { Text(dAway(m.short, m.away)).dmono(11).foregroundStyle(BackplaneDesign.faint).accessibilityIdentifier("data.thread.mark." + thread.id) }
            Text(dAgo(thread.updatedAt)).dmono(11).foregroundStyle(BackplaneDesign.faint)
        }
        .padding(.leading, 4 + 16 * CGFloat(min(depth, 4))).padding(.trailing, 12).padding(.vertical, 8).frame(minHeight: 44).opacity(thread.mark?.away == true ? 0.5 : thread.settled ? 0.55 : 1).contentShape(Rectangle())
    }
}

// MARK: new project / new thread

struct DataNewProjectSheet: View {
    let client: DataClient
    @Environment(\.dismiss) private var dismiss
    @State private var folderRead = FolderRead()
    @State private var dirs: DDirs?
    @State private var path = ""
    @State private var error = ""
    @State private var busy = false
    // Clone from git (feature clone): the second way in, its form kept while the sheet is open
    @State private var cloning = false
    @State private var clone = CloneForm()

    private func row(_ name: String, _ icon: String, _ to: String) -> some View { DataDirRow(name: name, icon: icon) { Task { await go(to) } } }
    var body: some View {
        NavigationStack {
            VStack(alignment: .leading, spacing: 0) {
                if client.has("clone") { DataProjectModes(clone: $cloning) }
                if cloning && client.has("clone") { DataCloneView(client: client, form: clone, finish: finish) } else { folder }
            }
            .background(BackplaneDesign.panel)
            .dataBar(Tr.t("New project"), back: false)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button(Tr.t("Cancel")) { dismiss() }.dmono(13) }.dflat()
                ToolbarItem(placement: .confirmationAction) {
                    if cloning && client.has("clone") {
                        if clone.job == nil { Button(Tr.t("Clone")) { Task { await clone.start(client) } }.dmono(13, bold: true).disabled(!clone.canStart).accessibilityIdentifier("data.clone.go") }
                    } else {
                        Button(Tr.t("Add")) { Task { await add() } }.dmono(13, bold: true).disabled(busy || path.trimmingCharacters(in: .whitespaces).isEmpty).accessibilityIdentifier("data.project.add.confirm")
                    }
                }.dflat()
            }
            .task { if dirs == nil && path.isEmpty { await go(nil) } }
            // `/project <address>`: open on Clone from git with that repository and the message after it
            .onAppear { if let c = client.pendingClone { client.pendingClone = nil; cloning = true; clone.repoText = c.repo; clone.text = c.text } }
        }.dataSheet()
    }
    // a done clone: its thread, else its project, else just close
    private func finish(_ a: Clone.After) {
        switch a {
        case .thread(let t): client.pendingThread = t
        case .project(let p): client.focusProject = p
        case .stay, .dismiss: break
        }
        dismiss()
    }
    private var folder: some View {
        VStack(alignment: .leading, spacing: 0) {
            TextField(Tr.t("Folder on the hub's computer"), text: Binding(get: { path }, set: { path = $0; folderRead.edited = true })).dmono(13).textInputAutocapitalization(.never).autocorrectionDisabled()
                .padding(.horizontal, 10).frame(height: 40).dbox().padding(12).accessibilityIdentifier("data.project.path")
            if !error.isEmpty { Text(Tr.t(error)).dmono(12).foregroundStyle(BackplaneDesign.bad).padding(.horizontal, 12).padding(.bottom, 8) }
            DLine()
            List {
                if let d = dirs {
                    if d.parent != d.path { row("..", "arrow.up.left", d.parent) }
                    ForEach(d.dirs, id: \.self) { n in row(n, "folder", d.path.hasSuffix("/") ? d.path + n : d.path + "/" + n) }
                }
            }.listStyle(.plain).scrollContentBackground(.hidden).environment(\.defaultMinListRowHeight, 1)
        }
    }
    private func go(_ p: String?) async {
        let request = folderRead.begin()
        do {
            let d = try await client.dirs(p)
            guard !Task.isCancelled, folderRead.accepts(request) else { return }
            dirs = d; error = ""
            if folderRead.fillsPath(request) { path = d.path }
        } catch {
            guard !Task.isCancelled, folderRead.accepts(request) else { return }
            self.error = error.localizedDescription
        }
    }
    private func add() async {
        busy = true; defer { busy = false }
        do { _ = try await client.addProject(path: path.trimmingCharacters(in: .whitespaces)); dismiss() } catch { self.error = error.localizedDescription }
    }
}

struct DataNewThreadSheet: View {
    let client: DataClient
    let project: String
    let started: (String) -> Void
    @Environment(\.dismiss) private var dismiss
    @State private var text = ""
    // the words are on disk as they are typed, as a thread's draft: Cancel and an app the system ended keep them, until the thread exists
    @State private var box = ""
    @State private var error = ""
    @State private var busy = false
    @State private var choice = DNewThreadChoice()
    @State private var chip = ""
    @State private var approval = "" // the approval level it starts with, the hub's word
    /// The picker, on the page named ("": the agent's). One value for both: a sheet shown by a flag was built with the page from before the tap.
    private struct Picking: Identifiable { let id: String }
    @State private var picking: Picking?
    // a thread can start with pictures or videos, as a reply carries them: Attach (a photo/video, or one taken now) and Draw, sent with the first message
    @State private var pending: [Data] = []
    @State private var pendingVideos: [URL] = []
    @State private var picked: [PhotosPickerItem] = []
    @State private var photoLibrary = false
    @State private var camera = false
    @State private var drawing = false
    private var owner: DProject? { client.projects.first { $0.id == project || $0.newOn.contains { $0.value == project } } }
    // where it runs (D6): the hub's choice first ("runs on desktop"); the line opens the machine picker when the project is on more than one
    @State private var target = ""
    @State private var pickRun = false
    // the box is ready to type in as the sheet opens (the keyboard comes up with it), as the desktop's composer is
    @FocusState private var typing: Bool
    private var runTo: String { target.isEmpty ? project : target }
    /// A Start pressed here that the hub has not answered: the sheet shows what it goes with, and every change takes it back.
    private var wait: StartWait? { box.isEmpty ? nil : client.waiting(box) }
    private var starting: Bool { busy || client.starting.contains(box) }
    @State private var minute = 0 // it grows too old while the sheet is open
    private var goes: Bool { _ = minute; return !box.isEmpty && client.goesByItself(box) }
    private var whereLine: String {
        guard let o = owner else { return "" }
        let chosen = o.newOn.first(where: { $0.value == runTo })
        if !o.runsOn.isEmpty && (chosen == nil || chosen == o.newOn.first) {
            return SidebarText.machineLine(o.runsOn, local: !(o.newOn.first?.value ?? o.id).contains("~"))
        }
        if let w = chosen, o.newOn.count > 1 || o.mark != nil { return w.line }
        return ""
    }

    var body: some View {
        sheet
        // the opening of the sheet fills these from the waiting Start itself: only what differs from it takes it back
        .onChange(of: choice) { if let w = wait, DNewThreadChoice(kept: w.choice) != choice { client.takeBack(box) } }
        .onChange(of: runTo) { if let w = wait, w.project != runTo { client.takeBack(box) } }
        .onChange(of: pending) { if wait != nil, pending != client.waitPictures(box) { client.takeBack(box) } }
        .onChange(of: pendingVideos) { if !pendingVideos.isEmpty { client.takeBack(box) } }
        .onChange(of: client.startEnd) { ended() }
        .task(id: wait) { while wait != nil, !Task.isCancelled { try? await Task.sleep(for: .seconds(60)); minute += 1 } }
    }
    private var sheet: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack {
                Text(project == Home.chats ? Tr.t("New chat") : owner?.title ?? Tr.t("New thread")).dmono(14, bold: true).lineLimit(1); Spacer()
                Button(Tr.t("Cancel")) { dismiss() }.dmono(13).foregroundStyle(BackplaneDesign.dim)
            }
            if !whereLine.isEmpty {
                Button { if (owner?.newOn.count ?? 0) > 1 { pickRun = true } } label: { Text(whereLine + ((owner?.newOn.count ?? 0) > 1 ? " ▾" : "")).dmono(11).foregroundStyle(BackplaneDesign.faint) }
                    .buttonStyle(.plain).accessibilityIdentifier("data.thread.new.where")
                    .confirmationDialog(owner?.title ?? "", isPresented: $pickRun) { ForEach(owner?.newOn ?? [], id: \.value) { n in Button(streamed(n.displayLabel)) { target = n.value } } }
            }
            ZStack(alignment: .topLeading) {
                TextEditor(text: $text).dmono(13).scrollContentBackground(.hidden).padding(6).focused($typing)
                    .onAppear { if box.isEmpty { open() }; typing = true }
                    .onChange(of: text) { old, t in client.typedNew(box, old, t, busy: starting) }.accessibilityIdentifier("data.thread.new.text")
                if text.isEmpty { Text(Tr.t("What should it do?")).dmono(13).foregroundStyle(BackplaneDesign.faint).padding(.horizontal, 11).padding(.vertical, 14).allowsHitTesting(false) }
            }.frame(minHeight: 120).dbox(BackplaneDesign.accent)
            if !error.isEmpty { Text(Tr.t(error)).dmono(12).foregroundStyle(BackplaneDesign.bad) }
            else if wait != nil, !starting { waitLine }
            DataPendingPics(pending: $pending)
            if !pendingVideos.isEmpty {
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 10) {
                        ForEach(pendingVideos, id: \.self) { u in
                            DataPendingVideoThumb(url: u) {
                                pendingVideos.removeAll { $0 == u }
                                try? FileManager.default.removeItem(at: u)
                            }
                        }
                    }
                }.accessibilityIdentifier("data.thread.new.videos")
            }
            HStack(spacing: 6) {
                if client.has("picker") {
                    let pv = choice.provider.flatMap { $0.isEmpty ? nil : $0 } ?? ProviderMarks.providerOfChip(chip)
                    Button { picking = Picking(id: "") } label: {
                        HStack(spacing: 6) {
                            if !pv.isEmpty { ProviderMark(provider: pv, size: 14) }
                            Text(chip.isEmpty ? " " : chip).dmono(12).foregroundStyle(BackplaneDesign.text).lineLimit(1)
                        }
                        .padding(.horizontal, 10).frame(maxWidth: .infinity, minHeight: 40, alignment: .leading).dbox(fill: BackplaneDesign.panel)
                    }
                        .buttonStyle(.plain).accessibilityLabel(streamed(Tr.ios_model_label(model: chip))).accessibilityIdentifier("data.thread.new.model")
                } else { Spacer() }
                Menu {
                    Button(Tr.t("Choose a photo"), systemImage: "photo") { photoLibrary = true }
                    if UIImagePickerController.isSourceTypeAvailable(.camera) { Button(Tr.t("Take a photo"), systemImage: "camera") { camera = true } }
                } label: {
                    Image(systemName: "paperclip").font(.system(size: 15)).foregroundStyle(BackplaneDesign.dim).frame(width: 40, height: 40).dbox(fill: BackplaneDesign.panel)
                }
                .disabled(!client.canSendImages || pending.count >= 4).accessibilityLabel(Tr.t("Attach pictures")).accessibilityIdentifier("data.thread.new.attach")
                Button { drawing = true } label: {
                    Image(systemName: "pencil.tip").font(.system(size: 15)).foregroundStyle(client.canSendImages ? BackplaneDesign.dim : BackplaneDesign.faint).frame(width: 40, height: 40).dbox(fill: BackplaneDesign.panel)
                }
                .disabled(!client.canSendImages || pending.count >= 4).accessibilityLabel(Tr.t("Draw")).accessibilityIdentifier("data.thread.new.draw")
                startButton
            }
            if !approval.isEmpty {
                Button { picking = Picking(id: DataPickerSheet.more) } label: { Text(Tr.native_thread_permissions_current(mode: Tr.t(approval))).dmono(11).foregroundStyle(BackplaneDesign.faint).lineLimit(1) }
                    .buttonStyle(.plain).accessibilityIdentifier("data.thread.new.approval")
            }
            Spacer(minLength: 0)
        }
        .padding(14).background(BackplaneDesign.panel)
        .presentationDetents([.medium, .large]).dataSheet()
        .sheet(item: $picking) { DataPickerSheet(client: client, thread: nil, choice: $choice, start: $0.id) }
        .fullScreenCover(isPresented: $drawing) { DataPadView { add([$0]) } }
        .photosPicker(isPresented: $photoLibrary, selection: $picked, maxSelectionCount: max(1, 4 - pending.count - pendingVideos.count), matching: .any(of: [.images, .videos]))
        .fullScreenCover(isPresented: $camera) { DCamera { d in camera = false; if let d { add([d]) } }.ignoresSafeArea() }
        .onChange(of: picked) { _, items in
            guard !items.isEmpty else { return }
            Task {
                var raw: [Data] = []
                for it in items {
                    if VideoMedia.isVideoItem(it) {
                        if let movie = try? await it.loadTransferable(type: PickedMovie.self) {
                            if pending.count + pendingVideos.count < 4 { pendingVideos.append(movie.url) }
                        }
                    } else if let d = try? await it.loadTransferable(type: Data.self) {
                        raw.append(d)
                    }
                }
                picked = []
                if !raw.isEmpty { add(raw) }
            }
        }
        .task(id: choice) { if client.has("picker"), let p = try? await client.picker(thread: nil, choice) { chip = p.chip; approval = p.approval } }
        .onChange(of: client.conn) { _, c in error = BoxDraft.still(error, online: c == .online) }
    }
    private var waitLine: some View {
        Text(Tr.k(goes ? "action.state.reserved" : "surface.not.sent")).dmono(12).foregroundStyle(goes ? BackplaneDesign.dim : BackplaneDesign.bad).accessibilityIdentifier("data.thread.new.wait")
    }
    @ViewBuilder private var startButton: some View {
        if goes, !starting {
            Button(Tr.k("queue.edit")) { client.takeBack(box); typing = true }.buttonStyle(DButton()).accessibilityIdentifier("data.thread.new.edit")
        } else {
            Button(streamed(Tr.t(starting ? "Starting…" : "Start"))) { Task { await start() } }.buttonStyle(DButton(primary: true)).disabled(starting).accessibilityIdentifier("data.thread.new.start")
        }
    }
    private func open() {
        box = client.box("new/" + project); text = client.drafts[box] ?? ""
        if let w = wait { choice = DNewThreadChoice(kept: w.choice); target = w.project; pending = client.waitPictures(box) }
        // a thread made while no sheet was open is in the list; a refusal is said whenever the sheet is opened
        if let e = client.startSeen(box) { error = e.refusal }
    }
    /// The thread is there: it opens. Or the hub said no.
    private func ended() {
        guard let e = client.startSeen(box) else { return }
        if e.thread.isEmpty { error = e.refusal } else { dismiss(); started(e.thread) }
    }
    private func start() async {
        error = ""
        guard !starting else { return }
        if pendingVideos.isEmpty { return client.start(box, project: runTo, choice: choice, images: pending) }
        // videos go up from this sheet, so this one does not wait
        client.takeBack(box); busy = true; defer { busy = false }
        let text = text, hub = client.usingKey, movies = pendingVideos
        do {
            let t = try await client.createThread(project: runTo, text: "", choice: choice, images: [], box: box)
            let uploaded = try await BoxDraft.uploadVideos(movies) { u in
                guard hub == client.usingKey, movies == pendingVideos else { throw DError(code: "upload", message: Tr.k("upload.failed")) }
                let file = try await client.attachFile(t.id, url: u)
                guard hub == client.usingKey, movies == pendingVideos else { throw DError(code: "upload", message: Tr.k("upload.failed")) }
                return file
            } remove: { try? FileManager.default.removeItem(at: $0) }
            pendingVideos = []
            client.send(t.id, text, images: pending, files: uploaded)
            client.boxSent(box, text)
            dismiss(); started(t.id)
        } catch { self.error = error.localizedDescription }
    }
    // pictures chosen, taken or drawn: shrunk off the main thread, at most four to a message (as the thread's composer)
    private func add(_ raw: [Data]) {
        Task {
            let small = await Task.detached { raw.compactMap { DataClient.prepared($0) } }.value
            pending = Array((pending + small).prefix(4))
        }
    }
}

// MARK: one thread

/// One probe per conversation. The VStack lays out all rows, so its
/// measured height includes merged folds and removal of the final header.
@MainActor final class DPrependPosition {
    weak var probe: DPrependProbe.View?
    /// Where each row is (DRowMark): the views die with their rows.
    let marks = NSMapTable<NSString, UIView>.strongToWeakObjects()
    func sample() -> DScrollSample? { probe?.scroller.map(DScrollSample.init) }
    func capture() { guard latest.allowsPrependCapture else { return }; probe?.capture() }
    /// The end is where the list is going (ThreadScrollLogic.settled): set with each scroll of ours to it, dropped when the reader or we go elsewhere.
    var endWanted = true
    private var reading: ThreadScrollLogic.ReadingAnchor?
    var reflowing: Bool {
        guard let reading, let s = probe?.scroller else { return false }
        return abs(reading.width - s.readableWidth) >= 0.5
    }
    /// Sent with each scroll of ours to the end. It may move nothing (a word more on the last line), and then only this has the list settle.
    let wants = PassthroughSubject<Void, Never>()
    func wantEnd() {
        endWanted = true
        if latest.allowsWantReschedule { wants.send() }
    }

    /// A tap outranks an earlier fling. Keep one check for when UIKit lets go,
    /// even if the scroll phase still says the reader is moving.
    private(set) var latest = ThreadScrollLogic.LatestJump()
    var latestPending: Bool { latest.pending }
    var isDecelerating: Bool { probe?.scroller?.isDecelerating ?? false }
    func jumpToLatest(fallback: () -> Void) -> Bool {
        reading = nil
        probe?.cancelCapture()
        latest.begin()
        endWanted = true
        defer { wants.send() }
        if let s = probe?.scroller {
            #if DEBUG && targetEnvironment(simulator)
            let flinging = s.isDecelerating
            defer {
                if flinging && !s.isDecelerating && abs(s.contentOffset.y + s.bounds.height - s.adjustedContentInset.bottom - s.contentSize.height) <= 1 {
                    DataClient.shared.gateInterrupted = true
                }
            }
            #endif
            return ThreadScrollLogic.LatestJump.interrupt(touching: s.isTracking || s.isDragging, cancelPan: {
                // Stop the current recognizer, including its eventual fling.
                // Re-enable immediately so the very next drag can take over.
                let pan = s.panGestureRecognizer
                if pan.isEnabled { pan.isEnabled = false; pan.isEnabled = true }
            }, stop: {
                if #available(iOS 17.4, *) { s.stopScrollingAndZooming() }
                else { s.setContentOffset(s.contentOffset, animated: false) }
            }, move: { moveToLatest(s) })
        }
        var tx = Transaction(); tx.disablesAnimations = true
        withTransaction(tx) { fallback() }
        return false
    }
    private func moveToLatest(_ s: UIScrollView) -> Bool? {
        ThreadScrollLogic.jumpToLatest(contentHeight: s.contentSize.height, viewportHeight: s.bounds.height,
                                       topInset: s.adjustedContentInset.top, bottomInset: s.adjustedContentInset.bottom) { y in
            if abs(s.contentOffset.y - y) > 1 {
                s.setContentOffset(CGPoint(x: s.contentOffset.x, y: y), animated: false)
            }
            return s.contentOffset.y
        }
    }
    /// A finger touched a row, or a run was opened or shut (VoiceOver does so without one): what they look at is what that opened, and if it leaves the
    /// end below, so do they, before a reply's next words.
    private(set) var touchedAt: TimeInterval = 0
    func touched(began: Bool = false) {
        if began { latest.touchBegan() }
        touchedAt = ProcessInfo.processInfo.systemUptime
        opening = false
    }
    /// A thread is being opened at its end. The list goes to its end before the title bar and the home bar are known; when they come it is moved off it
    /// by their height, and would show so until the rest of what the phone has of the thread is in the list, a frame or a few later (the hub and the
    /// line have no part in it). That ends this, and so does any scroll that is not ours to the end, and a second in any case.
    var opening = false { didSet { if opening { openedAt = ProcessInfo.processInfo.systemUptime } } }
    private var openedAt: TimeInterval = 0
    /// The list goes elsewhere than to its end, by its reader's doing or ours.
    func leaveEnd() { reading = nil; latest.cancel(); endWanted = false; opening = false }
    /// In the layout pass that brings the bars, before anything is drawn.
    func holdEnd() {
        guard opening else { return }
        guard ProcessInfo.processInfo.systemUptime - openedAt < 1, !scrolledForThem else { opening = false; return }
        guard let s = probe?.scroller, s.window != nil, !s.isTracking, !s.isDragging, !s.isDecelerating else { return }
        if let y = ThreadScrollLogic.settled(offset: s.contentOffset.y, contentHeight: s.contentSize.height, viewportHeight: s.bounds.height,
                                             topInset: s.adjustedContentInset.top, bottomInset: s.adjustedContentInset.bottom, atEnd: true, wanted: true).offset { s.bounds.origin.y = y }
    }
    /// UIKit is scrolling the list this moment, for a tap on the status bar, VoiceOver or a keyboard: a scroll of ours would end theirs before it showed.
    var scrolledForThem: Bool {
        guard #available(iOS 17.4, *) else { return false }
        return probe?.scroller?.isScrollAnimating ?? false
    }
    /// Only measure once the reader stops. DRowMark already tracks thread rows for history loads.
    private func rememberRow(in s: UIScrollView) {
        let top = s.bounds.minY + s.adjustedContentInset.top
        let bottom = s.bounds.maxY - s.adjustedContentInset.bottom
        reading = nil
        for case let (id as NSString, view as UIView) in marks.dictionaryRepresentation() where view.window != nil {
            let row = view.convert(view.bounds, to: s)
            guard row.maxY > top, row.minY < bottom, row.minY < (reading?.row.minY ?? .infinity) else { continue }
            reading = .init(id: id as String, width: s.readableWidth, row: row, visibleTop: top)
        }
    }

    /// Puts the list where it belongs, and answers whether its reader is at the end; nil while a finger or a fling has it.
    func settle(atEnd: Bool) -> (atEnd: Bool, latestFailed: Bool)? {
        guard let s = probe?.scroller else { return nil }
        let ready = !s.isTracking && !s.isDragging && !s.isDecelerating && !scrolledForThem
        if let outcome = latest.resolve(
            canSettle: ready,
            contentHeight: s.contentSize.height, viewportHeight: s.bounds.height,
            topInset: s.adjustedContentInset.top, bottomInset: s.adjustedContentInset.bottom
        ) { y in
            if abs(s.contentOffset.y - y) > 1 {
                s.setContentOffset(CGPoint(x: s.contentOffset.x, y: y), animated: false)
            }
            return s.contentOffset.y
        } {
            switch outcome {
            case .waiting: return nil
            case .arrived:
                endWanted = false
                return (true, false)
            case .failed:
                endWanted = false
                return (false, true)
            }
        }
        guard ready, s.readableWidth > 0, s.bounds.height > 0 else { return nil }
        if !atEnd, let reading, let view = marks.object(forKey: reading.id as NSString), view.window != nil {
            let inset = s.adjustedContentInset
            let end = ThreadScrollLogic.maxOffset(contentHeight: s.contentSize.height, viewportHeight: s.bounds.height,
                                                   topInset: inset.top, bottomInset: inset.bottom)
            if let y = reading.offset(after: view.convert(view.bounds, to: s), width: s.readableWidth,
                                      topInset: inset.top, end: end), abs(y - s.bounds.minY) > 0.5 {
                s.bounds.origin.y = y
            }
        }
        let to = ThreadScrollLogic.settled(offset: s.contentOffset.y, contentHeight: s.contentSize.height, viewportHeight: s.bounds.height,
                                           topInset: s.adjustedContentInset.top, bottomInset: s.adjustedContentInset.bottom, atEnd: atEnd, wanted: endWanted)
        endWanted = false
        if let y = to.offset { s.bounds.origin.y = y }
        if to.atEnd { reading = nil } else { rememberRow(in: s) }
        return (to.atEnd, false)
    }
    /// iOS 17 only: SwiftUI reports no scroll geometry there, so the probe reads it from the scroll view.
    let samples = PassthroughSubject<DScrollSample, Never>()
    /// iOS 17 only: true as a drag begins, false once the list is at rest after it.
    let motion = PassthroughSubject<Bool, Never>()
}

private extension UIScrollView {
    var readableWidth: CGFloat { bounds.width - adjustedContentInset.left - adjustedContentInset.right }
}

struct DScrollSample {
    let offsetY, topInset, contentHeight, viewportHeight, viewportWidth, visibleMaxY: Double
    @MainActor init(_ s: UIScrollView) {
        offsetY = s.contentOffset.y; topInset = s.adjustedContentInset.top; contentHeight = s.contentSize.height
        viewportWidth = s.readableWidth; viewportHeight = s.bounds.height; visibleMaxY = s.contentOffset.y + s.bounds.height - s.adjustedContentInset.bottom
    }
}

/// Behind each row of a conversation: where the row is, for the reader's place when a page lands (DPrependProbe).
struct DRowMark: UIViewRepresentable {
    let id: String
    let position: DPrependPosition
    func makeUIView(context: Context) -> UIView {
        let v = UIView(); v.isUserInteractionEnabled = false; v.isAccessibilityElement = false
        position.marks.setObject(v, forKey: id as NSString)
        return v
    }
    func updateUIView(_ v: UIView, context: Context) { position.marks.setObject(v, forKey: id as NSString) }
}

/// Whether SwiftUI reports the scroll itself (iOS 18). A debug run can take iOS 17's path on a newer system: BACKPLANE_SCROLL17=1.
enum DScrollCompat {
    @MainActor static var assisted: Bool { UIAccessibility.isVoiceOverRunning || UIAccessibility.isSwitchControlRunning }
    /// VoiceOver, Switch Control and a keyboard scroll with no finger on the list: such a scroll is the reader's too (ThreadScrollLogic.movedUp).
    @MainActor static var fingerless: Bool { assisted || GCKeyboard.coalesced != nil }
    static let old: Bool = {
        #if DEBUG
        if ProcessInfo.processInfo.environment["BACKPLANE_SCROLL17"] == "1" { return true }
        #endif
        if #available(iOS 18.0, *) { return false }
        return true
    }()
}

/// Notes each touch on the list and takes no part in it: it recognizes nothing, and neither stops nor waits for another.
private final class DTouchNote: UIGestureRecognizer {
    var note: (Bool) -> Void = { _ in }
    override func canPrevent(_: UIGestureRecognizer) -> Bool { false }
    override func canBePrevented(by _: UIGestureRecognizer) -> Bool { false }
    override func touchesBegan(_: Set<UITouch>, with _: UIEvent) { note(true) }
    override func touchesEnded(_: Set<UITouch>, with _: UIEvent) { note(false); state = .failed }
    override func touchesCancelled(_: Set<UITouch>, with _: UIEvent) { state = .failed }
}

struct DPrependProbe: UIViewRepresentable {
    let position: DPrependPosition
    final class View: UIView {
        private weak var scroll: UIScrollView?
        private var pending: (rows: [ThreadScrollLogic.RowPlace], height: CGFloat, offset: CGFloat, time: TimeInterval)?
        var scroller: UIScrollView? {
            var parent = superview
            while let p = parent, !(p is UIScrollView) { parent = p.superview }
            return parent as? UIScrollView
        }
        private func minY(_ id: String, in s: UIScrollView) -> Double? {
            guard let v = position?.marks.object(forKey: id as NSString), v.window != nil else { return nil }
            return v.convert(v.bounds, to: s).minY
        }
        func cancelCapture() { pending = nil }
        func capture() {
            guard let s = scroller, bounds.height > 0 else { return }
            scroll = s
            var rows: [ThreadScrollLogic.RowPlace] = []
            for case let (id as NSString, v as UIView) in (position?.marks.dictionaryRepresentation() ?? [:]) where v.window != nil {
                let r = v.convert(v.bounds, to: s)
                if r.maxY > s.bounds.minY, r.minY < s.bounds.maxY { rows.append(.init(id: id as String, minY: r.minY)) }
            }
            pending = (rows.sorted { $0.minY < $1.minY }, bounds.height, s.bounds.minY, ProcessInfo.processInfo.systemUptime)
        }
        private lazy var touches: DTouchNote = {
            let t = DTouchNote(); t.cancelsTouchesInView = false; t.delaysTouchesEnded = false
            t.note = { [weak self] began in self?.position?.touched(began: began) }
            return t
        }()
        // iOS 17: one sample a run loop, after layout, never from inside it
        weak var position: DPrependPosition?
        private var watches: [NSKeyValueObservation] = []
        private var queued = false
        private weak var pan: UIPanGestureRecognizer?
        private var settle: Task<Void, Never>?
        override func didMoveToWindow() {
            super.didMoveToWindow()
            touches.view?.removeGestureRecognizer(touches)
            if window != nil, let scroller { scroller.addGestureRecognizer(touches) }
            if window != nil, position?.latestPending == true { position?.wants.send() }
            guard DScrollCompat.old else { return }
            watches = []; settle?.cancel()
            pan?.removeTarget(self, action: nil); pan = nil
            guard window != nil else { return }
            guard let scroller else { return }
            watches = [
                scroller.observe(\.contentOffset) { [weak self] s, _ in MainActor.assumeIsolated { self?.sample(s) } },
                scroller.observe(\.contentSize) { [weak self] s, _ in MainActor.assumeIsolated { self?.sample(s) } },
                scroller.observe(\.contentInset) { [weak self] s, _ in MainActor.assumeIsolated { self?.sample(s) } },
            ]
            // the finger itself: a drag let go at rest moves nothing, so the offset cannot tell it ended
            pan = scroller.panGestureRecognizer
            pan?.addTarget(self, action: #selector(panned))
        }
        /// The insets the system adds (bars, the keyboard) come through here, and may change nothing else.
        override func safeAreaInsetsDidChange() {
            super.safeAreaInsetsDidChange()
            if DScrollCompat.old, let scroller { sample(scroller) }
        }
        @objc private func panned(_ g: UIPanGestureRecognizer) {
            guard let s = g.view as? UIScrollView else { return }
            switch g.state {
            case .began: settle?.cancel(); position?.motion.send(true)
            case .ended, .cancelled, .failed:
                settle?.cancel()
                settle = Task { [weak self, weak s] in
                    repeat {
                        try? await Task.sleep(for: .milliseconds(80))
                        if Task.isCancelled { return }
                    } while s.map { $0.isDragging || $0.isDecelerating } ?? false
                    self?.position?.motion.send(false)
                }
            default: break
            }
        }
        private func sample(_ s: UIScrollView) {
            guard !queued else { return }
            queued = true
            DispatchQueue.main.async { [weak self, weak s] in
                guard let self else { return }
                queued = false
                guard let s else { return }
                position?.samples.send(DScrollSample(s))
            }
        }
        override func layoutSubviews() {
            super.layoutSubviews()
            position?.holdEnd()
            guard let prior = pending, let scroll else { return }
            pending = nil
            guard ProcessInfo.processInfo.systemUptime - prior.time < 0.5 else { return }
            let delta = ThreadScrollLogic.prependShift(before: prior.rows, after: { self.minY($0, in: scroll) }, grown: bounds.height - prior.height)
            guard abs(delta) > 0.25 else { return }
            // Avoid a programmatic scroll animation interrupting deceleration.
            var rect = scroll.bounds
            // The end may have come nearer in this same layout (a message went to the queue strip, the keyboard left): never past it.
            rect.origin.y = min(prior.offset + delta, ThreadScrollLogic.maxOffset(
                contentHeight: scroll.contentSize.height, viewportHeight: rect.height,
                topInset: scroll.adjustedContentInset.top, bottomInset: scroll.adjustedContentInset.bottom))
            scroll.bounds = rect
        }
    }
    func makeUIView(context: Context) -> View {
        let view = View()
        view.isUserInteractionEnabled = false
        updateUIView(view, context: context)
        return view
    }
    func updateUIView(_ view: View, context: Context) { position.probe = view; view.position = position }
}

private final class DScrollGeomBox {
    var visibleMinY: Double = 0
    var visibleMaxY: Double = 0
    var visibleHeight: Double = 0
    var contentHeight: Double = 0
    /// The place before this one, nil after a finger's scroll.
    var last: ThreadScrollLogic.Place?
    /// The room the list has, and since when.
    var room: (place: ThreadScrollLogic.Place, since: TimeInterval)?
    /// Where the list last came to rest.
    var rest: ThreadScrollLogic.Place?
    var settling: Task<Void, Never>?
    /// `suppressAtEndUpdates` as it is now, for a task that outlives the view value it was made in.
    var suppressed = false
}

// The list's one bottom anchor (it opens at the end unless restoring a saved mid-scroll anchor, and keeps the end in view as rows grow),
// and whether the reader is at the end or actively dragging/decelerating.
struct DStick: ViewModifier {
    var position: DPrependPosition?
    @Binding var atEnd: Bool
    @Binding var userScrolling: Bool
    var initialAnchorBottom: Bool = true
    var suppressAtEndUpdates: Bool = false
    var onUserDragStart: (() -> Void)? = nil
    var onScrollIdle: ((Double, Double) -> Void)? = nil
    @State private var geom = DScrollGeomBox()
    @State private var resting: Task<Void, Never>?
    @State private var movedAt: TimeInterval = 0
    /// The list moved or was laid out with no finger on it. A tap on the status bar, VoiceOver and a keyboard scroll so, and take the reader from the end
    /// as a finger does; for the last two, which have no other way, `onUserDragStart` is called too, once for each scroll.
    private func atRest(_ place: ThreadScrollLogic.Place) {
        let now = ProcessInfo.processInfo.systemUptime
        if geom.room.map({ !place.sameRoom($0.place) }) ?? true { geom.room = (place, now) }
        if !suppressAtEndUpdates {
            let roomFor = now - (geom.room?.since ?? now)
            if let position, position.latestPending {
                if position.latest.shouldCancelOnRestMove(
                    place, from: geom.last, decelerating: position.isDecelerating,
                    scrolledForThem: position.scrolledForThem, fingerless: DScrollCompat.fingerless,
                    roomFor: roomFor
                ) {
                    if DScrollCompat.fingerless, now - movedAt > 0.3 { onUserDragStart?() }
                    movedAt = now
                    geom.settling?.cancel()
                    position.leaveEnd()
                    if atEnd { atEnd = false }
                }
            } else if ThreadScrollLogic.movedUp(place, from: geom.last) {
                if DScrollCompat.fingerless, now - movedAt > 0.3 { onUserDragStart?() }
                movedAt = now
                // at once, as with a finger: the next words of a reply would take them back
                if let position, ThreadScrollLogic.leftEnd(place, from: geom.last, roomFor: position.scrolledForThem ? .infinity : roomFor, below: geom.contentHeight - geom.visibleMaxY) {
                    position.leaveEnd()
                    if atEnd { atEnd = false }
                }
            }
        }
        if let position, geom.rest.map({ !place.sameRoom($0) }) ?? true { position.endWanted = true }
        geom.last = place
        // Streaming text must not keep postponing the check scheduled by a tap.
        if position?.latest.allowsWantReschedule ?? true { settleSoon() }
    }
    private func settleSoon() {
        guard let position else { return }
        geom.settling?.cancel()
        geom.settling = Task { @MainActor in
            // again while a finger rests on the list (it may leave without having moved it) or the thread is still being opened, and as long as it is shown
            while (try? await Task.sleep(for: .milliseconds(120))) != nil, position.probe?.window != nil, position.probe?.scroller != nil {
                guard !geom.suppressed, let result = position.settle(atEnd: atEnd) else { continue }
                if let last = geom.last { geom.rest = last }
                if atEnd != result.atEnd { atEnd = result.atEnd }
                if result.latestFailed {
                    if let s = position.sample() { sampled(s) }
                    onScrollIdle?(geom.visibleMinY, geom.contentHeight)
                }
                return
            }
            if !Task.isCancelled, position.latestPending { position.leaveEnd() }
        }
    }
    /// A finger took the list: where it goes is the reader's.
    private func taken() {
        geom.last = nil
        guard position?.latest.allowsTakenCancel ?? true else { return } // samples from the previous fling
        geom.settling?.cancel()
        position?.leaveEnd()
    }
    /// What the list's place says of the end while it moves. A finger leaves it at once. Without one a conversation's list waits until it settles
    /// (`atRest`); arriving there counts however it happened.
    private func moved(end: Bool) {
        guard !suppressAtEndUpdates, position?.latest.blocksPassiveUpdates != true, end != atEnd else { return }
        if let position {
            // A shorter layout can temporarily clamp the old offset to the bottom.
            if end && position.reflowing { return }
            let now = ProcessInfo.processInfo.systemUptime
            guard end ? now - movedAt > 0.1 : userScrolling || now - position.touchedAt < 0.5 else { return } // (at the end, but on the way up from it)
        }
        atEnd = end
    }
    private func sampled(_ s: DScrollSample) {
        geom.contentHeight = s.contentHeight; geom.visibleHeight = s.visibleMaxY - s.offsetY - s.topInset
        geom.visibleMinY = s.offsetY + s.topInset; geom.visibleMaxY = s.visibleMaxY
    }
    private func place(_ s: DScrollSample) -> ThreadScrollLogic.Place {
        .init(offset: s.offsetY, height: s.contentHeight, viewport: s.viewportHeight, visible: s.visibleMaxY - s.offsetY - s.topInset, width: s.viewportWidth)
    }
    private var legacyAtEnd: Bool {
        ThreadScrollLogic.isAtEnd(contentHeight: geom.contentHeight, visibleMaxY: geom.visibleMaxY, visibleHeight: geom.visibleHeight,
                                  previouslyAtEnd: atEnd, userScrolling: userScrolling)
    }

    func body(content: Content) -> some View {
        stuck(content)
            .onChange(of: suppressAtEndUpdates, initial: true) { _, now in geom.suppressed = now }
            .onReceive(position?.wants ?? PassthroughSubject()) {
                if position?.latestPending == true {
                    geom.last = nil
                    settleSoon()
                } else if !userScrolling {
                    settleSoon()
                }
            }
            .onDisappear {
                geom.settling?.cancel()
                if position?.latestPending == true { position?.leaveEnd() }
            }
    }
    @ViewBuilder private func stuck(_ content: Content) -> some View {
        if #available(iOS 18, *), !DScrollCompat.old {
            content
                .defaultScrollAnchor(initialAnchorBottom ? .bottom : .top)
                .onScrollPhaseChange { oldPhase, newPhase in
                    // SwiftUI can deliver a phase from the cancelled pan after the tap.
                    if newPhase == .tracking || newPhase == .interacting, let position,
                       position.latest.ignoreDragPhase(dragging: position.probe?.scroller?.isDragging == true) { return }
                    let active = newPhase == .tracking || newPhase == .interacting || newPhase == .decelerating
                    if userScrolling != active { userScrolling = active }
                    if newPhase == .tracking || newPhase == .interacting {
                        if position?.latestPending == true { geom.settling?.cancel() }
                        position?.leaveEnd()
                        if oldPhase != .tracking { onUserDragStart?() }
                    } else if newPhase == .idle {
                        if !suppressAtEndUpdates, position?.latest.blocksPassiveUpdates != true {
                            let settledAtEnd = ThreadScrollLogic.isAtEnd(
                                contentHeight: geom.contentHeight,
                                visibleMaxY: geom.visibleMaxY,
                                visibleHeight: geom.visibleHeight,
                                previouslyAtEnd: atEnd,
                                userScrolling: false
                            )
                            let byHand = oldPhase == .tracking || oldPhase == .interacting || oldPhase == .decelerating
                            if atEnd != settledAtEnd, settledAtEnd || byHand || position == nil { atEnd = settledAtEnd }
                        }
                        onScrollIdle?(geom.visibleMinY, geom.contentHeight)
                    }
                }
                .onScrollGeometryChange(for: Bool.self) { g in
                    let ch = Double(g.contentSize.height)
                    let vh = Double(g.visibleRect.height)
                    let vmin = Double(g.visibleRect.minY)
                    let vmax = Double(g.visibleRect.maxY)
                    geom.contentHeight = ch
                    geom.visibleHeight = vh
                    geom.visibleMinY = vmin
                    geom.visibleMaxY = vmax
                    return ThreadScrollLogic.isAtEnd(
                        contentHeight: ch,
                        visibleMaxY: vmax,
                        visibleHeight: vh,
                        previouslyAtEnd: atEnd,
                        userScrolling: userScrolling
                    )
                } action: { _, v in
                    moved(end: v)
                }
                // (nothing to report, so no work, while a finger scrolls or in a feed with no place to keep)
                .onScrollGeometryChange(for: ThreadScrollLogic.Place?.self) { g in
                    guard !userScrolling, position != nil || DScrollCompat.fingerless else { return nil }
                    return .init(offset: g.contentOffset.y, height: g.contentSize.height, viewport: g.containerSize.height,
                                 visible: g.containerSize.height - g.contentInsets.top - g.contentInsets.bottom,
                                 width: g.containerSize.width - g.contentInsets.leading - g.contentInsets.trailing)
                } action: { _, now in
                    if let now { atRest(now) } else if userScrolling { taken() }
                }
        } else {
            content
                .defaultScrollAnchor(initialAnchorBottom ? .bottom : .top)
                .onReceive(position?.samples ?? PassthroughSubject()) { s in
                    sampled(s)
                    // only the reader's own motion leaves the end; arriving there counts however it happened
                    moved(end: legacyAtEnd)
                    if userScrolling { taken(); return }
                    atRest(place(s))
                    if DScrollCompat.fingerless { // no finger says when it ends: it has when no more comes
                        resting?.cancel()
                        resting = Task {
                            guard (try? await Task.sleep(for: .milliseconds(250))) != nil else { return }
                            onScrollIdle?(geom.visibleMinY, geom.contentHeight)
                        }
                    }
                }
                // the keyboard and the composer change the room and may leave both the offset and the rows as they are
                .onGeometryChange(for: CGSize.self) { $0.size } action: { _ in
                    guard let position else { return }
                    DispatchQueue.main.async { if let s = position.sample() { position.samples.send(s) } }
                }
                .onReceive(position?.motion ?? PassthroughSubject()) { moving in
                    if userScrolling != moving { userScrolling = moving }
                    if moving {
                        if position?.latestPending == true { geom.settling?.cancel() }
                        position?.leaveEnd()
                        onUserDragStart?()
                        return
                    }
                    if let s = position?.sample() { sampled(s); atRest(place(s)) }
                    if !suppressAtEndUpdates, position?.latest.blocksPassiveUpdates != true, atEnd != legacyAtEnd { atEnd = legacyAtEnd }
                    onScrollIdle?(geom.visibleMinY, geom.contentHeight)
                }
        }
    }
}

/// A side question and its answer, until closed.
private struct DataBtwCard: View {
    let btw: DataClient.Btw
    let close: () -> Void
    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            HStack {
                Text(verbatim: streamed("btw · \(btw.q)")).font(.caption).foregroundStyle(.secondary).lineLimit(1)
                Spacer()
                Button(action: close) { Image(systemName: "xmark") }.buttonStyle(.plain).accessibilityLabel(Tr.t("Close")).accessibilityIdentifier("thread.btw.close")
            }
            ScrollView { Text(btw.a == "Thinking…" ? Tr.t(btw.a) : btw.a).font(.footnote).frame(maxWidth: .infinity, alignment: .leading).textSelection(.enabled) }.frame(maxHeight: 220)
        }
        .padding(.horizontal).padding(.vertical, 8).background(BackplaneDesign.panel).accessibilityElement(children: .contain).accessibilityIdentifier("thread.btw")
    }
}

/// The × in a card's corner that puts it away for good. Its touch area is larger than the space it takes in the head's line.
private struct DDismissX: View {
    let label: String
    let drop: () -> Void
    var body: some View {
        Button(action: drop) {
            Image(systemName: "xmark").font(.system(size: 13, weight: .semibold)).foregroundStyle(BackplaneDesign.dim)
                .frame(width: 44, height: 44).contentShape(Rectangle())
        }
        .buttonStyle(.plain).padding(.vertical, -14).padding(.trailing, -14).accessibilityLabel(label)
    }
}

/// The masked box of a chat: `/secret`, or an agent's request. The value is held here and leaves once, as `secret.set`; it is never a draft.
private struct DataSecretBox: View {
    @Bindable var client: DataClient
    let thread: String
    let name0: String
    let asked: DataClient.SecretAsk?
    let shut: () -> Void
    @State private var name = ""
    @State private var value = ""
    @State private var err = ""
    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(alignment: .firstTextBaseline, spacing: 8) {
                Text(name0.isEmpty ? Tr.t("A secret for this chat. Agents use it by name and never see the value.") : Tr.ios_secret_named(name: name0)).font(.footnote)
                Spacer(minLength: 4)
                // an agent's request: × says no to it (its agent goes on without), Cancel only shuts the box
                if let a = asked {
                    DDismissX(label: Tr.t("Not needed")) { Task { await client.dismissSecret(thread, name: a.name); value = ""; shut() } }
                        .accessibilityIdentifier("thread.secret.dismiss")
                }
            }
            if let p = asked?.purpose, !p.isEmpty { Text(p).font(.caption).foregroundStyle(.secondary) }
            if name0.isEmpty { TextField(Tr.t("Name"), text: $name).textFieldStyle(.roundedBorder).autocorrectionDisabled().textInputAutocapitalization(.never).accessibilityIdentifier("thread.secret.name") }
            SecureField(Tr.t("Paste the value"), text: $value).textFieldStyle(.roundedBorder).accessibilityIdentifier("thread.secret.value")
            if !err.isEmpty { Text(Tr.t(err)).font(.caption).foregroundStyle(.red) }
            HStack {
                Button(Tr.t("Save")) {
                    Task { do { try await client.saveSecret(thread, name: (name0.isEmpty ? name : name0).trimmingCharacters(in: .whitespaces), value: value, purpose: asked?.purpose ?? ""); value = ""; shut() }
                        catch { err = (error as? DError)?.message ?? "The hub refused the secret" } }
                }.disabled((name0.isEmpty && name.isEmpty) || value.isEmpty).accessibilityIdentifier("thread.secret.save")
                Button(Tr.t("Cancel")) { value = ""; shut() }.accessibilityIdentifier("thread.secret.cancel")
            }
        }
        .padding(12).background(BackplaneDesign.panel).accessibilityElement(children: .contain).accessibilityIdentifier("thread.secret")
    }
}

struct DataThreadView: View {
    @Bindable var client: DataClient
    let id: String
    @State private var text = ""
    private var pending: [Data] { client.pendingImages[id] ?? [] }
    // Choose a file (a datasheet, a CSV): sent to the hub at once, as the desktop's paperclip does; a chip with its name until the message goes
    private var pendingFiles: [DAttachedFile] { client.pendingFiles[id] ?? [] }
    private var pendingBinding: Binding<[Data]> {
        Binding(
            get: { client.pendingImages[id] ?? [] },
            set: { client.pendingImages[id] = $0.isEmpty ? nil : $0 }
        )
    }
    @State private var choosingFile = false
    @State private var uploading = ""
    @State private var photoPress: PhotoBatch.Press?
    private var photos: PhotoBatch { client.photoBatches[id] ?? PhotoBatch() }
    @State private var picked: [PhotosPickerItem] = []
    @State private var photoLibrary = false
    @State private var camera = false
    @State private var drawing = false
    @State private var notice = ""
    // the masked box: a name ("" for a new one) while open; the value stays in the box until Save
    @State private var box: String?
    // /project's folder that holds something: Add existing adds it as it is
    @State private var existing: (dir: String, command: String)?
    @State private var renaming: DThread?
    @State private var deleting: DThread?
    @State private var modelSheet = false
    @State private var modelPlace = ModelPlace() // the composer's model on this page, where the picker stands on a large screen
    @State private var noChoice = DNewThreadChoice()
    @State private var openRuns: Set<String> = []
    @State private var splitRuns: Set<String> = [] // every run opened on this visit (DataFold.rows)
    @State private var atEnd: Bool
    @State private var userScrolling = false
    @State private var userHasScrolled = false
    @State private var drags = 0            // the reader's drags, counted: each may load on
    @State private var anchorEntryId: String?
    @State private var restoringAnchor: Bool
    private let initialAnchorBottom: Bool
    @State private var fullWindowReady = false
    @State private var expandingInitialWindow = false
    @State private var restoreTask: Task<Void, Never>?
    @State private var order: DOrder?
    @State private var cancellingOrder = false
    @State private var review: DReviewBar?
    @State private var reviewing = false
    @State private var buy: DBuy?          // Buy it, when the hub offers it for this thread
    @State private var buying = false
    @State private var contextOpen = false
    @State private var usageOpen = false
    @State private var finding = false     // Search in thread
    @State private var findGo: String?     // the message to go to (Search in thread, the find bar, a search hit), read older pages until it is held
    @State private var mark: String?       // the message marked there, until the find bar closes
    @State private var findOpen = false    // the find bar (feature find)
    @State private var findQ = ""
    @State private var findRes: DFind?
    @State private var findAt: Int?        // the current match in findRes.matches (ThreadFind)
    @FocusState private var findFocus: Bool
    @State private var openViewer = false
    @State private var ownSession = DesignSession()
    @State private var viewerMoves = false
    @Environment(DuoDeck.self) private var deck: DuoDeck?
    @Environment(\.duoDense) private var duoDense
    @Environment(\.dynamicTypeSize) private var denseType
    private var dense: Bool { duoDense && !denseType.isAccessibilitySize }
    @State private var room = ComposerShape.Room.medium
    /// The software keyboard is up, whichever field has it.
    @State private var typing = false
    @Environment(\.barEdge) private var barEdge
    private var shape: ComposerShape { ComposerShape(room: room, typing: typing, dense: dense) }
    /// The system's bar stands at the side, where it costs no height: Back, the viewer and the thread's menu are in it, and only the title is on the page.
    private var barAtSide: Bool { barEdge != nil }
    /// The page draws its own head: none while typing on a screen held on its side, where the keyboard leaves about 300 pt to read in.
    private var ownBar: Bool { dense && !barAtSide && !(typing && deck?.landscape == true) }
    private var ownTitle: Bool { barAtSide && !(typing && deck?.landscape == true) }
    private var designSession: DesignSession { deck?.session(id) ?? ownSession }
    /// The viewer: beside the conversation where there is room for both, else over it.
    private func viewerPressed() { if let deck, deck.wide { deck.togglePane(id) } else { openViewer = true } }
    private let at: String?                // opened at this message (a search hit)
    private let home: ThreadHome?
    private let onOpenProject: ((DProjectRoute) -> Void)?
    @State private var hintsDismissed = false
    @State private var mentionSelection: NSRange?
    @State private var completion: (String, CommandMenu)?
    @State private var commandIndex = 0
    @State private var runningCommand = false
    private var commandKey: String {
        guard !hintsDismissed, text.drop(while: { $0.isWhitespace }).first == "/", (mentionSelection?.length ?? 0) == 0 else { return "" }
        return "\(id)|\(mentionSelection?.location ?? text.utf16.count)|\(text)"
    }
    /// The last answer stays up, not picked from, until the one for this text replaces it: the menu never goes away and comes back at each key.
    private var currentMenu: CommandMenu? { commandKey.isEmpty ? nil : completion?.1 }
    private func pickCommand(_ index: Int) {
        guard completion?.0 == commandKey, let (next, at) = currentMenu?.pick(text, index) else { return }
        text = next
        client.setDraft(id, next)
        mentionSelection = NSRange(location: at, length: 0)
        pickRev += 1
        caret = (at, 1_000_000_000 + pickRev)
    }
    private func commandKeyPress(_ delta: Int) -> Bool {
        guard let menu = currentMenu, !menu.items.isEmpty else { return false }
        if delta == 0 { pickCommand(commandIndex) }
        else { commandIndex = (commandIndex + delta + menu.items.count) % menu.items.count }
        return true
    }
    @State private var caret: (at: Int, rev: Int)?
    @State private var prependPosition = DPrependPosition()
    @State private var initialFillPages = 0
    // the draft's reference words of every sigil (feature skillrefs): the refs the hub gave (mentions.resolve) or a pick made, by the word as written,
    // and the words asked about since this thread opened or the hub came back (a word asked and not known has no ref: it stays text)
    @State private var refKnown: [String: DWordRef] = [:]
    @State private var refAsked: Set<String> = []
    @State private var resolvedScope = ""
    @State private var pickRev = 0
    @Environment(\.dismiss) private var dismiss

    init(client: DataClient, id: String, at: String? = nil, home: ThreadHome? = nil, onOpenProject: ((DProjectRoute) -> Void)? = nil) {
        self.client = client; self.id = id; self.at = at; self.home = home; self.onOpenProject = onOpenProject
        _text = State(initialValue: client.drafts[id] ?? "")
        client.ensureThreadLoadedFromDisk(id)
        let saved = client.scrollAnchors[id]
        let wantsRestore = saved != nil && !(saved!.atEnd) && !(saved!.entryId?.isEmpty ?? true)
        self.initialAnchorBottom = !wantsRestore
        _atEnd = State(initialValue: !wantsRestore)
        _anchorEntryId = State(initialValue: wantsRestore ? saved?.entryId : nil)
        _restoringAnchor = State(initialValue: wantsRestore)
        client.touch(id)
    }
    /// the find bar's current match: marked, and gone to
    private func findGoTo() { guard let i = findAt, let r = findRes, r.matches.indices.contains(i) else { return }; mark = r.matches[i].msg; findGo = r.matches[i].msg }
    private func findStep(_ by: Int) { findAt = ThreadFind.step(findAt, count: findRes?.matches.count ?? 0, by: by); findGoTo() }
    /// the review bar's button: the hub's `thread.review {on}`, then the bar as it is after it
    private func press(_ r: DReviewBar) {
        guard !reviewing else { return }; reviewing = true
        Task { do { review = try await client.review(id, on: r.value) } catch { notice = error.localizedDescription }; reviewing = false }
    }
    private func findClose() { findOpen = false; findFocus = false; findQ = ""; findRes = nil; findAt = nil; mark = nil }

    private var thread: DThread? { client.threads.first { $0.id == id } }
    private var projectRoute: DProjectRoute? {
        guard let t = thread else { return nil }
        return client.projectRoute(t.project, history: t.history)
    }
    /// What the line under the title leads up to: the bot whose own thread this is (its chat), else the project's page.
    private var upTo: (title: String, label: String, open: () -> Void)? {
        if let o = thread?.bot, !o.isEmpty, let b = client.bots.first(where: { $0.id == o && !$0.thread.isEmpty }) {
            return (b.name, b.name, { client.linkTarget = DLinkTarget(kind: .thread, id: b.thread) })
        }
        guard let route = projectRoute, let openProj = onOpenProject else { return nil }
        return (route.title, Tr.t("Open project home") + ": " + route.title, { openProj(route) })
    }
    /// Buy it: the hub makes the buy thread, which opens (as a link to it would)
    private func startBuy() {
        guard !buying else { return }
        buying = true
        Task { do { let t = try await client.buy(id); if !t.isEmpty { client.linkTarget = DLinkTarget(kind: .thread, id: t) } } catch { notice = error.localizedDescription }; buying = false }
    }
    // a message the hub holds in the queue shows in the strip over the composer, not in the conversation (the row's msg is its entry)
    private var list: [DEntry] {
        let all = client.entries[id] ?? []; let q = client.queues[id] ?? []
        let filtered: [DEntry]
        if q.isEmpty {
            filtered = all
        } else {
            let held = Set(q.map(\.msg))
            filtered = all.filter { !held.contains($0.id) && !($0.clientId.map(held.contains) ?? false) }
        }
        guard !fullWindowReady, filtered.count > 12 else { return filtered }
        if let target = anchorEntryId, let idx = filtered.firstIndex(where: { $0.id == target }) {
            let lo = max(0, idx - 2)
            let hi = min(filtered.count, idx + 8)
            return Array(filtered[lo..<hi])
        }
        return Array(filtered.suffix(10))
    }
    private var running: Bool { thread?.state == "working" }
    private var rows: [DRow] { DataFold.rows(list, running: running, split: splitRuns) }
    /// The draft's reference words the hub has not been asked about, in one line: what mentions.resolve is asked next ("" for nothing to ask).
    private var refAsk: String {
        guard client.has("skillrefs"), client.conn == .online, !id.isEmpty else { return "" }
        let changed = resolvedScope != SkillPills.machineScope(text)
        return SkillPills.unknown(text) { word in
            if changed && (word.hasPrefix("%") || word.hasPrefix(">")) { return false }
            return refAsked.contains(word)
        }.joined(separator: " ")
    }
    private var chip: String { guard let t = thread else { return "" }; return t.chip.isEmpty ? "\(t.provider) / \(t.model.isEmpty ? Tr.t("default") : t.model)" : t.chip }
    @ViewBuilder private var threadConnStatus: some View {
        if client.restartLine != .none {
            Text("·").dui(11).foregroundStyle(BackplaneDesign.faint)
            Button { client.connect() } label: {
                Text(Tr.t(client.conn == .offline ? "Offline" : "Connecting"))
                    .dui(11, weight: .medium)
                    .foregroundStyle(client.conn == .offline ? BackplaneDesign.bad : BackplaneDesign.warn)
                    .lineLimit(1)
            }
            .buttonStyle(.plain)
            .accessibilityLabel(streamed(Tr.t(client.conn == .offline ? "Retry" : "Connecting")))
            .accessibilityIdentifier("data.thread.conn")
        }
    }

    // Keep the layout and modifier chains in separate expressions for the Swift type checker.
    private func readEarlier(retry: Bool = false) {
        client.loadOlder(id, retry: retry) {
            if atEnd, let s = prependPosition.sample(), userHasScrolled, s.contentHeight > s.viewportHeight + 1,
               ThreadScrollLogic.isAtTop(offsetY: s.offsetY, topInset: s.topInset) { atEnd = false } // at the top of a list hardly taller than the screen: they stay where they are
            guard !atEnd else { return }
            // Measure at delivery so motion while the request was in flight
            // is part of the retained position.
            prependPosition.capture()
        }
    }

    private func messageList(follow: @escaping () -> Void) -> some View {
        ScrollView {
            // A VStack, not a LazyVStack: once a message with a picture and words was sent, the lazy stack's placement never settled
            // (the main thread at 100% in LazySubviewPlacements, no view of ours re-run, the screen frozen). A page is 40 entries with
            // tool runs folded, so the rows are few; older pages come as the reader nears the top (DTopLoadObserver), never by a row appearing:
            // in a VStack every row appears at once, so an onAppear would pull the whole history.
            VStack(alignment: .leading, spacing: dense ? 4 : 8) {
                ForEach(rows) { r in
                    switch r {
                    case .entry(let e): DataEntryRow(client: client, thread: id, entry: e, goTo: { mark = $0; findGo = $0 }, reply: { client.startReply(id, $0) })
                        // the message a find or a search hit went to
                        .background { if mark == e.id { Rectangle().fill(BackplaneDesign.accent.opacity(0.12)).overlay(alignment: .leading) { Rectangle().fill(BackplaneDesign.accent).frame(width: 2) }.padding(-4).accessibilityElement().accessibilityLabel(Tr.k("ios.thread.marked")).accessibilityIdentifier("data.thread.marked") } }
                        .background { DRowMark(id: e.id, position: prependPosition) }
                        .id(e.id)
                    case .fold(let f): DataFoldRow(client: client, thread: id, fold: f, openRuns: $openRuns).background { DRowMark(id: r.id, position: prependPosition) }.id(r.id)
                    }
                }
                DThreadTail(client: client, thread: id, empty: list.isEmpty, working: thread?.state == "working", follow: follow)
            }
            .padding(.horizontal, dense ? 12 : 14).padding(.top, dense ? 6 : 10)
            .background(DPrependProbe(position: prependPosition))
        }
        // Stay ahead of a reader even if the next page adds only a folded row.
        .modifier(DTopLoadObserver(
            position: prependPosition, cursor: client.older[id], drag: drags,
            open: client.conn != .connecting && !client.olderFailed.contains(id),
            ready: { ThreadScrollLogic.shouldLoadOlderAtTop(userHasScrolled: userHasScrolled, atEnd: atEnd, restoringAnchor: restoringAnchor, atTop: $0) },
            onArrive: { readEarlier() }
        ))
        .modifier(DInitialFillObserver(position: prependPosition, cursor: client.older[id], enabled: client.conn == .online && !client.olderFailed.contains(id) && fullWindowReady && atEnd && client.loadedThreads.contains(id) && client.older[id] != nil) { contentH, viewH in
            if ThreadScrollLogic.shouldAutoFillViewport(
                contentHeight: contentH, viewportHeight: viewH,
                hasOlder: client.older[id] != nil, loaded: client.loadedThreads.contains(id),
                fullWindowReady: fullWindowReady, pagesFetched: initialFillPages, assisted: DScrollCompat.assisted
            ), !client.loadingOlder(id) {
                initialFillPages += 1
                readEarlier() // (a run may be opened and read before it lands: their place is kept then too)
            }
        })
    }

    private var conversation: some View {
        ScrollViewReader { proxy in
            messageList(follow: {
                if ThreadScrollLogic.shouldAutoScrollToBottom(
                    atEnd: atEnd, userScrolling: userScrolling, restoringAnchor: restoringAnchor, hasPendingAsk: asking
                ) { toEnd(proxy) }
            })
                .environment(\.foldScroll, proxy)
                .modifier(DStick(
                    position: prependPosition,
                    atEnd: $atEnd,
                    userScrolling: $userScrolling,
                    initialAnchorBottom: initialAnchorBottom,
                    suppressAtEndUpdates: restoringAnchor || expandingInitialWindow,
                    onUserDragStart: {
                        userHasScrolled = true
                        drags += 1
                        if restoringAnchor {
                            restoreTask?.cancel()
                            restoreTask = nil
                            restoringAnchor = false
                        }
                        expandingInitialWindow = false
                    },
                    onScrollIdle: { visibleMinY, contentHeight in
                        guard !restoringAnchor, !prependPosition.latestPending else { return }
                        if atEnd {
                            anchorEntryId = nil
                            client.updateScrollAnchor(id, entryId: nil, atEnd: true)
                        } else if let est = ThreadScrollLogic.estimateAnchorEntryId(
                            visibleMinY: visibleMinY,
                            contentHeight: contentHeight,
                            entryIds: list.map(\.id)
                        ) {
                            anchorEntryId = est
                            client.updateScrollAnchor(id, entryId: est, atEnd: false)
                        }
                    }
                ))
                .scrollDismissesKeyboard(.interactively)
                .onChange(of: atEnd) { _, isAtEnd in
                    guard !restoringAnchor, !expandingInitialWindow else { return }
                    if isAtEnd {
                        anchorEntryId = nil
                        client.updateScrollAnchor(id, entryId: nil, atEnd: true)
                    } else {
                        client.markLocalAction("scroll")
                    }
                }
                .onChange(of: list.last?.id) { _, _ in
                    if ThreadScrollLogic.shouldAutoScrollToBottom(
                        atEnd: atEnd, userScrolling: userScrolling, restoringAnchor: restoringAnchor, hasPendingAsk: asking
                    ) { toEnd(proxy) }
                }
                .onChange(of: client.pendingAsk) { _, _ in toAsk(proxy) }
                .onChange(of: list.count) { _, _ in
                    let hasTarget = anchorEntryId.map { target in list.contains(where: { $0.id == target }) } ?? false
                    if ThreadScrollLogic.shouldPinRestoredAnchor(
                        atEnd: atEnd,
                        anchorEntryId: anchorEntryId,
                        restoringAnchor: restoringAnchor,
                        expandingInitialWindow: expandingInitialWindow,
                        userHasScrolled: userHasScrolled,
                        containsAnchor: hasTarget
                    ), let target = anchorEntryId {
                        var tx = Transaction(); tx.disablesAnimations = true
                        withTransaction(tx) { proxy.scrollTo(target, anchor: .top) }
                    } else if ThreadScrollLogic.shouldAutoScrollToBottom(
                        atEnd: atEnd,
                        userScrolling: userScrolling,
                        restoringAnchor: restoringAnchor,
                        hasPendingAsk: asking
                    ) { toEnd(proxy) }
                    toAsk(proxy)
                }
                // all the phone has of the thread is in the list, whether or not that is more rows (one may wait in the queue strip)
                .onChange(of: fullWindowReady) { _, _ in DispatchQueue.main.async { expandingInitialWindow = false; prependPosition.opening = false } }
                .onAppear {
                    if restoringAnchor, let target = anchorEntryId, list.contains(where: { $0.id == target }) {
                        var tx = Transaction(); tx.disablesAnimations = true
                        withTransaction(tx) { proxy.scrollTo(target, anchor: .top) }
                        restoreTask?.cancel()
                        restoreTask = Task {
                            try? await Task.sleep(for: .milliseconds(150))
                            guard !Task.isCancelled, !userHasScrolled else { return }
                            var tx2 = Transaction(); tx2.disablesAnimations = true
                            withTransaction(tx2) { proxy.scrollTo(target, anchor: .top) }
                            restoringAnchor = false
                        }
                    } else {
                        restoringAnchor = false
                        prependPosition.opening = atEnd && !fullWindowReady
                    }
                    toAsk(proxy)
                }
                .onChange(of: list.last?.text.count) { _, _ in
                    if ThreadScrollLogic.shouldAutoScrollToBottom(
                        atEnd: atEnd, userScrolling: userScrolling, restoringAnchor: restoringAnchor, hasPendingAsk: asking
                    ) { toEnd(proxy) }
                }
                // Search in thread: to the message, loading earlier pages until it is here (a few at most)
                .task(id: findGo) {
                    guard let m = findGo else { return }
                    for n in 0..<30 {
                        if list.contains(where: { $0.id == m }) { atEnd = false; prependPosition.leaveEnd(); mark = m; withAnimation { proxy.scrollTo(m, anchor: .center) }; break }
                        if client.older[id] == nil { notice = "That message is no longer in this thread."; break }
                        // looking for it is asking: once past an earlier failure, and no further than the next (its Retry shows)
                        if n > 0, client.olderFailed.contains(id) { break }
                        readEarlier(retry: n == 0)
                        guard (try? await Task.sleep(for: .milliseconds(400))) != nil else { return } // another search took over
                    }
                    findGo = nil
                }
                .onChange(of: openRuns) { _, now in splitRuns.formUnion(now); prependPosition.leaveEnd(); prependPosition.touched() }
                // over the rows, not one of them: it comes and goes without moving what is being read
                .overlay(alignment: .top) { DOlderNotice(client: client, thread: id, retry: { readEarlier(retry: true) }) }
                .modifier(ChatDock(atEnd: atEnd, items: list, tag: "thread", floats: dense || typing) {
                    restoreTask?.cancel()
                    restoringAnchor = false
                    expandingInitialWindow = false
                    anchorEntryId = nil
                    findGo = nil
                    if prependPosition.jumpToLatest(fallback: { proxy.scrollTo("end", anchor: .bottom) }) { atEnd = true }
                })
        }
    }

    // The screen in stages, each an AnyView on purpose: `some View` hands the whole screen's value, copied at every modifier, up through all of
    // them. That took 0.9 MB of an iPhone's 1 MB main stack, and the app died as it opened a thread (the simulator gives 8 MB and hid it).
    // Simulator builds get the phone's 1 MB too (OTHER_LDFLAGS), and scripts/mobile/ios-stack-check.sh opens a thread at launch on it.
    private var threadContent: AnyView {
        AnyView(VStack(spacing: 0) {
            if ownBar { DuoBar(back: { dismiss() }) { threadTitle } tools: { threadTools } }
            else if ownTitle {
                HStack(spacing: 8) { threadTitle.frame(maxWidth: .infinity, alignment: .leading); DataSandboxBadge(client: client, thread: id, state: thread?.state ?? ""); if client.streamer { StreamerBadge(compact: true) } }
                    .padding(.horizontal, 12).frame(minHeight: 44).background(BackplaneDesign.panel.ignoresSafeArea(edges: [.top, .horizontal])).overlay(alignment: .bottom) { DLine() }.barHead()
            }
            if let m = thread?.mark { Text(dAway(Tr.ios_machine_on(machine: m.name), m.away)).dmono(11).foregroundStyle(BackplaneDesign.faint).frame(maxWidth: .infinity, alignment: .leading).padding(.horizontal, 14).padding(.vertical, 3).accessibilityIdentifier("data.thread.machine") }
            if findOpen { findBar }
            liveBanner
            if let thread, client.has("browser") {
                BrowserEntry(client: client, thread: thread).id(thread.id + client.usingKey)
            }
            if let w = client.work[id], !w.rows.isEmpty { DataWorkPanel(client: client, thread: id, work: w) }
            if client.has("tasks"), let bot = client.bots.first(where: { $0.thread == id }) {
                DataBotTasks(client: client, bot: bot.id, threadState: thread?.state ?? "")
                    .id("\(client.usingKey):\(bot.id)")
            }
            DataPushBar(client: client, thread: id, entries: list)
            conversation
            if !id.contains("~") { DataNoProviderBanner(client: client) }
            if let review { DataReviewBar(bar: review, enabled: !reviewing) { press(review) } }
            if let order {
                DataOrderCard(order: order, canCancel: client.has("orderCancel"), cancelling: cancellingOrder, onRequote: { prompt in client.send(id, prompt) }, onCancel: {
                    guard !cancellingOrder else { return }; cancellingOrder = true
                    Task { defer { cancellingOrder = false }; do { try await client.cancelOrder(id); self.order = nil } catch { notice = error.localizedDescription } }
                }).id(id)
            }
            if let m = thread?.mark { Text(dAway(SidebarText.machineLine(m.runs), m.away)).dmono(11).foregroundStyle(BackplaneDesign.faint).frame(maxWidth: .infinity, alignment: .leading).padding(.horizontal, 14).padding(.top, 4).accessibilityIdentifier("data.thread.runs") }
            if let menu = currentMenu { CommandBar(menu: menu, selected: commandIndex, pick: pickCommand) }
            if !hintsDismissed && currentMenu?.mentions != false { DataMentionBar(client: client, text: text, selection: mentionSelection, thread: id, dismiss: { hintsDismissed = true }) { new, at, m in
                text = new; client.setDraft(id, new)
                // a picked word of any sigil is known at once (it is a pill as it lands); the caret goes after the word (its own revs, far from dictation's)
                if let r = m.picked { refKnown[r.word] = r; if r.isSkill { refAsked.insert(r.word) } else { refAsked.remove(r.word) } }
                mentionSelection = NSRange(location: at, length: 0)
                pickRev += 1; caret = (at, 1_000_000_000 + pickRev)
            } }
            DVoiceStrip(client: client, thread: id, draft: text)
            if let b = client.btw[id] { DataBtwCard(btw: b) { client.closeBtw(id) } }
            let asked = client.secretAsks[id]?.first
            if box != nil || asked != nil {
                DataSecretBox(client: client, thread: id, name0: box ?? asked?.name ?? "", asked: (box == nil || asked?.name == box) ? asked : nil) { box = nil }.id((box ?? "") + (asked?.name ?? ""))
            }
            let queued = client.queueRows(id)
            if !queued.isEmpty || client.queueError[id] != nil { DataQueueStrip(client: client, thread: id, rows: queued) }
            NeedsBar(thread: id)
            composer
                .fixedSize(horizontal: false, vertical: true)
                .layoutPriority(1)
        })
    }

    /// Its agent edits a design and the viewer is not beside it: what it does, and a press that shows it at work
    private var liveBanner: AnyView {
        guard deck?.isOpen(id) != true, let step = client.agentLive.steps.first(where: { $0.thread == id && !$0.tab.isEmpty }) else { return AnyView(EmptyView()) }
        return AnyView(AgentLiveBanner(step: step) { designSession.live = step; viewerPressed() })
    }

    private var threadWithDraft: AnyView {
        AnyView(threadContent
        // Edit in the strip, or a refusal: the text is back in the draft
        // (the caret goes to its end; negative revs, so they never meet dictation's)
        .task(id: commandKey) {
            let key = commandKey
            guard !key.isEmpty else { completion = nil; return }
            let params: [String: Any] = ["thread": id, "text": text, "caret": mentionSelection?.location ?? text.utf16.count]
            let menu: CommandMenu? = try? await client.call("composer.complete", params)
            guard !Task.isCancelled else { return }
            if menu?.items != completion?.1.items { commandIndex = 0 }
            completion = menu.map { (key, $0) }
        }
        .onChange(of: text) { _, value in
            hintsDismissed = false
            if photoPress?.draft != value { photoPress = nil }
        }
        .onChange(of: photos) { finishPhotoPress() }
        .task(id: photoPress) {
            guard let press = photoPress else { return }
            finishPhotoPress()
            guard photoPress == press else { return }
            try? await Task.sleep(for: .seconds(30))
            guard !Task.isCancelled, photoPress == press else { return }
            if !photos.busy { finishPhotoPress(); return }
            if press.hub == client.usingKey && press.thread == id { client.expirePhotos(id) }
            photoPress = nil
        }
        .onReceive(NotificationCenter.default.publisher(for: UIResponder.keyboardDidHideNotification)) { _ in hintsDismissed = true }
        .onChange(of: mentionSelection) { _, _ in hintsDismissed = false }
        .onChange(of: client.draftBack) { _, b in if b.thread == id { text = client.drafts[id] ?? ""; caret = (text.utf16.count, -b.rev) } }
        // Reply picked on a message: the box takes the keyboard
        .onChange(of: client.replyFocus) { _, f in if f.thread == id { DispatchQueue.main.async { ComposerHandle.view?.becomeFirstResponder() } } }
        .onChange(of: client.voice.caret.rev) { _, rev in
            // the hub's dictation wrote this thread's draft: show it and put the caret where it said
            let c = client.voice.caret
            guard c.thread == id else { return }
            let new = client.drafts[id] ?? ""
            text = new
            caret = (VoiceEdit.utf16(new, caret: c.at), rev)
        }
        // the draft's reference words the hub has said nothing about yet: asked once the typing has paused (a new word restarts the wait)
        .task(id: [refAsk, SkillPills.machineScope(text)]) {
            let ask = refAsk
            let scope = SkillPills.machineScope(text)
            guard !ask.isEmpty else { return }
            try? await Task.sleep(for: .milliseconds(150))
            // (a `%project` or `>thread` after a `~machine` is that machine's: such a draft is asked whole, as it will be read when sent)
            let query = scope.isEmpty ? ask : SkillPills.pillTokens(text).map(\.word).joined(separator: " ")
            guard !Task.isCancelled, let refs = await client.resolveRefs(id, query), !Task.isCancelled else { return }
            resolvedScope = scope
            for r in refs { refKnown[r.word] = r }
            for w in ask.split(separator: " ").map(String.init) { if !refs.contains(where: { $0.word == w }) { refKnown[w] = nil }; refAsked.insert(w) }
        }
        // what a hub said before it went away is asked again; the pills stay as they are until it answers
        .onChange(of: client.conn) { _, c in if c == .online { refAsked = [] } })
    }

    private var threadWithUpdates: AnyView {
        AnyView(threadWithDraft
        .onChange(of: id) { oldId, newId in
            if oldId != newId {
                openViewer = false
                ownSession = DesignSession(); deck?.resetSession(id)
                photoPress = nil
                client.closeThread(oldId)
                text = client.drafts[newId] ?? ""
                notice = ""
                caret = nil
                initialFillPages = 0
                refKnown = [:]
                refAsked = []
                resolvedScope = ""
                client.openThread(newId)
                client.voice.open(newId)
            }
        }
        .task(id: "\(list.count)|\(thread?.state ?? "")|\(client.conn == .online)") { if client.has("order"), let o = try? await client.order(id) { order = o } else if !client.has("order") { order = nil } }
        // the review bar (#1305): asked again when the thread's entries or turn change (a review starts with a turn; a press anywhere logs a line)
        .task(id: "r|\(list.count)|\(thread?.state ?? "")|\(client.conn == .online)") { if client.has("reviewmode") { if let r = try? await client.review(id) { review = r } } else { review = nil } }
        .task(id: "\(thread?.state ?? "")|\(client.conn == .online)") { if client.conn == .online, thread?.state != "working" { buy = await client.buyOf(id) } }
        .sheet(isPresented: $contextOpen) { DThreadContext(client: client, thread: id) }
        .sheet(isPresented: $usageOpen) {
            DUsageSheet(
                client: client,
                thread: id,
                memory: thread?.memory,
                onSwitchModel: { usageOpen = false; modelSheet = true },
                onCompact: { usageOpen = false; client.send(id, "/compact") }
            )
        })
    }

    private var threadTitle: some View {
        VStack(alignment: dense || barAtSide || BarLeading.first(deck) ? .leading : .center, spacing: 1) {
            Text(thread?.title.isEmpty == false ? thread!.title : Tr.t("Thread"))
                .dui(15, weight: .semibold).foregroundStyle(BackplaneDesign.text).lineLimit(1).minimumScaleFactor(client.streamer ? 0.85 : 1).allowsTightening(true).truncationMode(.tail)
            if let t = thread {
                // the whole line; else a shorter project name; else the state alone: half a screen never cuts every word to "…"
                ViewThatFits(in: .horizontal) {
                    if dense, room > .narrow { threadStatusLine(t, project: .infinity, model: true) }
                    threadStatusLine(t, project: .infinity)
                    threadStatusLine(t, project: 64)
                    threadStatusLine(t, project: 0)
                }
            }
        }
    }
    /// Under the title: the project (at least `project` wide, 0 without it), the state, the connection and the plan.
    private func threadStatusLine(_ t: DThread, project: CGFloat, model: Bool = false) -> some View {
        HStack(spacing: 5) {
            if project > 0, let up = upTo {
                Button(action: up.open) {
                    HStack(spacing: 2) {
                        Text(up.title).dui(11, weight: .medium).foregroundStyle(BackplaneDesign.accent).lineLimit(1).truncationMode(.tail)
                            .frame(idealWidth: project.isFinite ? project : nil)
                        Image(systemName: "chevron.right").font(.system(size: 8, weight: .semibold)).foregroundStyle(BackplaneDesign.accent.opacity(0.75))
                    }.dTapArea(height: 14)
                }
                .buttonStyle(.plain)
                .accessibilityLabel(streamed(up.label))
                .accessibilityIdentifier("data.thread.project")
                Text("·").dui(11).foregroundStyle(BackplaneDesign.faint)
            }
            DStatusDot(thread: t, size: 6)
            Text(Tr.t(dStatusWord(t))).dui(11).foregroundStyle(BackplaneDesign.dim).lineLimit(1).layoutPriority(1)
                .accessibilityIdentifier("data.thread.state")
            threadConnStatus.layoutPriority(1)
            if model, !chip.isEmpty { Text("· " + DThread.modelChip(chip)).dui(11).foregroundStyle(BackplaneDesign.dim).lineLimit(1) }
            if let pm = DPlanMode.effective(for: t), pm.isActive {
                Text("· " + planPhaseLabel(pm)).dui(11, weight: .medium).foregroundStyle(planModeTint(pm)).lineLimit(1)
                    .accessibilityIdentifier("data.thread.planmode")
            }
        }
    }

    private var hasFind: Bool { client.has("find") || client.has("search") }
    /// Open and upright: Find stands in the title's row, except where the list and Buy have taken the room (a fourth tool there and the system drops the title).
    private var findOnTop: Bool { deck?.wide == true && !dense && !(deck?.sidebarShown == true && buy != nil) }
    private var findWord: String { client.has("find") ? Tr.k("ios.find.bar") : Tr.t("Search in thread") }
    private func startFind() { if client.has("find") { findOpen = true; findFocus = true } else { finding = true } }
    private var findButton: some View {
        Button(action: startFind) { Label(findWord, systemImage: "magnifyingglass") }.accessibilityIdentifier("data.thread.find")
    }
    private var hasTerminal: Bool { client.has("termChat") && !ChatTerm.key(thread: id).isEmpty }
    private func openTerminal() {
        Task { do { _ = try await client.terms.openChat(ChatTerm.key(thread: id), title: thread?.title ?? "") } catch { client.say(client.conn == .online ? error.localizedDescription : "Not connected to the hub.") } }
    }
    private var ownProject: String? { client.projects.first { $0.id == thread?.project && $0.id != Home.chats }?.id }
    private var barItems: [ThreadBar.Item] {
        ThreadBar.items(ThreadBar.Page(
            viewer: client.has("viewers") && !client.streamer, find: hasFind, terminal: hasTerminal, buy: buy != nil,
            uber: home != nil && client.bots.contains { $0.uber && $0.thread == id }, project: home != nil && ownProject != nil,
            listBeside: deck?.sidebarShown == true || deck?.railShown == true, running: running, draft: !draftBlank))
    }
    @ViewBuilder private func barButton(_ item: ThreadBar.Item) -> some View {
        switch item {
        case .viewer:
            Toggle(isOn: Binding(get: { deck?.isOpen(id) == true }, set: { _ in viewerPressed() })) { Label(Tr.t("Viewer"), systemImage: deck?.wide == true ? "rectangle.split.2x1" : "square.grid.2x2") }
                .tint(BackplaneDesign.accent).accessibilityIdentifier("data.thread.design")
        case .find: findButton
        case .new:
            if let home {
                if let p = ownProject {
                    Button { home.newThread(p) } label: { Label(Tr.t("New thread"), systemImage: "plus") }.accessibilityIdentifier("data.thread.bar.new")
                } else {
                    Menu { home.newMenu() } label: { Label(Tr.t("New"), systemImage: "plus") }.accessibilityIdentifier("data.thread.bar.new")
                }
            }
        case .focus:
            if let home {
                Button(action: home.focus) { Label(Tr.t("Focus"), systemImage: "scope") }.badge(home.waiting)
                    .accessibilityValue(home.waiting > 0 ? String(home.waiting) : "").accessibilityIdentifier("data.thread.bar.focus")
            }
        case .terminal: Button(action: openTerminal) { Label(Tr.t("Terminal"), systemImage: "terminal") }.accessibilityIdentifier("data.chat.term")
        case .buy: if let b = buy { Button { startBuy() } label: { Label(streamed(Tr.t(b.label)), systemImage: "cart") }.disabled(buying).accessibilityIdentifier("data.thread.buy") }
        case .stop: Button { Task { await client.interrupt(id) } } label: { Label(Tr.t("Stop"), systemImage: "stop.fill") }.tint(BackplaneDesign.bad).accessibilityIdentifier("data.thread.stop.bar")
        }
    }

    private var threadMenu: some View {
        Menu { threadMenuItems } label: { Image(systemName: "ellipsis").foregroundStyle(BackplaneDesign.dim).frame(width: 40, height: 44).contentShape(Rectangle()) }
            .accessibilityLabel(Tr.t("Thread actions")).accessibilityIdentifier("data.thread.more")
    }
    @ViewBuilder private var threadMenuItems: some View {
            let bar = barAtSide ? barItems : []   // (what does not fit in the bar the system moves here itself)
            if client.has("viewers"), !bar.contains(.viewer) {
                Button(Tr.t("Viewer"), systemImage: "square.grid.2x2") { viewerPressed() }.accessibilityIdentifier("data.thread.viewer")
            }
            if hasTerminal, !bar.contains(.terminal) {
                Button(Tr.t("Terminal"), systemImage: "terminal", action: openTerminal).accessibilityIdentifier("data.chat.term")
            }
            // with a draft in the box the composer's button is Send
            if running, !bar.contains(.stop) { Button(Tr.t("Stop"), systemImage: "stop.fill") { Task { await client.interrupt(id) } }.accessibilityIdentifier("data.thread.stop") }
            if let b = buy, !bar.contains(.buy) { Button(streamed(Tr.t(b.label)), systemImage: "cart") { startBuy() } }
            // the find bar when the hub has `find`; else the older sheet of hits
            if hasFind, !bar.contains(.find), barAtSide || !findOnTop { findButton }
            Button(Tr.t("Usage & Models"), systemImage: "chart.bar") { usageOpen = true }.accessibilityIdentifier("data.thread.usage.menu")
            if client.has("threadContext") { Button(Tr.t("Context & Prompt"), systemImage: "doc.text.magnifyingglass") { contextOpen = true } }
            if let t = thread, client.has("actions") {
                DataThreadActions(client: client, thread: t, renaming: $renaming, deleting: $deleting)
            }
    }

    /// Beside the conversation the button stays lit while the viewer is open: the same press puts it away.
    private var viewerIcon: some View {
        let on = deck?.isOpen(id) == true
        let split = deck?.layout.fold == .horizontal ? "rectangle.split.1x2" : "rectangle.split.2x1"
        return Image(systemName: deck?.wide == true ? split : "square.grid.2x2").font(.system(size: 16, weight: on ? .semibold : .regular))
            .foregroundStyle(on ? BackplaneDesign.onAccent : BackplaneDesign.accent)
            .frame(width: 36, height: 32).background(on ? BackplaneDesign.accent : .clear, in: RoundedRectangle(cornerRadius: DRadius.pill))
            .frame(width: 40, height: 44).contentShape(Rectangle())
    }

    private var threadTools: some View {
        HStack(spacing: 0) {
            DataSandboxBadge(client: client, thread: id, state: thread?.state ?? "")
            if let b = buy {
                Button { startBuy() } label: {
                    Image(systemName: "cart").font(.system(size: 16)).foregroundStyle(BackplaneDesign.accent).frame(width: 40, height: 44).contentShape(Rectangle())
                }.disabled(buying).accessibilityLabel(streamed(Tr.t(b.label))).accessibilityIdentifier("data.thread.buy")
            }
            // an open Duo held upright has the width for it
            // (a symbol like its neighbours, not findButton: with a Label among them the system made the whole item that one button, measured on iOS 27.1)
            if findOnTop, hasFind {
                Button(action: startFind) {
                    Image(systemName: "magnifyingglass").font(.system(size: 16)).foregroundStyle(BackplaneDesign.accent).frame(width: 40, height: 44).contentShape(Rectangle())
                }.accessibilityLabel(findWord).accessibilityIdentifier("data.thread.find")
            }
            if client.has("viewers") && !client.streamer {
                Button { viewerPressed() } label: { viewerIcon }.accessibilityLabel(Tr.t("Viewer")).accessibilityAddTraits(deck?.isOpen(id) == true ? .isSelected : []).accessibilityIdentifier("data.thread.design")
            }
            if client.streamer { StreamerBadge(compact: true) }
            threadMenu
        }.buttonStyle(.plain)
    }

    private var threadNavigation: AnyView {
        AnyView(threadWithUpdates
        .background(BackplaneDesign.background)
        .navigationBarTitleDisplayMode(.inline).navigationBarBackButtonHidden(!barAtSide || BarLeading.first(deck))
        .barGround(title: false)
        .toolbar(dense && !barAtSide ? .hidden : .visible, for: .navigationBar) // (dense: DuoBar at the head of threadContent)
        .onReceive(NotificationCenter.default.publisher(for: UIResponder.keyboardWillChangeFrameNotification)) { n in
            guard let frame = n.userInfo?[UIResponder.keyboardFrameEndUserInfoKey] as? CGRect else { return }
            let up = ComposerShape.typing(keyboard: frame, screen: (n.object as? UIScreen ?? .main).bounds)
            if typing != up { typing = up }
        }
        // Run in terminal in this chat (a project's thread, a bot's chat, the uberbot's): its own shell (term.new {chat})
        .environment(\.runInTerminal, dRunIn(client, chat: ChatTerm.key(thread: id), title: thread?.title ?? ""))
        .toolbar { if barAtSide { sideItems } else { topItems } }
        .barOverflow(barAtSide) { threadMenuItems })
    }

    @ToolbarContentBuilder private var topItems: some ToolbarContent {
        // beside the list nothing is before the title: it begins the row, as it does on the other ways a Duo is held
        if BarLeading.first(deck) {
            // (the title's own place, filled: as a leading item the system cut it to "Fix t…" beside the list, measured on iOS 27.1)
            ToolbarItem(placement: .principal) { HStack(spacing: 4) { DuoLeading { dismiss() }; threadTitle }.frame(maxWidth: .infinity, alignment: .leading) }.dflat()
        } else {
            ToolbarItem(placement: .topBarLeading) { DuoLeading { dismiss() } }.dflat()
            ToolbarItem(placement: .principal) { threadTitle }.dflat()
        }
        // one item, not one each: the bar puts a gap around every item, and four of them left a compact phone's title a few letters
        ToolbarItem(placement: .topBarTrailing) { threadTools }.dflat()
    }
    /// The bar at the side (ThreadBar): an item each, as the system stacks them, with the thread's other actions in the system's own menu.
    @ToolbarContentBuilder private var sideItems: some ToolbarContent {
        let items = barItems
        BarLeading(deck: deck)
        if items.contains(.viewer) { ToolbarItem(placement: .topBarTrailing) { barButton(.viewer) }.keptInBar() }
        ToolbarItemGroup(placement: .topBarTrailing) { ForEach(items.filter { $0 != .viewer }, id: \.self) { barButton($0) } }
    }

    private var threadDestinations: AnyView {
        AnyView(threadNavigation
        .navigationDestination(isPresented: $openViewer) {
            Group {
                if let t = thread { DataViewerView(client: client, thread: t, session: designSession) }
                else { DLoading(text: Tr.t("Loading…")) }
            }
            // moving beside the thread: only once this one is gone, with its tab and notes saved and its file watch let go, may the next one start
            .onDisappear { if viewerMoves { viewerMoves = false; DispatchQueue.main.async { deck?.show(DViewerRoute(id: id)) } } }
        }
        .sheet(isPresented: $finding) { DataFindInThread(client: client, thread: id) { m in finding = false; findGo = m } }
        .modifier(DataThreadDialogs(client: client, renaming: $renaming, deleting: $deleting, deleted: { dismiss() }))
        .modifier(ModelPicker(client: client, thread: id, open: $modelSheet, choice: $noChoice, place: modelPlace)))
    }

    var body: some View {
        threadDestinations
        // full screen, not a sheet: a pen stroke downward must not swipe it away
        .fullScreenCover(isPresented: $drawing) { DataPadView { add([$0]) } }
        .photosPicker(isPresented: $photoLibrary, selection: $picked, maxSelectionCount: max(1, 4 - pending.count), matching: .any(of: [.images, .videos]))
        .fileImporter(isPresented: $choosingFile, allowedContentTypes: [.item], onCompletion: importFile)
        .fullScreenCover(isPresented: $camera) { DCamera { d in camera = false; if let d { add([d]) } }.ignoresSafeArea() }
        // a picture or video another app handed over waits here, like one chosen from Photos (a modifier of its own: the body's chain is at the type checker's limit)
        .modifier(DIncomingImages(client: client, add: add, addFiles: addIncomingFiles))
        .onChange(of: picked) { _, items in addPickedMedia(items) }
        .onAppear {
            threadAppeared()
        }
        // unfolded with the viewer over the conversation: it moves beside it
        .onChange(of: deck?.wide == true, initial: true) { _, wide in if wide, openViewer { viewerMoves = true; openViewer = false } }
        .onDisappear { photoPress = nil; restoreTask?.cancel(); restoreTask = nil; client.closeThread(id); client.voice.close(id) }
        .task(id: at) { if let at { try? await Task.sleep(for: .milliseconds(300)); findGo = at } }
        // the find bar: the hub's `find` a moment after typing stops, the newest match first
        .task(id: findOpen ? findQ : "") {
            guard findOpen, ThreadFind.asks(findQ) else { findRes = nil; findAt = nil; return }
            try? await Task.sleep(for: .milliseconds(250)); if Task.isCancelled { return }
            let r = await client.find(id, findQ.trimmingCharacters(in: .whitespacesAndNewlines)); if Task.isCancelled { return }
            findRes = r; findAt = ThreadFind.first(count: r?.matches.count ?? 0); if findAt == nil { mark = nil }; findGoTo()
        }
        .task(id: id) { await client.refreshSecretAsks(id) }
    }

    private func threadAppeared() {
        #if DEBUG
        #if targetEnvironment(simulator)
        if ProcessInfo.processInfo.environment["BP_GATE_SCENE"] == "scroll" { client.gatePosition = prependPosition }
        #endif
        client.agentLive.act(thread: id)
        #endif
        let had = !(client.entries[id] ?? []).isEmpty
        client.markFirstPaint("thread")
        text = client.drafts[id] ?? ""; client.openThread(id); client.voice.open(id)
        DispatchQueue.main.async {
            client.shown(id, hadCopy: had)
            if !fullWindowReady {
                if (client.entries[id] ?? []).count > 12 { expandingInitialWindow = true }
                fullWindowReady = true
            }
            #if DEBUG || BP_MEASURE
            if ProcessInfo.processInfo.environment["BACKPLANE_AUTO_ACTION"] == "1" {
                client.send(id, "Offline queued check-in")
            }
            #endif
        }
        #if DEBUG
        // BACKPLANE_SHOW: picker, fold (either, comma-separated)
        let show = ProcessInfo.processInfo.environment["BACKPLANE_SHOW"] ?? ""
        if show.contains("picker") { Task { while chip.isEmpty || modelPlace.rect.isNull { try? await Task.sleep(for: .seconds(0.3)) }; try? await Task.sleep(for: .seconds(2)); modelSheet = true } } // (once the model it stands at is drawn)
        if show.contains("fold") { DispatchQueue.main.asyncAfter(deadline: .now() + 1.5) { for r in DataFold.rows(client.entries[id] ?? [], running: false) { if case .fold(let f) = r { openRuns.insert(f.id) } } } }
        #endif
    }

    // find in this thread: the words, "n of total", previous and next (older, newer), close (which clears the mark)
    private var findBar: some View {
        VStack(spacing: 0) {
            HStack(spacing: 4) {
                TextField(Tr.k("ios.find.bar"), text: $findQ).dmono(13).textInputAutocapitalization(.never).autocorrectionDisabled().focused($findFocus).submitLabel(.search)
                    .onSubmit { findStep(-1) }
                    .padding(.horizontal, 10).frame(minHeight: 40).dbox().accessibilityIdentifier("data.find.bar")
                Text(Tr.t(ThreadFind.label(findAt, total: findRes?.total, more: findRes?.more ?? false))).dmono(11).foregroundStyle(BackplaneDesign.dim).fixedSize().accessibilityIdentifier("data.find.count")
                let none = (findRes?.matches.isEmpty ?? true)
                Button { findStep(-1) } label: { Image(systemName: "chevron.up").frame(width: 40, height: 44).contentShape(Rectangle()) }.disabled(none).accessibilityLabel(Tr.k("ios.find.prev")).accessibilityIdentifier("data.find.prev")
                Button { findStep(1) } label: { Image(systemName: "chevron.down").frame(width: 40, height: 44).contentShape(Rectangle()) }.disabled(none).accessibilityLabel(Tr.k("ios.find.next")).accessibilityIdentifier("data.find.next")
                Button { findClose() } label: { Image(systemName: "xmark").frame(width: 40, height: 44).contentShape(Rectangle()) }.accessibilityLabel(Tr.k("ios.find.close")).accessibilityIdentifier("data.find.close")
            }.foregroundStyle(BackplaneDesign.dim).padding(.horizontal, 10).padding(.vertical, 4).background(BackplaneDesign.panel)
            DLine()
        }
    }

    private func planPhaseLabel(_ pm: DPlanMode) -> String {
        switch pm.phase {
        case "armed": return pm.scope == "once" ? Tr.k("gpui.planmode.chip.once") : Tr.k("gpui.mgmt.plan.tab")
        case "planning": return Tr.k("gpui.planmode.top.planning")
        case "pending": return Tr.k("gpui.planmode.chip.review")
        case "executing": return Tr.k("gpui.planmode.chip.building")
        default: return Tr.k("gpui.mgmt.plan.tab")
        }
    }

    private func planBannerText(_ pm: DPlanMode) -> String {
        switch pm.phase {
        case "armed": return pm.scope == "once" ? Tr.k("gpui.planmode.bar.once") : Tr.k("gpui.planmode.bar.always")
        case "planning": return Tr.k("gpui.planmode.bar.planning")
        case "pending": return Tr.k("gpui.planmode.bar.pending")
        case "executing": return Tr.k("gpui.planmode.bar.executing")
        default: return ""
        }
    }

    private func planModeTint(_ pm: DPlanMode?) -> Color {
        guard let pm else { return BackplaneDesign.accent }
        switch pm.phase {
        case "armed", "planning", "pending": return PhaseColor.input
        case "executing": return BackplaneDesign.ok
        default: return BackplaneDesign.accent
        }
    }

    private func planModeBanner(_ pm: DPlanMode) -> some View {
        let ptint = planModeTint(pm)
        return VStack(spacing: 0) {
            HStack(spacing: 8) {
                Rectangle().fill(ptint).frame(width: 2, height: 16)
                Text(planBannerText(pm))
                    .dui(12, weight: .medium)
                    .foregroundStyle(ptint)
                    .lineLimit(3).fixedSize(horizontal: false, vertical: true)
                Spacer(minLength: 4)
                if pm.phase == "armed" || pm.phase == "planning" {
                    let isOnce = pm.scope == "once"
                    Button {
                        Task { try? await client.setPlanMode(id, target: isOnce ? .always : .once) }
                    } label: {
                        Text(Tr.k(isOnce ? "gpui.planmode.scope.always" : "gpui.planmode.scope.once"))
                            .dui(12, weight: .semibold).lineLimit(1).fixedSize()
                            .foregroundStyle(ptint)
                            .padding(.horizontal, 10).frame(minHeight: 32)
                            .overlay(RoundedRectangle(cornerRadius: DRadius.control).strokeBorder(ptint.opacity(0.6), lineWidth: 1))
                            .dTapArea(height: 32)
                    }.buttonStyle(.plain)
                    Button {
                        Task { try? await client.setPlanMode(id, target: .off) }
                    } label: {
                        Text(Tr.k("settings.lang.off"))
                            .dui(12, weight: .medium).lineLimit(1).fixedSize()
                            .foregroundStyle(BackplaneDesign.dim)
                            .padding(.horizontal, 10).frame(minHeight: 32)
                            .overlay(RoundedRectangle(cornerRadius: DRadius.control).strokeBorder(BackplaneDesign.line, lineWidth: 1))
                            .dTapArea(height: 32)
                    }.buttonStyle(.plain)
                }
            }
            .padding(.horizontal, 12).padding(.vertical, 6)
            .background(BackplaneDesign.panel)
            DLine()
        }.dChromeCap()
    }

    // the desktop's composer: the box in accent, under it the model chip, attach and Send
    private var composer: AnyView {
        let pm = DPlanMode.effective(for: thread)
        let planActive = pm?.isActive == true
        let borderColor = planModeTint(pm)
        let planPrimary = pm.map { ["armed", "planning", "pending"].contains($0.phase) } ?? false
        return AnyView(VStack(spacing: 0) {
            DLine().overlay(alignment: .leading) {
                // no meter has a row: the context fills the top line, the words are in the + menu and its Usage & Models
                if shape.meter, let pct = thread?.ctxPct {
                    Rectangle().fill(pct >= 85 ? BackplaneDesign.bad : pct >= 60 || thread?.memory?.state == "held" ? BackplaneDesign.warn : BackplaneDesign.accent).frame(height: 2)
                        .scaleEffect(x: CGFloat(min(max(pct, 0), 100)) / 100, anchor: .leading).accessibilityHidden(true)
                }
            }
            if let pm, pm.isActive, !typing { // (typing: the field's border and the + have its colour, the + menu its choices)
                planModeBanner(pm)
            }
            VStack(alignment: .leading, spacing: shape.row ? ComposerShape.gap : 6) {
                if photos.failed {
                    Text(Tr.k("ios.image.loadfail")).dmono(12).foregroundStyle(BackplaneDesign.warn)
                }
                if photoPress != nil {
                    ProgressView(Tr.k("image.loading")).controlSize(.small)
                }
                if !notice.isEmpty { Text(Tr.t(notice)).dmono(12).foregroundStyle(BackplaneDesign.warn).accessibilityIdentifier("data.images.notice") }
                if let offer = existing, text == offer.command {
                    Button(Tr.t("Add existing")) { Task { do { _ = try await client.addProject(path: offer.dir)
                        if existing?.command == offer.command { existing = nil; notice = "" }
                        if ConnectLifecycle.ownsDraft(offer.command, visible: text, saved: client.drafts[id]) { text = ""; client.setDraft(id, "") }
                     } catch { notice = (error as? DError)?.message ?? "That could not be done." } } }
                        .buttonStyle(DButton()).accessibilityIdentifier("data.project.existing")
                }
                SelectionChips(client: client, thread: id)
                DataPendingPics(pending: pendingBinding)
                if !pendingFiles.isEmpty || !uploading.isEmpty {
                    ScrollView(.horizontal, showsIndicators: false) {
                        HStack(spacing: 8) {
                            ForEach(pendingFiles, id: \.self) { f in
                                if VideoMedia.isVideo(name: f.name) {
                                    DataVideoChip(client: client, file: f) {
                                        var next = pendingFiles; next.removeAll { $0 == f }; client.pendingFiles[id] = next.isEmpty ? nil : next
                                    }
                                } else {
                                    DataFileChip(name: f.name) {
                                        var next = pendingFiles; next.removeAll { $0 == f }; client.pendingFiles[id] = next.isEmpty ? nil : next
                                    }
                                }
                            }
                            if !uploading.isEmpty { Text(Tr.gpui_attach_uploading(name: uploading)).dmono(12).foregroundStyle(BackplaneDesign.faint) }
                        }
                    }.accessibilityIdentifier("data.pending.files")
                }
                if let r = client.replying[id] { replyStrip(r) }
                if !(typing && dense) { suggestStrip() }
                // one place in the tree in every shape: folding gives the field another size, never another keyboard or draft
                let line = shape.row ? AnyLayout(HStackLayout(alignment: .bottom, spacing: ComposerShape.gap)) : AnyLayout(VStackLayout(alignment: .leading, spacing: ComposerShape.gap))
                line {
                if shape.row {
                    plusMenu(pm, planActive: planActive, borderColor: borderColor)
                    if shape.model == .chip { modelButton.dChromeCap().layoutPriority(1) } else if shape.model == .mark { modelIcon }
                }
                UIKitField(text: text, placeholder: Tr.t("Message"), editable: true,
                           onChange: { text = $0; client.setDraft(id, $0) },
                           onSend: { send() }, onPasteImages: { imgs in preparePhotos(imgs.count) { imgs.compactMap { $0.pngData() ?? $0.jpegData(compressionQuality: 0.95) } } },
                           font: UIFont.preferredFont(forTextStyle: .body), caret: caret, refs: client.has("skillrefs") ? refKnown : [:], dismissHints: {
                               if currentMenu == nil, !suggestion.isEmpty { client.suggestAway.put(id, thread?.suggest ?? ""); return true }
                               guard !hintsDismissed, currentMenu != nil || mentionSelection.flatMap({ MentionToken.at(text, $0) }) != nil else { return false }
                               hintsDismissed = true
                               return true
                           }, onSelection: { mentionSelection = $0 }, commandKeyPress: commandKeyPress, onTab: { takeSuggestion() })
                    .frame(minWidth: shape.row && room == .wide ? 200 : 0, maxWidth: .infinity) // (asked for its least and most width it says the one it has: a row would never widen it)
                    .padding(.horizontal, 8).padding(.vertical, 7)
                    .frame(minHeight: ComposerShape.item, alignment: .leading)
                    .fixedSize(horizontal: false, vertical: true)
                    .dbox(borderColor)
                    .accessibilityLabel(Tr.t("Message"))
                if shape.row { composerButtons(planPrimary: planPrimary) }
                else { composerActions(pm, planActive: planActive, borderColor: borderColor, planPrimary: planPrimary) }
                }
                alwaysOnRow
            }
            .padding(.horizontal, shape.row ? 8 : 12).padding(.vertical, shape.row ? ComposerShape.pad : ComposerShape.gap)
            .onChange(of: [thread?.suggest ?? "", turnRuns ? "1" : ""], initial: true) { _, now in client.suggestAway.heard(id, now[0], running: now[1] == "1") } // (here, not on the strip: that is not drawn while one is put away)
        }
        .onGeometryChange(for: ComposerShape.Room.self) { ComposerShape.room($0.size.width) } action: { room = $0 }
        #if DEBUG && targetEnvironment(simulator)
        .accessibilityElement(children: .contain).accessibilityIdentifier("gate.composer")
        #endif
        .chatSurface(BackplaneDesign.background))
    }
    // Extracted from composer so SwiftUI Debug builds keep DataThreadView.composer's stack frame small (#2412)
    /// Always on: its state and the one tap that stops it, or starts it again. A line of its own: beside the model, the mic, + and Send it left the model's name no room.
    @ViewBuilder private var alwaysOnRow: some View {
        if client.has("voice"), client.voice.always || client.voice.alwaysWanted {
            let (what, stops) = client.voice.always ? (client.voice.alwaysPaused.isEmpty && !client.voice.alwaysWaits ? "Listening" : "Paused", true) : ("Always on", false)
            Button { client.voice.alwaysToggle() } label: {
                HStack(spacing: 8) {
                    Rectangle().fill(stops ? (client.voice.alwaysPaused.isEmpty ? BackplaneDesign.bad : BackplaneDesign.dim) : BackplaneDesign.faint).frame(width: 8, height: 8)
                    Text(Tr.t(what)).dui(13).foregroundStyle(BackplaneDesign.dim)
                    Spacer(minLength: 8)
                    Text(Tr.t(stops ? "Stop" : "Listen")).dui(13, weight: .semibold).foregroundStyle(stops ? BackplaneDesign.bad : BackplaneDesign.accent)
                }.padding(.horizontal, 12).frame(minHeight: 44).dbox(fill: BackplaneDesign.panel).contentShape(Rectangle())
            }.buttonStyle(.plain).accessibilityIdentifier("voice.always")
        }
    }
    /// The model in a row with no room for its name: its maker's mark. The name is in the + menu, and under the title of a short screen.
    @ViewBuilder private var modelIcon: some View {
        if client.has("picker") || thread?.chip.isEmpty == false {
            let pv = (thread?.provider).flatMap { $0.isEmpty ? nil : $0 } ?? ProviderMarks.providerOfChip(chip)
            modelChip(AnyView(Group { if pv.isEmpty { Image(systemName: "sparkles").font(.system(size: 15)).foregroundStyle(BackplaneDesign.dim) } else { ProviderMark(provider: pv, size: 18) } }
                .frame(width: ComposerShape.item, height: ComposerShape.item).dbox(fill: BackplaneDesign.panel)
                .accessibilityElement(children: .ignore).accessibilityLabel(streamed(Tr.ios_model_label(model: DThread.modelChip(chip))))), square: true)
        }
    }
    @ViewBuilder private var modelButton: some View {
        if client.has("picker") || thread?.chip.isEmpty == false {
            let pv = (thread?.provider).flatMap { $0.isEmpty ? nil : $0 } ?? ProviderMarks.providerOfChip(chip)
            let modelLabel = DThread.modelChip(chip)
            modelChip(AnyView(HStack(spacing: 6) {
                if !pv.isEmpty { ProviderMark(provider: pv, size: 14) }
                ComposerModelLabel(label: modelLabel, resetAt: thread?.chipResetAt ?? 0, short: shape.row)
            }
            .padding(.horizontal, 10).frame(minHeight: ComposerShape.item).dbox(fill: BackplaneDesign.panel)))
        }
    }
    /// A tap opens the full picker; held, the favorites come up under the same finger (FavoriteModelsMenu.swift).
    private func modelChip(_ drawn: AnyView, square: Bool = false) -> FavoriteModelsChip {
        FavoriteModelsChip(client: client, thread: id, drawn: drawn, square: square, full: { modelSheet = true }, said: { notice = $0 }, place: modelPlace)
    }
    private var draftBlank: Bool { text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty && pending.isEmpty && pendingFiles.isEmpty && !photos.busy && !hasSelection }
    /// The mic and Send (Stop while a turn runs and there is nothing to send), as icons; a command's or the plan's Send has its word.
    private func composerButtons(planPrimary: Bool) -> AnyView {
        let blank = draftBlank, voice = client.has("voice")
        let on = voice && client.voice.listening(id)
        // (one that is on, or held down, stays: it is what stops it)
        let mic = voice && (!shape.swaps || blank || on || client.voice.holding == id)
        let send = !shape.swaps || !blank || running || !voice
        return AnyView(
            HStack(spacing: ComposerShape.gap) {
                if mic {
                    // a tap starts or stops; held (0.4 s) it is hold-to-talk: letting go stops, and the message goes once its last words are in
                    Image(systemName: on ? "mic.fill" : "mic").font(.system(size: 16)).foregroundStyle(on ? BackplaneDesign.bad : BackplaneDesign.dim)
                        .frame(width: ComposerShape.item, height: ComposerShape.item).dbox(fill: BackplaneDesign.panel).dTapSquare(ComposerShape.item)
                        .onTapGesture { micPress() }
                        .onLongPressGesture(minimumDuration: 0.4, perform: { if !on, micPress() { client.voice.holding = id } }, onPressingChanged: { pressing in
                            if pressing { client.voice.holding = nil } // one whose view went away was never let go
                            else if client.voice.holding == id { client.voice.holding = nil; client.voice.sendOnEnd(id); micPress() }
                        })
                        .accessibilityAddTraits(.isButton).accessibilityLabel(streamed(Tr.t(on ? "Stop dictation" : "Dictate"))).accessibilityIdentifier("data.mic")
                }
                if running && blank {
                    Button { Task { await client.interrupt(id) } } label: { Image(systemName: "stop.fill").frame(width: 16) }
                        .buttonStyle(DButton(danger: true, height: ComposerShape.item)).accessibilityLabel(Tr.t("Stop")).accessibilityIdentifier("thread.send")
                } else if send {
                    let command = client.commandOf(text)
                    let word = command.map { Tr.t($0.label) } ?? (planPrimary ? Tr.k("gpui.mgmt.plan.tab") : Tr.t("Send"))
                    Button { self.send() } label: { if command == nil, !planPrimary { Image(systemName: "arrow.up").frame(width: 16) } else { Text(streamed(word)) } }
                        .buttonStyle(DButton(primary: true, height: ComposerShape.item)).disabled(blank || !uploading.isEmpty || photoPress != nil)
                        .accessibilityLabel(streamed(word)).accessibilityIdentifier("thread.send")
                }
            }.fixedSize().dChromeCap()
        )
    }
    /// The + menu: pictures, files, a drawing, plan mode; and what the composer has no row for: the model, the context and the memory.
    private func plusMenu(_ pm: DPlanMode?, planActive: Bool, borderColor: Color) -> AnyView {
        AnyView(
            Menu {
                if client.canSendImages && pending.count < 4 {
                    Button(Tr.t("Choose a photo"), systemImage: "photo") { photoLibrary = true }
                    if UIImagePickerController.isSourceTypeAvailable(.camera) { Button(Tr.t("Take a photo"), systemImage: "camera") { camera = true } }
                    Button(Tr.t("Choose a file"), systemImage: "doc") { choosingFile = true }.accessibilityIdentifier("data.attach.file")
                    Button(Tr.t("Draw"), systemImage: "pencil.tip") { drawing = true }.accessibilityIdentifier("data.draw")
                }
                if client.has("plan"), let pm {
                    Menu {
                        Button(Tr.k("settings.lang.off")) { Task { try? await client.setPlanMode(id, target: .off) } }
                        Button(Tr.k("gpui.planmode.scope.once")) { Task { try? await client.setPlanMode(id, target: .once) } }
                        Button(Tr.k("gpui.planmode.scope.always")) { Task { try? await client.setPlanMode(id, target: .always) } }
                    } label: {
                        Label(streamed(planActive ? planPhaseLabel(pm) : Tr.k("gpui.mgmt.plan.tab")), systemImage: planActive ? "list.bullet.rectangle.fill" : "list.bullet.rectangle")
                    }.accessibilityIdentifier("data.composer.plan")
                }
                Section {
                    if shape.model != .chip, client.has("picker") || thread?.chip.isEmpty == false {
                        Button { modelSheet = true } label: {
                            Text(streamed(DThread.modelChip(chip)))
                            if let reset = DThread.chipResetTime(at: thread?.chipResetAt ?? 0, now: Int(Date().timeIntervalSince1970)) { Text(streamed(Tr.gpui_combo_resets(when: reset))) }
                            Image(systemName: "sparkles")
                        }.accessibilityIdentifier("data.composer.model")
                    }
                    Button { usageOpen = true } label: {
                        Text(streamed(Tr.t("Usage & Models") + (thread?.ctxPct.map { " · " + Tr.android_ctx_pct(pct: String($0)) } ?? "")))
                        if let m = thread?.memory { Text(streamed([Tr.t(m.line), Tr.t(m.status)].filter { !$0.isEmpty }.joined(separator: " · "))) }
                        Image(systemName: "chart.bar")
                    }.accessibilityIdentifier("data.thread.ctx")
                }
            } label: {
                Image(systemName: "plus").font(.system(size: 16, weight: .medium)).foregroundStyle(planActive ? borderColor : BackplaneDesign.dim)
                    .frame(width: ComposerShape.item, height: ComposerShape.item).dbox(planActive ? borderColor : BackplaneDesign.line, fill: BackplaneDesign.panel)
                    .frame(minWidth: 44, minHeight: 44).contentShape(Rectangle())
            }
            .menuOrder(.fixed)
            .padding(-max(0, 44 - ComposerShape.item) / 2) // (outside: a Menu takes presses in its own bounds only, so a dTapSquare in its label ends at the drawn box)
            .accessibilityLabel(Tr.t("Attach pictures")).accessibilityIdentifier("data.attach")
        )
    }
    private func composerActions(_ pm: DPlanMode?, planActive: Bool, borderColor: Color, planPrimary: Bool) -> AnyView {
        AnyView(HStack(spacing: ComposerShape.gap) {
            plusMenu(pm, planActive: planActive, borderColor: borderColor)
            modelButton
            Spacer(minLength: 4)
            composerButtons(planPrimary: planPrimary)
        }.dChromeCap())
    }
    private var turnRuns: Bool { thread?.state == "working" }
    // (offline, the kept row may be about a turn another device has gone past)
    private var suggestion: String { client.conn == .online ? client.suggestAway.offer(id, thread?.suggest ?? "", draft: text, running: turnRuns) : "" }
    /// The predicted prompt becomes the draft, the caret at its end; nothing is sent. False with none on show.
    @discardableResult private func takeSuggestion() -> Bool {
        let s = suggestion
        guard !s.isEmpty, currentMenu == nil else { return false }
        text = s
        client.setDraft(id, s)
        pickRev += 1
        caret = (s.utf16.count, 1_000_000_000 + pickRev)
        return true
    }
    // The next prompt the thread's agent predicted, over the empty box: a tap puts it in the box, × puts it away
    private func suggestStrip() -> AnyView {
        let s = suggestion
        return AnyView(Group {
            if !s.isEmpty {
                HStack(spacing: 6) {
                    Button { takeSuggestion() } label: {
                        Text(streamed(s)).dui(13).foregroundStyle(BackplaneDesign.dim).lineLimit(2).multilineTextAlignment(.leading)
                            .frame(maxWidth: .infinity, minHeight: 40, alignment: .leading).contentShape(Rectangle())
                    }.buttonStyle(.plain).accessibilityHint(Tr.t("Use the suggestion")).accessibilityIdentifier("data.suggest")
                    Button { client.suggestAway.put(id, thread?.suggest ?? "") } label: { Image(systemName: "xmark").font(.system(size: 11, weight: .bold)).foregroundStyle(BackplaneDesign.dim).frame(width: 40, height: 40) }
                        .buttonStyle(.plain).accessibilityLabel(Tr.t("Dismiss")).accessibilityIdentifier("data.suggest.drop")
                }.fixedSize(horizontal: false, vertical: true).padding(.leading, 8).dbox()
            }
        })
    }
    // Reply's strip over the box (the desktop's `reply-strip`): who wrote it and its first line, a tap goes to it, × drops it
    private func replyStrip(_ r: DReplyRef) -> some View {
        HStack(spacing: 6) {
            Rectangle().fill(BackplaneDesign.accent).frame(width: 2)
            Button { mark = r.id; findGo = r.id } label: {
                VStack(alignment: .leading, spacing: 1) {
                    Text(Tr.t(ReplyDraft.who(r))).dmono(11, bold: true).foregroundStyle(BackplaneDesign.accent)
                    Text(Tr.gpui_b_replying_to(line: ReplyDraft.firstLine(r.text))).dmono(11).foregroundStyle(BackplaneDesign.dim).lineLimit(1).truncationMode(.tail)
                }.frame(maxWidth: .infinity, alignment: .leading).contentShape(Rectangle())
            }.buttonStyle(.plain).accessibilityIdentifier("data.reply.strip")
            Button {
                if mark == r.id { mark = nil }
                if findGo == r.id { findGo = nil }
                client.dropReply(id)
            } label: { Image(systemName: "xmark").font(.system(size: 11, weight: .bold)).foregroundStyle(BackplaneDesign.dim).frame(width: 44, height: 44).contentShape(Rectangle()) }
                .buttonStyle(.plain).accessibilityLabel(Tr.t("Cancel reply")).accessibilityIdentifier("data.reply.drop")
        }.fixedSize(horizontal: false, vertical: true).padding(.trailing, 2).dbox(fill: BackplaneDesign.panel)
    }
    @discardableResult private func micPress() -> Bool {
        let at = ComposerHandle.view.map { VoiceEdit.chars(text, utf16: $0.selectedRange.location) } ?? VoiceEdit.count(text)
        return client.voice.press(id, draft: text, caret: at)
    }
    /// The approval a tapped notification is for is in this list, so it is gone to and not the end. (One that never comes, or is another thread's, stops nothing.)
    private var asking: Bool { let e = "ask:" + client.pendingAsk; return !client.pendingAsk.isEmpty && list.contains { $0.id == e } }
    // a tapped notification lands on its approval, once it is loaded
    private func toAsk(_ proxy: ScrollViewProxy) {
        guard asking else { return }
        let e = "ask:" + client.pendingAsk
        restoreTask?.cancel()
        restoringAnchor = false
        client.pendingAsk = ""
        // Shown where it is, until the list settles there and says whether that is its end: what comes in below does not take it away.
        if list.last?.id != e { atEnd = false; prependPosition.leaveEnd() }
        prependPosition.opening = false
        DispatchQueue.main.async { proxy.scrollTo(e, anchor: .center) }
    }
    /// Follow the newest message, at once.
    private func toEnd(_ proxy: ScrollViewProxy) {
        prependPosition.wantEnd()
        guard !prependPosition.scrolledForThem else { return }
        var tx = Transaction(); tx.disablesAnimations = true
        withTransaction(tx) { proxy.scrollTo("end", anchor: .bottom) }
    }
    // a command of the composer: the hub runs it; a refusal leaves the draft and says why
    private func run(_ t: String) {
        guard !runningCommand, uploading.isEmpty else { return }
        guard !hasSelection, (pending.isEmpty && pendingFiles.isEmpty) || client.takesFiles(t) else {
            notice = Tr.t("Remove attachments before running a command.")
            return
        }
        runningCommand = true
        notice = ""; existing = nil
        let images = pending, files = pendingFiles
        Task {
            defer { runningCommand = false }
            do {
                let r = try await client.runCommand(id, t.trimmingCharacters(in: .whitespacesAndNewlines), images: images, files: files)
                @MainActor func replace(_ value: String) {
                    guard ConnectLifecycle.ownsDraft(t, visible: text, saved: client.drafts[id]) else { return }
                    text = value
                    client.setDraft(id, value)
                }
                switch r.kind {
                case "edit": replace(r.text ?? "")
                case "secret": box = r.name ?? ""; replace("")
                case "intent": notice = "Intent saved"; replace("")
                // /project: alone, the Add project sheet; made, its first thread opens; a folder that holds something, Add existing under the reason
                case "project": replace(""); client.openAddProject = true
                // /project <address>: Add project opens on Clone from git with it, the rest of the line as the first thread's first message
                case "clone": replace(""); client.pendingClone = (r.repo ?? "", r.text ?? ""); client.openAddProject = true
                case "made":
                    replace("")
                    client.dropPending(id, images: images, files: files)
                    notice = r.note ?? ""
                    if let th = r.thread, !th.isEmpty {
                        if let prompt = r.unsent { client.setDraft(th, prompt); client.restorePendingAttachments(th, images: images, files: files) }
                        client.pendingThread = th
                    }
                case "exists": notice = r.error ?? ""; existing = r.path.map { ($0, t) }
                default: replace("")
                }
            } catch { notice = (error as? DError)?.message ?? "That could not be done." }
        }
    }
    private func finishPhotoPress() {
        guard let press = photoPress, !photos.busy else { return }
        photoPress = nil
        guard client.photoBatches[id] != nil, press.ready(photos, hub: client.usingKey, thread: id, text: text) else { return }
        send()
    }
    /// Something boxed in the viewer waits here (AgentLive.swift)
    private var hasSelection: Bool { !(client.pendingSelections[id] ?? []).isEmpty }
    private func send() {
        guard photoPress == nil, uploading.isEmpty else { return }
        if photos.busy {
            photoPress = .init(hub: client.usingKey, thread: id, draft: text)
            return
        }
        let t = text
        guard !t.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || !pending.isEmpty || !pendingFiles.isEmpty || hasSelection else { return }
        client.photoBatches[id] = nil
        if client.commandOf(t) != nil { run(t); return }
        let (images, files) = client.takePendingAttachments(id), selections = client.takeSelections(id)
        text = ""; userScrolling = false; userHasScrolled = false; atEnd = true
        // a dictated draft goes marked as spoken (the agent is told; edited when typed in)
        var refs: [DWordRef] = []
        if client.has("skillrefs") { for w in SkillPills.pillTokens(t) { if let r = refKnown[w.word], !refs.contains(where: { $0.word == r.word }) { refs.append(r) } } }
        let hasAtt = !images.isEmpty || !files.isEmpty || !selections.isEmpty
        let dictated = client.voice.dictated(id)
        let voiceMark = VoiceEdit.shouldMarkVoice(t, hasAttachments: hasAtt, hubSupportsVoiceAttachments: client.has("voiceAttachments")) ? dictated : nil
        client.suggestAway.sent(id, thread?.suggest ?? "")
        client.send(id, t, images: images, voice: voiceMark, reply: client.replying[id], files: files, selections: selections, refs: refs)
        client.voice.sent(id, draft: "")
    }
    private func importFile(_ result: Result<URL, Error>) {
        guard case .success(let url) = result else { return }
        let tid = id
        uploading = url.lastPathComponent; notice = ""
        client.trackUpload(tid) {
            await appendFile(url, to: tid)
            uploading = ""
        }
    }

    private func addIncomingFiles(_ urls: [URL]) {
        let tid = id
        client.trackUpload(tid) {
            for url in urls {
                uploading = url.lastPathComponent; notice = ""
                await appendFile(url, to: tid)
                try? FileManager.default.removeItem(at: url)
                uploading = ""
            }
        }
    }

    private func addPickedMedia(_ items: [PhotosPickerItem]) {
        guard !items.isEmpty else { return }
        picked = []
        let pictures = items.filter { !VideoMedia.isVideoItem($0) }
        if !pictures.isEmpty {
            preparePhotos(pictures.count) {
                var raw: [Data] = []
                for item in pictures {
                    if Task.isCancelled { break }
                    if let data = try? await item.loadTransferable(type: Data.self) { raw.append(data) }
                }
                return raw
            }
        }
        let movies = items.filter { VideoMedia.isVideoItem($0) }
        guard !movies.isEmpty else { return }
        let tid = id
        uploading = "…"; notice = ""
        client.trackUpload(tid) {
            for it in movies {
                if let movie = try? await it.loadTransferable(type: PickedMovie.self) {
                    uploading = movie.url.lastPathComponent
                    await appendFile(movie.url, to: tid)
                    try? FileManager.default.removeItem(at: movie.url)
                } else {
                    notice = Tr.k("upload.failed")
                }
            }
            uploading = ""
        }
    }

    private func appendFile(_ url: URL, to tid: String) async {
        do {
            let file: DAttachedFile = try await client.attachFile(tid, url: url)
            client.pendingFiles[tid, default: []].append(file)
        } catch {
            notice = (error as? DError)?.message ?? Tr.k("upload.failed")
        }
    }

    // pictures chosen or pasted: shrunk off the main thread, at most four to a message
    private func add(_ raw: [Data]) { preparePhotos(raw.count) { raw } }
    private func preparePhotos(_ count: Int, read: @escaping @MainActor () async -> [Data]) {
        guard client.canSendImages else { notice = "This hub does not take pictures yet: update it, then attach again."; return }
        notice = ""
        let target = id
        let ticket = client.photoBatches[target, default: PhotoBatch()].begin()
        client.trackUpload(target, token: ticket) {
            let raw = await read()
            guard !Task.isCancelled else { return }
            let small = await Task.detached { raw.compactMap { DataClient.prepared($0) } }.value
            let previous = client.pendingImages[target] ?? []
            let complete = small.count == count && previous.count + count <= 4
            guard client.photoBatches[target]?.finish(ticket, complete: complete) == true else { return }
            client.pendingImages[target] = Array((previous + small).prefix(4))
        }
    }
}

/// The open thread takes the pictures or videos another app handed over (DataClient.incomingImages / incomingFiles) into its composer.
struct DIncomingImages: ViewModifier {
    let client: DataClient
    let add: ([Data]) -> Void
    var addFiles: (([URL]) -> Void)? = nil
    func body(content: Content) -> some View {
        content
            .onChange(of: client.incomingImages, initial: true) { _, d in if !d.isEmpty { client.incomingImages = []; add(d) } }
            .onChange(of: client.incomingFiles, initial: true) { _, urls in if !urls.isEmpty { client.incomingFiles = []; addFiles?(urls) } }
    }
}

extension View {
    /// A press area 44 pt square around an icon drawn `side` square, without taking the room for it.
    func dTapSquare(_ side: CGFloat) -> some View {
        frame(minWidth: 44, minHeight: 44).contentShape(Rectangle()).padding(-max(0, 44 - side) / 2)
    }
    /// The same for something `height` high.
    func dTapArea(height: CGFloat) -> some View {
        frame(minHeight: 44).contentShape(Rectangle()).padding(.vertical, -max(0, 44 - height) / 2)
    }
}

/// What waits (the desktop's queue strip over the composer, docs/PHONE-DATA.md `thread.queue`): each row's tag and first line, and the buttons it has.
/// The hub's rows (Queued/Held with Steer, Edit, Remove; a thread elsewhere's Sending, Unsent, Refused with Edit and Remove) and this phone's own
/// Unsent ones (Outbox.swift) look the same; DataClient.queueAct sends each press where it belongs.
struct DataQueueStrip: View {
    @Bindable var client: DataClient
    let thread: String
    let rows: [DQueueRow]
    @Environment(\.dynamicTypeSize) private var typeSize
    var body: some View {
        Group {
            // at the largest text two waiting messages are taller than a compact phone has: they scroll, and the conversation keeps its place
            if typeSize.isAccessibilitySize && rows.count > 1 { ScrollView { waiting }.frame(height: 150) } else { waiting }
        }
        .background(BackplaneDesign.panel).overlay(alignment: .top) { DLine() }.dChromeCap()
        .accessibilityElement(children: .contain).accessibilityIdentifier("thread.queue")
    }
    private var waiting: some View {
        VStack(alignment: .leading, spacing: 6) {
            ForEach(rows) { r in
                let bot = client.bots.first { $0.thread == thread }
                let line = r.delivery?.line(bot: bot?.name, machine: bot?.mark?.name)
                VStack(alignment: .leading, spacing: 4) {
                    HStack(spacing: 8) {
                        if line == nil { Text(Tr.t(r.tag).uppercased()).dmono(10).foregroundStyle(r.tag == "Refused" ? BackplaneDesign.bad : BackplaneDesign.faint).accessibilityIdentifier("queue.tag") }
                        Text(r.preview).dui(14).foregroundStyle(BackplaneDesign.text).lineLimit(2).fixedSize(horizontal: false, vertical: true).frame(maxWidth: .infinity, alignment: .leading).accessibilityIdentifier("queue.text")
                    }
                    if let line {
                        Text(line).dui(12).foregroundStyle(r.delivery?.failed == true ? BackplaneDesign.bad : BackplaneDesign.dim)
                            .fixedSize(horizontal: false, vertical: true).accessibilityIdentifier("queue.delivery")
                    }
                    // under the message, not beside it: Steer, Edit and Remove took two thirds of a compact phone's line
                    let acts = r.buttons.filter { $0.action != "q-up" }
                    if !acts.isEmpty {
                        FlowRow(spacing: 8) {
                            ForEach(acts, id: \.self) { b in
                                Button { Task { await client.queueAct(thread, b) } } label: {
                                    Text(Tr.t(b.label)).dui(13, weight: .medium).foregroundStyle(b.action == "q-steer" ? BackplaneDesign.accent : b.action.hasSuffix("-remove") ? BackplaneDesign.bad : BackplaneDesign.dim)
                                        .lineLimit(1).padding(.horizontal, 12).frame(minWidth: 44, minHeight: 36)
                                        .background(BackplaneDesign.raised, in: RoundedRectangle(cornerRadius: DRadius.control))
                                        .overlay(RoundedRectangle(cornerRadius: DRadius.control).strokeBorder(BackplaneDesign.line, lineWidth: 1))
                                        .dTapArea(height: 36)
                                }.buttonStyle(.plain).accessibilityIdentifier("queue.\(b.action)")
                            }
                        }
                    }
                }.accessibilityElement(children: .contain).accessibilityIdentifier("queue.row")
            }
            if let e = client.queueError[thread] {
                HStack(spacing: 8) {
                    Text(Tr.t(e)).dmono(11).foregroundStyle(BackplaneDesign.bad).frame(maxWidth: .infinity, alignment: .leading).accessibilityIdentifier("queue.error")
                    if DNoProvider.isSendError(e) {
                        Button(Tr.t("Open Settings → Accounts")) { client.openAccounts = true }.buttonStyle(DButton(compact: true)).accessibilityIdentifier("queue.error.accounts")
                    }
                }
            }
        }
        .padding(.horizontal, 14).padding(.vertical, 6).frame(maxWidth: .infinity, alignment: .leading)
    }
}

private struct DataBotTasks: View {
    struct Row: Decodable, Identifiable {
        let action_id: String
        let bot_id: String
        let state: String
        let label_key: String
        let title_key: String
        let title_args: [DPresenceArg]?
        let args: [DPresenceArg]
        let tone: String
        let reason_code: String?
        let allowed_actions: [DPresenceAction]

        var id: String { action_id }
        var finished: Bool { state == "succeeded" || state == "cancelled" }
        var title: String? { DPresenceArg.line(title_key, values: DPresenceArg.vars(title_args ?? [])) }
        var status: String? {
            let statusArgs = DPresenceArg.vars(args)
            if state == "reserved", let machine = statusArgs["machine"],
               let project = DPresenceArg.vars(title_args ?? [])["project"], !project.isEmpty {
                return Tr.f("task.predispatch.statement", ["machine": machine, "project": project])
            }
            return DPresenceArg.line(label_key, values: statusArgs)
        }
    }

    struct Reply: Decodable { let tasks: [Row] }
    let client: DataClient
    let bot: String
    let threadState: String
    @State private var rows: [Row] = []
    @State private var busy: String?
    @State private var failed = false
    @State private var recent = false

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            ForEach(rows.filter { !$0.finished }) { row in taskRow(row) }
            if rows.contains(where: { $0.finished }) {
                DisclosureGroup(Tr.k("task.history"), isExpanded: $recent) {
                    ForEach(rows.filter { $0.finished }) { row in taskRow(row) }
                }
            }
            if failed { Text(Tr.k("gpui.c.kicad.try.again")).dui(13).foregroundStyle(BackplaneDesign.bad) }
        }
        .padding(rows.isEmpty && !failed ? 0 : 10)
        .frame(maxWidth: .infinity, alignment: .leading)
        .task(id: "\(client.conn.rawValue):\(threadState)") { await load() }
    }

    private func load() async {
        guard client.conn == .online else { return }
        let reply: Reply? = try? await client.call("bot.tasks.get", ["bot_id": bot])
        guard !Task.isCancelled, let reply else { return }
        rows = reply.tasks
    }

    @ViewBuilder
    private func taskRow(_ row: Row) -> some View {
        if let status = row.status {
            VStack(alignment: .leading, spacing: 4) {
                if let title = row.title { Text(title).dui(14, weight: .semibold) }
                Text(status).dui(13).foregroundStyle(row.tone == "danger" ? BackplaneDesign.bad : BackplaneDesign.dim)
                if let key = row.reason_code, let reason = DPresenceArg.line(key, values: [:]) {
                    Text(reason).dui(13).foregroundStyle(BackplaneDesign.dim)
                }
                ForEach(row.allowed_actions, id: \.id) { action in
                    if let label = DPresenceArg.line(action.label_key, values: [:]), row.state != "outcome_unknown" || action.id != "run_again" {
                        Button(streamed(label)) {
                            guard busy == nil, client.conn == .online else { return }
                            busy = row.id
                            failed = false
                            Task {
                                defer { busy = nil }
                                do {
                                    let updated: Row = try await client.call("bot.tasks.act", [
                                        "bot_id": row.bot_id, "action_id": row.action_id, "action": action.id
                                    ])
                                    if let index = rows.firstIndex(where: { $0.id == updated.id }) { rows[index] = updated }
                                } catch { failed = true }
                                await load()
                            }
                        }.buttonStyle(DButton(compact: true)).disabled(busy != nil || client.conn != .online)
                    }
                }
            }.fixedSize(horizontal: false, vertical: true)
        }
    }
}

struct DataWorkPanel: View {
    @Bindable var client: DataClient
    let thread: String
    let work: DWork
    @State private var chosen: Bool?
    private var open: Bool { chosen ?? (work.live > 0) }
    private var workRows: some View {
        VStack(alignment: .leading, spacing: 4) {
            ForEach(work.rows, id: \.self) { r in
                HStack(spacing: 8) {
                    // a subagent's row opens its own view (feature subview)
                    if !r.subKey.isEmpty && client.has("subview") {
                        NavigationLink(value: DSubRoute(thread: thread, key: r.subKey)) {
                            HStack(spacing: 6) {
                                VStack(alignment: .leading, spacing: 1) {
                                    Text(r.title).dmono(12).lineLimit(1).foregroundStyle(BackplaneDesign.text)
                                    if let m = r.meta, !m.isEmpty { Text(m).dmono(11).foregroundStyle(BackplaneDesign.faint).lineLimit(1) }
                                    Text(r.doing.isEmpty ? Tr.t(r.kind) + " · " + Tr.t(r.state) : Tr.t(r.doing)).dmono(11).foregroundStyle(BackplaneDesign.dim).lineLimit(1)
                                }
                                Spacer(minLength: 0)
                                Image(systemName: "chevron.right").font(.system(size: 11)).foregroundStyle(BackplaneDesign.accent)
                            }.contentShape(Rectangle())
                        }.buttonStyle(.plain).accessibilityIdentifier("data.work.sub.\(r.subKey)")
                    } else {
                        VStack(alignment: .leading, spacing: 1) {
                            Text(r.title).dmono(12).lineLimit(1)
                            Text(r.doing.isEmpty ? Tr.t(r.kind) + " · " + Tr.t(r.state) : Tr.t(r.doing)).dmono(11).foregroundStyle(BackplaneDesign.dim).lineLimit(1)
                        }
                        Spacer()
                    }
                    if let label = r.label, !label.isEmpty {
                        Button { if r.act == "open-thread", let u = URL(string: "backplane://thread/\(r.value ?? "")") { client.openLink(u, thread: thread) } else { client.workAct(thread, r) } } label: { Text(Tr.t(label)).dui(13, weight: .medium).lineLimit(1).fixedSize().padding(.leading, 8).frame(minWidth: 44, minHeight: 44, alignment: .trailing).contentShape(Rectangle()) }.accessibilityIdentifier("data.work.\(r.act ?? "").\(r.value ?? "")")
                    }
                }
            }
        }
    }
    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            Button { withAnimation(.easeOut(duration: 0.15)) { chosen = !open } } label: {
                HStack(spacing: 6) {
                    Image(systemName: open ? "chevron.down" : "chevron.right")
                        .font(.system(size: 10, weight: .semibold))
                        .foregroundStyle(BackplaneDesign.dim)
                        .frame(width: 12)
                    Text(Tr.ios_work_head(word: Tr.t(work.word)).uppercased())
                        .dmono(11)
                        .foregroundStyle(BackplaneDesign.dim)
                    Spacer(minLength: 0)
                }
                .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityValue(Tr.t(open ? "open" : "shut"))
            .accessibilityIdentifier("data.work.head")
            if open {
                if work.rows.count > 3 {
                    ScrollView { workRows }.frame(maxHeight: 168)
                } else {
                    workRows
                }
            }
        }
        .padding(.horizontal, 14).padding(.vertical, 4).background(BackplaneDesign.panel)
    }
}

/// Asks for the next older page while the reader is near the top (ThreadScrollLogic.OlderGate decides).
private struct DTopLoadObserver: ViewModifier {
    let position: DPrependPosition
    let cursor: String?
    let drag: Int
    /// The connection may be asked, and no failure waits for Retry.
    let open: Bool
    /// Whether the reader's place allows it, given whether the list is at its very top (an under-filled one is).
    let ready: (Bool) -> Bool
    let onArrive: () -> Void
    private struct Runway: Equatable {
        var inside = false
        var atTop = false
        var ready = false
        var cursor: String?
        var drag = 0
    }
    private final class Box { var gate = ThreadScrollLogic.OlderGate(); var last = Runway(); var queued = false }
    @State private var box = Box()

    private func runway(offsetY: Double, topInset: Double, contentHeight: Double, viewportHeight: Double) -> Runway {
        let under = ThreadScrollLogic.isUnderfilled(contentHeight: contentHeight, viewportHeight: viewportHeight)
        let inside = under || ThreadScrollLogic.isNearTop(offsetY: offsetY, topInset: topInset, contentHeight: contentHeight, viewportHeight: viewportHeight)
        let top = under || ThreadScrollLogic.isAtTop(offsetY: offsetY, topInset: topInset)
        return Runway(inside: inside, atTop: top, ready: open && ready(top), cursor: inside ? cursor : nil, drag: drag)
    }
    /// Decided after layout, on the last sample: a prepended page grows the content before the probe moves the offset, and a decision
    /// between the two would take the reader to be at the top and pull page after page.
    private func consider(_ r: Runway?) {
        if let r { box.last = r }
        guard !box.queued else { return }
        box.queued = true
        DispatchQueue.main.async {
            box.queued = false
            // as it is laid out now: a sample may still be of the place before the page that just landed
            let last = position.sample().map { runway(offsetY: $0.offsetY, topInset: $0.topInset, contentHeight: $0.contentHeight, viewportHeight: $0.viewportHeight) } ?? box.last
            // the reader and the connection as they are now; also right when no geometry moved (the hub is back, a page folded away unseen)
            if box.gate.shouldAsk(inside: last.inside, ready: open && ready(last.atTop), cursor: last.inside ? cursor : nil, drag: drag) { onArrive() }
        }
    }

    func body(content: Content) -> some View {
        observed(content)
            .onChange(of: open) { _, _ in consider(nil) }
            .onChange(of: cursor) { _, _ in consider(nil) }
    }
    @ViewBuilder private func observed(_ content: Content) -> some View {
        if #available(iOS 18.0, *), !DScrollCompat.old {
            // Sample the cursor together with the new layout. A tall page
            // moves us out of range before we can ask for another one.
            content.onScrollGeometryChange(for: Runway.self) { geo in
                runway(offsetY: Double(geo.contentOffset.y), topInset: Double(geo.contentInsets.top),
                       contentHeight: Double(geo.contentSize.height), viewportHeight: Double(geo.containerSize.height))
            } action: { _, new in consider(new) }
        } else {
            content.onReceive(position.samples) { s in
                consider(runway(offsetY: s.offsetY, topInset: s.topInset, contentHeight: s.contentHeight, viewportHeight: s.viewportHeight))
            }
        }
    }
}

/// Older pages load unseen. This says so only when one is slow, and offers Retry only when one failed.
private struct DOlderNotice: View {
    let client: DataClient
    let thread: String
    let retry: () -> Void
    @State private var slow = false

    var body: some View {
        let failed = client.olderFailed.contains(thread), loading = client.loadingOlder(thread)
        Group {
            if failed {
                HStack(spacing: 10) {
                    Text(Tr.k("thread.older.failed")).dui(13).foregroundStyle(BackplaneDesign.dim)
                    Button(Tr.t("Retry")) { if client.conn == .online { retry() } else if client.conn == .offline { client.connect() } }
                        .buttonStyle(.plain).dui(13, weight: .semibold).foregroundStyle(BackplaneDesign.accentText)
                        .frame(minHeight: 36).contentShape(Rectangle()).accessibilityIdentifier("data.thread.older.retry")
                }.modifier(Chip())
            } else if loading && slow {
                HStack(spacing: 8) {
                    ProgressView().controlSize(.small)
                    Text(Tr.k("thread.older.loading")).dui(13).foregroundStyle(BackplaneDesign.dim)
                }.frame(minHeight: 28).modifier(Chip()).allowsHitTesting(false).accessibilityIdentifier("data.thread.older.loading")
            }
        }
        .task(id: loading) {
            slow = false
            guard loading, (try? await Task.sleep(for: .milliseconds(350))) != nil else { return }
            slow = true
        }
    }
    private struct Chip: ViewModifier {
        func body(content: Content) -> some View {
            content.padding(.horizontal, 12)
                .background(BackplaneDesign.raised, in: Capsule()).overlay(Capsule().strokeBorder(BackplaneDesign.line, lineWidth: 1))
                .padding(.top, 8)
        }
    }
}

/// Observes `ScrollView` content vs container height on iOS 18+ so short initial thread pages can
/// pull earlier history until the viewport is filled (#2425).
private struct DInitialFillObserver: ViewModifier {
    let position: DPrependPosition
    let cursor: String?
    let enabled: Bool
    let onMeasure: (Double, Double) -> Void
    private final class Box { var dims: [Double] = [] }
    @State private var box = Box()
    func body(content: Content) -> some View {
        // a page that only adds to a folded run, or shows nothing, leaves the size as it was, and so may the thread's window opening: look again
        // once it is laid out
        observed(content).onChange(of: enabled ? cursor : nil, initial: true) { _, now in
            guard now != nil else { return }
            Task { @MainActor in
                try? await Task.sleep(for: .milliseconds(100))
                if enabled, let s = position.sample() { onMeasure(s.contentHeight, s.viewportHeight) }
            }
        }
    }
    @ViewBuilder private func observed(_ content: Content) -> some View {
        if #available(iOS 18.0, *), !DScrollCompat.old {
            content.onScrollGeometryChange(for: [Double].self) { geo in
                [Double(geo.contentSize.height), Double(geo.containerSize.height)]
            } action: { _, dims in
                guard enabled, dims.count == 2 else { return }
                onMeasure(dims[0], dims[1])
            }
        } else {
            content.onReceive(position.samples) { s in
                let dims = [s.contentHeight, s.viewportHeight]
                guard enabled, dims != box.dims else { return }
                box.dims = dims; onMeasure(dims[0], dims[1])
            }
        }
    }
}

private struct FoldScrollKey: EnvironmentKey {
    static let defaultValue: ScrollViewProxy? = nil
}
private extension EnvironmentValues {
    var foldScroll: ScrollViewProxy? {
        get { self[FoldScrollKey.self] }
        set { self[FoldScrollKey.self] = newValue }
    }
}

private struct FoldCollapse: View {
    let target: String
    let close: () -> Void
    @Environment(\.foldScroll) private var scroll

    var body: some View {
        Button {
            close()
            // Let the stack shrink first. With no anchor SwiftUI moves only
            // far enough to reveal the summary if it was offscreen.
            DispatchQueue.main.async { scroll?.scrollTo(target) }
        } label: {
            HStack(spacing: 8) {
                Image(systemName: "chevron.up").font(.system(size: 11)).frame(width: 12)
                Text(Tr.k("gpui.c.term.collapse")).dui(13)
            }.foregroundStyle(BackplaneDesign.dim).padding(.horizontal, 10).frame(minHeight: 40).contentShape(Rectangle())
        }.buttonStyle(.plain).accessibilityIdentifier("data.collapse." + target)
    }
}

struct DataFoldRow: View {
    let client: DataClient
    let thread: String
    let fold: DFold
    @Binding var openRuns: Set<String>
    private var open: Bool { openRuns.contains(fold.id) }

    var body: some View {
        VStack(alignment: .leading, spacing: 2) {
            Button { DataFold.toggle(fold.id, in: &openRuns) } label: {
                HStack(spacing: 8) {
                    Image(systemName: open ? "chevron.down" : "chevron.right").font(.system(size: 11)).foregroundStyle(BackplaneDesign.dim).frame(width: 12)
                    Text(Tr.t(fold.label)).dui(13).foregroundStyle(BackplaneDesign.dim).lineLimit(1)
                    Spacer(minLength: 0)
                }.padding(.horizontal, 10).frame(minHeight: 38).overlay(RoundedRectangle(cornerRadius: DRadius.card).strokeBorder(BackplaneDesign.line, lineWidth: 1)).contentShape(RoundedRectangle(cornerRadius: DRadius.card))
            }
            .buttonStyle(.plain).dChromeCap().accessibilityLabel(streamed(Tr.t(fold.label))).accessibilityValue(Tr.t(open ? "open" : "shut")).accessibilityIdentifier("data.fold." + fold.id)
            if open {
                ForEach(fold.items) { e in
                    if DataFold.isThought(e) {
                        let key = "thought:" + e.id
                        DataThoughtRow(client: client, thread: thread, entry: e, open: Binding(
                            get: { openRuns.contains(key) },
                            set: { if $0 { openRuns.insert(key) } else { openRuns.remove(key) } }
                        ))
                    } else { DataToolRow(entry: e) }
                }.padding(.leading, 8)
                if DataFold.needsCollapse(fold.items) {
                    FoldCollapse(target: "fold:" + fold.id) { DataFold.toggle(fold.id, in: &openRuns) }
                }
            }
        }.accessibilityIdentifier("data.entry.tool")
    }
}

/// What stands under a thread's messages: the reply still being written, or what an empty thread says; "Working…"; the end to scroll to.
/// It alone reads `client.paras`, so a new paragraph does not run the thread's view, and every message in it, again.
private struct DThreadTail: View {
    let client: DataClient; let thread: String; let empty, working: Bool
    let follow: () -> Void // more of the reply is here: a reader at the end stays there
    var body: some View {
        let paras = client.paras(thread)
        VStack(alignment: .leading, spacing: 8) { // (as between the messages)
            ForEach(paras) { DParaRow(client: client, thread: thread, para: $0) }
            if !paras.isEmpty { EmptyView() }
            else if empty && client.loadedThreads.contains(thread) { Text(Tr.t("Start a conversation.")).dui(15).foregroundStyle(BackplaneDesign.dim).padding(.top, 40).frame(maxWidth: .infinity, alignment: .leading) }
            else if empty { DLoading(text: Tr.t(client.conn == .online ? "Loading…" : "Connecting to the hub…")).padding(.top, 40) }
            if working { DWorkingRow() }
            // Include the six-point inset in the scroll target so a later
            // content-size clamp lands at the same offset as scrollTo.
            Color.clear.frame(height: 7).id("end")
        }
        .onChange(of: paras) { _, _ in follow() }
    }
}

/// A reply still being written: a message's Markdown (streamer mode included) in the message's place, with no footer and no menu.
private struct DParaRow: View {
    let client: DataClient; let thread: String; let para: LivePara
    var body: some View {
        let relative = dThreadAllowsRelativePaths(client, thread)
        VStack(alignment: .leading, spacing: 6) { // (as between a message's blocks)
            ForEach(Array(para.pieces.enumerated()), id: \.offset) { _, text in DataMarkdown(text: text, thread: thread, allowRelativePaths: relative) }
        }
        .padding(.vertical, 4).frame(maxWidth: .infinity, alignment: .leading)
        .accessibilityElement(children: .contain).accessibilityIdentifier("data.para")
    }
}

@MainActor private func dThreadAllowsRelativePaths(_ client: DataClient, _ thread: String) -> Bool {
    guard let p = client.threads.first(where: { $0.id == thread })?.project else { return false }
    return !p.isEmpty && p != "_chats" && p != "scratch" && !p.hasPrefix("_")
}

/// A thought the agent sent (data/1 `folds`, #1325): shut, its first line beside a chevron, as Settings' Show thinking says ("folded"); a tap opens the
/// whole of it as Markdown, selectable, and shuts it again. The desktop's screens/thought.rs.
struct DataThoughtRow: View {
    let client: DataClient
    let thread: String
    let entry: DEntry
    @Binding var open: Bool
    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            Button { open.toggle() } label: {
                HStack(alignment: .firstTextBaseline, spacing: 8) {
                    Image(systemName: open ? "chevron.down" : "chevron.right").font(.system(size: 10)).foregroundStyle(BackplaneDesign.faint).frame(width: 12)
                    Text(Tr.t(entry.label.isEmpty ? "thinking" : entry.label)).dmono(12, bold: true).foregroundStyle(BackplaneDesign.faint)
                    if !open { Text(DataFold.thoughtLine(entry.text)).dmono(12).foregroundStyle(BackplaneDesign.dim).lineLimit(1) }
                    Spacer(minLength: 0)
                }.padding(.vertical, 3).frame(minHeight: 32).contentShape(Rectangle())
            }
            .buttonStyle(.plain).accessibilityLabel(streamed(Tr.t("thinking") + ": " + DataFold.thoughtLine(entry.text))).accessibilityValue(Tr.t(open ? "open" : "shut")).accessibilityIdentifier("data.thought." + entry.id)
            if open {
                DataMarkdown(text: entry.text, thread: thread, entry: entry.id, images: [], copy: Copyable.list(entry.copy, hubHasCopy: client.has("copy")), allowRelativePaths: dThreadAllowsRelativePaths(client, thread), links: entry.links)
                    .opacity(0.85).padding(.leading, 10).overlay(alignment: .leading) { Rectangle().fill(BackplaneDesign.line).frame(width: 1) }.padding(.leading, 6)
                    .accessibilityIdentifier("data.thought.body")
                if DataFold.detailLines(entry.text) >= 8 {
                    FoldCollapse(target: "thought:" + entry.id) { open = false }.padding(.leading, 12)
                }
            }
        }.frame(maxWidth: .infinity, alignment: .leading).accessibilityElement(children: .contain).accessibilityIdentifier("data.entry.thought").id("thought:" + entry.id)
    }
}

struct DataToolRow: View {
    let entry: DEntry
    @State private var whole = false
    @Environment(\.dataSubThread) private var subThread
    private var name: String { entry.kind == "step" ? "" : entry.tool?.name ?? "tool" }
    private var what: String { entry.kind == "step" ? Tr.t(entry.label.isEmpty ? "Design change" : entry.label) : (entry.tool?.summary ?? "").isEmpty ? "" : entry.text }
    var body: some View {
        // an Agent call opens its subagent's own view (feature subview)
        if let sub = entry.tool?.sub, !sub.isEmpty, !subThread.isEmpty {
            NavigationLink(value: DSubRoute(thread: subThread, key: sub)) {
                HStack(alignment: .firstTextBaseline, spacing: 8) {
                    Text(name).dmono(12, bold: true).foregroundStyle(BackplaneDesign.text)
                    Text(what).dmono(12).foregroundStyle(BackplaneDesign.dim).lineLimit(2)
                    Spacer(minLength: 0)
                    Text(Tr.k("ios.handoff.open")).dmono(12).foregroundStyle(BackplaneDesign.accent); Image(systemName: "chevron.right").font(.system(size: 11)).foregroundStyle(BackplaneDesign.accent)
                }.padding(.vertical, 3).contentShape(Rectangle())
            }.buttonStyle(.plain).accessibilityIdentifier("data.tool.sub.\(sub)")
        } else {
            VStack(alignment: .leading, spacing: 0) {
                HStack(alignment: .firstTextBaseline, spacing: 8) {
                    if !name.isEmpty { Text(name).dmono(12, bold: true).foregroundStyle(BackplaneDesign.text) }
                    Text(what).dmono(12).foregroundStyle(BackplaneDesign.dim).lineLimit(whole ? nil : 3).textSelection(.enabled)
                    if !subThread.isEmpty, ["read","edit","write","read_file","write_file"].contains(name.lowercased()), !what.isEmpty, !what.contains("\n") {
                        EditorMenu(client: DataClient.shared, thread: subThread, path: what, link: true)
                    }
                    Spacer(minLength: 0)
                }.padding(.vertical, 3).contentShape(Rectangle()).onTapGesture { whole.toggle() }
                if whole && DataFold.detailLines(what) >= 8 {
                    FoldCollapse(target: "tool:" + entry.id) { whole = false }.padding(.leading, 12)
                }
            }.id("tool:" + entry.id)
        }
    }
}

/// A message's time: the clock today, the day too on another (in the app's language), adding the year when it differs from the current local year.
func dStamp(_ ms: Int) -> String { dStampFormat(ms: ms) }

struct DataEntryRow: View {
    let client: DataClient
    let thread: String
    let entry: DEntry
    var goTo: (String) -> Void = { _ in }   // a reply's chip: to the message it answers
    var reply: (DReplyRef) -> Void = { _ in }   // Reply on this message (feature `reply`): the composer's strip
    @State private var restoring: DRestore?   // Restore to before this, pressed: its confirm is up
    @State private var deleting = false   // Delete message, pressed: its confirm is up
    @State private var selecting = false   // Select text, pressed: the words stand selectable (SelectText.swift)
    @ScaledMetric(relativeTo: .footnote) private var said: CGFloat = 15   // DLinkText's size
    @State private var noteOpen = false   // a long hub note (the worktree, uncommitted design files) opened whole by a tap
    @Environment(\.duoDense) private var dense
    /// A dense thread has the clock beside a sent message, not on a line of its own; a stamp with its day, and one with more to say, keep the line.
    private var besideStamp: String? {
        guard dense, !entry.sending, !entry.failed, entry.voice == nil else { return nil }
        if let r = client.voice.recent, r.thread == thread { return nil }
        let s = dStamp(entry.at)
        return s.count <= 5 ? s : nil
    }
    private var noteLong: Bool { entry.text.count > 90 || entry.text.contains("\n") }

    /// The message a Reply here answers, when the hub takes replies
    private var replyRef: DReplyRef? { client.has("reply") ? ReplyDraft.of(id: entry.id, kind: entry.kind, text: entry.text, live: entry.live) : nil }
    // long-press: Reply, Copy and Select text; none while its words are being selected (the handles need the touch)
    @ViewBuilder private func menu(select: Bool = true) -> some View {
        if let r = replyRef { Button(Tr.t("Reply"), systemImage: "arrowshape.turn.up.left") { reply(r) }.accessibilityIdentifier("data.entry.reply.menu") }
        if !entry.text.isEmpty { Button(Tr.t("Copy"), systemImage: "doc.on.doc") { UIPasteboard.general.string = entry.text } }
        if select, !entry.live, !entry.text.isEmpty { DSelectButton(on: $selecting) }
        // Delete message (feature `delete`): asked first; the hub deletes it everywhere
        if canDelete { Button(Tr.t("Delete message"), systemImage: "trash", role: .destructive) { deleting = true }.accessibilityIdentifier("data.entry.delete") }
    }
    /// Delete is offered on the person's and the agent's logged messages, when the hub takes deletes
    private var canDelete: Bool { client.has("delete") && MessageDelete.of(id: entry.id, kind: entry.kind, live: entry.live, sending: entry.sending) }
    var body: some View {
        Group { row }
            .confirmationDialog(Tr.t("Delete this message?"), isPresented: $deleting, titleVisibility: .visible) {
                Button(Tr.t("Delete"), role: .destructive) { Task { await client.deleteMessage(thread, entry.id) } }.accessibilityIdentifier("data.entry.delete.yes")
                Button(Tr.t("Cancel"), role: .cancel) {}
            } message: { Text(Tr.t("It is removed from this conversation on every device. An agent that already read it still remembers it.")) }
    }
    @ViewBuilder private var row: some View {
        switch entry.kind {
        case "user":
            HStack(alignment: .bottom) { Spacer(minLength: 32)
                if let s = besideStamp { Text(s).dmono(11).foregroundStyle(BackplaneDesign.faint).fixedSize().padding(.bottom, 8).dChromeCap() }
                VStack(alignment: .trailing, spacing: 3) {
                    if let r = entry.replyTo {
                        Button { goTo(r.id) } label: { Text(Tr.gpui_b_in_reply_to(quote: r.quote)).dmono(11).foregroundStyle(BackplaneDesign.dim).lineLimit(1).truncationMode(.tail) }
                            .buttonStyle(.plain).accessibilityIdentifier("data.entry.replyto")
                    }
                    VStack(alignment: .leading, spacing: 6) {
                        ForEach(Array(entry.localImages.enumerated()), id: \.offset) { _, d in DataLocalImage(data: d) }
                        if entry.localImages.isEmpty { ForEach(entry.attachments) { a in DataAttachmentImage(client: client, attachment: a) } }
                        ForEach(entry.attached, id: \.self) { f in
                            if VideoMedia.isVideo(name: f.name) {
                                DataVideoChip(client: client, file: f, thread: thread).accessibilityIdentifier("data.entry.video")
                            } else {
                                DataFileChip(name: f.name).accessibilityIdentifier("data.entry.file")
                                DFileActions(file: f, thread: thread)
                            }
                        }
                        if selecting { DSelectText(text: DSelectable.plain(streamed(entry.text), size: said, color: BackplaneDesign.text), on: $selecting, fill: false) }
                        else if !entry.text.isEmpty {
                            // its reference words as pills in the words' place (feature skillrefs); a message without one is drawn as before
                            let refs = client.has("skillrefs") ? entry.pills : [:]
                            if refs.isEmpty || streamed(entry.text) != entry.text { DLinkText(text: entry.text, thread: thread, links: entry.links).foregroundStyle(BackplaneDesign.text).lineSpacing(3) }
                            else { DSkillText(text: entry.text, refs: refs, links: entry.links, thread: thread, open: { client.openRef($0) }) }
                        }
                    }.padding(.horizontal, 10).padding(.vertical, dense ? 6 : 8).dbox(fill: BackplaneDesign.raised, radius: DRadius.card)
                    // long-press: Reply, Copy, and Restore to before this when the hub has the snapshot before the turn this message started
                    .contextMenu { if !selecting { menu(); if let r = entry.restore { Button(Tr.t("Restore to before this"), systemImage: "clock.arrow.circlepath") { restoring = r }.accessibilityIdentifier("data.entry.restore") } } }
                    .confirmationDialog(Tr.t("Restore the project to before this message?"), isPresented: Binding(get: { restoring != nil }, set: { if !$0 { restoring = nil } }), titleVisibility: .visible, presenting: restoring) { r in
                        Button(Tr.t("Restore"), role: .destructive) { Task { await client.restore(thread, r) } }
                        Button(Tr.t("Cancel"), role: .cancel) {}
                    } message: { r in Text(r.info + "\n" + Tr.t("Restoring makes a new commit. The project as it is now is kept as a commit too.")) }
                    if !entry.launched.isEmpty {
                        DataLaunchedPills(client: client, thread: thread, items: entry.launched)
                    }
                    if besideStamp == nil { HStack(spacing: 6) {
                        // spoken: the mic, and how sure the engine was (edited when typed in); just sent by voice: Undo, for a moment
                        if let v = entry.voice {
                            Image(systemName: "mic").font(.system(size: 10)).foregroundStyle(BackplaneDesign.faint)
                                .accessibilityLabel(streamed(Tr.voice_mark_tip(stt: v.stt, conf: String(Int((v.conf ?? 0) * 100))) + (v.edited ? " · " + Tr.t("edited") : ""))).accessibilityIdentifier("data.entry.voice")
                            if let c = v.conf { Text("\(Int(c * 100))%" + (v.edited ? " · " + Tr.t("edited") : "")).dmono(10).foregroundStyle(BackplaneDesign.faint) }
                        }
                        if let r = client.voice.recent, r.thread == thread, entry.clientId == r.cid || entry.id == r.cid || entry.id == "local:" + r.cid {
                            Button(Tr.t("Undo")) { client.voice.unsend() }.dmono(11).foregroundStyle(BackplaneDesign.accent).accessibilityIdentifier("data.entry.undo")
                        }
                        if entry.sending { Text(Tr.t("Sending…")).dui(12).foregroundStyle(BackplaneDesign.faint) }
                        else if entry.failed {
                            Button(Tr.t("Not sent · Retry")) { client.retry(thread, entry) }.dui(12, weight: .medium).foregroundStyle(BackplaneDesign.bad).accessibilityIdentifier("data.entry.retry")
                            // apart: one of the two cannot be undone
                            Button(Tr.t("Remove")) { client.removeNotSent(thread, entry) }.dui(12, weight: .medium).foregroundStyle(BackplaneDesign.dim).padding(.leading, 10).accessibilityIdentifier("data.entry.remove")
                        }
                        else { Text(dStamp(entry.at)).dmono(12).foregroundStyle(BackplaneDesign.faint) }
                    }.dChromeCap() }
                }
            }.padding(.vertical, dense ? 2 : 4).modifier(DReplySwipe(ref: replyRef, on: !selecting, reply: reply)).accessibilityIdentifier("data.entry.user")
        case "assistant":
            if let push = entry.push, !push.items.isEmpty {
                DataPushCard(client: client, thread: thread, entry: entry, push: push)
                    .contentShape(Rectangle()).contextMenu { menu(select: false) }.modifier(DReplySwipe(ref: replyRef, reply: reply))
                    .accessibilityElement(children: .contain).accessibilityIdentifier("data.entry.push")
            } else {
            VStack(alignment: .leading, spacing: 4) {
                DataMarkdown(text: entry.text, thread: thread, entry: entry.imageEntry.isEmpty ? entry.id : entry.imageEntry, images: entry.live ? [] : entry.images, copy: Copyable.list(entry.copy, hubHasCopy: client.has("copy")), allowRelativePaths: dThreadAllowsRelativePaths(client, thread), links: entry.links, selecting: $selecting)
                // the pictures the reply names (the hub lists them as attachments); tap for the full size
                ForEach(entry.attachments) { a in DataAttachmentImage(client: client, attachment: a) }
                ForEach(entry.files.filter { $0.open == "download" || VideoMedia.isVideo(name: $0.name) }, id: \.path) { f in
                    let file = DAttachedFile(name: f.name, path: f.path)
                    if VideoMedia.isVideo(name: f.name) {
                        DataVideoChip(client: client, file: file, thread: thread)
                    } else {
                        DataFileChip(name: f.name)
                        DFileActions(file: file, thread: thread)
                    }
                }
                if !entry.launched.isEmpty {
                    DataLaunchedPills(client: client, thread: thread, items: entry.launched)
                }
                if !entry.live, !dense { HStack(spacing: 8) { Text(dStamp(entry.at)).dmono(12).foregroundStyle(BackplaneDesign.faint) }.dChromeCap() }
            // (dense: a long press says when)
            }.padding(.vertical, dense ? 2 : 4).frame(maxWidth: .infinity, alignment: .leading).contentShape(Rectangle()).contextMenu { if !selecting { if dense, !dStamp(entry.at).isEmpty { Text(dStamp(entry.at)) }; menu() } }.modifier(DReplySwipe(ref: replyRef, on: !selecting, reply: reply))
            .accessibilityElement(children: .contain).accessibilityIdentifier("data.entry.assistant")
            }
        case "tool", "step":
            DataToolRow(entry: entry).accessibilityIdentifier("data.entry.tool")
        case "ask":
            DataAskCard(client: client, thread: thread, entry: entry)
        case "term" where client.has("terms") && entry.term != nil:
            DataTermCard(client: client, info: entry.term!)
        case "handoff" where entry.handoff != nil:
            DataHandoffCard(client: client, thread: thread, handoff: entry.handoff!)
        case "note" where entry.card == "review":
            // a code review sent from the Diff page: its heading and the whole of it, never cut
            DataReviewNote(entry: entry, thread: thread, copy: Copyable.list(entry.copy, hubHasCopy: client.has("copy")), allowRelativePaths: dThreadAllowsRelativePaths(client, thread))
        default:
            if entry.label == "exit" || (entry.tone == "error" && entry.text.localizedCaseInsensitiveContains("exited with code")) {
                let code = entry.text.components(separatedBy: CharacterSet.decimalDigits.inverted).last(where: { !$0.isEmpty }) ?? ""
                let exitTag = code.isEmpty ? "" : "\(Tr.t("exit")) \(code)"
                HStack(spacing: 8) {
                    Image(systemName: "exclamationmark.triangle").font(.system(size: 13)).foregroundStyle(BackplaneDesign.warn)
                    Text(Tr.t("Agent stopped unexpectedly")).dui(13).foregroundStyle(BackplaneDesign.dim)
                    if !exitTag.isEmpty { Text(exitTag).dmono(11).foregroundStyle(BackplaneDesign.faint) }
                    Spacer(minLength: 0)
                }.padding(.vertical, 4)
            } else {
            HStack(alignment: .top, spacing: 8) {
                Image(systemName: entry.tone == "error" ? "exclamationmark.triangle" : "info.circle")
                    .font(.system(size: 13))
                    .foregroundStyle(entry.tone == "error" ? BackplaneDesign.bad : BackplaneDesign.faint)
                    .padding(.top, 2)
                VStack(alignment: .leading, spacing: 2) {
                    if !entry.label.isEmpty { Text(Tr.t(entry.label)).dmono(11).foregroundStyle(BackplaneDesign.faint) }
                    if entry.text.contains("`") || !(entry.copy ?? []).isEmpty {
                        DataMarkdown(text: Tr.t(entry.text), thread: thread, copy: Copyable.list(entry.copy, hubHasCopy: client.has("copy")),
                                     textColor: entry.tone == "error" ? BackplaneDesign.bad : BackplaneDesign.dim,
                                     toneKey: entry.tone == "error" ? "bad" : "dim", baseSize: 13, mono: false, allowRelativePaths: dThreadAllowsRelativePaths(client, thread))
                    } else {
                        DLinkText(text: Tr.t(entry.text), size: 13, thread: thread)
                    }
                }
                Spacer(minLength: 0)
            }.foregroundStyle(entry.tone == "error" ? BackplaneDesign.bad : BackplaneDesign.dim).padding(.vertical, 4)
            // wrap up to 3 lines instead of truncating with "…"; a tap opens longer notes whole
            .lineLimit(noteLong && !noteOpen ? 3 : nil)
            .contentShape(Rectangle())
            .onTapGesture { if noteLong { noteOpen.toggle() } }
            }
        }
    }
}

@available(iOS 18, *)
private struct DReplyPanGesture: UIGestureRecognizerRepresentable {
    let hasRef: Bool
    let onChanged: (CGFloat) -> Void
    let onEnded: (CGSize) -> Void
    let onCancelled: () -> Void

    final class Coordinator: NSObject, UIGestureRecognizerDelegate {
        var hasRef: Bool
        init(hasRef: Bool) { self.hasRef = hasRef }

        func gestureRecognizerShouldBegin(_ gestureRecognizer: UIGestureRecognizer) -> Bool {
            guard let pan = gestureRecognizer as? UIPanGestureRecognizer else { return false }
            let v = pan.velocity(in: pan.view)
            return ThreadScrollLogic.shouldBeginReplySwipe(velocityX: Double(v.x), velocityY: Double(v.y), hasReplyRef: hasRef)
        }

        func gestureRecognizer(_ gestureRecognizer: UIGestureRecognizer, shouldRecognizeSimultaneouslyWith otherGestureRecognizer: UIGestureRecognizer) -> Bool {
            false
        }

        func gestureRecognizer(_ gestureRecognizer: UIGestureRecognizer, shouldRequireFailureOf otherGestureRecognizer: UIGestureRecognizer) -> Bool {
            if let scroll = otherGestureRecognizer.view as? UIScrollView,
               otherGestureRecognizer === scroll.panGestureRecognizer,
               scroll.contentSize.width > scroll.bounds.width + 1 {
                return true
            }
            return false
        }
    }

    func makeCoordinator(converter: CoordinateSpaceConverter) -> Coordinator {
        Coordinator(hasRef: hasRef)
    }

    func makeUIGestureRecognizer(context: Context) -> UIPanGestureRecognizer {
        let pan = UIPanGestureRecognizer()
        pan.maximumNumberOfTouches = 1
        pan.cancelsTouchesInView = false
        pan.delegate = context.coordinator
        return pan
    }

    func updateUIGestureRecognizer(_ recognizer: UIPanGestureRecognizer, context: Context) {
        context.coordinator.hasRef = hasRef
        recognizer.isEnabled = hasRef
    }

    func handleUIGestureRecognizerAction(_ recognizer: UIPanGestureRecognizer, context: Context) {
        let t = recognizer.translation(in: recognizer.view)
        switch recognizer.state {
        case .began, .changed:
            onChanged(max(0, min(80, t.x)))
        case .ended:
            onEnded(CGSize(width: t.x, height: t.y))
        case .cancelled, .failed:
            onCancelled()
        default:
            break
        }
    }
}

/// Reply by a swipe right, as messaging apps do: the arrow shows as the message is pulled; let go past it, Reply (ReplyDraft.swipe).
/// On iOS 18+, uses a velocity-gated UIKit UIPanGestureRecognizer so vertical ScrollView drags fail immediately and never fight or stall scrolling.
struct DReplySwipe: ViewModifier {
    let ref: DReplyRef?
    var on = true   // off while the message's words are being selected
    let reply: (DReplyRef) -> Void
    @State private var pull: CGFloat = 0
    @ViewBuilder func body(content: Content) -> some View {
        if let ref {
            let base = content.offset(x: pull).overlay(alignment: .leading) {
                if pull > 0 { Image(systemName: "arrowshape.turn.up.left").font(.system(size: 14)).foregroundStyle(pull >= 60 ? BackplaneDesign.accent : BackplaneDesign.faint).opacity(min(1, pull / 60)).offset(x: pull / 2 - 14) }
            }
            if #available(iOS 18, *) {
                base.gesture(DReplyPanGesture(
                    hasRef: on,
                    onChanged: { dx in pull = dx },
                    onEnded: { t in
                        if ReplyDraft.swipe(dx: t.width, dy: t.height) {
                            UIImpactFeedbackGenerator(style: .light).impactOccurred()
                            reply(ref)
                        }
                        withAnimation(.easeOut(duration: 0.15)) { pull = 0 }
                    },
                    onCancelled: {
                        if pull != 0 { withAnimation(.easeOut(duration: 0.15)) { pull = 0 } }
                    }
                ))
            } else {
                base.simultaneousGesture(DragGesture(minimumDistance: 30).onChanged { g in
                    guard on, g.translation.width > 24, abs(g.translation.height) < g.translation.width / 2.5 else { if pull != 0 { pull = 0 }; return }
                    pull = min(80, g.translation.width)
                }.onEnded { g in
                    if on, ReplyDraft.swipe(dx: g.translation.width, dy: g.translation.height) { UIImpactFeedbackGenerator(style: .light).impactOccurred(); reply(ref) }
                    withAnimation(.easeOut(duration: 0.15)) { pull = 0 }
                })
            }
        } else {
            content
        }
    }
}

/// A line of a push card's Markdown (its headline, its folded body, its next step): bold, code and links drawn, a link opening what it names.
struct DPushInline: View {
    let md: String
    let thread: String
    var size: CGFloat = 14
    var bold = false
    var color: Color = BackplaneDesign.text
    @ScaledMetric(relativeTo: .footnote) private var unit: CGFloat = 13
    var body: some View {
        Text(dMdInline(streamed(md), size: unit * size / 13, bold: bold, textColor: color, ui: true, allowRelativePaths: false))
            .foregroundStyle(color).lineSpacing(2).multilineTextAlignment(.leading)
            .fixedSize(horizontal: false, vertical: true).frame(maxWidth: .infinity, alignment: .leading)
            .environment(\.openURL, OpenURLAction { url in dMdOpen(url, thread: thread) })
    }
}

/// The thread's unread push cards, over its timeline: how many, how many need the person, and Mark all read.
struct DataPushBar: View {
    let client: DataClient
    let thread: String
    let entries: [DEntry]
    var body: some View {
        let unread = entries.filter { $0.push != nil && !client.pushAcked($0) }
        let count = unread.reduce(0) { $0 + ($1.push?.items.count ?? 0) }
        let needs = unread.reduce(0) { $0 + ($1.push?.items.filter { $0.kind == "needs_you" }.count ?? 0) }
        if count > 0 {
            HStack(spacing: 6) {
                RoundedRectangle(cornerRadius: 1.5).fill(needs > 0 ? BackplaneDesign.warn : BackplaneDesign.accent).frame(width: 6, height: 6)
                Text(Tr.push_card_unread(n: String(count))).dmono(11).foregroundStyle(BackplaneDesign.text).lineLimit(1)
                if needs > 0 { Text("· " + Tr.push_card_needyou(n: String(needs))).dmono(11).foregroundStyle(BackplaneDesign.warn).lineLimit(1) }
                Spacer(minLength: 8)
                Button { client.pushAckAll(thread, entries) } label: { Text(Tr.k("push.card.markallread")).dmono(11).foregroundStyle(BackplaneDesign.dim).lineLimit(1).fixedSize().frame(minHeight: 44).contentShape(Rectangle()) }
                    .buttonStyle(.plain).accessibilityIdentifier("push.ackall")
            }
            .padding(.horizontal, 14).padding(.vertical, 1)
            .overlay(alignment: .bottom) { Rectangle().fill(BackplaneDesign.line).frame(height: 1) }
            .dChromeCap().accessibilityIdentifier("push.bar")
        }
    }
}

/// A mailroom push card: one update, or a burst of them in one card. A hairline card on the panel colour, a small square and a word for what it
/// is, the hub's Markdown drawn as a reply's is (never a raw mark), its links as pills that wrap, and one line once it was read.
struct DataLaunchedPills: View {
    let client: DataClient
    let thread: String
    let items: [DLaunchedThread]
    var body: some View {
        let pills = DLaunchedThread.dedupe(items)
        if !pills.isEmpty {
            FlowRow(spacing: 6) {
                ForEach(pills) { item in
                    Button {
                        let raw = item.openUrl
                        if let u = URL(string: raw) ?? raw.addingPercentEncoding(withAllowedCharacters: .urlQueryAllowed).flatMap(URL.init(string:)) {
                            client.openLink(u, thread: thread)
                        }
                    } label: {
                        HStack(spacing: 4) {
                            Image(systemName: "arrow.triangle.branch").font(.system(size: 9, weight: .semibold)).foregroundStyle(BackplaneDesign.accent)
                            Text(item.displayLabel).dmono(11).lineLimit(1).truncationMode(.tail)
                            Image(systemName: "arrow.up.right").font(.system(size: 8, weight: .semibold)).opacity(0.7)
                        }
                        .foregroundStyle(BackplaneDesign.text)
                        .padding(.horizontal, 9).padding(.vertical, 5)
                        .overlay(Capsule().strokeBorder(BackplaneDesign.line, lineWidth: 1))
                        .contentShape(Capsule())
                    }.buttonStyle(.plain).accessibilityIdentifier("data.entry.launched")
                }
            }.padding(.top, 2)
        }
    }
}

struct DataPushCard: View {
    let client: DataClient
    let thread: String
    let entry: DEntry
    let push: DPush
    @State private var expanded = false
    @State private var openRows: Set<Int> = []
    @State private var openAcked = false
    private var isAcked: Bool { client.pushAcked(entry) }
    private func toggleAck() {
        let next = !isAcked
        if next { openAcked = false }
        withAnimation(.easeOut(duration: 0.15)) { client.pushAck(entry, next) }
    }
    private func toneColor(_ t: String) -> Color {
        switch t {
        case "warn": return BackplaneDesign.warn
        case "ok": return BackplaneDesign.ok
        case "accent": return BackplaneDesign.accent
        case "bad": return BackplaneDesign.bad
        default: return BackplaneDesign.dim
        }
    }
    /// A button's link: an address outside Backplane (a pull request, a release) opens in the browser; a thread, a room or a file is the hub's to
    /// resolve (it knows only its own addresses, and said "That link does not open here." to a pull request).
    private func open(_ url: String) {
        let t = url.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let u = URL(string: t) ?? t.addingPercentEncoding(withAllowedCharacters: .urlQueryAllowed).flatMap(URL.init(string:)) else { return }
        if dPushLinkIsWeb(t) { UIApplication.shared.open(u) } else { client.openLink(u, thread: thread) }
    }
    /// What an update is: a small square in its colour and its word (an outline once read).
    private func kind(_ tone: String, _ label: String) -> some View {
        let c = isAcked ? BackplaneDesign.faint : toneColor(tone)
        return HStack(spacing: 5) {
            ZStack { if isAcked { RoundedRectangle(cornerRadius: 1.5).strokeBorder(c, lineWidth: 1) } else { RoundedRectangle(cornerRadius: 1.5).fill(c) } }.frame(width: 6, height: 6)
            Text(label).dmono(10, bold: true).foregroundStyle(c).lineLimit(1).fixedSize()
        }
    }
    @ViewBuilder private func projectLabel(_ item: DPushItem) -> some View {
        if let p = item.project, !p.title.isEmpty {
            HStack(spacing: 5) {
                if p.icon == "backplane" { BrandMark(size: 14) }
                else { Image(systemName: dataBadgeSymbol(p.icon)).font(.system(size: 14, weight: .medium)).foregroundStyle(Color(css: p.css) ?? BackplaneDesign.ok) }
                Text(p.title).dmono(11, bold: true).foregroundStyle(BackplaneDesign.text).lineLimit(1).truncationMode(.tail)
            }
        }
    }
    private var ackButton: some View {
        Button { toggleAck() } label: {
            Group {
                if isAcked { Text(Tr.k("push.card.markunread")).dmono(11).foregroundStyle(BackplaneDesign.dim) }
                else { Image(systemName: "checkmark").font(.system(size: 12, weight: .semibold)).foregroundStyle(BackplaneDesign.dim) }
            }.frame(minWidth: 44, minHeight: 28).dTapArea(height: 28)
        }.buttonStyle(.plain).accessibilityLabel(streamed(Tr.k(isAcked ? "push.card.markunread" : "push.card.markread"))).accessibilityIdentifier("push.ack")
    }
    private func pill(_ l: DPushLink, primary: Bool) -> some View {
        Button { open(l.url) } label: {
            HStack(spacing: 4) {
                Text(l.label).dmono(11).lineLimit(1)
                Image(systemName: "arrow.up.right").font(.system(size: 8, weight: .semibold)).opacity(0.7)
            }
            .foregroundStyle(primary ? BackplaneDesign.accent : BackplaneDesign.text)
            .padding(.horizontal, 9).padding(.vertical, 5)
            .overlay(Capsule().strokeBorder(primary ? BackplaneDesign.accent : BackplaneDesign.line, lineWidth: 1))
            .contentShape(Capsule())
        }.buttonStyle(.plain).accessibilityIdentifier("push.link")
    }
    /// The body (its preview while folded), the next step, the links and the checks of one item.
    @ViewBuilder private func detail(_ item: DPushItem, folds: Bool, open isOpen: Bool, toggle: @escaping () -> Void) -> some View {
        if !item.bodyText.isEmpty {
            if folds && !isOpen && !item.previewMd.isEmpty {
                DPushInline(md: item.previewMd, thread: thread, size: 13).lineLimit(4)
            } else {
                DataMarkdown(text: item.bodyText, thread: thread, baseSize: 12, allowRelativePaths: false)
            }
            if folds && !item.previewMd.isEmpty {
                Button(action: toggle) { Text(Tr.k(isOpen ? "push.card.less" : "push.card.more")).dmono(11).foregroundStyle(BackplaneDesign.dim).frame(minHeight: 22) }
                    .buttonStyle(.plain).accessibilityIdentifier("push.more")
            }
        }
        if !item.nextText.isEmpty {
            HStack(alignment: .firstTextBaseline, spacing: 7) {
                Text(Tr.k("push.card.next")).dmono(10, bold: true).foregroundStyle(BackplaneDesign.accent).fixedSize()
                DPushInline(md: item.nextText, thread: thread, size: 13)
            }
        }
        let links = item.shownLinks
        if !links.isEmpty || item.checks == "passed" || item.checks == "failed" {
            FlowRow(spacing: 6) {
                ForEach(Array(links.enumerated()), id: \.offset) { i, l in pill(l, primary: item.kind == "needs_you" && i == 0) }
                if item.checks == "passed" { Label(Tr.k("push.card.checks.passed"), systemImage: "checkmark").labelStyle(.titleAndIcon).dmono(11).foregroundStyle(BackplaneDesign.ok).padding(.vertical, 5) }
                else if item.checks == "failed" { Label(Tr.k("push.card.checks.failed"), systemImage: "xmark").labelStyle(.titleAndIcon).dmono(11).foregroundStyle(BackplaneDesign.bad).padding(.vertical, 5) }
            }.padding(.top, 1)
        }
    }
    var body: some View {
        let urgent = push.urgent && !isAcked
        if isAcked && !openAcked, let first = push.items.first {
            HStack(spacing: 7) {
                Image(systemName: "checkmark").font(.system(size: 10, weight: .semibold)).foregroundStyle(BackplaneDesign.faint)
                Text(push.items.count == 1 ? first.badge : Tr.push_card_updates(n: String(push.items.count))).dmono(10, bold: true).foregroundStyle(BackplaneDesign.faint).lineLimit(1).fixedSize()
                VStack(alignment: .leading, spacing: 2) {
                    projectLabel(first)
                    Text(first.title).dui(13).foregroundStyle(BackplaneDesign.dim).lineLimit(1).truncationMode(.tail).frame(maxWidth: .infinity, alignment: .leading)
                }
                Text(dStamp(entry.at)).dmono(10).foregroundStyle(BackplaneDesign.faint).lineLimit(1).fixedSize()
            }
            .padding(.horizontal, 11).padding(.vertical, 8)
            .overlay(RoundedRectangle(cornerRadius: DRadius.control).strokeBorder(BackplaneDesign.line, lineWidth: 1))
            .contentShape(Rectangle())
            .padding(.vertical, 1)
            .onTapGesture { withAnimation(.easeOut(duration: 0.15)) { openAcked = true } }
            .accessibilityIdentifier("push.receipt")
        } else {
        VStack(alignment: .leading, spacing: 0) {
            if push.items.count == 1, let item = push.items.first {
                VStack(alignment: .leading, spacing: 7) {
                    HStack(spacing: 7) {
                        kind(item.tone, item.badge)
                        VStack(alignment: .leading, spacing: 2) {
                            projectLabel(item)
                            Text(item.source).dmono(11).foregroundStyle(BackplaneDesign.dim).lineLimit(1).truncationMode(.tail).frame(maxWidth: .infinity, alignment: .leading)
                        }
                        Text(dStamp(entry.at)).dmono(11).foregroundStyle(BackplaneDesign.faint).lineLimit(1).fixedSize()
                        ackButton
                    }.padding(.top, -3).padding(.trailing, -6)
                    DPushInline(md: item.titleText, thread: thread, size: 15, bold: true)
                    detail(item, folds: true, open: expanded) { withAnimation(.easeOut(duration: 0.15)) { expanded.toggle() } }
                }.padding(.horizontal, 12).padding(.top, 9).padding(.bottom, 12)
            } else {
                let needs = push.items.filter { $0.kind == "needs_you" }.count
                HStack(spacing: 7) {
                    kind(push.urgent ? "warn" : (push.items.first?.tone ?? "dim"), Tr.push_card_updates(n: String(push.items.count)))
                    if needs > 0 { Text("· " + Tr.push_card_needyou_caps(n: String(needs))).dmono(10, bold: true).foregroundStyle(BackplaneDesign.warn).lineLimit(1).fixedSize() }
                    Spacer(minLength: 4)
                    Button { withAnimation(.easeOut(duration: 0.15)) { expanded.toggle() } } label: { Text(Tr.k(expanded ? "push.card.collapse" : "push.card.expand")).dmono(11).foregroundStyle(BackplaneDesign.dim).frame(minHeight: 28) }
                        .buttonStyle(.plain).accessibilityIdentifier("push.expand")
                    Text(dStamp(entry.at)).dmono(11).foregroundStyle(BackplaneDesign.faint).lineLimit(1).fixedSize()
                    ackButton
                }.padding(.leading, 12).padding(.trailing, 6).padding(.vertical, 3)
                ForEach(Array(push.items.enumerated()), id: \.offset) { idx, item in
                    let must = item.kind == "needs_you"
                    let hasDetail = !item.bodyText.isEmpty || !item.nextText.isEmpty || !item.checks.isEmpty || !item.shownLinks.isEmpty || item.title.count > 44
                    let isOpen = expanded || must || openRows.contains(idx)
                    Rectangle().fill(BackplaneDesign.line).frame(height: 1)
                    VStack(alignment: .leading, spacing: 7) {
                        projectLabel(item)
                        HStack(alignment: .firstTextBaseline, spacing: 8) {
                            kind(item.tone, item.badge)
                            if isOpen { DPushInline(md: item.titleText, thread: thread, size: 14, bold: true) }
                            else { Text(item.title).dui(14).foregroundStyle(BackplaneDesign.text).lineLimit(1).truncationMode(.tail).frame(maxWidth: .infinity, alignment: .leading) }
                            if hasDetail && !must && !expanded { Image(systemName: isOpen ? "chevron.down" : "chevron.right").font(.system(size: 10, weight: .semibold)).foregroundStyle(BackplaneDesign.faint) }
                        }
                        if isOpen { detail(item, folds: false, open: true) {} }
                    }
                    .padding(.horizontal, 12).padding(.vertical, 10)
                    .contentShape(Rectangle())
                    .onTapGesture { if hasDetail && !must && !expanded { withAnimation(.easeOut(duration: 0.15)) { if openRows.contains(idx) { openRows.remove(idx) } else { openRows.insert(idx) } } } }
                    .accessibilityIdentifier("push.row")
                }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(BackplaneDesign.panel)
        .clipShape(RoundedRectangle(cornerRadius: DRadius.card))
        .overlay(RoundedRectangle(cornerRadius: DRadius.card).strokeBorder(urgent ? BackplaneDesign.warn : BackplaneDesign.line, lineWidth: 1))
        .padding(.vertical, 2)
        .accessibilityIdentifier("push.card")
        }
    }
}

/// A `/give` received: the way back, the summary, the note, and what the work touched, each reference opening what it names (the hub's `link.resolve`).
struct DataHandoffCard: View {
    let client: DataClient
    let thread: String
    let handoff: DHandoff
    private func open(_ r: DHandoffRef) {
        let file = r.kind == "file" || r.kind == "board"
        let text = file ? dPathScheme + ":" + (r.url.addingPercentEncoding(withAllowedCharacters: .urlPathAllowed) ?? r.url) : r.url
        if let u = URL(string: text) { client.openLink(u, thread: r.thread) }
    }
    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 6) {
                Button { if let u = URL(string: "backplane://thread/\(handoff.from)") { client.openLink(u, thread: thread) } } label: {
                    Text(handoff.fromMachine.isEmpty ? Tr.ios_handoff_from(title: handoff.title) : Tr.mobile_handoff_moved(machine: handoff.fromMachine, title: handoff.title))
                        .dmono(11).foregroundStyle(BackplaneDesign.accent).lineLimit(1)
                }.accessibilityIdentifier("handoff.back")
                Spacer(minLength: 0)
                if !handoff.gitBranch.isEmpty || (!handoff.gitStatus.isEmpty && handoff.gitStatus != "clean") {
                    let st = handoff.gitStatus == "applied" ? "patch applied" : handoff.gitStatus == "saved_patch" ? "patch saved" : handoff.gitStatus == "clean" ? "" : handoff.gitStatus
                    let badge = [handoff.gitBranch, st].filter { !$0.isEmpty }.joined(separator: " · ")
                    Text(badge).dmono(10).foregroundStyle(BackplaneDesign.accent).padding(.horizontal, 6).padding(.vertical, 2).dbox(fill: BackplaneDesign.panel).accessibilityIdentifier("handoff.git")
                }
            }
            Text(handoff.summary).dmono(13).foregroundStyle(BackplaneDesign.text).accessibilityIdentifier("handoff.summary")
            if !handoff.note.isEmpty { Text(Tr.ios_handoff_note(note: handoff.note)).dmono(12).foregroundStyle(BackplaneDesign.dim) }
            ForEach(Array(handoff.refs.enumerated()), id: \.offset) { i, r in
                Button { open(r) } label: {
                    HStack(spacing: 8) {
                        Text(r.kind == "thread" ? "▸" : r.kind == "message" ? "“" : r.kind == "board" ? "▦" : "·").dmono(12, bold: true).foregroundStyle(BackplaneDesign.accent)
                        Text(r.label).dmono(12).foregroundStyle(BackplaneDesign.text).lineLimit(1)
                        Spacer(minLength: 0)
                    }.padding(.horizontal, 8).padding(.vertical, 6).dbox(fill: BackplaneDesign.panel)
                }.buttonStyle(.plain).accessibilityIdentifier("handoff.ref.\(i)")
            }
        }.padding(10).frame(maxWidth: .infinity, alignment: .leading).dbox(fill: BackplaneDesign.raised, radius: DRadius.card).padding(.vertical, 4).accessibilityElement(children: .contain).accessibilityIdentifier("handoff.card")
    }
}

private struct DApprovalCard: Decodable {
    struct Action: Decodable, Identifiable {
        let id: String
        let label_key: String
        let args: [DPresenceArg]
        var label: String? { DPresenceArg.line(label_key, values: DPresenceArg.vars(args)) }
    }
    struct Preset: Decodable, Identifiable {
        let until_ms: UInt64
        let args: [DPresenceArg]
        var id: UInt64 { until_ms }
    }
    struct Scope: Decodable {
        let scope: String
        let presets: [Preset]?
    }
    struct ListReply: Decodable { let cards: [DApprovalCard] }
    struct ActReply: Decodable { let stale: Bool; let card: DApprovalCard? }

    let approval_id: String
    let label_key: String
    let args: [DPresenceArg]
    let expiry_label_key: String?
    let expiry_args: [DPresenceArg]?
    let allowed_actions: [Action]
    let scopes: [Scope]
    let outcome_label_key: String?
    let outcome_args: [DPresenceArg]?

    var summary: String? { DPresenceArg.line(label_key, values: DPresenceArg.vars(args)) }
    var tool: String? { DPresenceArg.vars(args)["action"]?.trimmingCharacters(in: .whitespacesAndNewlines) }
    var expiry: String? {
        expiry_label_key.flatMap { DPresenceArg.line($0, values: DPresenceArg.vars(expiry_args ?? [])) }
    }
    var outcome: String? {
        outcome_label_key.flatMap { DPresenceArg.line($0, values: DPresenceArg.vars(outcome_args ?? [])) }
    }
    var presets: [Preset] { scopes.first { $0.scope == "until_time" }?.presets ?? [] }
}

struct DataAskCard: View {
    let client: DataClient
    let thread: String
    let entry: DEntry
    @State private var answer = ""
    @State private var selected: Set<String> = []
    @State private var revising = false
    @State private var revision = ""
    @State private var expanded = false
    @State private var copied = false

    @State private var projectedApproval: DApprovalCard?
    @State private var approvalBusy = false
    @State private var approvalStale = false
    @State private var approvalNotice: String?

    private var isPlan: Bool { entry.ask?.kind == "plan" }
    private var isInput: Bool { entry.ask?.kind == "input" }
    /// The words typed here are on disk as they are typed, as a thread's draft: scrolling, Back and an app that ended keep them, until the question is answered.
    private var box: String { client.box(BoxDraft.ask(thread, entry.ask?.id ?? "")) }
    private func keep(_ words: String) { if entry.ask?.isOpen == true, words != client.drafts[box] ?? "" { client.putDraft(box, words) } }

    var body: some View {
        let ask = entry.ask
        let accent = ask?.isOpen == true ? ((isPlan || isInput) ? BackplaneDesign.accent : BackplaneDesign.bad) : BackplaneDesign.line
        VStack(alignment: .leading, spacing: 10) {
            if let card = projectedApproval, let summary = card.summary {
                approvalBody(card, summary: summary, open: ask?.isOpen == true)
            } else if isPlan {
                planBody(ask: ask)
            } else {
                standardBody(ask: ask)
            }
            if let ask, !ask.isOpen, let words = client.drafts[box] { // closed without an answer while the message field had words of its own
                Text(Tr.k("surface.not.sent")).dmono(11).foregroundStyle(BackplaneDesign.bad)
                Text(words).dui(15).foregroundStyle(BackplaneDesign.text).textSelection(.enabled).accessibilityIdentifier("data.ask.stayed")
            }
        }
        .padding(14).frame(maxWidth: .infinity, alignment: .leading)
        .dbox(accent, fill: BackplaneDesign.panel, radius: DRadius.card)
        .overlay(alignment: .leading) {
            if isPlan && ask?.isOpen == true {
                Rectangle().fill(BackplaneDesign.accent).frame(width: 3)
            }
        }
        .clipShape(RoundedRectangle(cornerRadius: DRadius.card)) // the bar too, or its ends stand out past the corners
        .accessibilityIdentifier("data.entry.ask")
        .onAppear {
            guard entry.ask?.isOpen == true, let words = client.drafts[box] else { return }
            if isPlan { revision = words; revising = true } else { answer = words }
        }
        .onChange(of: answer) { keep(answer) }
        .onChange(of: revision) { keep(revision) }
        .onChange(of: entry.ask?.isOpen, initial: true) { if let a = entry.ask, !a.isOpen { client.askClosed(thread, box, a.answered) } }
        .task(id: "\(client.usingKey):\(client.conn.rawValue):\(ask?.id ?? ""):\(ask?.state ?? "")") {
            guard let ask, ask.kind == "approval", ask.isOpen, client.has("approvalcards"), client.conn == .online else { return }
            projectedApproval = nil
            approvalStale = false
            approvalNotice = nil
            let reply: DApprovalCard.ListReply? = try? await client.call("approval.cards.get")
            guard !Task.isCancelled else { return }
            projectedApproval = reply?.cards.first { $0.approval_id == ask.id }
        }
    }

    private func answerApproval(_ card: DApprovalCard, scope: String = "once", until: UInt64? = nil, deny: Bool = false) {
        guard !approvalBusy, client.conn == .online else { return }
        approvalBusy = true
        approvalNotice = nil
        let hub = client.usingKey
        Task {
            defer { approvalBusy = false }
            var params: [String: Any] = ["id": card.approval_id, "scope": scope, "deny": deny]
            if let until { params["until_ms"] = until }
            do {
                let result: DApprovalCard.ActReply = try await client.call("approval.cards.act", params)
                guard client.usingKey == hub else { return }
                if let decided = result.card { projectedApproval = decided }
                approvalStale = result.stale
                if result.stale { approvalNotice = Tr.k("approval.stale") }
            } catch {
                guard client.usingKey == hub else { return }
                approvalNotice = Tr.k("gpui.c.kicad.try.again")
            }
        }
    }

    @ViewBuilder
    private func approvalBody(_ card: DApprovalCard, summary: String, open: Bool) -> some View {
        Text(summary).dui(15, weight: .semibold).fixedSize(horizontal: false, vertical: true)
        if let notice = approvalNotice { Text(notice).dui(13).foregroundStyle(BackplaneDesign.dim) }
        if let outcome = card.outcome {
            Text(outcome).dui(14).foregroundStyle(BackplaneDesign.dim)
        } else if open && !approvalStale {
            if let expiry = card.expiry { Text(expiry).dui(13).foregroundStyle(BackplaneDesign.dim) }
            ForEach(card.allowed_actions) { action in
                if let label = action.label {
                    switch action.id {
                    case "allow_once":
                        Button(streamed(label)) { answerApproval(card) }.buttonStyle(DButton(primary: true)).disabled(approvalBusy || client.conn != .online)
                    case "allow_session":
                        if let tool = card.tool, !tool.isEmpty {
                            Button(streamed(Tr.approval_action_session_tool(tool: tool))) { answerApproval(card, scope: "session") }
                                .buttonStyle(DButton(lines: 3)).disabled(approvalBusy || client.conn != .online)
                        }
                    case "allow_project":
                        if let tool = card.tool, !tool.isEmpty, let project = DPresenceArg.vars(action.args)["project"], !project.isEmpty {
                            Button(streamed(Tr.approval_action_project_tool(tool: tool, project: project))) { answerApproval(card, scope: "this_project") }
                                .buttonStyle(DButton(lines: 3)).disabled(approvalBusy || client.conn != .online)
                        }
                    case "allow_until":
                        if let tool = card.tool, !tool.isEmpty, !card.presets.isEmpty {
                            Text(Tr.approval_action_longer_tool(tool: tool)).dui(13)
                                .foregroundStyle(BackplaneDesign.dim).fixedSize(horizontal: false, vertical: true)
                            Menu {
                                ForEach(card.presets) { preset in
                                    if let title = DPresenceArg.line(action.label_key, values: DPresenceArg.vars(preset.args)) {
                                        Button(streamed(title)) { answerApproval(card, scope: "until_time", until: preset.until_ms) }
                                    }
                                }
                            } label: { Text(Tr.k("approval.action.allow.longer")) }
                                .buttonStyle(DButton()).disabled(approvalBusy || client.conn != .online)
                        }
                    case "deny":
                        Button(streamed(label)) { answerApproval(card, deny: true) }.buttonStyle(DButton(danger: true)).disabled(approvalBusy || client.conn != .online)
                    default: EmptyView()
                    }
                }
            }
        } else if approvalNotice == nil {
            Text(Tr.k("approval.stale")).dui(13).foregroundStyle(BackplaneDesign.dim)
        }
    }

    @ViewBuilder
    private func standardBody(ask: DAsk?) -> some View {
        let heading = (ask?.head.isEmpty == false) ? Tr.t(ask!.head) : Tr.t(ask?.isOpen == true ? "Asks" : "Asked")
        HStack(alignment: .firstTextBaseline, spacing: 8) {
            DHeading(text: heading)
            Spacer(minLength: 4)
            // a sign-in card has its own Cancel; an approval's Deny is its way out
            if let ask, ask.isOpen, ask.kind == "input", ask.authServer.isEmpty {
                DDismissX(label: Tr.k("approval.dismiss")) { Task { await client.answer(thread, ask: ask.id, option: "") } }
                    .accessibilityIdentifier("data.ask.dismiss")
            }
        }
        Text(ask?.question ?? entry.text).dui(15).foregroundStyle(BackplaneDesign.text).textSelection(.enabled)
        if let ask, ask.isOpen {
            let hasOptions = !ask.options.isEmpty
            let isMulti = ask.multi && hasOptions
            let showOther = !hasOptions || ask.allowOther
            if hasOptions {
                VStack(alignment: .leading, spacing: 8) { ForEach(ask.options) { o in
                    let isOn = selected.contains(o.id)
                    let isPrimary = isMulti ? isOn : (o.id == "accept" || o.id == "implement")
                    let isDanger = !isMulti && (o.id == "deny" || o.id == "decline")
                    Button {
                        if isMulti {
                            if isOn { selected.remove(o.id) } else { selected.insert(o.id) }
                        } else {
                            Task { await client.answer(thread, ask: ask.id, option: o.id) }
                        }
                    } label: {
                        HStack(spacing: 10) {
                            VStack(alignment: .leading, spacing: 2) {
                                Text(Tr.t(o.label)).dui(15, weight: .semibold)
                                    .foregroundStyle(isPrimary ? BackplaneDesign.onAccent : isDanger ? BackplaneDesign.bad : BackplaneDesign.text)
                                    .frame(maxWidth: .infinity, alignment: .leading)
                                if !o.description.isEmpty {
                                    Text(o.description).dui(13)
                                        .foregroundStyle(isPrimary ? BackplaneDesign.onAccent.opacity(0.85) : BackplaneDesign.dim)
                                        .frame(maxWidth: .infinity, alignment: .leading)
                                }
                            }
                            Image(systemName: isMulti ? (isOn ? "checkmark.circle.fill" : "circle") : "chevron.right")
                                .font(.system(size: isMulti ? 18 : 13, weight: .semibold))
                                .foregroundStyle(isPrimary ? BackplaneDesign.onAccent : BackplaneDesign.faint)
                        }
                        .padding(.horizontal, 12).padding(.vertical, 10).frame(minHeight: 52)
                        .background(isPrimary ? BackplaneDesign.accent : BackplaneDesign.raised, in: RoundedRectangle(cornerRadius: DRadius.control))
                        .overlay(RoundedRectangle(cornerRadius: DRadius.control).strokeBorder(isPrimary ? BackplaneDesign.accent : BackplaneDesign.line, lineWidth: 1))
                        .contentShape(RoundedRectangle(cornerRadius: DRadius.control))
                    }
                    .buttonStyle(.plain)
                    .accessibilityIdentifier("data.ask." + o.id)
                } }
            }
            if showOther || isMulti {
                HStack(spacing: 8) {
                    if showOther {
                        TextField(Tr.t(hasOptions ? (isMulti ? "Or type another answer" : "Or type an answer") : "Your answer"), text: $answer)
                            .dui(15).padding(.horizontal, 10).frame(minHeight: 44).dbox()
                    }
                    let combined: String = {
                        if isMulti {
                            var parts = ask.options.filter { selected.contains($0.id) }.map(\.id)
                            let extra = answer.trimmingCharacters(in: .whitespacesAndNewlines)
                            if !extra.isEmpty && !parts.contains(extra) { parts.append(extra) }
                            return parts.joined(separator: ", ")
                        }
                        return answer.trimmingCharacters(in: .whitespacesAndNewlines)
                    }()
                    Button(streamed(Tr.t(isMulti ? "Submit" : "Send"))) {
                        Task { await client.answer(thread, ask: ask.id, option: combined) }
                    }.buttonStyle(DButton(primary: true)).disabled(combined.isEmpty)
                }
            }
        } else if let a = ask?.answered { Text(a.isEmpty ? Tr.k("ask.dismissed") : Tr.ios_ask_answered(answer: Tr.t(a))).dui(13).foregroundStyle(BackplaneDesign.dim) }
    }

    private func planTitle(_ ask: DAsk?) -> some View {
        HStack(spacing: 6) {
            Text(Tr.t((ask?.head.isEmpty == false ? ask!.head : "Proposed plan")))
                .dui(14, weight: .semibold).foregroundStyle(BackplaneDesign.text).lineLimit(1)
            if ask?.isOpen == true {
                Text(Tr.k("gpui.ask.plan.ready"))
                    .dui(11, weight: .semibold).lineLimit(1).fixedSize()
                    .foregroundStyle(PhaseColor.input)
                    .padding(.horizontal, 7).padding(.vertical, 1)
                    .overlay(Capsule().strokeBorder(PhaseColor.input.opacity(0.65), lineWidth: 1))
            }
        }
    }
    private func planTools(_ content: String) -> some View {
        HStack(spacing: 6) {
            Button(streamed(Tr.k(copied ? "mobile.plan.copied" : "common.copy"))) {
                UIPasteboard.general.string = content
                copied = true
                Task { try? await Task.sleep(for: .seconds(1.5)); copied = false }
            }
            .buttonStyle(DButton(compact: true))
            .accessibilityIdentifier("data.ask.copy")
            Button(streamed(Tr.k(expanded ? "gpui.mgmt.plan.compact" : "gpui.mgmt.plan.expand"))) {
                expanded.toggle()
            }
            .buttonStyle(DButton(compact: true))
            .accessibilityIdentifier("data.ask.expand")
        }.fixedSize()
    }

    @ViewBuilder
    private func planBody(ask: DAsk?) -> some View {
        let content = ask?.question ?? entry.text
        ViewThatFits(in: .horizontal) {
            HStack(spacing: 8) { planTitle(ask); Spacer(minLength: 4); planTools(content) }
            VStack(alignment: .leading, spacing: 8) { planTitle(ask); planTools(content) }
        }

        Group {
            if expanded {
                DataMarkdown(text: content, thread: thread, entry: entry.id, images: [], copy: [])
                    .padding(10)
            } else {
                ScrollView {
                    DataMarkdown(text: content, thread: thread, entry: entry.id, images: [], copy: [])
                        .padding(10)
                }
                .frame(maxHeight: 260)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .dbox(fill: BackplaneDesign.background)

        if ask?.isOpen == true {
            // they wrap: a row that scrolled sideways cut an answer off at larger text, with nothing to say there was more
            McpFlow(spacing: 8) {
                ForEach(ask!.options) { o in
                    let isPrimary = o.id == "accept" || o.id == "implement"
                    Button {
                        Task { await client.answer(thread, ask: ask!.id, option: o.id) }
                    } label: {
                        Text(Tr.t(o.label))
                    }
                    .buttonStyle(DButton(primary: isPrimary, compact: false))
                    .accessibilityIdentifier("data.ask." + o.id)
                }
                if ask?.revise == true {
                    Button(Tr.k("gpui.ask.plan.revise")) {
                        revising.toggle()
                    }
                    .buttonStyle(DButton(primary: revising, compact: false))
                    .accessibilityIdentifier("data.ask.revise")
                }
            }
            if ask?.revise == true && revising {
                VStack(alignment: .leading, spacing: 6) {
                    TextField(Tr.k("gpui.ask.plan.reviseph"), text: $revision)
                        .dmono(13).padding(.horizontal, 10).frame(height: 40).dbox()
                    HStack(spacing: 6) {
                        Button(Tr.k("gpui.ask.plan.sendrev")) {
                            let fb = revision.trimmingCharacters(in: .whitespacesAndNewlines)
                            guard !fb.isEmpty else { return }
                            Task { await client.answer(thread, ask: ask!.id, option: "revise:" + fb) } // (the field and its words stay until the hub has them)
                        }
                        .buttonStyle(DButton(primary: true, compact: true))
                        .disabled(revision.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                        Button(Tr.k("common.cancel")) {
                            revising = false; revision = ""
                        }
                        .buttonStyle(DButton(compact: true))
                    }
                }
                .padding(.top, 2)
            }
        } else if let a = ask?.answered {
            Text(a.isEmpty || a == "dismiss" ? Tr.k("ask.dismissed") : Tr.ios_ask_answered(answer: Tr.t(a))).dmono(12).foregroundStyle(BackplaneDesign.dim)
        }
    }
}

// MARK: Improvements

struct DataImprovementsView: View {
    let client: DataClient
    @Environment(\.openURL) private var openURL
    @State private var text = ""
    @State private var sendingIdea = false
    @State private var box = "" // kept on disk as a new thread's text is
    @State private var project = ""
    @State private var sent = ""
    // where it goes: the hub searches every machine's projects and says the last one chosen (improvements.projects); a pick is remembered there
    @State private var q = ""
    @State private var rows: [DImpProject] = []

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 12) {
                DHeading(text: Tr.t("What would you like to improve?"))
                TextEditor(text: $text).dmono(13).scrollContentBackground(.hidden).padding(6).frame(minHeight: 140).dbox(BackplaneDesign.accent).accessibilityIdentifier("improvements.text")
                    .onAppear { if box.isEmpty { box = client.box("improve"); text = client.drafts[box] ?? "" } }
                    .onChange(of: text) { _, t in client.putDraft(box, t) }
                Text(Tr.t("A public GitHub issue draft on BackplaneWorks/Backplane opens in your browser, filled with this text. You review it and press Submit there; nothing is sent from here. Do not include private information.")).dmono(11).foregroundStyle(BackplaneDesign.dim)
                Button(Tr.t("Open a GitHub issue draft")) { openURL(issueURL) }.buttonStyle(DButton())
                    .disabled(text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty).accessibilityIdentifier("improvements.github")
                if !client.projects.isEmpty || !rows.isEmpty {
                    DLine()
                    DHeading(text: Tr.t("Project"))
                    TextField(Tr.t("Search projects…"), text: $q).dmono(13).textInputAutocapitalization(.never).autocorrectionDisabled()
                        .padding(.horizontal, 10).frame(height: 36).dbox().accessibilityIdentifier("improvements.search")
                    if rows.isEmpty { Text(Tr.t("No project matches.")).dmono(12).foregroundStyle(BackplaneDesign.dim) }
                    ForEach(rows.prefix(12)) { r in
                        Button { project = r.id; Task { _ = try? await client.call("improvements.project", ["project": r.id], as: DEmpty.self) } } label: {
                            Text((r.id == project ? "● " : "○ ") + r.title + (r.short.isEmpty ? "" : " · \(r.short)")).dmono(13).foregroundStyle(BackplaneDesign.text).frame(maxWidth: .infinity, alignment: .leading)
                        }.accessibilityIdentifier("improvements.project.\(r.id)")
                    }
                    Button(Tr.t("Send to an agent thread")) {
                        guard !sendingIdea else { return }
                        let p = project, idea = text
                        sendingIdea = true
                        Task {
                            defer { sendingIdea = false }
                            do {
                                _ = try await client.createThread(project: p, text: "Improvement idea for this app:\n\n" + idea)
                                sent = "Thread started in Threads."
                                if ImprovementSend.canClear(idea, visible: text, stored: client.drafts[box]) {
                                    text = ""; client.putDraft(box, "")
                                }
                            } catch { client.refused(error) }
                        }
                    }
                    .buttonStyle(DButton(primary: true))
                    .disabled(sendingIdea || text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || client.conn != .online || project.isEmpty).accessibilityIdentifier("improvements.thread")
                    if !sent.isEmpty { Text(Tr.t(sent)).dmono(12).foregroundStyle(BackplaneDesign.dim) }
                    Text(Tr.t("Starts a thread on your hub in the chosen project with this text.")).dmono(11).foregroundStyle(BackplaneDesign.dim)
                }
            }.padding(16)
        }
        .background(BackplaneDesign.background)
        .dataBar(Tr.t("Improvements"))
        .task(id: q) {
            if !q.isEmpty { try? await Task.sleep(for: .milliseconds(250)) }
            guard let r = try? await client.call("improvements.projects", ["q": q], as: DImpProjects.self) else { return }
            rows = r.projects
            if project.isEmpty { project = r.project.isEmpty ? (r.projects.first?.id ?? "") : r.project }
        }
    }
    private var issueURL: URL {
        let info = Bundle.main.infoDictionary
        let v = "\(info?["CFBundleShortVersionString"] as? String ?? "?") (\(info?["CFBundleVersion"] as? String ?? "?"))"
        let title = String(text.split(separator: "\n").first ?? "Improvement").prefix(80)
        var c = URLComponents(string: "https://github.com/BackplaneWorks/Backplane/issues/new")!
        c.queryItems = [URLQueryItem(name: "title", value: String(title)),
                        URLQueryItem(name: "body", value: text + "\n\n---\nBackplane iOS \(v), iOS \(UIDevice.current.systemVersion)")]
        return c.url!
    }
}

// the 3D viewers' background (Mech and the 3D board share it), on this phone: auto, light, dark, or a colour of one's own
struct DataViewerBackgroundSection: View {
    @Bindable var settings: AppSettings
    private var colour: Binding<Color> {
        Binding(get: {
            let (r, g, b) = ViewerBackdrop.unit(ViewerBackdrop.parse(settings.viewerBgCustom) ?? ViewerBackdrop.defaultCustom)
            return Color(.sRGB, red: Double(r), green: Double(g), blue: Double(b))
        }, set: { c in
            var r: CGFloat = 0, g: CGFloat = 0, b: CGFloat = 0, a: CGFloat = 0
            guard UIColor(c).getRed(&r, green: &g, blue: &b, alpha: &a) else { return }
            func byte(_ x: CGFloat) -> UInt32 { UInt32((min(max(x, 0), 1) * 255).rounded()) }
            settings.viewerBgCustom = ViewerBackdrop.hex(byte(r) << 16 | byte(g) << 8 | byte(b))
            settings.viewerBg = "custom"
        })
    }
    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            FlowRow(spacing: 8) {
                ForEach([
                    (label: Tr.k("ios.viewerbg.auto"), value: "auto"),
                    (label: Tr.k("settings.theme.light"), value: "light"),
                    (label: Tr.k("settings.theme.dark"), value: "dark"),
                    (label: Tr.k("ios.viewerbg.custom"), value: "custom")
                ], id: \.value) { opt in
                    Button(streamed(opt.label)) { settings.viewerBg = opt.value }
                        .buttonStyle(DButton(primary: settings.viewerBg == opt.value, compact: true))
                        .accessibilityAddTraits(settings.viewerBg == opt.value ? .isSelected : [])
                }
            }
            .accessibilityIdentifier("settings.viewerbg")
            if settings.viewerBg == "custom" {
                ColorPicker(Tr.k("ios.viewerbg.color"), selection: colour, supportsOpacity: false)
                    .dui(14).accessibilityIdentifier("settings.viewerbg.color")
            }
            Text(Tr.k("gpui.viewerbg.note")).dui(12).foregroundStyle(BackplaneDesign.dim).fixedSize(horizontal: false, vertical: true)
        }
    }
}

// the hub's updates: the hub says what to show (update.status + fleet.update.status); this draws it
struct DataUpdateSection: View {
    @Bindable var client: DataClient
    @State private var status: DUpdate?
    @State private var fleet: DFleetUpdateSnapshot?
    @State private var optimistic = false
    private func load(_ m: String, _ p: [String: Any] = [:]) async { if let r: DUpdate = try? await client.call(m, p) { status = r } }
    private func loadFleet() async { if let r: DFleetUpdateSnapshot = try? await client.call("fleet.update.status") { fleet = r; if !r.running { optimistic = false } } }
    private func startFleet(_ machines: [String]? = nil, _ providers: [String]? = nil) async {
        optimistic = true
        var p: [String: Any] = [:]
        if let machines { p["machines"] = machines }
        if let providers { p["providers"] = providers }
        if let r: DFleetStartReply = try? await client.call("fleet.update.start", p) { fleet = r.state }
        if fleet?.running != true { optimistic = false }
    }
    private func cancelFleet() async {
        if let r: DFleetUpdateSnapshot = try? await client.call("fleet.update.cancel") { fleet = r }
        optimistic = false
    }
    private func setSilent(_ patch: [String: Any]) async {
        if let r: DFleetUpdateSnapshot = try? await client.call("fleet.update.settings", patch) { fleet = r }
    }
    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            if let u = status {
                HStack {
                    Text(verbatim: streamed("Backplane \(u.current)")).dui(15, weight: .medium).foregroundStyle(BackplaneDesign.text)
                    Spacer()
                }
                Text(Tr.t(u.line)).dui(12).foregroundStyle(BackplaneDesign.dim).fixedSize(horizontal: false, vertical: true).accessibilityIdentifier("settings.update.line")
                DChoices(options: [(label: Tr.t("Stable"), value: "stable"), (label: Tr.t("Beta"), value: "beta"), (label: Tr.t("Nightly"), value: "nightly")],
                         value: Binding(get: { u.channel }, set: { c in Task { await load("update.channel", ["channel": c]) } })).accessibilityIdentifier("settings.update.channel")
                if u.canCheck {
                    Button(Tr.t("Check now")) { Task { await load("update.check"); try? await Task.sleep(for: .seconds(3)); await load("update.status") } }.buttonStyle(DButton(compact: true)).accessibilityIdentifier("settings.update.check")
                }

                Divider().overlay(BackplaneDesign.line)
                fleetUpdatesBlock
                Divider().overlay(BackplaneDesign.line)
                silentUpdatesBlock
            } else { Text(Tr.t("Not connected")).dmono(12).foregroundStyle(BackplaneDesign.dim) }
        }
        .task(id: client.conn) {
            await load("update.status")
            await loadFleet()
        }
        .task(id: fleet?.running ?? false) {
            while fleet?.running == true {
                try? await Task.sleep(for: .seconds(2))
                await loadFleet()
            }
        }
    }

    @ViewBuilder private var fleetUpdatesBlock: some View {
        let isRunning = optimistic || (fleet?.running == true)
        let failedCount = fleet?.summary.failed ?? 0
        VStack(alignment: .leading, spacing: 8) {
            Text(Tr.t("Fleet updates")).dui(14, weight: .semibold).foregroundStyle(BackplaneDesign.text)
            Text(Tr.t("Update Backplane and all installed AI provider CLIs across this computer and paired machines.")).dui(12).foregroundStyle(BackplaneDesign.dim)
            HStack(spacing: 8) {
                if failedCount > 0 && !isRunning {
                    Button(streamed("\(Tr.t("Retry failed")) (\(failedCount))")) {
                        Task { await retryFailedFleet() }
                    }.buttonStyle(DButton(primary: true, compact: true)).accessibilityIdentifier("settings.fleet.retryFailed")
                }
                Button(streamed(Tr.t(isRunning ? "Updating…" : "Update all machines & providers"))) {
                    Task { await startFleet() }
                }.buttonStyle(DButton(primary: failedCount == 0 || isRunning, compact: true)).disabled(isRunning).accessibilityIdentifier("settings.fleet.start")
                if isRunning {
                    Button(Tr.t("Cancel")) { Task { await cancelFleet() } }.buttonStyle(DButton(compact: true)).accessibilityIdentifier("settings.fleet.cancel")
                }
            }
            if let fl = fleet, !fl.machines.isEmpty {
                ForEach(fl.machines) { m in
                    VStack(alignment: .leading, spacing: 4) {
                        let mFailed = (m.app.state == "failed" ? 1 : 0) + m.providers.filter { $0.state == "failed" }.count
                        let badgeLabel: String = !m.online ? Tr.t("Offline")
                            : mFailed > 0 ? "\(mFailed) \(Tr.t("failed"))"
                            : m.state == "waiting_idle" ? Tr.t("Waiting for idle")
                            : m.state == "updated" ? Tr.t("Updated")
                            : m.state == "done" ? Tr.t("Up to date")
                            : (m.state == "updating" || m.state == "checking") ? Tr.t("Updating…")
                            : m.state
                        let badgeColor: Color = !m.online ? BackplaneDesign.warn
                            : mFailed > 0 ? BackplaneDesign.bad
                            : m.state == "waiting_idle" ? BackplaneDesign.warn
                            : (m.state == "updated" || m.state == "done") ? BackplaneDesign.ok
                            : BackplaneDesign.dim
                        HStack {
                            Text(m.name).dui(13, weight: .semibold).foregroundStyle(m.online ? BackplaneDesign.text : BackplaneDesign.dim)
                            Spacer()
                            Text(badgeLabel).dmono(11).foregroundStyle(badgeColor)
                        }
                        if !m.online {
                            HStack {
                                Text(m.note.isEmpty ? Tr.t("Offline — skipped") : m.note).dui(11).foregroundStyle(BackplaneDesign.dim)
                                Spacer()
                                if !isRunning {
                                    Button(Tr.t("Retry")) { Task { await startFleet([m.id], nil) } }.buttonStyle(DButton(compact: true))
                                }
                            }
                        } else {
                            if !m.app.state.isEmpty {
                                HStack {
                                    Text("\(Tr.t("Backplane")) · \(m.app.note)").dui(11).foregroundStyle(m.app.state == "failed" ? BackplaneDesign.bad : BackplaneDesign.dim)
                                    Spacer()
                                    if m.app.retryable && !isRunning {
                                        Button(Tr.t("Retry")) { Task { await startFleet([m.id], nil) } }.buttonStyle(DButton(compact: true))
                                    }
                                }
                            }
                            ForEach(m.providers) { p in
                                HStack {
                                    Text("\(p.title) · \(p.note.isEmpty ? p.state : p.note)").dui(11).foregroundStyle(p.state == "failed" ? BackplaneDesign.bad : (p.state == "updated" ? BackplaneDesign.ok : BackplaneDesign.dim))
                                    Spacer()
                                    if p.retryable && !isRunning {
                                        Button(Tr.t("Retry")) { Task { await startFleet([m.id], [p.id]) } }.buttonStyle(DButton(compact: true))
                                    }
                                }
                            }
                        }
                    }.padding(8).background(BackplaneDesign.raised).clipShape(RoundedRectangle(cornerRadius: 8))
                }
            }
        }
    }

    @ViewBuilder private var silentUpdatesBlock: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(Tr.t("Silent background auto-updates")).dui(14, weight: .semibold).foregroundStyle(BackplaneDesign.text)
            Toggle(isOn: Binding(get: { fleet?.silent.appEnabled ?? true }, set: { v in Task { await setSilent(["app": v]) } })) {
                VStack(alignment: .leading, spacing: 2) {
                    Text(Tr.t("Backplane silent auto-update")).dui(13, weight: .medium).foregroundStyle(BackplaneDesign.text)
                    Text(Tr.t("Stage updates quietly; restart only when idle (0 active turns).")).dui(11).foregroundStyle(BackplaneDesign.dim)
                }
            }.accessibilityIdentifier("settings.silent.app")
            Toggle(isOn: Binding(get: { fleet?.silent.providersEnabled ?? false }, set: { v in Task { await setSilent(["providers": v]) } })) {
                VStack(alignment: .leading, spacing: 2) {
                    Text(Tr.t("Providers silent auto-update")).dui(13, weight: .medium).foregroundStyle(BackplaneDesign.text)
                    Text(Tr.t("Silently update installed AI provider CLIs in the background when idle.")).dui(11).foregroundStyle(BackplaneDesign.dim)
                }
            }.accessibilityIdentifier("settings.silent.providers")
            if fleet?.silent.providersEnabled == true {
                Toggle(isOn: Binding(get: { fleet?.silent.peersEnabled ?? true }, set: { v in Task { await setSilent(["peers": v]) } })) {
                    Text(Tr.t("Include paired machines")).dui(13, weight: .medium).foregroundStyle(BackplaneDesign.text)
                }.accessibilityIdentifier("settings.silent.peers")
            }
            if let line = fleet?.silent.summaryLine, !line.isEmpty {
                Text(line).dui(11).foregroundStyle(BackplaneDesign.dim).fixedSize(horizontal: false, vertical: true).accessibilityIdentifier("settings.silent.log")
            }
        }
    }

    private func retryFailedFleet() async {
        optimistic = true
        defer { optimistic = false }
        if let r: DFleetStartReply = try? await client.call("fleet.update.start", ["retryFailed": true]) {
            fleet = r.state
        } else {
            await loadFleet()
        }
    }
}

// a picture of a message: this phone's copy when it has one, else fetched once from the hub (attachment.get) and kept
struct DataAttachmentImage: View {
    let client: DataClient
    let attachment: DAttachment
    @State private var decoded: DDecodedImage?
    @State private var data: Data?
    @State private var failed = false
    @State private var full = false
    var body: some View {
        Group {
            if let decoded {
                DPictureView(image: decoded.image, animated: decoded.animated, contentMode: .fit)
                    .frame(maxWidth: 220, maxHeight: 220).onTapGesture { full = true }.dImageMenu(decoded.image, data: data)
            }
            else if failed { Label(streamed(attachment.name), systemImage: "photo").font(.footnote).foregroundStyle(.secondary) }
            else { ProgressView().frame(width: 80, height: 80) }
        }
        .dPictureTask(attachment.id) {
            guard let d = await client.attachmentData(attachment.id),
                  let dec = await Task.detached(priority: .userInitiated, operation: { DDecodedImage.decode(d, maxPixelSize: 1400) }).value
            else { failed = true; return false }
            decoded = dec; data = d
            return true
        }
        .fullScreenCover(isPresented: $full) { if let decoded { DImageFull(image: decoded.image, data: data, animated: decoded.animated) { full = false } } }
        .accessibilityIdentifier("data.entry.image")
    }
}

// a picture this phone just sent, from its own copy until the hub has it: tap for the full size, long press to save or share
struct DataLocalImage: View {
    let data: Data
    @State private var decoded: DDecodedImage?
    @State private var full = false
    var body: some View {
        Group {
            if let decoded {
                DPictureView(image: decoded.image, animated: decoded.animated, contentMode: .fit)
                    .frame(maxWidth: 220, maxHeight: 220).onTapGesture { full = true }.dImageMenu(decoded.image, data: data)
                    .fullScreenCover(isPresented: $full) { DImageFull(image: decoded.image, data: data, animated: decoded.animated) { full = false } }
                    .accessibilityIdentifier("data.entry.image")
            } else if let u = UIImage(data: data) {
                Image(uiImage: u).resizable().scaledToFit().frame(maxWidth: 220, maxHeight: 220).onTapGesture { full = true }.dImageMenu(u, data: data)
                    .fullScreenCover(isPresented: $full) { DImageFull(image: u, data: data) { full = false } }
                    .accessibilityIdentifier("data.entry.image")
            }
        }
        .task(id: data) {
            if AnimatedImage.isGIF(data) {
                decoded = await Task.detached(priority: .userInitiated, operation: { DDecodedImage.decode(data, maxPixelSize: 1400) }).value
            }
        }
    }
}

/// The review bar (#1305): while the thread is read-only, why, and Allow edits; just after the person switched it off, Read-only again. As the Android app's ReviewBar.
struct DataReviewBar: View {
    let bar: DReviewBar
    let enabled: Bool
    let press: () -> Void
    var body: some View {
        HStack(spacing: 8) {
            Text(Tr.t(bar.text)).dmono(12).foregroundStyle(bar.on ? BackplaneDesign.text : BackplaneDesign.dim).frame(maxWidth: .infinity, alignment: .leading).accessibilityIdentifier("thread.review.text")
            Button(streamed(Tr.t(bar.button))) { press() }.buttonStyle(DButton(compact: true)).disabled(!enabled).accessibilityIdentifier("thread.review.button")
        }
        .padding(.horizontal, 10).padding(.vertical, 6).background(BackplaneDesign.panel, in: RoundedRectangle(cornerRadius: DRadius.card)).overlay(RoundedRectangle(cornerRadius: DRadius.card).strokeBorder(bar.on ? BackplaneDesign.warn : BackplaneDesign.line, lineWidth: 1))
        .padding(.horizontal, 12).padding(.vertical, 6).accessibilityElement(children: .contain).accessibilityIdentifier("thread.review")
    }
}

/// Proactive banner shown when the hub has zero AI providers configured or signed in.
struct DataNoProviderBanner: View {
    let client: DataClient
    var body: some View {
        if let n = client.noProvider {
            VStack(alignment: .leading, spacing: 6) {
                Text(Tr.t(n.head)).dmono(12, bold: true).foregroundStyle(BackplaneDesign.text).accessibilityIdentifier("provider.notice.head")
                if !n.text.isEmpty { Text(Tr.t(n.text)).dmono(11).foregroundStyle(BackplaneDesign.dim).accessibilityIdentifier("provider.notice.text") }
                Button(streamed(n.button.isEmpty ? Tr.t("Open Settings → Accounts") : Tr.t(n.button))) { client.openAccounts = true }
                    .buttonStyle(DButton(primary: true, compact: true)).accessibilityIdentifier("provider.notice.button")
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.horizontal, 10).padding(.vertical, 8).background(BackplaneDesign.panel, in: RoundedRectangle(cornerRadius: DRadius.card)).overlay(RoundedRectangle(cornerRadius: DRadius.card).strokeBorder(BackplaneDesign.warn, lineWidth: 1))
            .padding(.horizontal, 12).padding(.vertical, 6).accessibilityElement(children: .contain).accessibilityIdentifier("provider.notice")
        }
    }
}

/// A buy thread's Order card: the steps, the hub's line, the total and what it covers about customs, Re-quote when stale/unavailable, Cancel (with confirmation), and Buy now (the hub's link, opened in the browser). As the Android app's OrderCard.
struct DataOrderCard: View {
    @State private var folded = false
    @State private var confirmCancel = false
    let order: DOrder
    let canCancel: Bool
    let cancelling: Bool
    let onRequote: (String) -> Void
    let onCancel: () -> Void
    @Environment(\.openURL) private var openURL
    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 8) {
                Button { folded.toggle() } label: {
                    HStack {
                        Text(order.name.isEmpty ? Tr.t("Order").uppercased() : Tr.ios_order_named(name: order.name).uppercased()).dmono(12, bold: true).foregroundStyle(BackplaneDesign.text).lineLimit(1)
                        Spacer()
                        if folded && !order.total.isEmpty { Text(order.total).dmono(12, bold: true) }
                        Text(Tr.t(folded ? "Expand" : "Collapse")).dui(12).foregroundStyle(BackplaneDesign.accentText)
                    }.padding(.vertical, 5).contentShape(Rectangle())
                }.buttonStyle(.plain).accessibilityIdentifier("thread.order.fold")
                if !folded && canCancel && order.canCancelOrDismiss {
                    Button { if order.cancelNeedsConfirm { confirmCancel = true } else { onCancel() } } label: {
                        Text(Tr.t(order.cancellable ? "Cancel" : "Dismiss")).dui(12, weight: .medium)
                            .foregroundStyle(cancelling ? BackplaneDesign.faint : BackplaneDesign.dim)
                            .fixedSize().padding(.leading, 6).frame(minWidth: 44, minHeight: 28).dTapArea(height: 28)
                    }
                    .buttonStyle(.plain).disabled(cancelling)
                    .accessibilityIdentifier("thread.order.cancel")
                }
            }
            if !folded {
                ScrollView(.vertical) {
                    VStack(alignment: .leading, spacing: 6) {
                        ScrollView(.horizontal, showsIndicators: false) {
                            HStack(spacing: 6) {
                                ForEach(Array(order.steps.enumerated()), id: \.offset) { i, s in
                                    if i > 0 { Text("›").dmono(11).foregroundStyle(BackplaneDesign.faint) }
                                    switch s.mark {
                                    case "done": Text("✓ " + Tr.t(s.label)).dmono(11).foregroundStyle(BackplaneDesign.dim)
                                    case "on": Text(Tr.t(s.label)).dmono(11, bold: true).foregroundStyle(BackplaneDesign.accentText)
                                    default: Text(Tr.t(s.label)).dmono(11).foregroundStyle(BackplaneDesign.faint)
                                    }
                                }
                            }
                        }
                        Text(Tr.t(order.line)).dmono(12).foregroundStyle(order.stale && !order.waiting ? BackplaneDesign.warn : (order.waiting ? BackplaneDesign.dim : BackplaneDesign.text))
                        if !order.total.isEmpty { Text(Tr.t(order.total)).dmono(14, bold: true).foregroundStyle(BackplaneDesign.text) }
                        if !order.customs.isEmpty { Text(Tr.t(order.customs)).dmono(11).foregroundStyle(BackplaneDesign.dim) }
                        if order.leadDays > 0 { Text(Tr.order_lead_days(days: order.leadDays)).dmono(11).foregroundStyle(BackplaneDesign.dim).accessibilityIdentifier("thread.order.lead") }
                        if !order.estimateWarnings.isEmpty { Text(Tr.order_estimate_warnings(warnings: order.estimateWarnings)).dmono(11).foregroundStyle(BackplaneDesign.warn).fixedSize(horizontal: false, vertical: true).accessibilityIdentifier("thread.order.warnings") }
                        // every board's specs before Buy now (the hub's words: layers, finish in words, quantity, assembly)
                        ForEach(Array(order.specs.enumerated()), id: \.offset) { _, b in
                            VStack(alignment: .leading, spacing: 2) {
                                if !b.name.isEmpty { Text(b.name).dmono(12, bold: true).foregroundStyle(BackplaneDesign.text) }
                                ForEach(Array(b.rows.enumerated()), id: \.offset) { _, r in
                                    HStack(alignment: .top, spacing: 8) { Text(Tr.t(r.label)).dmono(11).foregroundStyle(BackplaneDesign.dim).frame(width: 120, alignment: .leading); Text(Tr.t(r.value)).dmono(11).foregroundStyle(BackplaneDesign.text) }
                                }
                            }.accessibilityIdentifier("thread.order.specs")
                        }
                        let acts = order.actions
                        if !acts.isEmpty {
                            ScrollView(.horizontal, showsIndicators: false) {
                                HStack(spacing: 8) {
                                    ForEach(Array(acts.enumerated()), id: \.offset) { _, a in
                                        switch a {
                                        case .requote(let primary):
                                            Button(Tr.t("Re-quote")) { onRequote(order.requotePrompt) }.buttonStyle(DButton(primary: primary)).accessibilityIdentifier("thread.order.requote")
                                        case .pay(let primary):
                                            if let u = order.payURL {
                                                Button(streamed(Tr.t(order.label.isEmpty ? "Buy now" : order.label))) { openURL(u) }.buttonStyle(DButton(primary: primary)).accessibilityIdentifier("thread.order.pay")
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }.frame(maxWidth: .infinity, alignment: .leading)
                }.frame(maxHeight: 220)
            }
        }
        .padding(10).frame(maxWidth: .infinity, alignment: .leading).background(BackplaneDesign.panel, in: RoundedRectangle(cornerRadius: DRadius.card)).overlay(RoundedRectangle(cornerRadius: DRadius.card).strokeBorder(BackplaneDesign.line, lineWidth: 1))
        .onChange(of: order) { _, next in folded = false; if !next.cancelNeedsConfirm { confirmCancel = false } }
        .confirmationDialog(Tr.t("Cancel this order?"), isPresented: $confirmCancel, titleVisibility: .visible) {
            Button(Tr.t("Cancel order"), role: .destructive) { onCancel() }
            Button(Tr.t("Keep order"), role: .cancel) {}
        } message: {
            Text(Tr.t("Clears this quote and stops any running order work."))
        }
        .padding(.horizontal, 12).padding(.vertical, 6).accessibilityElement(children: .contain).accessibilityIdentifier("thread.order") // a container: Buy now keeps its own identifier
    }
}

// A link from outside the app names the hub it would pair with; Cancel comes first.
struct AskPairView: View {
    let client: DataClient
    let link: String
    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text(Tr.t("Pair with this hub?")).font(.title2.weight(.semibold))
            Text(verbatim: streamed(Pairing.invitation(link)?.origin.absoluteString ?? Pairing.key(link) ?? "")).font(.system(.body, design: .monospaced))
            Text(Tr.t("A link opened this. Pair only with a hub you know.")).font(.footnote).foregroundStyle(.secondary)
            HStack(spacing: 8) {
                Button(Tr.t("Cancel")) { client.askLink = nil }.buttonStyle(PairActionStyle()).accessibilityIdentifier("pair.ask.cancel")
                Button(Tr.t("Pair")) { client.askLink = nil; client.pair(link) }.buttonStyle(.bordered).buttonBorderShape(.roundedRectangle(radius: DRadius.control)).accessibilityIdentifier("pair.ask.yes")
            }
        }
        .padding(24).frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .leading).background(BackplaneDesign.background)
        #if DEBUG
        .task { // the simulator's answer, with no taps
            switch ProcessInfo.processInfo.environment["BACKPLANE_ASK"] {
            case "cancel": try? await Task.sleep(for: .seconds(3)); client.askLink = nil
            case "yes": try? await Task.sleep(for: .seconds(3)); client.askLink = nil; client.pair(link)
            default: break
            }
        }
        #endif
    }
}

/// A machine's word with " · away" when it does not answer (the hub's `away`), in the language on show.
func dAway(_ label: String, _ away: Bool) -> String { away ? Tr.ios_machine_away(label: label) : label }

/// Infinite context: the thread's memory line in the usage sheet, in the hub's words (`thread.memory`).
struct MemoryBar: View {
    let m: DMemory
    var body: some View {
        HStack(spacing: 8) {
            GeometryReader { g in
                ZStack(alignment: .leading) {
                    Rectangle().fill(BackplaneDesign.line)
                    Rectangle().fill(m.state == "held" ? BackplaneDesign.warn : m.state == "caught" ? BackplaneDesign.ok : BackplaneDesign.accent).frame(width: max(m.fill > 0 ? 2 : 0, g.size.width * m.fill))
                }
            }.frame(width: 48, height: 4)
            Text(Tr.t(m.line)).dmono(11).foregroundStyle(BackplaneDesign.dim).lineLimit(1)
            Text(Tr.t(m.status)).dmono(11).foregroundStyle(m.state == "held" ? BackplaneDesign.warn : BackplaneDesign.faint).lineLimit(1)
        }.accessibilityElement(children: .combine).accessibilityIdentifier("data.thread.memory")
    }
}

private struct DThreadContext: View {
    struct Snapshot: Decodable {
        struct Instruction: Decodable { let path: String; let bytes: Int; let estimated_tokens: Int; let status: String; let preview: String; let note: String }
        struct Skill: Decodable { let name: String; let description: String; let scope: String; let status: String; let path: String; let source: String; let provider: String; let model: String }
        struct Server: Decodable { let name: String; let command: String; let args: [String]; let url: String; let cwd: String; let status: String }
        struct Config: Decodable { let path: String; let sha256: String; let state: String; let error: String; let servers: [Server] }
        struct Sections: Decodable { let base: String; let instructions: String; let skills: String }
        let cwd: String
        let instructions: [Instruction]
        let skills: [Skill]
        let mcp: [Config]
        let sections: Sections
        let prompt: String
    }

    let client: DataClient
    let thread: String
    @Environment(\.dismiss) private var dismiss
    @State private var data: Snapshot?
    @State private var selected = 0
    @State private var busy = false
    @State private var problem = ""

    var body: some View {
        NavigationStack {
            VStack(spacing: 0) {
                Picker(Tr.t("Context & Prompt"), selection: $selected) {
                    Text(Tr.t("Instructions")).tag(0)
                    Text(Tr.t("Prompt")).tag(1)
                    Text(Tr.t("Skills")).tag(2)
                    Text(Tr.t("MCPs")).tag(3)
                }
                .pickerStyle(.segmented)
                .padding()
                if busy { ProgressView().padding(.bottom, 8) }
                if !problem.isEmpty { Text(problem).foregroundStyle(.red).padding() }
                if let data {
                    List {
                        switch selected {
                        case 0:
                            if data.instructions.isEmpty { Text(Tr.t("No project instructions found.")) }
                            ForEach(data.instructions, id: \.path) { item in
                                DisclosureGroup {
                                    code(item.preview)
                                    if !item.note.isEmpty { Text(item.note).font(.caption).foregroundStyle(.secondary) }
                                } label: {
                                    VStack(alignment: .leading, spacing: 4) {
                                        summary(URL(fileURLWithPath: item.path).lastPathComponent, item.status)
                                        Text(item.path).font(.caption).foregroundStyle(.secondary)
                                        Text(Tr.thread_context_size(bytes: String(item.bytes), tokens: String(item.estimated_tokens))).font(.caption2).foregroundStyle(.secondary)
                                    }
                                }
                            }
                        case 1:
                            Text(Tr.t("Backplane’s launch prompt. Native files are loaded by the provider.")).foregroundStyle(.secondary)
                            Button(Tr.t("Copy prompt"), systemImage: "doc.on.doc") { UIPasteboard.general.string = data.prompt }
                            promptSection("Backplane", data.sections.base)
                            promptSection("Injected project instructions", data.sections.instructions)
                            promptSection("Available skills index", data.sections.skills)
                        case 2:
                            ForEach(["Project", "User", "Bundled"], id: \.self) { scope in
                                let items = data.skills.filter { $0.scope == scope }
                                if !items.isEmpty {
                                    Section(Tr.t(scope)) {
                                        ForEach(items, id: \.path) { item in
                                            VStack(alignment: .leading, spacing: 5) {
                                                summary(item.name, item.status)
                                                Text(item.description).font(.subheadline)
                                                Text([item.source, item.provider, item.model].filter { !$0.isEmpty }.joined(separator: " · ")).font(.caption).foregroundStyle(.secondary)
                                                Text(item.path).font(.caption2).foregroundStyle(.secondary).textSelection(.enabled)
                                            }
                                        }
                                    }
                                }
                            }
                        default:
                            if data.mcp.isEmpty { Text(Tr.t("No project MCP configurations found.")) }
                            ForEach(data.mcp, id: \.path) { config in
                                Section {
                                    ForEach(config.servers, id: \.name) { server in
                                        VStack(alignment: .leading, spacing: 6) {
                                            summary(server.name, server.status)
                                            code(server.url.isEmpty ? ([server.command] + server.args).map { String(reflecting: $0) }.joined(separator: " ") : server.url)
                                            if !server.cwd.isEmpty { Text(server.cwd).font(.caption2).foregroundStyle(.secondary) }
                                        }
                                    }
                                    if !config.error.isEmpty { Text(config.error).font(.caption).foregroundStyle(.red) }
                                    if let action = action(for: config.state) {
                                        Button(streamed(Tr.t(action.label))) { Task { await load(action: action.id, config: config) } }.disabled(busy)
                                    }
                                } header: {
                                    Text(config.path).textCase(nil)
                                }
                            }
                        }
                    }
                    .listStyle(.insetGrouped)
                } else { Spacer() }
            }
            .navigationTitle(Tr.t("Context & Prompt"))
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button(Tr.t("Close")) { dismiss() } }
                ToolbarItem(placement: .primaryAction) { Button { Task { await load() } } label: { Image(systemName: "arrow.clockwise") }.accessibilityLabel(Tr.t("Refresh")).disabled(busy) }
            }
            .task { await load() }
        }
    }

    private func summary(_ title: String, _ status: String) -> some View {
        HStack(alignment: .firstTextBaseline) {
            Text(title).font(.subheadline.weight(.semibold))
            Spacer(minLength: 8)
            Text(Tr.t(status)).font(.caption.weight(.medium))
                .foregroundStyle(status == "Native" || status == "Enabled" ? BackplaneDesign.accent : Color(uiColor: .secondaryLabel))
        }
    }

    private func code(_ text: String) -> some View {
        Text(verbatim: streamed(text)).font(.system(.caption, design: .monospaced)).textSelection(.enabled)
    }

    @ViewBuilder private func promptSection(_ label: String, _ text: String) -> some View {
        if !text.isEmpty { Section(Tr.t(label)) { code(text) } }
    }

    private func action(for state: String) -> (id: String, label: String)? {
        switch state {
        case "Untrusted": ("trust", "Trust and enable")
        case "Enabled": ("disable", "Disable")
        case "Disabled": ("enable", "Enable")
        default: nil
        }
    }

    @MainActor private func load(action: String? = nil, config: Snapshot.Config? = nil) async {
        guard !busy else { return }
        busy = true
        problem = ""
        defer { busy = false }
        do {
            if let action, let config {
                data = try await client.call("thread.context.mcp", ["thread": thread, "action": action, "path": config.path, "sha256": config.sha256])
            } else { data = try await client.call("thread.context", ["thread": thread]) }
        } catch { problem = error.localizedDescription }
    }
}

/// A file sent with a message, or waiting in the composer (with its × to drop it): a document mark and its name.
struct DataFileChip: View {
    let name: String
    var remove: (() -> Void)? = nil
    var body: some View {
        HStack(spacing: 6) {
            Image(systemName: "doc").font(.system(size: 13)).foregroundStyle(BackplaneDesign.dim)
            Text(verbatim: streamed(name)).dmono(12).foregroundStyle(BackplaneDesign.text).lineLimit(1).truncationMode(.middle).frame(maxWidth: 220, alignment: .leading)
            if let remove { Button(action: remove) { Image(systemName: "xmark").font(.system(size: 10, weight: .bold)).foregroundStyle(BackplaneDesign.dim).frame(width: 44, height: 32).dTapArea(height: 32) }.buttonStyle(.plain).accessibilityLabel(Tr.t("Remove")) }
        }.padding(.leading, 8).padding(.trailing, remove == nil ? 10 : 2).frame(minHeight: 32)
        .background(BackplaneDesign.raised, in: RoundedRectangle(cornerRadius: DRadius.control)).overlay(RoundedRectangle(cornerRadius: DRadius.control).strokeBorder(BackplaneDesign.line, lineWidth: 1))
    }
}

/// The pictures waiting to go with a message (a thread's composer, New thread): a thumbnail each with its × to drop it.
struct DataPendingPics: View {
    @State private var preview: Int?
    @Binding var pending: [Data]
    var body: some View {
        if !pending.isEmpty {
            GeometryReader { bounds in
                let cap: CGFloat = pending.count == 3 ? max(96, min(158, (bounds.size.width - 39) / 3)) : 158
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 10) {
                        ForEach(Array(pending.enumerated()), id: \.offset) { i, d in
                            ZStack(alignment: .topTrailing) {
                                if let u = UIImage(data: d) {
                                    Image(uiImage: u).resizable().scaledToFill()
                                        .frame(width: min(cap, max(96, 76 * u.size.width / max(1, u.size.height))), height: 76)
                                        .clipShape(RoundedRectangle(cornerRadius: DRadius.control))
                                        .overlay(RoundedRectangle(cornerRadius: DRadius.control).strokeBorder(BackplaneDesign.line, lineWidth: 1))
                                        .contentShape(Rectangle())
                                        .onTapGesture { preview = i }
                                        .accessibilityLabel(Tr.k("editor.preview"))
                                        .accessibilityIdentifier("data.pending.image.\(i)")
                                        .overlay(alignment: .topLeading) {
                                            Text(verbatim: String(i + 1)).dmono(11).foregroundStyle(.black)
                                                .frame(width: 19, height: 19).background(BackplaneDesign.accent, in: Circle())
                                                .padding(5).allowsHitTesting(false)
                                        }
                                }
                                Button { pending.remove(at: i) } label: {
                                    Image(systemName: "xmark")
                                        .font(.system(size: 10, weight: .bold))
                                        .foregroundStyle(.white)
                                        .frame(width: 22, height: 22)
                                        .background(Color.black.opacity(0.68), in: Circle())
                                        .frame(width: 44, height: 44, alignment: .topTrailing)
                                        .contentShape(Rectangle())
                                }
                                .buttonStyle(.plain)
                                .offset(x: 6, y: -6)
                                .accessibilityLabel(Tr.t("Remove picture"))
                            }
                            .padding(.top, 6).padding(.trailing, 6)
                        }
                    }
                }.accessibilityIdentifier("data.pending.images")
            }.frame(height: 84)
            .fullScreenCover(isPresented: Binding(get: { preview != nil }, set: { if !$0 { preview = nil } })) {
                if let i = preview, pending.indices.contains(i), let u = UIImage(data: pending[i]) {
                    DImageFull(image: u, data: pending[i], reserveControls: true) { preview = nil }
                        .id(i)
                        .overlay(alignment: .topLeading) { galleryControls(i, u) }
                }
            }
        }
    }

    private func galleryControls(_ index: Int, _ image: UIImage) -> some View {
        let size = ByteCountFormatter.string(fromByteCount: Int64(pending[index].count), countStyle: .file)
        let dims = "\(Int(image.size.width * image.scale))×\(Int(image.size.height * image.scale))"
        return HStack(spacing: 0) {
            if pending.count > 1 {
                Button { preview = (index + pending.count - 1) % pending.count } label: {
                    Image(systemName: "chevron.left").frame(width: 44, height: 44)
                }.accessibilityIdentifier("data.pending.previous")
                Text(verbatim: "\(index + 1) / \(pending.count)").dmono(12)
                Button { preview = (index + 1) % pending.count } label: {
                    Image(systemName: "chevron.right").frame(width: 44, height: 44)
                }.accessibilityIdentifier("data.pending.next")
            }
            Text(verbatim: dims + " · " + size).dmono(12).lineLimit(1).minimumScaleFactor(0.75)
        }.foregroundStyle(.white).frame(height: 60).padding(.leading, 8).padding(.trailing, 60)
    }
}

#if DEBUG && targetEnvironment(simulator)
/// XCTest waits for scrolling to stop before injecting its next touch. Activate the
/// actual Latest button while its list is still decelerating, on the main actor.
private struct FlingActivation: PrimitiveButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        Button(configuration).buttonStyle(.plain)
            .task { @MainActor in
                guard let position = DataClient.shared.gatePosition else { return }
                while !Task.isCancelled {
                    if position.isDecelerating {
                        configuration.trigger()
                        return
                    }
                    try? await Task.sleep(for: .milliseconds(16))
                }
            }
    }
}
#endif

/// A sibling of the viewport, so the last row remains fully readable.
struct ChatDock<Row: Identifiable>: ViewModifier where Row.ID == String {
    let atEnd: Bool
    let items: [Row]
    private var tail: String? { items.last?.id }
    let tag: String
    /// Over the last rows instead of under them: a short view keeps its height for what is read.
    var floats = false
    let jump: () -> Void
    @State private var unread = 0

    private var latest: some View {
        Button(action: jump) {
            HStack(spacing: 6) {
                Image(systemName: "arrow.down")
                Text(unread > 0 ? Tr.native_thread_new(n: String(unread)) : Tr.k("native.thread.latest"))
            }
            .font(.system(size: 13, weight: .medium))
            .foregroundStyle(unread > 0 ? BackplaneDesign.accent : BackplaneDesign.text)
            .padding(.horizontal, 14).frame(minHeight: 34)
            .background(BackplaneDesign.raised, in: Capsule())
            .overlay(Capsule().strokeBorder(unread > 0 ? BackplaneDesign.accent : BackplaneDesign.line, lineWidth: 1))
            .frame(minHeight: 44).contentShape(Rectangle())
        }
        #if DEBUG && targetEnvironment(simulator)
        .buttonStyle(FlingActivation())
        #else
        .buttonStyle(.plain)
        #endif
        .accessibilityLabel(Tr.t("Jump to the end"))
        .accessibilityValue(unread > 0 ? String(unread) : "")
        .accessibilityIdentifier("data.\(tag).bottom")
        .transition(.opacity)
    }

    func body(content: Content) -> some View {
        VStack(spacing: 0) {
            content.overlay(alignment: .bottomTrailing) { if floats, !atEnd, tail != nil { latest.padding(.trailing, 12) } }
            if !floats, !atEnd, tail != nil { latest }
        }
        .onChange(of: tail) { old, _ in
            unread = ThreadScrollLogic.unread(unread, old: old, rows: items, atEnd: atEnd)
        }
        .onChange(of: atEnd) { _, end in if end { unread = 0 } }
    }
}

/// Rooms and steps use the thread's geometry probe and settling policy,
/// including late changes to the height of images and the software keyboard.
struct ChatFeed<Row: Identifiable, Rows: View>: View where Row.ID == String {
    let items: [Row]
    private var tail: String? { items.last?.id }
    let tag: String
    @ViewBuilder let rows: () -> Rows
    @State private var position = DPrependPosition()
    @State private var atEnd = true
    @State private var scrolling = false

    var body: some View {
        ScrollViewReader { proxy in
            ScrollView {
                VStack(spacing: 0) {
                    rows()
                    Color.clear.frame(height: 1).id("chat.end")
                }
                .background(DPrependProbe(position: position))
            }
            .modifier(DStick(position: position, atEnd: $atEnd, userScrolling: $scrolling))
            .scrollBounceBehavior(.always, axes: .vertical) // Allow a pull even in an empty room.
            .scrollDismissesKeyboard(.interactively)
            .onChange(of: tail, initial: true) { _, _ in
                if ThreadScrollLogic.shouldAutoScrollToBottom(atEnd: atEnd, userScrolling: scrolling, restoringAnchor: false) {
                    position.wantEnd()
                    proxy.scrollTo("chat.end", anchor: .bottom)
                }
            }
            .modifier(ChatDock(atEnd: atEnd, items: items, tag: tag) {
                if position.jumpToLatest(fallback: { proxy.scrollTo("chat.end", anchor: .bottom) }) { atEnd = true }
            })
        }
    }
}
