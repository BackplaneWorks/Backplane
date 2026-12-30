import AppIntents
import SwiftUI
import WidgetKit

// The Home Screen, Lock Screen and StandBy widgets. Each asks the hub itself, over the address the app left in the shared Keychain group, so they work without an App Group;
// when the hub is out of reach they show what it last said, and say how old that is.

struct SurfaceEntry: TimelineEntry {
    var date: Date
    var overview: Overview
    var widget: HubWidget?
    var hub = ""
    var note: SurfaceNote?
    var missing = false
    /// The moment the shown picture was made, when the hub did not answer now.
    var old: Date?
}
private func entry(_ o: Overview, now: Date = .now) -> SurfaceEntry {
    let at = o.hubs.map(\.glance.at).filter { $0 > 0 }.min()
    return SurfaceEntry(date: now, overview: o, old: o.offline ? at.map { Date(timeIntervalSince1970: Double($0)) } : nil)
}
/// An unreachable hub's picture says its age in words, so it is drawn again as it ages, also when iOS lets nothing be fetched.
private func aging(_ e: SurfaceEntry) -> [SurfaceEntry] {
    guard e.old != nil else { return [e] }
    return [0, 5, 10, 20, 30, 45, 60, 120, 180, 240, 360, 480, 720, 1440].map { var x = e; x.date = e.date.addingTimeInterval($0 * 60); return x }
}
/// Sooner while something waits or runs, and never so often that iOS's daily allowance runs out before the evening.
private func next(_ e: SurfaceEntry) -> Date { e.date.addingTimeInterval(e.note != nil ? 60 : e.overview.offline ? 600 : e.overview.pendingCount + e.overview.runningCount > 0 ? 900 : 2700) }

private struct GlanceProvider: TimelineProvider {
    let kind: String
    func placeholder(in: Context) -> SurfaceEntry { SurfaceEntry(date: .now, overview: .sample) }
    func getSnapshot(in c: Context, completion: @escaping (SurfaceEntry) -> Void) {
        if c.isPreview { return completion(placeholder(in: c)) }
        Task { completion(entry(await SurfaceHubs.focused())) }
    }
    func getTimeline(in: Context, completion: @escaping (Timeline<SurfaceEntry>) -> Void) {
        Task { var e = entry(await SurfaceHubs.focused()); e.note = SurfaceNote.of(kind, hub: ""); completion(Timeline(entries: aging(e), policy: .after(next(e)))) }
    }
}

// MARK: the person's own widgets

