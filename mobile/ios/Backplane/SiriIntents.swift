import AppIntents
import SwiftUI
import WidgetKit

// Siri, Shortcuts, Spotlight and the Action button. Each answers in words and with a small picture, without opening the app when it need not. Under Streamer Mode the hub
// itself sends no names, so there is none here to say.

struct ProjectEntity: AppEntity {
    static var typeDisplayRepresentation: TypeDisplayRepresentation { "Project" }
    static var defaultQuery = ProjectQuery()
    var id: String   // "<hub>|<project>"
    var title: String
    var place: String
    var displayRepresentation: DisplayRepresentation { DisplayRepresentation(title: "\(title)", subtitle: "\(place)", image: .init(systemName: "folder.fill")) }
}
struct ProjectQuery: EntityStringQuery {
    private func all() async -> [ProjectEntity] { await SurfaceHubs.overview().projects.map { ProjectEntity(id: $0.hub + "|" + $0.project.id, title: $0.project.title, place: $0.hubName) } }
    /// One whose hub is away keeps its place, or a Focus set to it would lose it.
    func entities(for ids: [String]) async throws -> [ProjectEntity] { let all = await all(); return ids.map { id in all.first { $0.id == id } ?? ProjectEntity(id: id, title: Tr.k("surface.project.away"), place: "") } }
    func entities(matching s: String) async throws -> [ProjectEntity] { await all().filter { $0.title.localizedCaseInsensitiveContains(s) } }
    func suggestedEntities() async throws -> [ProjectEntity] { await all() }
}
struct ThreadEntity: AppEntity {
    static var typeDisplayRepresentation: TypeDisplayRepresentation { "Thread" }
    static var defaultQuery = ThreadQuery()
    var id: String   // "<hub>|<thread>"
    var title: String
    var place: String
    var running: Bool
    var hub: String { WidgetEntity.parts(id).hub }
    var thread: String { WidgetEntity.parts(id).widget }
    var displayRepresentation: DisplayRepresentation { DisplayRepresentation(title: "\(title)", subtitle: "\(place)", image: .init(systemName: running ? "gearshape.2.fill" : "bubble.left.fill")) }
    init(hub: String, hubName: String, row: Glance.Row) { id = hub + "|" + row.thread; title = row.title; place = row.owner.isEmpty ? hubName : row.owner; running = row.running }
}
@available(iOS 18.0, *) extension ThreadEntity: IndexedEntity {}
struct ThreadQuery: EntityStringQuery {
    static func all(_ o: Overview) -> [ThreadEntity] { (o.threads + o.recent).map { ThreadEntity(hub: $0.hub, hubName: $0.hubName, row: $0.row) } }
    func entities(for ids: [String]) async throws -> [ThreadEntity] { Self.all(await SurfaceHubs.overview()).filter { ids.contains($0.id) } }
    func entities(matching s: String) async throws -> [ThreadEntity] { Self.all(await SurfaceHubs.overview()).filter { $0.title.localizedCaseInsensitiveContains(s) } }
    func suggestedEntities() async throws -> [ThreadEntity] { Self.all(await SurfaceHubs.overview()) }
}
/// Only what runs now: for Stop.
struct RunningQuery: EntityStringQuery {
    private func all() async -> [ThreadEntity] { ThreadQuery.all(await SurfaceHubs.overview()).filter(\.running) }
    func entities(for ids: [String]) async throws -> [ThreadEntity] { await all().filter { ids.contains($0.id) } }
    func entities(matching s: String) async throws -> [ThreadEntity] { await all().filter { $0.title.localizedCaseInsensitiveContains(s) } }
    func suggestedEntities() async throws -> [ThreadEntity] { await all() }
}
struct BotEntity: AppEntity {
    static var typeDisplayRepresentation: TypeDisplayRepresentation { "Bot" }
    static var defaultQuery = BotQuery()
    var id: String   // "<hub>|<thread>"
    var name: String
    var place: String
    var displayRepresentation: DisplayRepresentation { DisplayRepresentation(title: "\(name)", subtitle: "\(place)", image: .init(systemName: "sparkles")) }
}
struct BotQuery: EntityStringQuery {
    /// Each hub's Bub, and every bot with a chat among what is running or recent.
    private func all() async -> [BotEntity] {
        var out: [BotEntity] = [], seen = Set<String>()
        for h in await SurfaceHubs.overview().hubs {
            if let b = h.glance.bub, !b.thread.isEmpty, seen.insert(h.key + b.name).inserted { out.append(BotEntity(id: h.key + "|" + b.thread, name: b.name, place: h.name)) }
            for r in h.glance.threads + h.glance.recent where !r.bot.isEmpty && seen.insert(h.key + r.bot).inserted { out.append(BotEntity(id: h.key + "|" + r.thread, name: r.bot, place: h.name)) }
        }
        return out
    }
    func entities(for ids: [String]) async throws -> [BotEntity] { await all().filter { ids.contains($0.id) } }
    func entities(matching s: String) async throws -> [BotEntity] { await all().filter { $0.name.localizedCaseInsensitiveContains(s) } }
    func suggestedEntities() async throws -> [BotEntity] { await all() }
}
struct ApprovalEntity: AppEntity {
    static var typeDisplayRepresentation: TypeDisplayRepresentation { "Request" }
    static var defaultQuery = ApprovalQuery()
    var id: String   // "<hub>|<request>"
    var title: String
    var detail: String
    var displayRepresentation: DisplayRepresentation { DisplayRepresentation(title: "\(title)", subtitle: "\(detail)", image: .init(systemName: "hand.raised.fill")) }
}
struct ApprovalQuery: EntityQuery {
    private func all() async -> [ApprovalEntity] { await SurfaceHubs.overview().asks.map { ApprovalEntity(id: $0.id, title: $0.ask.title, detail: $0.ask.quick ?? $0.ask.text) } }
    func entities(for ids: [String]) async throws -> [ApprovalEntity] { await all().filter { ids.contains($0.id) } }
    func suggestedEntities() async throws -> [ApprovalEntity] { await all() }
}

