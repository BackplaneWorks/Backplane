import SwiftUI

// MARK: - Wire Models (matches host `present/tokstats.rs` `usage` schema)

struct DUsageResponse: Decodable {
    let thread: String?
    let usage: DUsagePayload?
    let combo: DUsageCombo?
}

struct DUsageCombo: Decodable {
    let account: String?
    let left: Int?
    let tone: String?
}

struct DUsagePayload: Decodable {
    let kind: String?
    let botName: String?
    let model: String?
    let window: String?
    let ctx: DUsageCtx?
    let ctxNote: String?
    let feeds: [DUsageFeed]?
    let session: [DUsageSession]?
    let turns: [DUsageTurn]?
    let totals: [DUsageTotal]?
    let modelRoles: [DUsageModelRole]?
    let modelRolesTitle: String?
    let modelRolesTotal: String?
    let unpricedNote: String?
    let unpriced: [String]?
    let lanesNote: String?
    let budget: DUsageBudget?
    let actions: [DUsageAction]?
    let note: String?
}

struct DUsageCtx: Decodable {
    let big: String?
    let line: String?
    let room: String?
    let hint: String?
    let tip: String?
    let tone: String?
    let frac: Double?
}

struct DUsageFeed: Decodable, Identifiable {
    var id: String { "\(label ?? "")|\(value ?? "")" }
    let label: String?
    let value: String?
    let sub: String?
    let meter: String?
    let tip: String?
    let frac: Double?
}

struct DUsageSession: Decodable, Identifiable {
    var id: String { "\(label ?? "")|\(value ?? "")" }
    let label: String?
    let value: String?
    let tip: String?
}

struct DUsageTurnPart: Decodable, Identifiable {
    var id: String { key ?? label ?? UUID().uuidString }
    let key: String?
    let label: String?
    let short: String?
    let exact: String?
    let frac: Double?
}

struct DUsageTurn: Decodable, Identifiable {
    var id: String { "\(title ?? "")|\(live ?? false)|\(total ?? "")" }
    let title: String?
    let live: Bool?
    let total: String?
    let totalTip: String?
    let cost: String?
    let costTip: String?
    let meta: String?
    let parts: [DUsageTurnPart]?
}

struct DUsageSparkBar: Decodable {
    let frac: Double?
    let tokens: String?
    let model: String?
    let age: String?
    let colorIdx: Int?
    let tip: String?
}

struct DUsageTotal: Decodable, Identifiable {
    var id: String { title ?? UUID().uuidString }
    let title: String?
    let tokens: String?
    let cost: String?
    let sub: String?
    let taskDelta: String?
    let tip: String?
    let spark: [Double]?
    let sparkBars: [DUsageSparkBar]?
    let sparkTip: String?
}

struct DUsageModelRole: Decodable, Identifiable {
    var id: String { "\(model ?? "")|\(provider ?? "")" }
    let model: String?
    let provider: String?
    let roles: [String]?
    let turns: Int?
    let turnsLabel: String?
    let tokens: String?
    let cacheHitPct: Int?
    let cacheHitLabel: String?
    let cost: String?
    let priced: Bool?
    let share: Double?
    let colorIdx: Int?
    let input: String?
    let cacheRead: String?
    let output: String?
    let roleBreakdownLine: String?
    let tip: String?
}

struct DUsageBudgetButton: Decodable, Identifiable {
    var id: String { "\(action)|\(value ?? "")|\(label)" }
    let label: String
    let action: String
    let value: String?
}

struct DUsageBudget: Decodable {
    let limit: String?
    let spent: String?
    let frac: Double?
    let reached: Bool?
    let buttons: [DUsageBudgetButton]?
}

struct DUsageAction: Decodable, Identifiable {
    let id: String
    let label: String
    let tip: String?
}

// MARK: - Shared Pure Helpers (parity with GPUI usage.rs & Web usage-popover.ts)

enum DUsagePalette {
    static let input = BackplaneDesign.color(0x7446d0, 0xb48cff)
    static let queued = BackplaneDesign.color(0x127c84, 0x4fc1c9)
    static let waiting = BackplaneDesign.color(0xa3399a, 0xe07bd0)

    static func partColor(_ key: String?) -> Color {
        switch key {
        case "input": return input
        case "cread": return Kit.accent
        case "cwrite": return queued
        default: return Kit.good
        }
    }

    static func toneColor(_ tone: String?) -> Color {
        switch tone {
        case "bad": return Kit.bad
        case "warn": return Kit.warn
        default: return Kit.accent
        }
    }

    static func modelColor(_ idx: Int) -> Color {
        let palette: [Color] = [
            Kit.accent,
            input,
            Kit.good,
            queued,
            waiting,
            Kit.warn,
        ]
        return palette[abs(idx) % palette.count]
    }

    static func sparkBarHeight(_ frac: Double, maxHeight: CGFloat) -> CGFloat {
        let c = CGFloat(min(1, max(0, frac.isFinite ? frac : 0)))
        if c > 0 { return min(max(maxHeight, 2), max(2, c * maxHeight)) }
        return 1
    }

    static func compactUnpricedNote(_ u: DUsagePayload) -> String {
        if let n = u.unpricedNote?.trimmingCharacters(in: .whitespacesAndNewlines), !n.isEmpty { return n }
        let items = (u.unpriced ?? [])
            .map { $0.replacingOccurrences(of: "No cost data for ", with: "").trimmingCharacters(in: .whitespacesAndNewlines) }
            .filter { !$0.isEmpty }
        guard !items.isEmpty else { return "" }
        if items.count == 1 { return "1 model has no published rate: \(items[0])" }
        if items.count <= 3 { return "\(items.count) models have no published rate: \(items.joined(separator: ", "))" }
        return "\(items.count) models have no published rate: \(items.prefix(2).joined(separator: ", ")), +\(items.count - 2) more"
    }