struct ChooseWidget: WidgetConfigurationIntent {
    static var title: LocalizedStringResource = "Choose widget"
    static var description = IntentDescription("Any widget you or an agent made.")
    @Parameter(title: "Widget") var widget: WidgetEntity?
}
private struct PersonalProvider: AppIntentTimelineProvider {
    func placeholder(in: Context) -> SurfaceEntry { SurfaceEntry(date: .now, overview: .sample, widget: .sample) }
    func snapshot(for c: ChooseWidget, in x: Context) async -> SurfaceEntry { x.isPreview && c.widget == nil ? placeholder(in: x) : await load(c) }
    func timeline(for c: ChooseWidget, in: Context) async -> Timeline<SurfaceEntry> { let e = await load(c); return Timeline(entries: aging(e), policy: .after(next(e))) }
    private func load(_ c: ChooseWidget) async -> SurfaceEntry {
        let s = SurfaceVault.share
        guard let chosen = c.widget else { return SurfaceEntry(date: .now, overview: Overview(hubs: [])) }
        let p = WidgetEntity.parts(chosen.id)
        guard let h = s.hubs.first(where: { $0.key == p.hub }) else { return SurfaceEntry(date: .now, overview: Overview(hubs: []), missing: true) }
        func made(_ w: HubWidget, _ g: Glance?, live: Bool) -> SurfaceEntry {
            SurfaceEntry(date: .now, overview: Overview(hubs: [HubGlance(key: h.key, name: h.name, glance: g ?? Glance(), live: live)]), widget: w, hub: h.key, note: SurfaceNote.of(w.id, hub: h.key), old: live ? nil : Date(timeIntervalSince1970: Double(max(g?.at ?? 0, w.updated))))
        }
        switch await WidgetStore.one(h, p.widget, hidden: s.hidden.contains(h.key)) {
        case .live(let w, let g): return made(w, g, live: true)
        case .old(let w, let g): return made(w, g, live: false)
        case .gone: return SurfaceEntry(date: .now, overview: Overview(hubs: []), missing: true)
        }
    }
}
struct PersonalWidget: Widget {
    var body: some WidgetConfiguration {
        AppIntentConfiguration(kind: "personal", intent: ChooseWidget.self, provider: PersonalProvider()) { PersonalView(entry: $0) }
            .configurationDisplayName("Personal widget").description("Any widget you or an agent made, with live data.")
            .supportedFamilies([.systemSmall, .systemMedium, .systemLarge, .accessoryRectangular, .accessoryCircular, .accessoryInline])
    }
}
private struct PersonalView: View {
    @Environment(\.widgetFamily) private var family
    let entry: SurfaceEntry
    var body: some View {
        if let w = entry.widget {
            if w.isPrivate { Message(symbol: "eye.slash.fill", title: Tr.k("surface.hidden"), text: Tr.k("surface.hidden.note")) }
            else if w.blueprint.isNull { Message(symbol: "wifi.exclamationmark", title: Tr.k("surface.stale"), text: Tr.k("surface.offline")) }
            else { content(w) }
        } else if entry.missing { Message(symbol: "trash", title: Tr.k("surface.widget.gone"), text: Tr.k("surface.widget.gone.note")) }
        else if SurfaceVault.share.hubs.isEmpty { Message(symbol: "link", title: "Backplane", text: Tr.k("surface.unpaired")) }
        else { Message(symbol: "square.grid.2x2", title: Tr.k("surface.widget.choose"), text: Tr.k("surface.widget.choose.note"), url: SurfaceRoute.url("widgets")) }
    }
    @ViewBuilder private func content(_ w: HubWidget) -> some View {
        let g = entry.overview.hubs.first?.glance
        let link = URL(string: w.blueprint["link"].text) ?? (w.by.isEmpty ? SurfaceRoute.url("widgets") : SurfaceRoute.thread(entry.hub, w.by))
        switch family {
        case .accessoryInline: Label(w.inline(glance: g), systemImage: w.blueprint["icon"].text.isEmpty ? "square.grid.2x2" : w.blueprint["icon"].text).containerBackground(.clear, for: .widget)
        case .accessoryCircular:
            Group {
                if w.root(.circular, glance: g) != nil { BlueprintView(hub: entry.hub, widget: w, glance: g, size: .circular, old: entry.old) }
                else if let h = w.headline { VStack(spacing: 0) { Text(verbatim: h.value).font(.title3.bold()).minimumScaleFactor(0.4).lineLimit(1); Text(verbatim: h.label).font(.system(size: 9)).lineLimit(1) }.padding(4) }
                else { Image(systemName: w.blueprint["icon"].text.isEmpty ? "square.grid.2x2" : w.blueprint["icon"].text).font(.title2) }
            }.containerBackground(for: .widget) { AccessoryWidgetBackground() }.widgetURL(link)
        case .accessoryRectangular: BlueprintView(hub: entry.hub, widget: w, glance: g, size: .rectangular, old: entry.old).containerBackground(.clear, for: .widget).widgetURL(link)
        default:
            VStack(alignment: .leading, spacing: 6) {
                BlueprintView(hub: entry.hub, widget: w, glance: g, size: family == .systemSmall ? .small : family == .systemLarge ? .large : .medium, old: entry.old)
                Foot(entry: entry)
            }
            .environment(\.colorScheme, w.blueprint["gradient"].list.count >= 2 ? .dark : colors)
            .containerBackground(for: .widget) { BlueprintBackground(widget: w) }.widgetURL(link)
        }
    }
    @Environment(\.colorScheme) private var colors
}
/// The last press's outcome, else how old an unreachable hub's picture is; nothing when all is well.
private struct Foot: View {
    let entry: SurfaceEntry
    /// From this entry's own time: the timeline holds one for each step of it.
    private func ago(_ old: Date) -> String {
        let f = RelativeDateTimeFormatter(); f.locale = Tr.locale; f.unitsStyle = .short
        return f.localizedString(for: min(old, entry.date.addingTimeInterval(-1)), relativeTo: entry.date)
    }
    var body: some View {
        if let n = entry.note {
            Label(n.text, systemImage: n.bad ? "exclamationmark.triangle.fill" : "checkmark.circle.fill").font(.caption2.bold()).foregroundStyle(n.bad ? .red : .green).lineLimit(1)
        } else if let old = entry.old {
            Label { Text(Tr.surface_seen(ago: ago(old))).lineLimit(1).minimumScaleFactor(0.8) } icon: { Image(systemName: "wifi.exclamationmark") }.font(.caption2).foregroundStyle(.secondary)
        } else if entry.overview.filtered > 0 {
            Label(Tr.k("surface.focus.filtered"), systemImage: "moon.fill").font(.caption2).foregroundStyle(.secondary).lineLimit(1)
        }
    }
}
private struct Message: View {
    @Environment(\.widgetFamily) private var family
    let symbol: String, title: String, text: String
    var url: URL?
    var body: some View {
        Group {
            switch family {
            case .accessoryCircular: Image(systemName: symbol).font(.title2)
            case .accessoryInline: Label(title, systemImage: symbol)
            case .accessoryRectangular: VStack(alignment: .leading) { Label(title, systemImage: symbol).font(.headline).lineLimit(1); Text(text).font(.caption).lineLimit(2) }.frame(maxWidth: .infinity, alignment: .leading)
            default:
                VStack(alignment: .leading, spacing: 6) {
                    Image(systemName: symbol).font(.title2).foregroundStyle(.secondary); Spacer(minLength: 0)
                    Text(title).font(.headline).lineLimit(2).minimumScaleFactor(0.8); Text(text).font(.caption).foregroundStyle(.secondary).lineLimit(4).minimumScaleFactor(0.8)
                }.frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .leading)
            }
        }.containerBackground(for: .widget) { Rectangle().fill(.background) }.widgetURL(url ?? SurfaceRoute.url("needs"))
    }
}

