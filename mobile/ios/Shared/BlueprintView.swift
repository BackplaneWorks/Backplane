import AppIntents
import SwiftUI
import WidgetKit

// Draws a personal widget. The widget extension and the app's Widget Studio draw with the same code, so a preview is what the Home Screen shows.
enum Paint {
    /// The system's bright colours are about 2:1 on white. In light a deeper one of the same name is drawn, at 4.5:1 or more.
    private static func deep(_ light: Int, _ dark: UIColor) -> Color {
        Color(uiColor: UIColor { $0.userInterfaceStyle == .dark ? dark : UIColor(red: CGFloat(light >> 16 & 255) / 255, green: CGFloat(light >> 8 & 255) / 255, blue: CGFloat(light & 255) / 255, alpha: 1) })
    }
    static func color(_ name: String, accent: Color = .accentColor) -> Color? {
        switch name {
        case "": return nil
        case "primary": return .primary
        case "secondary": return .secondary
        case "accent": return accent
        case "red": return deep(0xc02626, .systemRed); case "orange": return deep(0xb04a00, .systemOrange); case "yellow": return deep(0x8a5a00, .systemYellow); case "green": return deep(0x1a7a37, .systemGreen)
        case "mint": return deep(0x0b7568, .systemMint); case "teal": return deep(0x0f6f78, .systemTeal); case "cyan": return deep(0x0b6b8c, .systemCyan); case "blue": return deep(0x1a5fc4, .systemBlue)
        case "indigo": return .indigo; case "purple": return .purple; case "pink": return deep(0xb8185a, .systemPink); case "brown": return deep(0x7a5a35, .systemBrown)
        case "gray": return .gray; case "white": return .white; case "black": return .black; case "clear": return .clear
        default:
            guard name.hasPrefix("#"), name.count == 7 || name.count == 9, let v = UInt64(name.dropFirst(), radix: 16) else { return nil }
            let a = name.count == 9 ? Double(v & 255) / 255 : 1, rgb = name.count == 9 ? v >> 8 : v
            return Color(.sRGB, red: Double(rgb >> 16 & 255) / 255, green: Double(rgb >> 8 & 255) / 255, blue: Double(rgb & 255) / 255, opacity: a)
        }
    }
}

struct BlueprintContext {
    var hub: String
    var widget: String
    var glance: Glance?
    var accent: Color
    var size: WidgetSize
    /// When the hub was last heard, once it no longer answers: clocks stop there and nothing is answered from here.
    var old: Date?
}

struct BlueprintView: View {
    let hub: String
    let widget: HubWidget
    var glance: Glance?
    let size: WidgetSize
    var old: Date?
    private var accent: Color { Paint.color(widget.blueprint["accent"].text) ?? .accentColor }
    var body: some View {
        if let root = widget.root(size, glance: glance) {
            NodeView(node: root, cx: BlueprintContext(hub: hub, widget: widget.id, glance: old == nil ? glance : glance?.last, accent: accent, size: size, old: old))
                .tint(accent)
                .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: size == .circular ? .center : .topLeading)
        } else { Text(widget.title).font(.headline) }
    }
}
/// The widget's own background: its gradient, else the system's.
struct BlueprintBackground: View {
    let widget: HubWidget
    var body: some View {
        let c = widget.blueprint["gradient"].list.compactMap { Paint.color($0.text) }
        if c.count >= 2 { LinearGradient(colors: c, startPoint: .topLeading, endPoint: .bottomTrailing) } else { Rectangle().fill(.background) }
    }
}

/// A clock that stands still.
enum BlueprintClock {
    static func still(_ s: Double) -> String { let n = Int(max(0, s)); return Duration.seconds(n).formatted(.time(pattern: n >= 3600 ? .hourMinuteSecond : .minuteSecond)) }
}
private struct NodeView: View {
    let node: WidgetNode
    let cx: BlueprintContext
    private func paint(_ k: String = "color") -> Color? { Paint.color(node.text(k), accent: cx.accent) }
    var body: some View {
        Group {
            if let bg = paint("background") {
                block.padding(node.number("padding").map { CGFloat(min(24, max(0, $0))) } ?? 8).background(bg.opacity(node.text("background").hasPrefix("#") ? 1 : 0.16), in: RoundedRectangle(cornerRadius: 10))
            } else if let p = node.number("padding") { block.padding(CGFloat(min(24, max(0, p)))) } else { block }
        }
    }
    private var spacing: CGFloat { CGFloat(min(32, max(0, node.number("spacing") ?? 6))) }
    private var children: some View { ForEach(node.children) { NodeView(node: $0, cx: cx) } }
    private var font: Font {
        let f: Font = switch node.text("size") { case "caption": .caption; case "footnote": .footnote; case "headline": .headline; case "title": .title2; case "large": .largeTitle; default: .subheadline }
        let w: Font.Weight? = switch node.text("weight") { case "regular": .regular; case "medium": .medium; case "semibold": .semibold; case "bold": .bold; default: nil }
        let g = w.map { f.weight($0) } ?? f
        return node.props["mono"]?.truthy == true ? g.monospaced() : g
    }