    static func shortTokenCount(_ raw: String) -> String {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        let digits = trimmed.replacingOccurrences(of: ",", with: "")
        guard let n = Double(digits), trimmed.allSatisfy({ $0.isNumber || $0 == "," }) else {
            return trimmed
        }
        if n >= 1_000_000_000 { return String(format: "%.1fB", n / 1_000_000_000) }
        if n >= 1_000_000 { return String(format: n >= 100_000_000 ? "%.0fM" : "%.1fM", n / 1_000_000) }
        if n >= 1_000 { return String(format: n >= 100_000 ? "%.0fk" : "%.1fk", n / 1_000) }
        return "\(Int(n))"
    }

    static func modelBreakdown(_ mr: DUsageModelRole) -> [(key: String, label: String, value: String)] {
        if let i = mr.input, !i.isEmpty, let c = mr.cacheRead, !c.isEmpty, let o = mr.output, !o.isEmpty {
            return [("input", "Input", i), ("cread", "Cache read", c), ("out", "Output", o)]
        }
        guard let tip = mr.tip, !tip.isEmpty else { return [] }
        func capture(_ pattern: String) -> String? {
            guard let re = try? NSRegularExpression(pattern: pattern, options: [.caseInsensitive]),
                  let m = re.firstMatch(in: tip, range: NSRange(tip.startIndex..., in: tip)),
                  m.numberOfRanges > 1,
                  let r = Range(m.range(at: 1), in: tip)
            else { return nil }
            return shortTokenCount(String(tip[r]))
        }
        let inp = capture(#"([\d.,]+[kMB]?)\s+in\b"#) ?? capture(#"Input\s+([\d.,]+[kMB]?)"#)
        let cread = capture(#"([\d.,]+[kMB]?)\s+cache\b"#) ?? capture(#"Cache(?:\s+read)?\s+([\d.,]+[kMB]?)"#)
        let out = capture(#"([\d.,]+[kMB]?)\s+out\b"#) ?? capture(#"Output\s+([\d.,]+[kMB]?)"#)
        var cells: [(key: String, label: String, value: String)] = []
        if let inp { cells.append(("input", "Input", inp)) }
        if let cread { cells.append(("cread", "Cache read", cread)) }
        if let out { cells.append(("out", "Output", out)) }
        return cells
    }
}

// MARK: - Wrapping Flow Layout for Role Chips (zero clipping on iPhone SE)

struct DUsageFlowLayout: Layout {
    var spacing: CGFloat = 6
    var lineSpacing: CGFloat = 6

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let maxW = proposal.width ?? .infinity
        var x: CGFloat = 0
        var y: CGFloat = 0
        var lineH: CGFloat = 0
        var maxLineW: CGFloat = 0
        for v in subviews {
            let s = v.sizeThatFits(.unspecified)
            if x > 0 && x + s.width > maxW {
                maxLineW = max(maxLineW, x - spacing)
                x = 0
                y += lineH + lineSpacing
                lineH = 0
            }
            x += s.width + spacing
            lineH = max(lineH, s.height)
        }
        maxLineW = max(maxLineW, max(0, x - spacing))
        return CGSize(width: proposal.width ?? maxLineW, height: y + lineH)
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        var x = bounds.minX
        var y = bounds.minY
        var lineH: CGFloat = 0
        for v in subviews {
            let s = v.sizeThatFits(.unspecified)
            if x > bounds.minX && x + s.width > bounds.maxX {
                x = bounds.minX
                y += lineH + lineSpacing
                lineH = 0
            }
            v.place(at: CGPoint(x: x, y: y), proposal: ProposedViewSize(s))
            x += s.width + spacing
            lineH = max(lineH, s.height)
        }
    }
}

// MARK: - Sheet Wrapper (fetches `thread.usage` over data/1)

struct DUsageSheet: View {
    let client: DataClient
    let thread: String
    var memory: DMemory?
    var onSwitchModel: () -> Void = {}
    var onCompact: () -> Void = {}

    @Environment(\.dismiss) private var dismiss
    @State private var payload: DUsagePayload?
    @State private var combo: DUsageCombo?
    @State private var busy = false
    @State private var problem = ""
    /// Why the hub did not take a budget button; stays until the next press (`load` clears only `problem`).
    @State private var refused = ""

    var body: some View {
        NavigationStack {
            sheetContent
                .safeAreaInset(edge: .top, spacing: 0) {
                    if let memory, payload == nil {
                        MemoryBar(m: memory)
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .padding(.horizontal, Kit.Space.gutter)
                            .padding(.vertical, Kit.Space.medium)
                    }
                }
                .safeAreaInset(edge: .top, spacing: 0) {
                    let banner = UsageNotice.banner(hasFigures: payload != nil, read: problem, action: refused)
                    if !banner.isEmpty {
                        HStack(alignment: .top, spacing: Kit.Space.small) {
                            Image(systemName: "exclamationmark.circle.fill").foregroundStyle(Kit.bad)
                            Text(streamed(banner)).font(Kit.TypeRole.detail).foregroundStyle(Kit.bad)
                        }
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding(.horizontal, Kit.Space.gutter)
                        .padding(.vertical, Kit.Space.small)
                        .background(Kit.card)
                        .accessibilityIdentifier("usage.refused")
                    }
                }
                .navigationTitle(Tr.t("Usage & Models"))
                .navigationBarTitleDisplayMode(.inline)
                .toolbarBackground(Kit.ground, for: .navigationBar)
                .toolbarBackground(.visible, for: .navigationBar)
                .toolbar {
                    ToolbarItem(placement: .cancellationAction) {
                        Button(Tr.t("Close")) { dismiss() }.accessibilityIdentifier("data.usage.close")
                    }
                    ToolbarItem(placement: .primaryAction) {
                        Button { Task { await load() } } label: { Image(systemName: "arrow.clockwise") }
                            .disabled(busy)
                            .accessibilityLabel(Tr.t("Refresh"))
                    }
                }
                .task { await load() }
        }
        .dataSheet()
    }

    @ViewBuilder private var sheetContent: some View {
        if let payload {
            DUsageContentView(
                usage: payload,
                combo: combo,
                memory: memory,
                onAction: { id in
                    if id == "model" { onSwitchModel() }
                    else if id == "compact" { onCompact() }
                },
                onBudgetAction: { action, value in
                    Task {
                        struct Ok: Decodable {}
                        refused = ""
                        do { let _: Ok = try await client.call("thread.budget", ["thread": thread, "action": action, "value": value]) }
                        catch { refused = client.conn == .online ? Tr.t(error.localizedDescription) : Tr.t("Not connected to the hub.") }
                        await load()
                    }
                }
            )
        } else if busy {
            VStack(spacing: Kit.Space.medium) {
                ProgressView()
                Text(Tr.t("Loading usage…")).font(Kit.TypeRole.detail).foregroundStyle(Kit.secondary)
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .background(Kit.ground)
        } else if !problem.isEmpty {
            VStack(spacing: Kit.Space.medium) {
                Image(systemName: "exclamationmark.triangle.fill")
                    .font(.title2)
                    .foregroundStyle(Kit.bad)
                    .accessibilityHidden(true)
                Text(verbatim: problem)
                    .font(Kit.TypeRole.detail)
                    .foregroundStyle(Kit.bad)
                    .multilineTextAlignment(.center)
                Button(Tr.t("Retry")) { Task { await load() } }
                    .buttonStyle(KitButton(kind: .tinted))
            }
            .padding(Kit.Space.large)
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .background(Kit.ground)
        } else {
            VStack(spacing: Kit.Space.small) {
                Image(systemName: "chart.bar")
                    .font(.title2)
                    .foregroundStyle(Kit.tertiary)
                    .accessibilityHidden(true)
                Text(Tr.t("No usage data yet.")).font(Kit.TypeRole.detail).foregroundStyle(Kit.secondary)
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .background(Kit.ground)
        }
    }

    @MainActor private func load() async {
        guard !busy else { return }
        busy = true
        problem = ""
        defer { busy = false }
        do {
            let res: DUsageResponse = try await client.call("thread.usage", ["thread": thread])
            payload = res.usage
            combo = res.combo
        } catch {
            problem = error.localizedDescription
        }
    }
}

// MARK: - Pure Content View (reused in live sheet + snapshot tests)

struct DUsageContentView: View {
    let usage: DUsagePayload
    var combo: DUsageCombo? = nil
    var memory: DMemory? = nil
    var initialSelectedSpark: Int? = nil
    var initialExpandedModel: Int? = nil
    var onAction: (String) -> Void = { _ in }
    var onBudgetAction: (String, String) -> Void = { _, _ in }

    @Environment(\.dynamicTypeSize) private var typeSize
    @State private var selectedSparkIdx: Int? = nil
    @State private var expandedModelIdx: Int? = nil

    init(
        usage: DUsagePayload,
        combo: DUsageCombo? = nil,
        memory: DMemory? = nil,
        initialSelectedSpark: Int? = nil,
        initialExpandedModel: Int? = nil,
        onAction: @escaping (String) -> Void = { _ in },
        onBudgetAction: @escaping (String, String) -> Void = { _, _ in }
    ) {
        self.usage = usage
        self.combo = combo
        self.memory = memory
        self.initialSelectedSpark = initialSelectedSpark
        self.initialExpandedModel = initialExpandedModel
        self.onAction = onAction
        self.onBudgetAction = onBudgetAction
        _selectedSparkIdx = State(initialValue: initialSelectedSpark)
        _expandedModelIdx = State(initialValue: initialExpandedModel)
    }

    var body: some View {
        ScrollView {
            sectionsBody
        }
        .background(Kit.ground)
        .accessibilityIdentifier("data.usage.sheet")
    }

    var sectionsBody: some View {
        VStack(alignment: .leading, spacing: Kit.Space.gutter) {
            contextCard
            if let memory { MemoryBar(m: memory).kitCard(padding: Kit.Space.gutter) }
            if let feeds = usage.feeds, !feeds.isEmpty || !(usage.session ?? []).isEmpty {
                feedsCard(feeds: feeds, session: usage.session ?? [])
            }
            if let turns = usage.turns, !turns.isEmpty {
                ForEach(turns) { turn in turnCard(turn) }
            }
            if let tots = usage.totals, !tots.isEmpty {
                totalsCard(tots)
            }
            if let mrs = usage.modelRoles, !mrs.isEmpty {
                modelsRolesCard(mrs)
            } else {
                let note = DUsagePalette.compactUnpricedNote(usage)
                if !note.isEmpty {
                    Text(Tr.t(note)).font(Kit.TypeRole.meta).foregroundStyle(Kit.secondary).kitCard(padding: Kit.Space.medium)
                }
            }
            if let budget = usage.budget {
                budgetCard(budget)
            }
            footerCard
        }
        .padding(.horizontal, Kit.Space.gutter)
        .padding(.vertical, Kit.Space.medium)
    }

    // MARK: Section 1 — Hero Context Window

    private var contextCard: some View {
        VStack(alignment: .leading, spacing: Kit.Space.medium) {
            ViewThatFits(in: .horizontal) {
                HStack(alignment: .firstTextBaseline, spacing: Kit.Space.small) {
                    Text(verbatim: usage.model ?? "").font(Kit.TypeRole.title).foregroundStyle(Kit.ink)
                    if let w = usage.window, !w.isEmpty {
                        Text(Tr.t(w)).font(Kit.TypeRole.meta).foregroundStyle(Kit.secondary).fixedSize()
                    }
                    Spacer(minLength: Kit.Space.tight)
                    if let bn = usage.botName, !bn.isEmpty {
                        Text(verbatim: bn).dmono(12).foregroundStyle(Kit.tertiary).fixedSize()
                    }
                }
                VStack(alignment: .leading, spacing: Kit.Space.hair) {
                    Text(verbatim: usage.model ?? "").font(Kit.TypeRole.title).foregroundStyle(Kit.ink).fixedSize(horizontal: false, vertical: true)
                    HStack(spacing: Kit.Space.small) {
                        if let w = usage.window, !w.isEmpty { Text(Tr.t(w)).font(Kit.TypeRole.meta).foregroundStyle(Kit.secondary) }
                        if let bn = usage.botName, !bn.isEmpty { Text(verbatim: bn).dmono(12).foregroundStyle(Kit.tertiary) }
                    }
                }
            }

            if let ctx = usage.ctx {
                let tone = DUsagePalette.toneColor(ctx.tone)
                let frac = min(1, max(0, ctx.frac ?? 0))
                ViewThatFits(in: .horizontal) {
                    HStack(alignment: .firstTextBaseline, spacing: Kit.Space.small) {
                        Text(verbatim: ctx.big ?? "").dmono(28, bold: true).monospacedDigit().foregroundStyle(tone)
                        if let line = ctx.line, !line.isEmpty {
                            Text(Tr.t(line)).font(Kit.TypeRole.detail).foregroundStyle(Kit.secondary)
                        }
                        Spacer(minLength: Kit.Space.tight)
                        if let room = ctx.room, !room.isEmpty {
                            Text(Tr.t(room)).dmono(12).monospacedDigit().foregroundStyle(Kit.secondary)
                        }
                    }
                    VStack(alignment: .leading, spacing: Kit.Space.tight) {
                        Text(verbatim: ctx.big ?? "").dmono(28, bold: true).monospacedDigit().foregroundStyle(tone)
                        if let line = ctx.line, !line.isEmpty {
                            Text(Tr.t(line)).font(Kit.TypeRole.detail).foregroundStyle(Kit.secondary)
                        }
                        if let room = ctx.room, !room.isEmpty {
                            Text(Tr.t(room)).dmono(12).monospacedDigit().foregroundStyle(Kit.secondary)
                        }
                    }
                }
                GeometryReader { g in
                    ZStack(alignment: .leading) {
                        Capsule().fill(Kit.well)
                        Capsule().fill(tone).frame(width: max(frac > 0 ? 6 : 0, g.size.width * CGFloat(frac)))
                    }
                }
                .frame(height: 8)
                if let hint = ctx.hint, !hint.isEmpty {
                    Text(Tr.t(hint)).font(Kit.TypeRole.meta).foregroundStyle(Kit.secondary).fixedSize(horizontal: false, vertical: true)
                }
            } else if let note = usage.ctxNote, !note.isEmpty {
                Text(Tr.t(note)).font(Kit.TypeRole.detail).foregroundStyle(Kit.secondary)
            }
        }
        .kitCard(padding: Kit.Space.gutter)
    }

    // MARK: Section 2 — Bot Feeds & Session

    private func feedsCard(feeds: [DUsageFeed], session: [DUsageSession]) -> some View {
        VStack(alignment: .leading, spacing: Kit.Space.medium) {
            KitSectionHeader(title: Tr.t("Each turn starts with"))
            ForEach(feeds) { f in
                feedRow(f)
            }
            if !session.isEmpty {
                DUsageFlowLayout(spacing: Kit.Space.medium, lineSpacing: Kit.Space.tight) {
                    ForEach(session) { s in
                        HStack(spacing: Kit.Space.tight) {
                            Text(Tr.t(s.label ?? "")).font(Kit.TypeRole.meta).foregroundStyle(Kit.secondary)
                            Text(Tr.t(s.value ?? "")).font(Kit.TypeRole.meta.weight(.semibold)).foregroundStyle(Kit.ink)
                        }
                    }
                }
                .padding(.top, Kit.Space.hair)
            }
        }
        .kitCard(padding: Kit.Space.gutter)
    }

    @ViewBuilder private func feedRow(_ f: DUsageFeed) -> some View {
        let large = typeSize.isAccessibilitySize
        if large {
            VStack(alignment: .leading, spacing: Kit.Space.hair) {
                Text(Tr.t(f.label ?? "")).font(Kit.TypeRole.meta.weight(.medium)).foregroundStyle(Kit.secondary)
                Text(Tr.t(f.value ?? "")).font(Kit.TypeRole.detail).foregroundStyle(Kit.ink).fixedSize(horizontal: false, vertical: true)
                if let sub = f.sub, !sub.isEmpty {
                    Text(Tr.t(sub)).font(Kit.TypeRole.meta).foregroundStyle(Kit.secondary).fixedSize(horizontal: false, vertical: true)
                }
                if let meter = f.meter, !meter.isEmpty {
                    Text(verbatim: meter).dmono(12).monospacedDigit().foregroundStyle(Kit.secondary)
                }
            }
        } else {
            HStack(alignment: .center, spacing: Kit.Space.small) {
                Text(Tr.t(f.label ?? ""))
                    .font(Kit.TypeRole.meta.weight(.medium))
                    .foregroundStyle(Kit.secondary)
                    .frame(width: 86, alignment: .leading)
                VStack(alignment: .leading, spacing: Kit.Space.hair) {
                    Text(Tr.t(f.value ?? "")).font(Kit.TypeRole.detail).foregroundStyle(Kit.ink).fixedSize(horizontal: false, vertical: true)
                    if let sub = f.sub, !sub.isEmpty {
                        Text(Tr.t(sub)).font(Kit.TypeRole.meta).foregroundStyle(Kit.secondary).fixedSize(horizontal: false, vertical: true)
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                if let meter = f.meter, !meter.isEmpty {
                    Text(verbatim: meter).dmono(12).monospacedDigit().foregroundStyle(Kit.secondary)
                }
                if let frac = f.frac {
                    GeometryReader { g in
                        ZStack(alignment: .leading) {
                            Capsule().fill(Kit.well)
                            Capsule().fill(Kit.secondary).frame(width: g.size.width * CGFloat(min(1, max(0.04, frac))))
                        }
                    }
                    .frame(width: 38, height: 5)
                }
            }
        }
    }

    // MARK: Section 3 — Live / Last Turn

    private func turnCard(_ turn: DUsageTurn) -> some View {
        let cols = typeSize.isAccessibilitySize
            ? [GridItem(.flexible())]
            : [GridItem(.flexible(), spacing: Kit.Space.medium), GridItem(.flexible(), spacing: Kit.Space.medium)]
        return VStack(alignment: .leading, spacing: Kit.Space.medium) {
            HStack(alignment: .center, spacing: Kit.Space.small) {
                if turn.live == true {
                    Circle().fill(Kit.accent).frame(width: 7, height: 7).accessibilityHidden(true)
                }
                KitSectionHeader(title: Tr.t(turn.title ?? "")) {
                    HStack(spacing: Kit.Space.tight) {
                        Text(verbatim: turn.total ?? "").dmono(13, bold: true).monospacedDigit().foregroundStyle(Kit.ink)
                        if let cost = turn.cost, !cost.isEmpty {
                            Text(verbatim: "·").dmono(13).foregroundStyle(Kit.tertiary)
                            Text(verbatim: cost).dmono(13, bold: true).monospacedDigit().foregroundStyle(Kit.ink)
                        }
                    }
                    .fixedSize()
                }
            }

            if let parts = turn.parts, !parts.isEmpty {
                GeometryReader { g in
                    HStack(spacing: 1) {
                        ForEach(parts.filter { ($0.frac ?? 0) > 0 }) { p in
                            Rectangle()
                                .fill(DUsagePalette.partColor(p.key))
                                .frame(width: g.size.width * CGFloat(p.frac ?? 0))
                        }
                    }
                    .clipShape(Capsule())
                    .background(Capsule().fill(Kit.well))
                }
                .frame(height: 8)

                LazyVGrid(columns: cols, spacing: Kit.Space.small) {
                    ForEach(parts) { p in
                        HStack(spacing: Kit.Space.small) {
                            Circle().fill(DUsagePalette.partColor(p.key)).frame(width: 8, height: 8)
                            Text(Tr.t(p.label ?? "")).font(Kit.TypeRole.meta).foregroundStyle(Kit.secondary).lineLimit(typeSize.isAccessibilitySize ? 2 : 1)
                            Spacer(minLength: Kit.Space.tight)
                            Text(verbatim: p.short ?? "").dmono(12).monospacedDigit().foregroundStyle(Kit.ink).fixedSize()
                        }
                    }
                }
            }

            if let meta = turn.meta, !meta.isEmpty {
                Text(Tr.t(meta)).font(Kit.TypeRole.meta).foregroundStyle(Kit.secondary).fixedSize(horizontal: false, vertical: true)
            }
        }
        .kitCard(padding: Kit.Space.gutter)
    }

    // MARK: Section 4 — Totals (2-col max) + Interactive 24-Turn Sparkline

    private func totalsCard(_ tots: [DUsageTotal]) -> some View {
        VStack(alignment: .leading, spacing: Kit.Space.medium) {
            HStack(alignment: .top, spacing: Kit.Space.medium) {
                ForEach(Array(tots.enumerated()), id: \.offset) { idx, tot in
                    if idx > 0 { Rectangle().fill(Kit.hairline).frame(width: 1) }
                    VStack(alignment: .leading, spacing: Kit.Space.tight) {
                        Text(Tr.t(tot.title ?? "")).font(Kit.TypeRole.meta.weight(.semibold)).foregroundStyle(Kit.secondary)
                        HStack(alignment: .firstTextBaseline, spacing: Kit.Space.tight) {
                            Text(verbatim: tot.tokens ?? "").dmono(20, bold: true).monospacedDigit().foregroundStyle(Kit.ink)
                            if let t = tot.tokens, !t.isEmpty {
                                Text(Tr.t("tokens")).font(Kit.TypeRole.meta).foregroundStyle(Kit.secondary)
                            }
                        }
                        if let cost = tot.cost, !cost.isEmpty {
                            Text(Tr.t(cost)).dmono(13, bold: true).monospacedDigit().foregroundStyle(Kit.ink)
                        }
                        if let sub = tot.sub, !sub.isEmpty {
                            let segs = Tr.t(sub).components(separatedBy: " · ").map { $0.trimmingCharacters(in: .whitespaces) }.filter { !$0.isEmpty }
                            VStack(alignment: .leading, spacing: Kit.Space.hair) {
                                ForEach(Array(segs.enumerated()), id: \.offset) { _, seg in
                                    Text(verbatim: seg).font(Kit.TypeRole.meta).foregroundStyle(Kit.secondary).fixedSize(horizontal: false, vertical: true)
                                }
                            }
                        }
                        if let delta = tot.taskDelta, !delta.isEmpty {
                            Text(Tr.t(delta)).font(Kit.TypeRole.meta).foregroundStyle(Kit.secondary).fixedSize(horizontal: false, vertical: true)
                        }
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                }
            }

            if let first = tots.first {
                sparklineBlock(first)
            }
        }
        .kitCard(padding: Kit.Space.gutter)
    }

    @ViewBuilder
    private func sparklineBlock(_ tot: DUsageTotal) -> some View {
        let bars = tot.sparkBars ?? []
        let legacy = tot.spark ?? []
        if !bars.isEmpty {
            let distinctModels: [(model: String, colorIdx: Int)] = bars.reduce(into: []) { acc, b in
                if let m = b.model, !m.isEmpty, !acc.contains(where: { $0.model == m }) {
                    acc.append((m, b.colorIdx ?? 0))
                }
            }
            let multiModel = distinctModels.count > 1
            let activeBar: DUsageSparkBar? = selectedSparkIdx.flatMap { bars.indices.contains($0) ? bars[$0] : nil }

            VStack(alignment: .leading, spacing: Kit.Space.small) {
                if let tip = tot.sparkTip, !tip.isEmpty {
                    Text(Tr.t(tip)).font(Kit.TypeRole.meta.weight(.medium)).foregroundStyle(Kit.secondary)
                }
                if let ab = activeBar {
                    let summary = ab.tip ?? [ab.tokens, ab.model, ab.age].compactMap { $0 }.filter { !$0.isEmpty }.joined(separator: " · ")
                    Text(verbatim: summary)
                        .dmono(12)
                        .monospacedDigit()
                        .foregroundStyle(Kit.ink)
                        .fixedSize(horizontal: false, vertical: true)
                        .padding(.horizontal, Kit.Space.small)
                        .padding(.vertical, Kit.Space.tight)
                        .background(Kit.well, in: RoundedRectangle(cornerRadius: Kit.Corner.inner, style: .continuous))
                }

                HStack(alignment: .bottom, spacing: 2) {
                    ForEach(Array(bars.enumerated()), id: \.offset) { idx, bar in
                        let frac = bar.frac ?? 0
                        let h = DUsagePalette.sparkBarHeight(frac, maxHeight: 32)
                        let col = multiModel ? DUsagePalette.modelColor(bar.colorIdx ?? 0) : Kit.accent
                        let isSel = selectedSparkIdx == idx
                        Button {
                            selectedSparkIdx = isSel ? nil : idx
                        } label: {
                            VStack(spacing: 0) {
                                Spacer(minLength: 0)
                                RoundedRectangle(cornerRadius: 2, style: .continuous)
                                    .fill(col.opacity(frac > 0 ? (isSel ? 1.0 : 0.82) : 0.25))
                                    .frame(height: h)
                            }
                            .frame(maxWidth: .infinity, minHeight: Kit.touch)
                            .background(isSel ? Kit.well : .clear, in: RoundedRectangle(cornerRadius: 4, style: .continuous))
                            .contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                        .accessibilityLabel(streamed(bar.tip ?? "\(bar.tokens ?? "") \(bar.model ?? "")"))
                    }
                }
                .frame(height: Kit.touch)
                .kitHaptic(.pick, trigger: selectedSparkIdx)

                if multiModel {
                    DUsageFlowLayout(spacing: Kit.Space.medium, lineSpacing: Kit.Space.tight) {
                        ForEach(Array(distinctModels.prefix(4).enumerated()), id: \.offset) { _, dm in
                            HStack(spacing: Kit.Space.tight) {
                                Circle().fill(DUsagePalette.modelColor(dm.colorIdx)).frame(width: 7, height: 7)
                                Text(verbatim: dm.model).dmono(11).foregroundStyle(Kit.secondary)
                            }
                        }
                    }
                }
            }
            .padding(.top, Kit.Space.tight)
        } else if !legacy.isEmpty {
            VStack(alignment: .leading, spacing: Kit.Space.small) {
                if let tip = tot.sparkTip, !tip.isEmpty {
                    Text(Tr.t(tip)).font(Kit.TypeRole.meta.weight(.medium)).foregroundStyle(Kit.secondary)
                }
                HStack(alignment: .bottom, spacing: 2) {
                    ForEach(Array(legacy.enumerated()), id: \.offset) { _, v in
                        let h = DUsagePalette.sparkBarHeight(v, maxHeight: 24)
                        RoundedRectangle(cornerRadius: 2, style: .continuous)
                            .fill(Kit.accent.opacity(0.75))
                            .frame(maxWidth: .infinity, minHeight: h, maxHeight: h)
                    }
                }
                .frame(height: 24)
            }
        }
    }

    // MARK: Section 5 — Unified "Models & Roles"

    private func modelsRolesCard(_ mrs: [DUsageModelRole]) -> some View {
        let unpricedNote = DUsagePalette.compactUnpricedNote(usage)
        return VStack(alignment: .leading, spacing: Kit.Space.medium) {
            KitSectionHeader(title: Tr.t(usage.modelRolesTitle ?? "Models & roles")) {
                Text(usage.modelRolesTotal ?? Tr.t("TOKENS · COST"))
                    .dmono(11)
                    .monospacedDigit()
                    .foregroundStyle(Kit.tertiary)
            }

            VStack(spacing: 0) {
                ForEach(Array(mrs.enumerated()), id: \.offset) { idx, mr in
                    if idx > 0 { Rectangle().fill(Kit.hairline).frame(height: 1) }
                    modelRoleRow(mr, idx: idx)
                }
            }

            if !unpricedNote.isEmpty {
                Text(Tr.t(unpricedNote)).font(Kit.TypeRole.meta).foregroundStyle(Kit.secondary).fixedSize(horizontal: false, vertical: true)
            }
            if let ln = usage.lanesNote, !ln.isEmpty {
                Text(Tr.t(ln)).font(Kit.TypeRole.meta).foregroundStyle(Kit.secondary).fixedSize(horizontal: false, vertical: true)
            }
        }
        .kitCard(padding: Kit.Space.gutter)
        .kitAnimation(Kit.Motion.quick, value: expandedModelIdx)
        .kitHaptic(.pick, trigger: expandedModelIdx)
    }

    private func modelRoleRow(_ mr: DUsageModelRole, idx: Int) -> some View {
        let col = DUsagePalette.modelColor(mr.colorIdx ?? idx)
        let costText = (mr.priced == false || (mr.cost ?? "").isEmpty) ? "—" : (mr.cost ?? "—")
        let meta = [mr.turnsLabel, mr.cacheHitLabel].compactMap { $0 }.filter { !$0.isEmpty }.joined(separator: " · ")
        let expandable = !DUsagePalette.modelBreakdown(mr).isEmpty || !(mr.tip ?? "").isEmpty
        let isExpanded = expandedModelIdx == idx

        return VStack(alignment: .leading, spacing: Kit.Space.small) {
            HStack(alignment: .center, spacing: Kit.Space.small) {
                Circle().fill(col).frame(width: 8, height: 8)
                VStack(alignment: .leading, spacing: Kit.Space.hair) {
                    Text(verbatim: mr.model ?? "").font(Kit.TypeRole.rowStrong).foregroundStyle(Kit.ink).fixedSize(horizontal: false, vertical: true)
                    if let pv = mr.provider, !pv.isEmpty {
                        Text(verbatim: pv).font(Kit.TypeRole.meta).foregroundStyle(Kit.secondary)
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                if !typeSize.isAccessibilitySize {
                    HStack(spacing: Kit.Space.small) {
                        Text(verbatim: mr.tokens ?? "").dmono(13, bold: true).monospacedDigit().foregroundStyle(Kit.ink).fixedSize()
                        Text(verbatim: costText).dmono(13).monospacedDigit().foregroundStyle(Kit.secondary).frame(minWidth: 54, alignment: .trailing).fixedSize()
                    }
                }
                if expandable {
                    Image(systemName: isExpanded ? "chevron.up" : "chevron.down")
                        .font(.caption2.weight(.semibold))
                        .foregroundStyle(Kit.tertiary)
                        .accessibilityHidden(true)
                }
            }
            if typeSize.isAccessibilitySize {
                HStack(spacing: Kit.Space.medium) {
                    Text(verbatim: mr.tokens ?? "").dmono(13, bold: true).monospacedDigit().foregroundStyle(Kit.ink)
                    Text(verbatim: costText).dmono(13).monospacedDigit().foregroundStyle(Kit.secondary)
                }
                .padding(.leading, Kit.Space.gutter)
            }

            let roles = mr.roles ?? []
            if !roles.isEmpty || !meta.isEmpty {
                VStack(alignment: .leading, spacing: Kit.Space.tight) {
                    if !roles.isEmpty {
                        DUsageFlowLayout(spacing: Kit.Space.tight, lineSpacing: Kit.Space.tight) {
                            ForEach(roles, id: \.self) { role in
                                Text(Tr.t(role))
                                    .font(Kit.TypeRole.meta.weight(.medium))
                                    .foregroundStyle(Kit.secondary)
                                    .padding(.horizontal, Kit.Space.small)
                                    .padding(.vertical, 3)
                                    .background(Kit.well, in: Capsule())
                            }
                        }
                    }
                    if !meta.isEmpty {
                        Text(verbatim: meta).dmono(11).monospacedDigit().foregroundStyle(Kit.secondary)
                    }
                }
                .padding(.leading, Kit.Space.gutter)
            }

            if let share = mr.share, share > 0 {
                GeometryReader { g in
                    ZStack(alignment: .leading) {
                        Capsule().fill(Kit.well)
                        Capsule().fill(col.opacity(0.8)).frame(width: g.size.width * CGFloat(min(1, max(0.03, share))))
                    }
                }
                .frame(height: 3)
                .padding(.leading, Kit.Space.gutter)
            }

            if isExpanded {
                expandedModelDetail(mr)
            }
        }
        .padding(.vertical, Kit.Space.small + Kit.Space.hair)
        .frame(maxWidth: .infinity, minHeight: Kit.touch, alignment: .leading)
        .contentShape(Rectangle())
        .onTapGesture {
            if expandable { expandedModelIdx = isExpanded ? nil : idx }
        }
    }

    @ViewBuilder private func expandedModelDetail(_ mr: DUsageModelRole) -> some View {
        let cells = DUsagePalette.modelBreakdown(mr)
        if let rb = mr.roleBreakdownLine, !rb.isEmpty {
            Text(verbatim: rb).dmono(11).monospacedDigit().foregroundStyle(Kit.secondary)
                .fixedSize(horizontal: false, vertical: true)
                .padding(.leading, Kit.Space.gutter)
        }
        if !cells.isEmpty {
            Group {
                if typeSize.isAccessibilitySize {
                    VStack(alignment: .leading, spacing: Kit.Space.small) {
                        ForEach(Array(cells.enumerated()), id: \.offset) { _, cell in
                            HStack(spacing: Kit.Space.small) {
                                Circle().fill(DUsagePalette.partColor(cell.key)).frame(width: 6, height: 6)
                                Text(Tr.t(cell.label)).font(Kit.TypeRole.meta).foregroundStyle(Kit.secondary)
                                Spacer(minLength: Kit.Space.tight)
                                Text(verbatim: cell.value).dmono(13, bold: true).monospacedDigit().foregroundStyle(Kit.ink)
                            }
                        }
                    }
                } else {
                    HStack(spacing: Kit.Space.small) {
                        ForEach(Array(cells.enumerated()), id: \.offset) { _, cell in
                            VStack(alignment: .leading, spacing: Kit.Space.hair) {
                                HStack(spacing: Kit.Space.tight) {
                                    Circle().fill(DUsagePalette.partColor(cell.key)).frame(width: 6, height: 6)
                                    Text(Tr.t(cell.label)).font(Kit.TypeRole.meta).foregroundStyle(Kit.secondary).lineLimit(1)
                                }
                                Text(verbatim: cell.value).dmono(13, bold: true).monospacedDigit().foregroundStyle(Kit.ink)
                            }
                            .frame(maxWidth: .infinity, alignment: .leading)
                        }
                    }
                }
            }
            .padding(.horizontal, Kit.Space.medium)
            .padding(.vertical, Kit.Space.small)
            .background(Kit.well, in: RoundedRectangle(cornerRadius: Kit.Corner.inner, style: .continuous))
            .padding(.leading, Kit.Space.gutter)
        } else if let tip = mr.tip, !tip.isEmpty {
            Text(verbatim: tip).dmono(11).foregroundStyle(Kit.secondary)
                .fixedSize(horizontal: false, vertical: true)
                .padding(.leading, Kit.Space.gutter)
        }
    }

    // MARK: Section 6 — Optional Task Budget

    private func budgetCard(_ b: DUsageBudget) -> some View {
        let reached = b.reached == true
        let tone = reached ? Kit.warn : Kit.accent
        return VStack(alignment: .leading, spacing: Kit.Space.medium) {
            KitSectionHeader(title: Tr.t("Task budget")) {
                Text(verbatim: "\(b.spent ?? "") / \(Tr.t(b.limit ?? ""))")
                    .dmono(13, bold: true)
                    .monospacedDigit()
                    .foregroundStyle(reached ? Kit.warn : Kit.ink)
            }
            if b.limit != "Unlimited" {
                GeometryReader { g in
                    ZStack(alignment: .leading) {
                        Capsule().fill(Kit.well)
                        Capsule().fill(tone).frame(width: g.size.width * CGFloat(min(1, max(0, b.frac ?? 0))))
                    }
                }
                .frame(height: 6)
            }
            if let btns = b.buttons, !btns.isEmpty {
                DUsageFlowLayout(spacing: Kit.Space.small, lineSpacing: Kit.Space.small) {
                    ForEach(btns) { btn in
                        Button(streamed(Tr.t(btn.label))) { onBudgetAction(btn.action, btn.value ?? "") }
                            .buttonStyle(KitButton(kind: .tinted))
                    }
                }
            }
        }
        .kitCard(padding: Kit.Space.gutter)
    }

    // MARK: Section 7 — Account + Actions + Note

    @ViewBuilder
    private var footerCard: some View {
        let acts = (usage.actions ?? []).filter { $0.id == "compact" || $0.id == "model" }
        let acct = combo?.account ?? ""
        if !acct.isEmpty || !acts.isEmpty || !(usage.note ?? "").isEmpty {
            VStack(alignment: .leading, spacing: Kit.Space.medium) {
                if !acct.isEmpty {
                    HStack(spacing: Kit.Space.small) {
                        Image(systemName: "person.crop.circle").font(.body).foregroundStyle(Kit.secondary)
                        Text(verbatim: acct).font(Kit.TypeRole.detail).foregroundStyle(Kit.ink)
                        if let left = combo?.left {
                            Text(Tr.gpui_combo_left(pct: String(left))).dmono(12).monospacedDigit().foregroundStyle(Kit.secondary)
                        }
                        Spacer(minLength: Kit.Space.tight)
                    }
                }
                if !acts.isEmpty {
                    DUsageFlowLayout(spacing: Kit.Space.small, lineSpacing: Kit.Space.small) {
                        ForEach(acts) { a in
                            Button(streamed(Tr.t(a.label))) { onAction(a.id) }
                                .buttonStyle(KitButton(kind: .tinted))
                        }
                    }
                }
                if let note = usage.note, !note.isEmpty {
                    Text(Tr.t(note)).font(Kit.TypeRole.meta).foregroundStyle(Kit.secondary).fixedSize(horizontal: false, vertical: true)
                }
            }
            .kitCard(padding: Kit.Space.gutter)
        }
    }
}
