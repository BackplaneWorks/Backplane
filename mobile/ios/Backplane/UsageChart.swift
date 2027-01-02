import SwiftUI

// Usage over time (feature "accounts.usage"; docs/PHONE-DATA.md): a smooth line for each account in each limit window and each provider's tokens, on top of Settings, Accounts.
// The hub decides everything but the pixels (UsageChartModel.swift). A finger drawn along the chart reads every line at one moment, and the rows under it say what they were
// then. The same chart as the Android app's UsageChart.kt.

/// The line colours, by the hub's slot (assets/web/style.css --series-1..6); one past the last is neutral.
private let usageColors = [BackplaneDesign.color(0x257de0, 0x4a9bf5), BackplaneDesign.color(0xe0621a, 0xe8743a), BackplaneDesign.color(0x009c80, 0x00a888),
                           BackplaneDesign.color(0xb82390, 0xea60cf), BackplaneDesign.color(0x7935c6, 0x8e5ff2), BackplaneDesign.color(0x8d5901, 0x976b15)]
func usageColor(_ slot: Int) -> Color { usageColors.indices.contains(slot) ? usageColors[slot] : Kit.secondary }
private let usageRule = BackplaneDesign.color(0xbcbab2, 0x353c49)

/// The page's charts: what the hub last said, and what the person picked.
@MainActor @Observable final class UsageState {
    var chart: UChart?
    var frame = "24h"
    var group = ""
    var flipped: Set<String> = []
    /// where along the chart the finger is, 0...1; nil while none is
    var finger: Double?
    init() {
        #if DEBUG
        // a check without hands (scripts/mobile/usage-charts-ios.sh): BACKPLANE_USAGE="<group>,<range>[,<where the finger rests>]"
        let asked = (ProcessInfo.processInfo.environment["BACKPLANE_USAGE"] ?? "").split(separator: ",").map(String.init)
        if asked.count > 1 { group = asked[0]; frame = asked[1]; finger = asked.count > 2 ? Double(asked[2]) : nil }
        #endif
    }
    func on(_ s: USeries) -> Bool { s.main != flipped.contains(s.id) }
    func press(_ s: USeries) { if flipped.remove(s.id) == nil { flipped.insert(s.id) } }
    /// The range is the one the charts are of: one that could not be read is not lit over another's lines.
    private func stay() { if let c = chart, !c.frame.isEmpty, frame != c.frame { frame = c.frame } }
    /// Asked again every minute while the page is up; the last charts stay while the hub is away.
    func follow(_ client: DataClient) async {
        while !Task.isCancelled, client.has("accounts.usage") {
            let asked = frame
            if let c: UChart = try? await client.call("accounts.usage", ["frame": asked]), asked == frame { chart = c }
            if Task.isCancelled || asked != frame { return }
            stay()
            try? await Task.sleep(for: .seconds(chart?.filling == true ? 2 : 60))
        }
        if !Task.isCancelled { stay() }
    }
}