// MARK: what is asked

struct AskIntent: AppIntent {
    static var title: LocalizedStringResource = "Ask Bub"
    static var description = IntentDescription("Sends a message to Bub, a bot or a thread and reads the answer back.")
    @Parameter(title: "Message", requestValueDialog: "What should I ask?") var prompt: String
    @Parameter(title: "Bot") var bot: BotEntity?
    @Parameter(title: "Thread") var thread: ThreadEntity?
    static var parameterSummary: some ParameterSummary { Summary("Ask \(\.$prompt)") { \.$bot; \.$thread } }
    @MainActor func perform() async throws -> some IntentResult & ProvidesDialog & ShowsSnippetView & ReturnsValue<String> {
        func out(_ text: String, _ s: AskSnippet) -> some IntentResult & ProvidesDialog & ShowsSnippetView & ReturnsValue<String> { .result(value: text, dialog: "\(Briefing.spoken(text, max: 350))", view: s) }
        let o = await SurfaceHubs.overview()
        guard !o.hubs.isEmpty else { let t = Tr.k("surface.unpaired"); return out(t, AskSnippet(you: prompt, them: t, state: .failed)) }
        let picked = (bot?.id ?? thread?.id).map(WidgetEntity.parts)
        let to = picked.map { p in (hub: p.hub, thread: p.widget, name: bot?.name ?? thread?.title ?? "") } ?? TalkTarget(SurfaceVault.share.talk).resolve(o, preferred: SurfaceVault.share.current)
        guard let to else { let t = Tr.k(o.offline ? "surface.offline" : "surface.talk.nobody"); return out(t, AskSnippet(you: prompt, them: t, state: .failed)) }
        let hidden = o.streamer, name = hidden ? "" : to.name, id = UUID().uuidString
        do { try await SurfaceHubs.send(to.hub, thread: to.thread, prompt, id: id) } catch { let t = SurfaceError.text(error); return out(t, AskSnippet(you: prompt, them: t, name: name, state: .failed)) }
        // Siri waits about half a minute for an intent: what is not answered by then goes on, and the thread tells
        let until = Date.now.addingTimeInterval(22)
        var said = ""
        while Date.now < until {
            try? await Task.sleep(for: .seconds(1.2))
            guard let a = try? await SurfaceHubs.answer(to.hub, thread: to.thread, to: id) else { continue }
            said = a.text
            if a.done { return hidden ? out(Tr.k("surface.siri.hidden"), AskSnippet(you: "", them: Tr.k("surface.siri.hidden"), state: .done)) : out(said, AskSnippet(you: prompt, them: said, name: name, state: .done)) }
        }
        return out(Tr.k("surface.siri.working"), AskSnippet(you: hidden ? "" : prompt, them: hidden ? "" : said, name: name, state: .working))
    }
}
struct StatusIntent: AppIntent {
    static var title: LocalizedStringResource = "Check agent status"
    static var description = IntentDescription("Says what is running and what waits for you, on every paired hub.")
    @MainActor func perform() async throws -> some IntentResult & ProvidesDialog & ShowsSnippetView {
        let o = await SurfaceHubs.focused()
        return .result(dialog: "\(Briefing.status(o))", view: StatusSnippet(overview: o))
    }
}
struct NeedsMeIntent: AppIntent {
    static var title: LocalizedStringResource = "What needs me"
    static var description = IntentDescription("Reads the requests waiting for you.")
    @MainActor func perform() async throws -> some IntentResult & ProvidesDialog & ShowsSnippetView {
        let o = await SurfaceHubs.focused()
        let words = o.hubs.isEmpty ? Tr.k("surface.unpaired") : o.offline ? Tr.k("surface.offline") : o.asks.isEmpty ? Tr.k("surface.needs.none")
            : ([Tr.surface_brief_waiting(n: o.pendingCount)] + o.asks.prefix(3).map { Briefing.ask($0.ask, streamer: o.streamer) }).joined(separator: " ")
        return .result(dialog: "\(words)", view: NeedsSnippet(overview: o))
    }
}
/// A yes is asked twice, with the whole request read out, and only for what the hub lets one press allow. A risky one is opened in the app and answered there.
struct ApproveIntent: AppIntent {
    static var title: LocalizedStringResource = "Approve request"
    static var description = IntentDescription("Approves a request after you confirm it. Risky requests open in the app.")
    static var authenticationPolicy: IntentAuthenticationPolicy { .requiresLocalDeviceAuthentication }
    @Parameter(title: "Request") var request: ApprovalEntity?
    @MainActor func perform() async throws -> some IntentResult & ProvidesDialog & ShowsSnippetView {
        let o = await SurfaceHubs.overview()
        guard let a = request.map({ r in o.asks.first { $0.id == r.id } }) ?? o.asks.first else { return .result(dialog: "\(Tr.k(o.offline ? "surface.offline" : "surface.needs.none"))", view: NeedsSnippet(overview: o)) }
        guard a.ask.oneTap else { return .result(dialog: "\(Briefing.ask(a.ask, streamer: o.streamer) + " " + Tr.k("surface.siri.review"))", view: NeedsSnippet(overview: Overview(hubs: o.hubs), only: a.id)) }
        try await requestConfirmation(result: .result(dialog: "\(Briefing.ask(a.ask, streamer: o.streamer) + " " + Tr.k("surface.siri.sure"))", view: NeedsSnippet(overview: o, only: a.id, buttons: false)))
        do { try await SurfaceHubs.answer(a.hub, thread: a.ask.thread, ask: a.ask.id, "accept", quick: a.ask.quick) } catch { return .result(dialog: "\(SurfaceError.text(error))", view: NeedsSnippet(overview: o, only: a.id)) }
        WidgetCenter.shared.reloadAllTimelines()
        return .result(dialog: "\(Tr.k("surface.allowed"))", view: NeedsSnippet(overview: await SurfaceHubs.focused()))
    }
}
struct DenyIntent: AppIntent {
    static var title: LocalizedStringResource = "Deny request"
    static var description = IntentDescription("Denies a request waiting for you.")
    static var authenticationPolicy: IntentAuthenticationPolicy { .requiresLocalDeviceAuthentication }
    @Parameter(title: "Request") var request: ApprovalEntity?
    @MainActor func perform() async throws -> some IntentResult & ProvidesDialog & ShowsSnippetView {
        let o = await SurfaceHubs.overview(), asks = o.asks.filter { $0.ask.approval }
        guard let a = request.map({ r in asks.first { $0.id == r.id } }) ?? asks.first else { return .result(dialog: "\(Tr.k(o.offline ? "surface.offline" : "surface.needs.none"))", view: NeedsSnippet(overview: o)) }
        if request == nil { try await requestConfirmation(result: .result(dialog: "\(Briefing.ask(a.ask, streamer: o.streamer) + " " + Tr.k("surface.siri.deny"))", view: NeedsSnippet(overview: o, only: a.id, buttons: false))) }
        do { try await SurfaceHubs.answer(a.hub, thread: a.ask.thread, ask: a.ask.id, "decline", quick: a.ask.quick) } catch { return .result(dialog: "\(SurfaceError.text(error))", view: NeedsSnippet(overview: o, only: a.id)) }
        WidgetCenter.shared.reloadAllTimelines()
        return .result(dialog: "\(Tr.k("surface.denied"))", view: NeedsSnippet(overview: await SurfaceHubs.focused()))
    }
}
struct StopIntent: AppIntent {
    static var title: LocalizedStringResource = "Stop running agent"
    static var description = IntentDescription("Interrupts a running thread.")
    static var authenticationPolicy: IntentAuthenticationPolicy { .requiresLocalDeviceAuthentication }
    @Parameter(title: "Thread", query: RunningQuery()) var thread: ThreadEntity?
    @MainActor func perform() async throws -> some IntentResult & ProvidesDialog & ShowsSnippetView {
        let o = await SurfaceHubs.overview(), running = ThreadQuery.all(o).filter(\.running)
        guard !running.isEmpty else { return .result(dialog: "\(Tr.k(o.offline ? "surface.offline" : "surface.threads.none"))", view: StatusSnippet(overview: o)) }
        let t: ThreadEntity
        if let thread { t = thread } else if running.count == 1 { t = running[0] } else { t = try await $thread.requestDisambiguation(among: running, dialog: "\(Tr.k("surface.siri.which"))") }
        do { try await SurfaceHubs.stop(t.hub, thread: t.thread) } catch { return .result(dialog: "\(SurfaceError.text(error))", view: StatusSnippet(overview: o)) }
        WidgetCenter.shared.reloadAllTimelines()
        return .result(dialog: "\(Tr.k("surface.stopped"))", view: StatusSnippet(overview: await SurfaceHubs.focused()))
    }
}
struct OpenThreadIntent: AppIntent, OpenIntent {
    static var title: LocalizedStringResource = "Open thread"
    @Parameter(title: "Thread") var target: ThreadEntity
    @MainActor func perform() async throws -> some IntentResult { SurfaceRouter.go(.open(SurfaceRoute.thread(target.hub, target.thread).absoluteString)); return .result() }
}
struct MakeWidgetIntent: AppIntent {
    static var title: LocalizedStringResource = "Create widget"
    static var description = IntentDescription("Asks Bub to make a personal widget from your words.")
    @Parameter(title: "What it shows", requestValueDialog: "What should the widget show?") var what: String
    @MainActor func perform() async throws -> some IntentResult & ProvidesDialog {
        let o = await SurfaceHubs.overview()
        guard let to = TalkTarget.bub.resolve(o, preferred: SurfaceVault.share.current) else { return .result(dialog: "\(Tr.k(o.hubs.isEmpty ? "surface.unpaired" : "surface.talk.nobody"))") }
        do { try await SurfaceHubs.send(to.hub, thread: to.thread, WidgetAsk.make(what)) } catch { return .result(dialog: "\(SurfaceError.text(error))") }
        return .result(dialog: "\(Tr.k("surface.studio.asked"))")
    }
}
struct RefreshWidgetIntent: AppIntent {
    static var title: LocalizedStringResource = "Refresh widget"
    static var description = IntentDescription("Asks a personal widget's maker for fresh data and draws every widget again.")
    static var authenticationPolicy: IntentAuthenticationPolicy { .requiresLocalDeviceAuthentication }
    @Parameter(title: "Widget") var widget: WidgetEntity
    @MainActor func perform() async throws -> some IntentResult & ProvidesDialog {
        let p = WidgetEntity.parts(widget.id)
        _ = try await WidgetSend(p.hub, p.widget, ["do": .string("refresh")]).perform()
        return .result(dialog: "\(SurfaceNote.of(p.widget, hub: p.hub)?.text ?? Tr.k("surface.widget.fresh"))")
    }
}