// MARK: the live presets

private struct Preset<C: View>: View {
    @Environment(\.widgetFamily) private var family
    let entry: SurfaceEntry
    let title: String, symbol: String, tint: Color, count: Int
    @ViewBuilder let content: () -> C
    var body: some View {
        if entry.overview.hubs.isEmpty { Message(symbol: "link", title: "Backplane", text: Tr.k("surface.unpaired")) } else {
            VStack(alignment: .leading, spacing: 8) {
                HStack(spacing: 6) {
                    Image(systemName: symbol).foregroundStyle(tint); Text(title).lineLimit(1).minimumScaleFactor(0.8); Spacer(minLength: 0)
                    if count > 0 { Text(count, format: .number).monospacedDigit().foregroundStyle(tint) }
                }.font(.subheadline.bold())
                if entry.overview.streamer { Label(Tr.k("surface.hidden"), systemImage: "eye.slash.fill").font(.subheadline).foregroundStyle(.secondary); Spacer(minLength: 0) }
                else { content(); Spacer(minLength: 0) }
                Foot(entry: entry)
            }.frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading).containerBackground(for: .widget) { Rectangle().fill(.background) }
        }
    }
}
private extension Overview {
    /// What moves first: the count above is of these, and what waits has a widget of its own.
    var sorted: [RowAt] { threads.sorted { ($0.row.asks > 0 ? 1 : 0, $0.id) < ($1.row.asks > 0 ? 1 : 0, $1.id) } }
}
private struct Part: View {
    let text: String
    var body: some View { Text(text).font(.caption.bold()).foregroundStyle(.secondary).padding(.top, 4) }
}
/// Threads that are done or waiting for the next word, newest first, with how long ago.
private struct Finished: View {
    let rows: [Overview.RowAt]
    let max: Int
    var body: some View {
        if !rows.isEmpty, max > 0 {
            Part(text: Tr.k("surface.recent"))
            ForEach(rows.prefix(max)) { r in
                Link(destination: SurfaceRoute.thread(r.hub, r.row.thread)) {
                    HStack(spacing: 8) {
                        Image(systemName: "checkmark.circle").font(.caption).foregroundStyle(.secondary).frame(width: 16)
                        Text(verbatim: r.row.title).font(.subheadline).lineLimit(1); Spacer(minLength: 4)
                        Text(Date(timeIntervalSince1970: Double(r.row.at)), format: .relative(presentation: .numeric, unitsStyle: .narrow).locale(Tr.locale)).font(.caption).foregroundStyle(.secondary).lineLimit(1)
                    }
                }
            }
        }
    }
}
struct AgentsWidget: Widget {
    var body: some WidgetConfiguration {
        StaticConfiguration(kind: "agents", provider: GlanceProvider(kind: "agents")) { AgentsView(entry: $0) }
            .configurationDisplayName("Active agents").description("What is running, for how long, and on what.")
            .supportedFamilies([.systemSmall, .systemMedium, .systemLarge, .accessoryRectangular, .accessoryCircular, .accessoryInline])
    }
}
private struct AgentsView: View {
    @Environment(\.widgetFamily) private var family
    let entry: SurfaceEntry
    var body: some View {
        let o = entry.overview, rows = o.sorted
        switch family {
        case .accessoryInline: Label(Tr.surface_active(n: o.runningCount), systemImage: "gearshape.2.fill").containerBackground(.clear, for: .widget)
        case .accessoryCircular: VStack(spacing: 0) { Image(systemName: "gearshape.2.fill").font(.caption); Text(o.runningCount, format: .number).font(.title2.bold()) }.containerBackground(for: .widget) { AccessoryWidgetBackground() }.accessibilityElement(children: .ignore).accessibilityLabel(Tr.surface_active(n: o.runningCount))
        case .accessoryRectangular:
            VStack(alignment: .leading, spacing: 1) {
                Label(Tr.surface_active(n: o.runningCount), systemImage: "gearshape.2.fill").font(.headline)
                ForEach(rows.prefix(2)) { r in Text(verbatim: r.row.title).font(.caption).lineLimit(1) }
            }.frame(maxWidth: .infinity, alignment: .leading).containerBackground(.clear, for: .widget)
        case .systemSmall:
            Preset(entry: entry, title: Tr.k("surface.car.active"), symbol: "gearshape.2.fill", tint: .teal, count: o.runningCount) {
                if rows.isEmpty { LiveThreads(rows: [], max: 1, hub: "") } else {
                    ForEach(rows.prefix(2)) { r in VStack(alignment: .leading, spacing: 0) { Text(verbatim: r.row.title).font(.footnote.bold()).lineLimit(1); Text(verbatim: r.row.asks > 0 ? Tr.k("surface.needs.you") : Tr.t(r.row.doing)).font(.caption).foregroundStyle(r.row.asks > 0 ? .orange : .secondary).lineLimit(1) } }
                }
            }.widgetURL(rows.first.map { SurfaceRoute.thread($0.hub, $0.row.thread) } ?? SurfaceRoute.url("needs"))
        default:
            let hubs = Dictionary(rows.map { ($0.row.thread, $0.hub) }) { a, _ in a }
            Preset(entry: entry, title: Tr.k("surface.agents"), symbol: "gearshape.2.fill", tint: .teal, count: o.runningCount) {
                LiveThreads(rows: rows.map(\.row), max: family == .systemLarge ? 5 : 2, hub: "", hubOf: { hubs[$0.thread] ?? "" })
                // the large one has room for what just ended too
                if family == .systemLarge, rows.count < 5 { Finished(rows: o.recent, max: min(4, 6 - rows.count)) }
            }
        }
    }
}
struct NeedsWidget: Widget {
    var body: some WidgetConfiguration {
        StaticConfiguration(kind: "needs", provider: GlanceProvider(kind: "needs")) { NeedsView(entry: $0) }
            .configurationDisplayName("Needs you").description("Requests from your agents, with Allow, Deny and Review.")
            .supportedFamilies([.systemSmall, .systemMedium, .systemLarge, .accessoryRectangular, .accessoryCircular, .accessoryInline])
    }
}
private struct NeedsView: View {
    @Environment(\.widgetFamily) private var family
    let entry: SurfaceEntry
    var body: some View {
        let o = entry.overview, asks = o.asks, n = o.pendingCount
        switch family {
        case .accessoryInline: Label(n > 0 ? Tr.surface_needs_count(n: n) : Tr.k("surface.needs.none"), systemImage: "hand.raised.fill").containerBackground(.clear, for: .widget)
        case .accessoryCircular: VStack(spacing: 0) { Image(systemName: n > 0 ? "hand.raised.fill" : "checkmark").font(.caption); Text(n, format: .number).font(.title2.bold()) }.containerBackground(for: .widget) { AccessoryWidgetBackground() }.widgetURL(SurfaceRoute.url("needs")).accessibilityElement(children: .ignore).accessibilityLabel(Tr.surface_needs_count(n: n))
        case .accessoryRectangular:
            VStack(alignment: .leading, spacing: 1) {
                Label(n > 0 ? Tr.surface_needs_count(n: n) : Tr.k("surface.needs.none"), systemImage: "hand.raised.fill").font(.headline).lineLimit(1)
                if let a = asks.first, !o.streamer { Text(verbatim: a.ask.title).font(.caption).lineLimit(1); Text(verbatim: a.ask.quick ?? a.ask.text).font(.caption2).foregroundStyle(.secondary).lineLimit(1) }
            }.frame(maxWidth: .infinity, alignment: .leading).containerBackground(.clear, for: .widget).widgetURL(SurfaceRoute.url("needs"))
        default:
            let hubs = Dictionary(asks.map { ($0.ask.id, $0.hub) }) { a, _ in a }
            Preset(entry: entry, title: Tr.k("surface.needs"), symbol: "hand.raised.fill", tint: .orange, count: n) {
                if family == .systemSmall, let a = asks.first { // no room for the whole request and three buttons: read it, then answer in the app
                    Text(verbatim: a.ask.title).font(.footnote.bold()).lineLimit(2); Text(verbatim: a.ask.quick ?? a.ask.text).font(.caption.monospaced()).foregroundStyle(.secondary).lineLimit(3)
                } else {
                    LiveAsks(asks: asks.map(\.ask), max: family == .systemLarge ? 2 : 1, hub: "", widget: "@needs", hubOf: { hubs[$0.id] ?? "" }, old: entry.old != nil)
                    if family == .systemLarge, asks.count < 3, !o.working.isEmpty {
                        let of = Dictionary(o.working.map { ($0.row.thread, $0.hub) }) { a, _ in a }
                        Part(text: Tr.k("surface.agents"))
                        LiveThreads(rows: o.working.map(\.row), max: asks.count == 2 ? 2 : 4, hub: "", hubOf: { of[$0.thread] ?? "" })
                    }
                }
            }.widgetURL(asks.first.map { SurfaceRoute.thread($0.hub, $0.ask.thread, ask: $0.ask.id) } ?? SurfaceRoute.url("needs"))
        }
    }
}
struct PulseWidget: Widget {
    var body: some WidgetConfiguration {
        StaticConfiguration(kind: "pulse", provider: GlanceProvider(kind: "pulse")) { PulseView(entry: $0) }
            .configurationDisplayName("Project pulse").description("Which projects are moving and which wait on you.").supportedFamilies([.systemSmall, .systemMedium, .systemLarge])
    }
}
private struct PulseView: View {
    @Environment(\.widgetFamily) private var family
    let entry: SurfaceEntry
    var body: some View {
        let all = entry.overview.projects.sorted { ($0.project.asks, $0.project.running) > ($1.project.asks, $1.project.running) }
        Preset(entry: entry, title: Tr.k("surface.pulse"), symbol: "waveform.path.ecg", tint: .indigo, count: 0) {
            VStack(alignment: .leading, spacing: family == .systemSmall ? 5 : 8) {
                ForEach(Array(all.prefix(family == .systemLarge ? 9 : family == .systemMedium ? 4 : 4).enumerated()), id: \.offset) { _, p in
                    HStack(spacing: 6) {
                        Text(verbatim: p.project.title).lineLimit(1); Spacer(minLength: 4)
                        if p.project.asks > 0 { Label("\(p.project.asks)", systemImage: "hand.raised.fill").foregroundStyle(.orange) }
                        if p.project.running > 0, family != .systemSmall || p.project.asks == 0 { Label("\(p.project.running)", systemImage: "gearshape.2.fill").foregroundStyle(.teal) }
                        if p.project.asks + p.project.running == 0 {
                            // no room for the words beside a name on the small one
                            if family == .systemSmall { Image(systemName: "minus").foregroundStyle(.secondary).accessibilityLabel(Tr.k("surface.quiet")) } else { Text(Tr.k("surface.quiet")).foregroundStyle(.secondary).lineLimit(1) }
                        }
                    }.font(family == .systemSmall ? .caption : .subheadline).labelStyle(.titleAndIcon).monospacedDigit().accessibilityElement(children: .combine)
                }
            }
            if family == .systemLarge, all.count < 7 { Finished(rows: entry.overview.recent, max: min(4, 8 - all.count)) }
        }.widgetURL(SurfaceRoute.url("needs"))
    }
}
struct TalkWidget: Widget {
    var body: some WidgetConfiguration {
        StaticConfiguration(kind: "talk", provider: GlanceProvider(kind: "talk")) { TalkView(entry: $0) }
            .configurationDisplayName("Quick talk").description("Press and speak to Bub.").supportedFamilies([.systemSmall, .accessoryCircular])
    }
}
private struct TalkView: View {
    @Environment(\.widgetFamily) private var family
    let entry: SurfaceEntry
    var body: some View {
        if family == .accessoryCircular { Button(intent: TalkIntent()) { Image(systemName: "mic.fill").font(.title2) }.buttonStyle(.plain).containerBackground(for: .widget) { AccessoryWidgetBackground() }.accessibilityLabel(Tr.k("surface.talk")) } else {
            Button(intent: TalkIntent()) {
                VStack(alignment: .leading, spacing: 4) {
                    Image(systemName: "mic.fill").font(.title).frame(width: 52, height: 52).background(.white.opacity(0.22), in: Circle()); Spacer(minLength: 0)
                    Text(Tr.k("surface.talk")).font(.headline).lineLimit(2).minimumScaleFactor(0.8)
                    let n = entry.overview.pendingCount
                    Text(n > 0 ? Tr.surface_needs_count(n: n) : Tr.surface_active(n: entry.overview.runningCount)).font(.caption).opacity(0.85).lineLimit(1)
                }.foregroundStyle(.white).frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .leading)
            }.buttonStyle(.plain).containerBackground(for: .widget) { LinearGradient(colors: [Color(red: 0.12, green: 0.44, blue: 0.82), Color(red: 0.28, green: 0.22, blue: 0.62)], startPoint: .topLeading, endPoint: .bottomTrailing) }
        }
    }
}