    @ViewBuilder private var block: some View {
        switch node.type {
        case "vstack": VStack(alignment: node.text("align") == "center" ? .center : node.text("align") == "trailing" ? .trailing : .leading, spacing: spacing) { children }
        case "hstack": HStack(alignment: node.text("align") == "top" ? .top : node.text("align") == "bottom" ? .bottom : .center, spacing: spacing) { children }
        case "zstack": ZStack { children }
        case "text":
            Text(verbatim: node.text("text")).font(font).foregroundStyle(paint() ?? .primary).lineLimit(node.int("lines", 3)).minimumScaleFactor(0.75)
                .multilineTextAlignment(node.text("align") == "center" ? .center : node.text("align") == "trailing" ? .trailing : .leading)
        case "metric", "kpi": metric
        case "progress":
            VStack(alignment: .leading, spacing: 3) {
                if !node.text("label").isEmpty { HStack { Text(verbatim: node.text("label")).lineLimit(1); Spacer(minLength: 4); Text(node.fraction, format: .percent.precision(.fractionLength(0))).monospacedDigit() }.font(.caption).foregroundStyle(.secondary) }
                ProgressView(value: node.fraction).tint(paint() ?? cx.accent)
            }.accessibilityElement(children: .combine)
        case "gauge":
            Gauge(value: node.fraction) { Text(verbatim: node.text("label")).lineLimit(1) } currentValueLabel: { Text(verbatim: node.text("text").isEmpty ? node.text("value") : node.text("text")).minimumScaleFactor(0.5) }
                .gaugeStyle(.accessoryCircularCapacity).tint(paint() ?? cx.accent)
        case "sparkline":
            Sparkline(values: node.series, color: paint() ?? cx.accent, fill: node.props["fill"]?.truthy == true).frame(minHeight: 18, maxHeight: 90)
        case "bar_chart": bars
        case "checklist": checklist
        case "list": rows
        case "badge":
            HStack(spacing: 3) { if !node.text("icon").isEmpty { Image(systemName: node.text("icon")) }; Text(verbatim: node.text("text")) }
                .font(.caption2.bold()).lineLimit(1).foregroundStyle(paint() ?? cx.accent).padding(.horizontal, 7).padding(.vertical, 3).background((paint() ?? cx.accent).opacity(0.16), in: Capsule())
        case "icon": Image(systemName: node.text("name")).font(.system(size: CGFloat(min(64, max(8, node.number("size") ?? 17))))).foregroundStyle(paint() ?? cx.accent)
        case "timer", "countdown": clock
        case "divider": Divider()
        case "spacer": Spacer(minLength: 0)
        case "button": button
        case "asks": LiveAsks(asks: cx.glance?.asks ?? [], max: node.int("max", cx.size == .large ? 3 : 1), hub: cx.hub, widget: cx.widget, old: cx.old != nil)
        case "threads": LiveThreads(rows: cx.glance?.threads ?? [], max: node.int("max", cx.size == .large ? 5 : 2), hub: cx.hub)
        default: EmptyView()
        }
    }