struct BackplaneShortcuts: AppShortcutsProvider {
    static var shortcutTileColor: ShortcutTileColor { .blue }
    static var appShortcuts: [AppShortcut] {
        AppShortcut(intent: TalkIntent(), phrases: ["Talk to \(.applicationName)", "Talk with \(.applicationName)"], shortTitle: "Talk", systemImageName: "mic.fill")
        AppShortcut(intent: AskIntent(), phrases: ["Ask \(.applicationName)", "Ask Bub in \(.applicationName)", "Ask \(\.$bot) in \(.applicationName)"], shortTitle: "Ask Bub", systemImageName: "sparkles")
        AppShortcut(intent: StatusIntent(), phrases: ["\(.applicationName) status", "Check \(.applicationName)", "What is running in \(.applicationName)"], shortTitle: "Status", systemImageName: "gearshape.2.fill")
        AppShortcut(intent: NeedsMeIntent(), phrases: ["What needs me in \(.applicationName)", "Pending requests in \(.applicationName)"], shortTitle: "Needs you", systemImageName: "hand.raised.fill")
        AppShortcut(intent: ApproveIntent(), phrases: ["Approve in \(.applicationName)", "Approve the request in \(.applicationName)"], shortTitle: "Approve", systemImageName: "checkmark.circle.fill")
        AppShortcut(intent: DenyIntent(), phrases: ["Deny in \(.applicationName)", "Deny the request in \(.applicationName)"], shortTitle: "Deny", systemImageName: "xmark.circle.fill")
        AppShortcut(intent: StopIntent(), phrases: ["Stop \(.applicationName)", "Stop \(\.$thread) in \(.applicationName)", "Stop the agent in \(.applicationName)"], shortTitle: "Stop", systemImageName: "stop.fill")
        AppShortcut(intent: MakeWidgetIntent(), phrases: ["Create a widget in \(.applicationName)", "Make a \(.applicationName) widget"], shortTitle: "Create widget", systemImageName: "wand.and.stars")
        AppShortcut(intent: RefreshWidgetIntent(), phrases: ["Refresh \(\.$widget) in \(.applicationName)", "Refresh my \(.applicationName) widget"], shortTitle: "Refresh widget", systemImageName: "arrow.clockwise")
    }
}