/// One line in the rectangle `r`: the wash under each stretch, its curve, what is still ahead of it dashed, and a dot at its end ringed in `ring`.
private func usageLine(_ ctx: GraphicsContext, _ r: CGRect, _ g: UGroup, _ s: USeries, _ color: Color, width: CGFloat, wash: Double, ring: Color?) {
    func at(_ t: Double, _ y: Double) -> CGPoint { CGPoint(x: r.minX + r.width * g.across(t), y: r.minY + r.height * (1 - min(max(y / g.max, 0), 1))) }
    for seg in s.segs {
        let p = seg.pts, a = at(p[0].t, p[0].y)
        if p.count == 1 { ctx.fill(Path(ellipseIn: CGRect(x: a.x - width, y: a.y - width, width: width * 2, height: width * 2)), with: .color(color)); continue }
        var line = Path(); line.move(to: a)
        for (q, n) in zip(p, p.dropFirst()) {
            let h = (n.t - q.t) / 3
            line.addCurve(to: at(n.t, n.y), control1: at(q.t + h, q.y + q.m * h / 3600), control2: at(n.t - h, n.y - n.m * h / 3600))
        }
        if wash > 0 {
            var under = line
            under.addLine(to: CGPoint(x: at(p[p.count - 1].t, 0).x, y: r.maxY)); under.addLine(to: CGPoint(x: a.x, y: r.maxY)); under.closeSubpath()
            ctx.fill(under, with: .linearGradient(Gradient(colors: [color.opacity(wash), color.opacity(0)]), startPoint: CGPoint(x: 0, y: r.minY), endPoint: CGPoint(x: 0, y: r.maxY)))
        }
        ctx.stroke(line, with: .color(color), style: StrokeStyle(lineWidth: width, lineCap: .round, lineJoin: .round))
    }
    if s.proj.count > 1 {
        var ahead = Path(); ahead.addLines(s.proj.map { at($0.at, $0.v) })
        ctx.stroke(ahead, with: .color(color.opacity(0.75)), style: StrokeStyle(lineWidth: width * 0.75, dash: [4, 4]))
    }
    guard let end = s.segs.last?.pts.last else { return }
    usageDot(ctx, at(end.t, end.y), color, ring)
}
private func usageDot(_ ctx: GraphicsContext, _ p: CGPoint, _ color: Color, _ ring: Color?) {
    func disc(_ r: CGFloat, _ c: Color) { ctx.fill(Path(ellipseIn: CGRect(x: p.x - r, y: p.y - r, width: r * 2, height: r * 2)), with: .color(c)) }
    if let ring { disc(6, ring); disc(4, color) } else { disc(2.5, color) }
}

/// The line of one window on its account's card: the chart's own line with no axes, 100% its top.
struct UsageSpark: View {
    let group: UGroup
    let series: USeries
    var body: some View {
        Canvas { ctx, size in
            ctx.fill(Path(CGRect(x: 0, y: size.height - 1, width: size.width, height: 1)), with: .color(Kit.hairline))
            usageLine(ctx, CGRect(x: 0, y: 4, width: size.width - 4, height: size.height - 5), group, series, usageColor(series.slot), width: 1.75, wash: 0.24, ring: nil)
        }.frame(height: 28).accessibilityHidden(true)
    }
}

/// A segmented control on a quiet well surface: active choice sits on a crisp card pill, every segment meets the 44 pt touch minimum.
private struct UsageChoices: View {
    let tag: String
    let items: [(id: String, word: String)]
    let lit: String
    let pick: (String) -> Void
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast

    var body: some View {
        let trackShape = RoundedRectangle(cornerRadius: Kit.Corner.inner + 2, style: .continuous)
        let pillShape = RoundedRectangle(cornerRadius: Kit.Corner.inner, style: .continuous)
        HStack(spacing: Kit.Space.hair) {
            ForEach(items, id: \.id) { i in
                let on = i.id == lit
                Button { pick(i.id) } label: {
                    Text(verbatim: i.word)
                        .font(Kit.TypeRole.detail.weight(on ? .semibold : .regular))
                        .foregroundStyle(on ? Kit.ink : Kit.secondary)
                        .lineLimit(1)
                        .padding(.horizontal, Kit.Space.medium)
                        .frame(minHeight: Kit.touch - 6)
                        .background {
                            if on {
                                pillShape.fill(Kit.card)
                                    .shadow(color: .black.opacity(scheme == .dark ? 0.28 : 0.08), radius: 2, y: 1)
                            }
                        }
                        .frame(minHeight: Kit.touch)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityAddTraits(on ? .isSelected : [])
                .accessibilityIdentifier("\(tag).\(i.id)")
            }
        }
        .padding(3)
        .background(Kit.well, in: trackShape)
        .overlay { if contrast == .increased { trackShape.strokeBorder(Kit.hairline, lineWidth: 1) } }
        .dChromeCap()
        .kitAnimation(Kit.Motion.quick, value: lit)
        .kitHaptic(.pick, trigger: lit)
    }
}

/// The chart on top of the Accounts page. Nothing until the hub sent one.
struct UsageChartCard: View {
    @Bindable var usage: UsageState
    @Environment(\.dynamicTypeSize) private var typeSize