    private var metric: some View {
        VStack(alignment: .leading, spacing: 1) {
            if !node.text("label").isEmpty {
                HStack(spacing: 4) { if !node.text("icon").isEmpty { Image(systemName: node.text("icon")).foregroundStyle(paint() ?? cx.accent) }; Text(verbatim: node.text("label")).lineLimit(1) }.font(.caption).foregroundStyle(.secondary)
            }
            HStack(alignment: .firstTextBaseline, spacing: 3) {
                Text(verbatim: node.text("value")).font(.system(size: cx.size == .large ? 38 : 32, weight: .semibold, design: .rounded)).monospacedDigit().minimumScaleFactor(0.4).lineLimit(1).foregroundStyle(paint() ?? .primary).contentTransition(.numericText())
                if !node.text("unit").isEmpty { Text(verbatim: node.text("unit")).font(.footnote).foregroundStyle(.secondary) }
            }
            if !node.text("delta").isEmpty {
                let t = node.text("trend")
                // the arrow says the direction; the colour is not the only sign of it
                Label { Text(verbatim: node.text("delta")) } icon: { Image(systemName: t == "up" ? "arrow.up.right" : t == "down" ? "arrow.down.right" : "arrow.right") }
                    .font(.caption.bold()).foregroundStyle(t == "up" ? .green : t == "down" ? .red : .secondary).lineLimit(1)
            }
        }.accessibilityElement(children: .combine)
    }
    private var bars: some View {
        let v = node.series, top = max(v.max() ?? 1, 0.000_001), labels = (node.props["labels"]?.list ?? []).map(\.text)
        return HStack(alignment: .bottom, spacing: v.count > 16 ? 2 : 5) {
            ForEach(Array(v.enumerated()), id: \.offset) { i, x in
                VStack(spacing: 2) {
                    GeometryReader { g in
                        RoundedRectangle(cornerRadius: 3).fill((paint() ?? cx.accent).gradient).frame(height: max(2, g.size.height * CGFloat(max(0, x) / top))).frame(maxHeight: .infinity, alignment: .bottom)
                    }
                    if labels.indices.contains(i), v.count <= 12 { Text(verbatim: labels[i]).font(.system(size: 9)).foregroundStyle(.secondary).lineLimit(1).minimumScaleFactor(0.6) }
                }
            }
        }.frame(minHeight: 28, maxHeight: 120)
    }
    private var checklist: some View {
        let items = node.props["items"]?.list ?? [], key = node.text("key"), n = node.int("max", cx.size == .large ? 8 : 3)
        return VStack(alignment: .leading, spacing: 5) {
            ForEach(Array(items.prefix(max(1, n)).enumerated()), id: \.offset) { i, x in
                let done = x["done"].truthy
                let row = HStack(spacing: 7) {
                    Image(systemName: done ? "checkmark.circle.fill" : "circle").foregroundStyle(done ? paint() ?? cx.accent : .secondary)
                    Text(verbatim: x["text"].text).strikethrough(done).foregroundStyle(done ? .secondary : .primary).lineLimit(1)
                    Spacer(minLength: 0)
                }.font(.subheadline)
                if key.isEmpty { row } else {
                    Button(intent: WidgetTap(cx.hub, cx.widget, ["do": .string("check"), "key": .string(key), "index": .number(Double(i)), "text": x["text"]])) { row.contentShape(Rectangle()) }
                        .buttonStyle(.plain).accessibilityAddTraits(done ? .isSelected : [])
                }
            }
            if items.count > n { Text(Tr.surface_more(n: items.count - n)).font(.caption).foregroundStyle(.secondary) }
        }
    }
    private var rows: some View {
        let items = node.props["items"]?.list ?? [], n = max(1, node.int("max", cx.size == .large ? 7 : 3))
        return VStack(alignment: .leading, spacing: 6) {
            ForEach(Array(items.prefix(n).enumerated()), id: \.offset) { _, x in
                HStack(spacing: 7) {
                    if !x["icon"].text.isEmpty { Image(systemName: x["icon"].text).foregroundStyle(Paint.color(x["color"].text, accent: cx.accent) ?? cx.accent).frame(width: 18) }
                    Text(verbatim: x["text"].text).lineLimit(1)
                    Spacer(minLength: 4)
                    Text(verbatim: x["detail"].text).foregroundStyle(.secondary).lineLimit(1).monospacedDigit().layoutPriority(1)
                }.font(.subheadline)
            }
        }
    }
    @ViewBuilder private var clock: some View {
        let at = Date(timeIntervalSince1970: node.number("at") ?? 0)
        let down = node.type == "countdown" || node.text("style") == "down"
        Group {
            if let old = cx.old { Text(verbatim: BlueprintClock.still(down ? at.timeIntervalSince(old) : old.timeIntervalSince(at))) }
            else if down { if at > .now { Text(timerInterval: Date.now ... at, countsDown: true) } else { Text(verbatim: "0:00") } }
            else { Text(timerInterval: at ... Date.distantFuture, countsDown: false) }
        }.font(node.text("size").isEmpty ? .title2.monospacedDigit() : font.monospacedDigit()).foregroundStyle(paint() ?? .primary).lineLimit(1).minimumScaleFactor(0.5)
    }
    @ViewBuilder private var button: some View {
        let a: [String: JSONValue] = { if case .object(let o)? = node.props["action"] { o } else { [:] } }()
        let what = a["do"]?.text ?? "", tint = paint() ?? cx.accent, filled = node.text("style") != "plain"
        let label = HStack(spacing: 5) { if !node.text("icon").isEmpty { Image(systemName: node.text("icon")) }; Text(verbatim: node.text("label")).lineLimit(1).minimumScaleFactor(0.7) }
            .font(.footnote.bold()).foregroundStyle(tint).padding(.horizontal, 10).frame(minHeight: ["approve", "deny", "stop"].contains(what) ? 44 : 36).background(filled ? tint.opacity(0.18) : .clear, in: Capsule()).contentShape(Capsule())
        let ask = a["ask"].flatMap { id in cx.glance?.asks.first { $0.id == id.text } }
        switch what {
        case "talk": Button(intent: TalkIntent(hub: cx.hub, thread: "")) { label }.buttonStyle(.plain)
        case "open": Button(intent: OpenLinkIntent(a["url"]?.text ?? "")) { label }.buttonStyle(.plain)
        case "stop": Button(intent: SurfaceStop(cx.hub, a["thread"]?.text ?? "", widget: cx.widget)) { label }.buttonStyle(.plain)
        case "approve": // only what one tap may allow; anything else opens the request
            if let ask { if ask.oneTap { Button(intent: WidgetAnswer(cx.hub, ask, allow: true, widget: cx.widget)) { label }.buttonStyle(.plain) } else { Button(intent: OpenLinkIntent(SurfaceRoute.thread(cx.hub, ask.thread, ask: ask.id).absoluteString)) { label }.buttonStyle(.plain) } }
        case "deny": if let ask { Button(intent: WidgetAnswer(cx.hub, ask, allow: false, widget: cx.widget)) { label }.buttonStyle(.plain) }
        case "prompt", "refresh": Button(intent: WidgetSend(cx.hub, cx.widget, a)) { label }.buttonStyle(.plain)
        default: Button(intent: WidgetTap(cx.hub, cx.widget, a)) { label }.buttonStyle(.plain)
        }
    }
}