// MARK: the pictures beside the words

struct AskSnippet: View {
    enum State { case done, working, failed }
    var you: String, them: String
    var name = ""
    let state: State
    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 6) {
                Image(systemName: state == .failed ? "exclamationmark.triangle.fill" : "sparkles").foregroundStyle(state == .failed ? .orange : .blue)
                Text(verbatim: name.isEmpty ? "Backplane" : name).font(.subheadline.bold()); Spacer()
                if state == .working { ProgressView().controlSize(.small) }
            }
            if !you.isEmpty { Text(verbatim: you).font(.footnote).foregroundStyle(.secondary).lineLimit(2) }
            if !them.isEmpty { Text(verbatim: them).font(.body).lineLimit(12) }
        }.padding().frame(maxWidth: .infinity, alignment: .leading)
    }
}
struct StatusSnippet: View {
    let overview: Overview
    var body: some View {
        let hubs = Dictionary(overview.threads.map { ($0.row.thread, $0.hub) }) { a, _ in a }
        VStack(alignment: .leading, spacing: 12) {
            HStack(spacing: 16) {
                Label(Tr.surface_active(n: overview.runningCount), systemImage: "gearshape.2.fill").foregroundStyle(.teal)
                Label(Tr.surface_needs_count(n: overview.pendingCount), systemImage: "hand.raised.fill").foregroundStyle(.orange)
            }.font(.subheadline.bold()).lineLimit(1).minimumScaleFactor(0.7)
            if overview.streamer { Label(Tr.k("surface.hidden"), systemImage: "eye.slash.fill").foregroundStyle(.secondary) }
            else { LiveThreads(rows: overview.threads.map(\.row), max: 4, hub: "", hubOf: { hubs[$0.thread] ?? "" }) }
        }.padding().frame(maxWidth: .infinity, alignment: .leading)
    }
}
struct NeedsSnippet: View {
    let overview: Overview
    var only: String?
    var buttons = true
    var body: some View {
        let asks = overview.asks.filter { only == nil || $0.id == only }, hubs = Dictionary(asks.map { ($0.ask.id, $0.hub) }) { a, _ in a }
        Group {
            if overview.streamer { Label(Tr.k("surface.hidden"), systemImage: "eye.slash.fill").foregroundStyle(.secondary) }
            else if buttons { LiveAsks(asks: asks.map(\.ask), max: 3, hub: "", widget: "siri", hubOf: { hubs[$0.id] ?? "" }) }
            else if let a = asks.first { VStack(alignment: .leading, spacing: 4) { Text(verbatim: a.ask.title).font(.headline); Text(verbatim: a.ask.quick ?? a.ask.text).font(.footnote.monospaced()).foregroundStyle(.secondary) } }
        }.padding().frame(maxWidth: .infinity, alignment: .leading)
    }
}