    var body: some View {
        if let c = usage.chart, let g = c.groups.first(where: { $0.id == usage.group }) ?? c.groups.first {
            let shown = g.series.filter { usage.on($0) }
            let moment = shown.isEmpty ? nil : usage.finger.map { Usage.moment(g, g.from + (g.to - g.from) * $0, now: c.now) }
            let said = moment.map { t in Dictionary(shown.compactMap { s in Usage.at(s, t, near: g.near).map { (s.id, $0) } }, uniquingKeysWith: { a, _ in a }) } ?? [:]
            VStack(alignment: .leading, spacing: Kit.Space.medium) {
                ViewThatFits(in: .horizontal) {
                    HStack(spacing: Kit.Space.small) { groups(c, g); Spacer(minLength: Kit.Space.small); frames(c) }
                    VStack(alignment: .leading, spacing: Kit.Space.small) { groups(c, g); frames(c) }
                    VStack(alignment: .leading, spacing: Kit.Space.small) { ScrollView(.horizontal, showsIndicators: false) { groups(c, g) }; frames(c) }
                }
                let stampText = Text(verbatim: moment.map { Usage.head(c, g, $0, now: Tr.k("gpui.acct.now")) } ?? Usage.clock(c, c.now))
                    .dmono(12, bold: moment != nil)
                    .monospacedDigit()
                    .foregroundStyle(moment == nil ? Kit.tertiary : Kit.ink)
                    .accessibilityIdentifier("usage.when")
                ViewThatFits(in: .horizontal) {
                    HStack(spacing: Kit.Space.small) {
                        if moment != nil {
                            Circle().fill(Kit.accent).frame(width: 6, height: 6).accessibilityHidden(true)
                        }
                        stampText.lineLimit(1)
                        if let moment, moment > c.now {
                            Text(Tr.k("gpui.usage.at.pace")).font(Kit.TypeRole.meta).foregroundStyle(Kit.secondary).lineLimit(1)
                        }
                    }
                    VStack(alignment: .leading, spacing: Kit.Space.hair) {
                        HStack(spacing: Kit.Space.small) {
                            if moment != nil {
                                Circle().fill(Kit.accent).frame(width: 6, height: 6).accessibilityHidden(true)
                            }
                            stampText.fixedSize(horizontal: false, vertical: true)
                        }
                        if let moment, moment > c.now {
                            Text(Tr.k("gpui.usage.at.pace")).font(Kit.TypeRole.meta).foregroundStyle(Kit.secondary).fixedSize(horizontal: false, vertical: true)
                        }
                    }
                }
                UsagePlot(chart: c, group: g, shown: shown, moment: moment, said: said, waiting: usage.frame != c.frame, finger: $usage.finger)
                VStack(alignment: .leading, spacing: 0) {
                    ForEach(Array(g.series.enumerated()), id: \.element.id) { idx, s in
                        if idx > 0 { Rectangle().fill(Kit.hairline).frame(height: 1).padding(.leading, 24) }
                        Button { usage.press(s) } label: {
                            UsageRow(group: g, series: s, on: usage.on(s), moment: moment, said: said[s.id])
                        }
                        .buttonStyle(KitRowPress())
                        .accessibilityIdentifier("usage.line." + s.id)
                    }
                }
                if !c.hint.isEmpty {
                    Text(Tr.t(c.hint)).font(Kit.TypeRole.meta).foregroundStyle(Kit.tertiary).fixedSize(horizontal: false, vertical: true)
                }
            }
            .kitCard(padding: Kit.Space.gutter)
            .accessibilityElement(children: .contain)
            .accessibilityIdentifier("usage.chart")
        }
    }
    private func groups(_ c: UChart, _ g: UGroup) -> some View { UsageChoices(tag: "usage.group", items: c.groups.map { ($0.id, Tr.t($0.label)) }, lit: g.id) { usage.group = $0 }.fixedSize() }
    private func frames(_ c: UChart) -> some View { UsageChoices(tag: "usage.frame", items: c.frames.map { ($0, $0) }, lit: usage.frame) { usage.frame = $0 }.fixedSize() }
}

private struct UsagePlot: View {
    let chart: UChart
    let group: UGroup
    let shown: [USeries]
    let moment: Double?
    let said: [String: USaid]
    let waiting: Bool
    @Binding var finger: Double?
    /// the plot inside its axes, as last drawn: where a finger's place is measured
    @State private var gutter: CGFloat = 0
    @ScaledMetric(relativeTo: .footnote) private var small: CGFloat = 11
    @ScaledMetric(relativeTo: .footnote) private var tall: CGFloat = 216