struct Sparkline: View {
    let values: [Double]
    let color: Color
    var fill = false
    var body: some View {
        GeometryReader { g in
            if values.count > 1, let lo = values.min(), let hi = values.max() {
                let span = hi - lo, w = g.size.width, h = g.size.height
                let pts = values.enumerated().map { CGPoint(x: w * CGFloat($0) / CGFloat(values.count - 1), y: span == 0 ? h / 2 : 2 + (h - 4) * CGFloat(1 - ($1 - lo) / span)) }
                if fill { Path { p in p.move(to: CGPoint(x: 0, y: h)); pts.forEach { p.addLine(to: $0) }; p.addLine(to: CGPoint(x: w, y: h)); p.closeSubpath() }.fill(LinearGradient(colors: [color.opacity(0.35), color.opacity(0.02)], startPoint: .top, endPoint: .bottom)) }
                Path { p in p.move(to: pts[0]); pts.dropFirst().forEach { p.addLine(to: $0) } }.stroke(color, style: StrokeStyle(lineWidth: 2, lineCap: .round, lineJoin: .round))
            }
        }.accessibilityHidden(true)
    }
}

/// Stop one running thread from a widget.
struct SurfaceStop: AppIntent {
    static var title: LocalizedStringResource = "Stop running agent"
    static var isDiscoverable: Bool { false }
    static var authenticationPolicy: IntentAuthenticationPolicy { .requiresLocalDeviceAuthentication }
    @Parameter(title: "Hub") var hub: String
    @Parameter(title: "Thread") var thread: String
    @Parameter(title: "Widget") var widget: String
    init() {}
    init(_ hub: String, _ thread: String, widget: String) { self.hub = hub; self.thread = thread; self.widget = widget }
    func perform() async throws -> some IntentResult {
        // a widget cannot ask, so the first press says what the second does
        let again = Tr.k("surface.stop.again")
        guard let note = SurfaceNote.of(widget, hub: hub), note.text == again, note.stop == thread else {
            SurfaceNote.put(widget, again, bad: true, stop: thread, hub: hub); WidgetCenter.shared.reloadAllTimelines(); return .result()
        }
        do { try await SurfaceHubs.stop(hub, thread: thread); SurfaceNote.put(widget, Tr.k("surface.stopped"), bad: false, hub: hub) } catch { SurfaceNote.put(widget, SurfaceError.text(error), bad: true, hub: hub) }
        WidgetCenter.shared.reloadAllTimelines()
        return .result()
    }
}

// MARK: the live blocks, which the presets use too

/// Requests, each with the buttons it may have here.
struct LiveAsks: View {
    let asks: [Glance.Ask]
    let max: Int
    let hub: String
    let widget: String
    var hubOf: ((Glance.Ask) -> String)?
    /// No computer answers now: the request may be gone, so it is opened, not answered.
    var old = false
    var body: some View {
        if asks.isEmpty {
            Label(Tr.k("surface.needs.none"), systemImage: "checkmark.circle.fill").font(.subheadline).foregroundStyle(.secondary)
        } else {
            VStack(alignment: .leading, spacing: 10) {
                ForEach(asks.prefix(Swift.max(1, max))) { a in AskRow(ask: a, hub: hubOf?(a) ?? hub, widget: widget, old: old) }
                if asks.count > max { Text(Tr.surface_more(n: asks.count - max)).font(.caption).foregroundStyle(.secondary) }
            }
        }
    }
}
struct AskRow: View {
    let ask: Glance.Ask
    let hub: String
    let widget: String
    var old = false
    private var review: String { SurfaceRoute.thread(hub, ask.thread, ask: ask.id).absoluteString }
    private func label(_ t: String, _ c: Color, strong: Bool = false) -> some View {
        Text(t).font(.footnote.bold()).lineLimit(1).minimumScaleFactor(0.7).foregroundStyle(strong ? .black : c).frame(maxWidth: .infinity, minHeight: 44).background(strong ? c : c.opacity(0.16), in: Capsule()).contentShape(Capsule())
    }
    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(verbatim: ask.title).font(.subheadline.bold()).lineLimit(1)
            Text(verbatim: ask.quick ?? ask.text).font(.caption.monospaced()).foregroundStyle(.secondary).lineLimit(2)
            HStack(spacing: 6) {
                if ask.oneTap, !old { Button(intent: WidgetAnswer(hub, ask, allow: true, widget: widget)) { label(Tr.t("Allow"), .orange, strong: true) }.buttonStyle(.plain) }
                if ask.approval, !old { Button(intent: WidgetAnswer(hub, ask, allow: false, widget: widget)) { label(Tr.t("Deny"), .primary) }.buttonStyle(.plain) }
                if !ask.oneTap || old { Button(intent: OpenLinkIntent(review)) { label(Tr.t(ask.wantsReply ? "Reply" : "Review"), .orange) }.buttonStyle(.plain) }
            }
        }
    }
}
struct LiveThreads: View {
    let rows: [Glance.Row]
    let max: Int
    let hub: String
    var hubOf: ((Glance.Row) -> String)?
    var body: some View {
        if rows.isEmpty { Label(Tr.k("surface.threads.none"), systemImage: "moon.zzz.fill").font(.subheadline).foregroundStyle(.secondary) } else {
            VStack(alignment: .leading, spacing: 8) {
                ForEach(rows.prefix(Swift.max(1, max))) { r in Link(destination: SurfaceRoute.thread(hubOf?(r) ?? hub, r.thread)) { ThreadLine(row: r) } }
                if rows.count > max { Text(Tr.surface_more(n: rows.count - max)).font(.caption).foregroundStyle(.secondary) }
            }
        }
    }
}
struct ThreadLine: View {
    let row: Glance.Row
    @Environment(\.dynamicTypeSize) private var size
    private var ticks: Bool { row.startedAt > 0 && row.asks == 0 }
    /// From a hub that stopped answering: how long it had run then. It may have ended since.
    private var clock: Text {
        row.seen > 0 ? Text(verbatim: BlueprintClock.still(Double(row.seen - row.startedAt)))
            : Text(timerInterval: Date(timeIntervalSince1970: Double(row.startedAt)) ... Date.distantFuture, countsDown: false)
    }
    var body: some View {
        HStack(spacing: 8) {
            Image(systemName: row.asks > 0 ? "hand.raised.fill" : "circle.dotted.circle").font(.caption).foregroundStyle(row.asks > 0 ? .orange : .teal).frame(width: 16)
            VStack(alignment: .leading, spacing: 0) {
                Text(verbatim: row.title).font(.subheadline).foregroundStyle(.primary).lineLimit(size.isAccessibilitySize ? 2 : 1)
                Text(verbatim: [row.owner, row.asks > 0 ? Tr.k("surface.needs.you") : Tr.t(row.doing)].filter { !$0.isEmpty }.joined(separator: " · ")).font(.caption).foregroundStyle(.secondary).lineLimit(1)
                if ticks, size.isAccessibilitySize { clock.font(.caption.monospacedDigit()).foregroundStyle(.secondary).lineLimit(1) } // beside a long title it would be cut
            }
            Spacer(minLength: 4)
            if ticks, !size.isAccessibilitySize {
                clock.font(.caption.monospacedDigit()).foregroundStyle(.secondary).multilineTextAlignment(.trailing).frame(maxWidth: 58, alignment: .trailing).lineLimit(1)
            }
        }
    }
}