    private static let right: CGFloat = 6
    private func word(_ s: String, _ c: Color) -> Text { Text(verbatim: s).font(.system(size: min(small, 18))).foregroundStyle(c) }

    var body: some View {
        let g = group, c = chart
        GeometryReader { box in
            // the axis's words set the plot's place, so a larger text size takes its room from the plot and is never cut
            let left = gutter + 8, width = max(box.size.width - left - Self.right, 1)
            Canvas { ctx, size in
                let ys = g.yticks.map { ($0.at, ctx.resolve(word($0.v, Kit.tertiary))) }, xs = g.xticks.map { ($0.at, ctx.resolve(word($0.v, Kit.tertiary))) }
                let nowWord = ctx.resolve(word(Tr.k("gpui.acct.now"), Kit.secondary)), free = CGSize(width: 400, height: 100)
                let nowSize = nowWord.measure(in: free), top: CGFloat = 7
                let r = CGRect(x: left, y: top, width: width, height: max(size.height - top - nowSize.height - 8, 1))
                func x(_ t: Double) -> CGFloat { r.minX + r.width * g.across(t) }
                func y(_ v: Double) -> CGFloat { r.minY + r.height * (1 - min(max(v / g.max, 0), 1)) }
                func rule(_ a: CGPoint, _ b: CGPoint, _ color: Color, _ w: CGFloat = 1, dash: [CGFloat] = []) {
                    var p = Path(); p.move(to: a); p.addLine(to: b); ctx.stroke(p, with: .color(color), style: StrokeStyle(lineWidth: w, dash: dash))
                }
                let at = x(c.now)
                ctx.fill(Path(CGRect(x: at, y: r.minY, width: max(r.maxX - at, 0), height: r.height)), with: .color(Kit.well.opacity(0.45)))
                for (v, t) in ys {
                    rule(CGPoint(x: r.minX, y: y(v)), CGPoint(x: r.maxX, y: y(v)), v == 0 ? usageRule : Kit.hairline, 0.5)
                    ctx.draw(t, at: CGPoint(x: left - 8, y: y(v)), anchor: .trailing)
                }
                rule(CGPoint(x: at, y: r.minY), CGPoint(x: at, y: r.maxY), usageRule)
                let wide = (xs.map { $0.1.measure(in: free).width }.max() ?? 0) + 14, gap = xs.count > 1 ? x(xs[1].0) - x(xs[0].0) : r.width, every = max(Int((wide / max(gap, 1)).rounded(.up)), 1)
                for (i, (t, w)) in xs.enumerated() where (xs.count - 1 - i) % every == 0 && abs(x(t) - at) > (wide + nowSize.width) / 2 {
                    let half = w.measure(in: free).width / 2
                    if x(t) + half <= size.width { ctx.draw(w, at: CGPoint(x: max(x(t), half), y: r.maxY + 6), anchor: .top) }
                }
                ctx.draw(nowWord, at: CGPoint(x: min(at, size.width - nowSize.width / 2), y: r.maxY + 6), anchor: .top)
                // a reset is a dashed line in the account's colour while they are few, a mark on the time axis when they would hatch the chart
                for s in shown {
                    let many = s.resetsAt.count > 8 || shown.count > 2, color = usageColor(s.slot)
                    for t in s.resetsAt + (s.reset > 0 && s.reset <= g.to ? [s.reset] : []) {
                        if many { rule(CGPoint(x: x(t), y: r.maxY - 6), CGPoint(x: x(t), y: r.maxY), color.opacity(0.8), 2) }
                        else { rule(CGPoint(x: x(t), y: r.minY), CGPoint(x: x(t), y: r.maxY), color.opacity(0.55), 1, dash: [2, 3]) }
                    }
                }
                for s in shown { usageLine(ctx, r, g, s, s.main ? usageColor(s.slot) : usageColor(s.slot).opacity(0.7), width: s.main ? 2 : 1.5, wash: shown.count == 1 ? 0.24 : shown.count <= 3 ? 0.13 : 0.08, ring: Kit.card) }
                if let moment {
                    rule(CGPoint(x: x(moment), y: r.minY), CGPoint(x: x(moment), y: r.maxY), Kit.secondary)
                    for s in shown { if let v = said[s.id] { usageDot(ctx, CGPoint(x: x(moment), y: y(v.y)), usageColor(s.slot), Kit.card) } }
                }
            }
            .contentShape(Rectangle())
            // along the chart it is read; up and down the page still scrolls
            .modifier(UsageScrub { p in finger = p.map { min(max(Double(($0 - left) / width), 0), 1) } })
        }
        .frame(height: min(tall, 300)).opacity(waiting ? 0.5 : 1)
        // the widest of the axis's words, measured where they are laid out
        .background(alignment: .topLeading) {
            ZStack { ForEach(g.yticks, id: \.at) { word($0.v, .clear).fixedSize() } }.hidden().onGeometryChange(for: CGFloat.self) { $0.size.width } action: { gutter = $0 }
        }
        .accessibilityElement().accessibilityIdentifier("usage.plot")
        .accessibilityLabel(Text(verbatim: streamed(Tr.t(g.label) + ": " + g.series.map { s in [s.name, Usage.more(g, s, window: Tr.t), s.text].filter { !$0.isEmpty }.joined(separator: " ") }.joined(separator: ", "))))
    }
}

/// A finger drawn across the chart, its place in the view's own points and nil once it is lifted; a drag that starts up or down stays the page's scroll.
private struct UsageScrub: ViewModifier {
    let moved: (CGFloat?) -> Void
    @State private var across: Bool?
    func body(content: Content) -> some View {
        if #available(iOS 18, *) { content.gesture(UsagePan(moved: moved)) }
        else {
            content.simultaneousGesture(DragGesture(minimumDistance: 8).onChanged { v in
                if across == nil { across = abs(v.translation.width) > abs(v.translation.height) }
                if across == true { moved(v.location.x) }
            }.onEnded { _ in across = nil; moved(nil) })
        }
    }
}
@available(iOS 18, *)
private struct UsagePan: UIGestureRecognizerRepresentable {
    let moved: (CGFloat?) -> Void
    final class Coordinator: NSObject, UIGestureRecognizerDelegate {
        func gestureRecognizerShouldBegin(_ g: UIGestureRecognizer) -> Bool {
            guard let pan = g as? UIPanGestureRecognizer else { return true }
            let v = pan.velocity(in: pan.view); return abs(v.x) > abs(v.y)
        }
    }
    func makeCoordinator(converter: CoordinateSpaceConverter) -> Coordinator { Coordinator() }
    func makeUIGestureRecognizer(context: Context) -> UIPanGestureRecognizer {
        let g = UIPanGestureRecognizer(); g.maximumNumberOfTouches = 1; g.delegate = context.coordinator; return g
    }
    func handleUIGestureRecognizerAction(_ g: UIPanGestureRecognizer, context: Context) {
        switch g.state { case .began, .changed: moved(context.converter.localLocation.x); default: moved(nil) }
    }
}

/// A line's row: its key and name, its reading, its pace and reset; while a finger reads the chart, what it said at that moment. A press shows or hides the line.
private struct UsageRow: View {
    let group: UGroup
    let series: USeries
    let on: Bool
    let moment: Double?
    let said: USaid?
    /// at the largest text the account has a line of its own, and the reset is written out
    @Environment(\.dynamicTypeSize) private var type

    var body: some View {
        let s = series, g = group, reading = moment != nil && on, large = type.isAccessibilitySize
        let more = Text(verbatim: streamed(Usage.more(g, s, window: Tr.t))).font(Kit.TypeRole.detail).foregroundStyle(Kit.secondary).lineLimit(1).truncationMode(.tail)
        let value = !reading ? s.text : said.map { g.tokens ? Usage.human($0.y) : ($0.ahead ? "≈" : "") + Usage.percent($0.y) } ?? "–"
        let facts = (reading ? said.map { Usage.facts(g, $0, moment ?? 0) } ?? [] : [s.pace, s.resets]).filter { !$0.isEmpty }.map { Tr.t($0) }.joined(separator: " · ")
        let tone = reading ? Kit.ink : s.tone == "bad" ? Kit.bad : s.runsOut || s.tone == "warn" ? Kit.warn : Kit.ink
        VStack(alignment: .leading, spacing: Kit.Space.hair) {
            HStack(spacing: Kit.Space.small) {
                Capsule()
                    .fill(on ? usageColor(s.slot) : Kit.hairline)
                    .frame(width: 16, height: s.main ? 4 : 3)
                if ProviderMarks.spec(s.provider) != nil { ProviderMark(provider: s.provider, size: 15) }
                Text(Tr.t(s.name)).font(Kit.TypeRole.row).foregroundStyle(Kit.ink).lineLimit(large ? 2 : 1).layoutPriority(1)
                if !large { more }
                Spacer(minLength: 0)
                if !large {
                    Text(verbatim: value).font(Kit.TypeRole.rowStrong).monospacedDigit().foregroundStyle(tone).lineLimit(1).layoutPriority(2)
                }
            }
            if large {
                Text(verbatim: value).font(Kit.TypeRole.rowStrong).monospacedDigit().foregroundStyle(tone).padding(.leading, 24)
            }
            if large && !Usage.more(g, s, window: { $0 }).isEmpty { more.padding(.leading, 24) }
            // the rows keep their height while the finger moves
            if !(facts + s.pace + s.resets).isEmpty {
                Text(verbatim: facts.isEmpty ? " " : facts)
                    .font(Kit.TypeRole.meta)
                    .foregroundStyle(Kit.secondary)
                    .lineLimit(large ? 2 : 1, reservesSpace: large)
                    .padding(.leading, 24)
            }
            if !s.note.isEmpty {
                Text(Tr.t(s.note))
                    .font(Kit.TypeRole.meta)
                    .foregroundStyle(s.runsOut ? Kit.warn : Kit.tertiary)
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(.leading, 24)
                    .opacity(reading ? 0 : 1)
            }
        }
        .padding(.vertical, Kit.Space.small)
        .frame(maxWidth: .infinity, minHeight: Kit.touch, alignment: .leading)
        .opacity(on ? 1 : 0.52)
        .contentShape(Rectangle())
        .accessibilityElement(children: .combine)
        .accessibilityAddTraits(on ? .isSelected : [])
        .kitHaptic(.pick, trigger: on)
    }
}
