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
        case "cread": return BackplaneDesign.accent
        case "cwrite": return queued
        default: return BackplaneDesign.ok
        }
    }

    static func toneColor(_ tone: String?) -> Color {
        switch tone {
        case "bad": return BackplaneDesign.bad
        case "warn": return BackplaneDesign.warn
        default: return BackplaneDesign.accent
        }
    }

    static func modelColor(_ idx: Int) -> Color {
        let palette: [Color] = [
            BackplaneDesign.accent,
            input,
            BackplaneDesign.ok,
            queued,
            waiting,
            BackplaneDesign.warn,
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
    var spacing: CGFloat = 5
    var lineSpacing: CGFloat = 4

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
            Group {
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
                    VStack(spacing: 10) {
                        ProgressView()
                        Text(Tr.t("Loading usage…")).dui(13).foregroundStyle(BackplaneDesign.dim)
                    }
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                    .background(BackplaneDesign.background)
                } else if !problem.isEmpty {
                    VStack(spacing: 10) {
                        Text(problem).dui(13).foregroundStyle(BackplaneDesign.bad).multilineTextAlignment(.center)
                        Button(Tr.t("Retry")) { Task { await load() } }
                            .buttonStyle(.bordered)
                    }
                    .padding(20)
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                    .background(BackplaneDesign.background)
                } else {
                    Text(Tr.t("No usage data yet.")).dui(14).foregroundStyle(BackplaneDesign.dim)
                        .frame(maxWidth: .infinity, maxHeight: .infinity)
                        .background(BackplaneDesign.background)
                }
            }
            .safeAreaInset(edge: .top, spacing: 0) {
                // (with the figures it has its card among them)
                if let memory, payload == nil { MemoryBar(m: memory).frame(maxWidth: .infinity, alignment: .leading).padding(.horizontal, 14).padding(.vertical, 10) }
            }
            .safeAreaInset(edge: .top, spacing: 0) {
                let banner = UsageNotice.banner(hasFigures: payload != nil, read: problem, action: refused)
                if !banner.isEmpty {
                    Text(streamed(banner)).dui(13).foregroundStyle(BackplaneDesign.bad).frame(maxWidth: .infinity, alignment: .leading)
                        .padding(.horizontal, 14).padding(.vertical, 8).background(BackplaneDesign.panel).accessibilityIdentifier("usage.refused")
                }
            }
            .navigationTitle(Tr.t("Usage & Models"))
            .navigationBarTitleDisplayMode(.inline)
            .toolbarBackground(BackplaneDesign.panel, for: .navigationBar)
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
        .background(BackplaneDesign.background)
        .accessibilityIdentifier("data.usage.sheet")
    }

    var sectionsBody: some View {
        VStack(alignment: .leading, spacing: 12) {
            contextCard
            if let memory { sectionCard { MemoryBar(m: memory) } }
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
                    sectionCard {
                        Text(note).dui(12).foregroundStyle(BackplaneDesign.dim)
                    }
                }
            }
            if let budget = usage.budget {
                budgetCard(budget)
            }
            footerCard
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 12)
    }

    // MARK: Section 1 — Hero Context Window

    private var contextCard: some View {
        sectionCard {
            VStack(alignment: .leading, spacing: 8) {
                HStack(alignment: .firstTextBaseline, spacing: 6) {
                    Text(usage.model ?? "")
                        .dui(15, weight: .bold)
                        .foregroundStyle(BackplaneDesign.text)
                        .fixedSize(horizontal: false, vertical: true)
                    if let w = usage.window, !w.isEmpty {
                        Text(Tr.t(w)).dui(12).foregroundStyle(BackplaneDesign.dim).fixedSize()
                    }
                    Spacer(minLength: 4)
                    if let bn = usage.botName, !bn.isEmpty {
                        Text(bn).dmono(11).foregroundStyle(BackplaneDesign.dim).fixedSize()
                    }
                }

                if let ctx = usage.ctx {
                    let tone = DUsagePalette.toneColor(ctx.tone)
                    let frac = min(1, max(0, ctx.frac ?? 0))
                    HStack(alignment: .firstTextBaseline, spacing: 8) {
                        Text(ctx.big ?? "")
                            .dmono(24, bold: true)
                            .monospacedDigit()
                            .foregroundStyle(tone)
                        if let line = ctx.line, !line.isEmpty {
                            Text(Tr.t(line)).dui(13).foregroundStyle(BackplaneDesign.dim)
                        }
                        Spacer(minLength: 4)
                        if let room = ctx.room, !room.isEmpty {
                            Text(Tr.t(room)).dmono(12).monospacedDigit().foregroundStyle(BackplaneDesign.dim)
                        }
                    }
                    GeometryReader { g in
                        ZStack(alignment: .leading) {
                            RoundedRectangle(cornerRadius: 3).fill(BackplaneDesign.line)
                            RoundedRectangle(cornerRadius: 3).fill(tone)
                                .frame(width: g.size.width * CGFloat(frac))
                        }
                    }
                    .frame(height: 6)
                    if let hint = ctx.hint, !hint.isEmpty {
                        Text(Tr.t(hint)).dui(12).foregroundStyle(BackplaneDesign.dim).fixedSize(horizontal: false, vertical: true)
                    }
                } else if let note = usage.ctxNote, !note.isEmpty {
                    Text(Tr.t(note)).dui(13).foregroundStyle(BackplaneDesign.dim)
                }
            }
        }
    }

    // MARK: Section 2 — Bot Feeds & Session

    private func feedsCard(feeds: [DUsageFeed], session: [DUsageSession]) -> some View {
        sectionCard {
            VStack(alignment: .leading, spacing: 8) {
                sectionHeader("Each turn starts with")
                ForEach(feeds) { f in
                    HStack(alignment: .center, spacing: 8) {
                        Text(Tr.t(f.label ?? ""))
                            .dui(12, weight: .medium)
                            .foregroundStyle(BackplaneDesign.dim)
                            .frame(width: 82, alignment: .leading)
                        VStack(alignment: .leading, spacing: 2) {
                            Text(Tr.t(f.value ?? ""))
                                .dui(12)
                                .foregroundStyle(BackplaneDesign.text)
                                .fixedSize(horizontal: false, vertical: true)
                            if let sub = f.sub, !sub.isEmpty {
                                Text(Tr.t(sub))
                                    .dui(10.5)
                                    .foregroundStyle(BackplaneDesign.dim)
                                    .fixedSize(horizontal: false, vertical: true)
                            }
                        }
                        .frame(maxWidth: .infinity, alignment: .leading)
                        if let meter = f.meter, !meter.isEmpty {
                            Text(meter).dmono(11).monospacedDigit().foregroundStyle(BackplaneDesign.dim)
                        }
                        if let frac = f.frac {
                            GeometryReader { g in
                                ZStack(alignment: .leading) {
                                    RoundedRectangle(cornerRadius: 2).fill(BackplaneDesign.line)
                                    RoundedRectangle(cornerRadius: 2).fill(BackplaneDesign.dim)
                                        .frame(width: g.size.width * CGFloat(min(1, max(0.02, frac))))
                                }
                            }
                            .frame(width: 36, height: 4)
                        }
                    }
                }
                if !session.isEmpty {
                    DUsageFlowLayout(spacing: 12, lineSpacing: 4) {
                        ForEach(session) { s in
                            HStack(spacing: 4) {
                                Text(Tr.t(s.label ?? "")).dui(11).foregroundStyle(BackplaneDesign.dim)
                                Text(Tr.t(s.value ?? "")).dui(11, weight: .medium).foregroundStyle(BackplaneDesign.text)
                            }
                        }
                    }
                    .padding(.top, 2)
                }
            }
        }
    }

    // MARK: Section 3 — Live / Last Turn

    private func turnCard(_ turn: DUsageTurn) -> some View {
        sectionCard {
            VStack(alignment: .leading, spacing: 8) {
                HStack(alignment: .center, spacing: 6) {
                    if turn.live == true {
                        Circle().fill(BackplaneDesign.accent).frame(width: 6, height: 6)
                    }
                    sectionHeader(turn.title ?? "")
                    Spacer(minLength: 4)
                    HStack(spacing: 5) {
                        Text(turn.total ?? "").dmono(12, bold: true).monospacedDigit().foregroundStyle(BackplaneDesign.text)
                        if let cost = turn.cost, !cost.isEmpty {
                            Text("·").dmono(12).foregroundStyle(BackplaneDesign.dim)
                            Text(cost).dmono(12, bold: true).monospacedDigit().foregroundStyle(BackplaneDesign.text)
                        }
                    }
                }

                if let parts = turn.parts, !parts.isEmpty {
                    GeometryReader { g in
                        HStack(spacing: 0) {
                            ForEach(parts.filter { ($0.frac ?? 0) > 0 }) { p in
                                Rectangle()
                                    .fill(DUsagePalette.partColor(p.key))
                                    .frame(width: g.size.width * CGFloat(p.frac ?? 0))
                            }
                        }
                        .clipShape(RoundedRectangle(cornerRadius: 3))
                        .background(RoundedRectangle(cornerRadius: 3).fill(BackplaneDesign.line))
                    }
                    .frame(height: 6)

                    LazyVGrid(columns: [GridItem(.flexible(), spacing: 12), GridItem(.flexible(), spacing: 12)], spacing: 5) {
                        ForEach(parts) { p in
                            HStack(spacing: 6) {
                                RoundedRectangle(cornerRadius: 1.5)
                                    .fill(DUsagePalette.partColor(p.key))
                                    .frame(width: 7, height: 7)
                                Text(Tr.t(p.label ?? "")).dui(12).foregroundStyle(BackplaneDesign.dim).lineLimit(1)
                                Spacer(minLength: 4)
                                Text(p.short ?? "").dmono(12).monospacedDigit().foregroundStyle(BackplaneDesign.text)
                            }
                        }
                    }
                }

                if let meta = turn.meta, !meta.isEmpty {
                    Text(Tr.t(meta)).dui(11.5).foregroundStyle(BackplaneDesign.dim).fixedSize(horizontal: false, vertical: true)
                }
            }
        }
    }

    // MARK: Section 4 — Totals (2-col max) + Interactive 24-Turn Sparkline

    private func totalsCard(_ tots: [DUsageTotal]) -> some View {
        sectionCard {
            VStack(alignment: .leading, spacing: 10) {
                HStack(alignment: .top, spacing: 12) {
                    ForEach(Array(tots.enumerated()), id: \.offset) { idx, tot in
                        if idx > 0 {
                            Rectangle().fill(BackplaneDesign.line).frame(width: 1)
                        }
                        VStack(alignment: .leading, spacing: 3) {
                            sectionHeader(tot.title ?? "")
                            HStack(alignment: .firstTextBaseline, spacing: 4) {
                                Text(tot.tokens ?? "").dmono(18, bold: true).monospacedDigit().foregroundStyle(BackplaneDesign.text)
                                if let t = tot.tokens, !t.isEmpty {
                                    Text(Tr.t("tokens")).dui(12).foregroundStyle(BackplaneDesign.dim)
                                }
                            }
                            if let cost = tot.cost, !cost.isEmpty {
                                Text(Tr.t(cost)).dmono(13, bold: true).monospacedDigit().foregroundStyle(BackplaneDesign.text)
                            }
                            if let sub = tot.sub, !sub.isEmpty {
                                let segs = Tr.t(sub).components(separatedBy: " · ").map { $0.trimmingCharacters(in: .whitespaces) }.filter { !$0.isEmpty }
                                VStack(alignment: .leading, spacing: 1) {
                                    ForEach(Array(segs.enumerated()), id: \.offset) { _, seg in
                                        Text(seg).dui(11.5).foregroundStyle(BackplaneDesign.dim).fixedSize(horizontal: false, vertical: true)
                                    }
                                }
                            }
                            if let delta = tot.taskDelta, !delta.isEmpty {
                                Text(Tr.t(delta)).dui(11.5).foregroundStyle(BackplaneDesign.dim).fixedSize(horizontal: false, vertical: true)
                            }
                        }
                        .frame(maxWidth: .infinity, alignment: .leading)
                    }
                }

                if let first = tots.first {
                    sparklineBlock(first)
                }
            }
        }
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

            VStack(alignment: .leading, spacing: 6) {
                sectionHeader(tot.sparkTip ?? "Last \(bars.count) turns")
                if let ab = activeBar {
                    let summary = ab.tip ?? [ab.tokens, ab.model, ab.age].compactMap { $0 }.filter { !$0.isEmpty }.joined(separator: " · ")
                    Text(summary)
                        .dmono(10.5)
                        .monospacedDigit()
                        .foregroundStyle(BackplaneDesign.text)
                        .fixedSize(horizontal: false, vertical: true)
                }

                HStack(alignment: .bottom, spacing: 2) {
                    ForEach(Array(bars.enumerated()), id: \.offset) { idx, bar in
                        let frac = bar.frac ?? 0
                        let h = DUsagePalette.sparkBarHeight(frac, maxHeight: 28)
                        let col = multiModel ? DUsagePalette.modelColor(bar.colorIdx ?? 0) : BackplaneDesign.accent
                        let isSel = selectedSparkIdx == idx
                        Button {
                            selectedSparkIdx = isSel ? nil : idx
                        } label: {
                            VStack(spacing: 0) {
                                Spacer(minLength: 0)
                                RoundedRectangle(cornerRadius: 1)
                                    .fill(col.opacity(frac > 0 ? (isSel ? 1.0 : 0.82) : 0.25))
                                    .frame(height: h)
                            }
                            .frame(maxWidth: .infinity, minHeight: 28)
                            .background(isSel ? BackplaneDesign.raised : .clear)
                        }
                        .buttonStyle(.plain)
                        .accessibilityLabel(streamed(bar.tip ?? "\(bar.tokens ?? "") \(bar.model ?? "")"))
                    }
                }
                .frame(height: 28)

                if multiModel {
                    DUsageFlowLayout(spacing: 10, lineSpacing: 3) {
                        ForEach(Array(distinctModels.prefix(4).enumerated()), id: \.offset) { _, dm in
                            HStack(spacing: 4) {
                                RoundedRectangle(cornerRadius: 1.5)
                                    .fill(DUsagePalette.modelColor(dm.colorIdx))
                                    .frame(width: 7, height: 7)
                                Text(dm.model).dmono(10.5).foregroundStyle(BackplaneDesign.dim)
                            }
                        }
                    }
                }
            }
            .padding(.top, 2)
        } else if !legacy.isEmpty {
            VStack(alignment: .leading, spacing: 5) {
                if let tip = tot.sparkTip, !tip.isEmpty { sectionHeader(tip) }
                HStack(alignment: .bottom, spacing: 2) {
                    ForEach(Array(legacy.enumerated()), id: \.offset) { _, v in
                        let h = DUsagePalette.sparkBarHeight(v, maxHeight: 22)
                        RoundedRectangle(cornerRadius: 1)
                            .fill(BackplaneDesign.accent.opacity(0.75))
                            .frame(maxWidth: .infinity, minHeight: h, maxHeight: h)
                    }
                }
                .frame(height: 22)
            }
        }
    }

    // MARK: Section 5 — Unified "Models & Roles"

    private func modelsRolesCard(_ mrs: [DUsageModelRole]) -> some View {
        let unpricedNote = DUsagePalette.compactUnpricedNote(usage)
        return sectionCard {
            VStack(alignment: .leading, spacing: 10) {
                HStack(alignment: .firstTextBaseline, spacing: 6) {
                    sectionHeader(usage.modelRolesTitle ?? "Models & roles")
                    Spacer(minLength: 4)
                    Text(usage.modelRolesTotal ?? Tr.t("TOKENS · COST"))
                        .dmono(10.5)
                        .monospacedDigit()
                        .foregroundStyle(BackplaneDesign.dim)
                }

                ForEach(Array(mrs.enumerated()), id: \.offset) { idx, mr in
                    let col = DUsagePalette.modelColor(mr.colorIdx ?? idx)
                    let costText = (mr.priced == false || (mr.cost ?? "").isEmpty) ? "—" : (mr.cost ?? "—")
                    let meta = [mr.turnsLabel, mr.cacheHitLabel].compactMap { $0 }.filter { !$0.isEmpty }.joined(separator: " · ")

                    VStack(alignment: .leading, spacing: 5) {
                        HStack(alignment: .firstTextBaseline, spacing: 6) {
                            RoundedRectangle(cornerRadius: 1.5)
                                .fill(col)
                                .frame(width: 7, height: 7)
                            VStack(alignment: .leading, spacing: 1) {
                                Text(mr.model ?? "")
                                    .dui(13, weight: .semibold)
                                    .foregroundStyle(BackplaneDesign.text)
                                    .fixedSize(horizontal: false, vertical: true)
                                if let pv = mr.provider, !pv.isEmpty {
                                    Text(pv).dui(11).foregroundStyle(BackplaneDesign.dim)
                                }
                            }
                            .frame(maxWidth: .infinity, alignment: .leading)
                            HStack(spacing: 10) {
                                Text(mr.tokens ?? "")
                                    .dmono(12.5, bold: true)
                                    .monospacedDigit()
                                    .foregroundStyle(BackplaneDesign.text)
                                    .fixedSize()
                                Text(costText)
                                    .dmono(12.5)
                                    .monospacedDigit()
                                    .foregroundStyle(BackplaneDesign.dim)
                                    .frame(minWidth: 54, alignment: .trailing)
                                    .fixedSize()
                            }
                        }

                        let roles = mr.roles ?? []
                        if !roles.isEmpty || !meta.isEmpty {
                            VStack(alignment: .leading, spacing: 4) {
                                if !roles.isEmpty {
                                    DUsageFlowLayout(spacing: 5, lineSpacing: 4) {
                                        ForEach(roles, id: \.self) { role in
                                            Text(Tr.t(role))
                                                .dui(11, weight: .medium)
                                                .foregroundStyle(BackplaneDesign.dim)
                                                .padding(.horizontal, 6)
                                                .padding(.vertical, 2)
                                                .background(BackplaneDesign.raised, in: RoundedRectangle(cornerRadius: DRadius.pill))
                                                .overlay(RoundedRectangle(cornerRadius: DRadius.pill).strokeBorder(BackplaneDesign.line, lineWidth: 1))
                                        }
                                    }
                                }
                                if !meta.isEmpty {
                                    Text(meta).dmono(10.5).monospacedDigit().foregroundStyle(BackplaneDesign.dim)
                                }
                            }
                            .padding(.leading, 13)
                        }

                        if let share = mr.share, share > 0 {
                            GeometryReader { g in
                                ZStack(alignment: .leading) {
                                    RoundedRectangle(cornerRadius: 1).fill(BackplaneDesign.line)
                                    RoundedRectangle(cornerRadius: 1).fill(col.opacity(0.75))
                                        .frame(width: g.size.width * CGFloat(min(1, max(0.02, share))))
                                }
                            }
                            .frame(height: 2.5)
                            .padding(.leading, 13)
                        }

                        if expandedModelIdx == idx {
                            let cells = DUsagePalette.modelBreakdown(mr)
                            if let rb = mr.roleBreakdownLine, !rb.isEmpty {
                                Text(rb)
                                    .dmono(10.5)
                                    .monospacedDigit()
                                    .foregroundStyle(BackplaneDesign.dim)
                                    .fixedSize(horizontal: false, vertical: true)
                                    .padding(.leading, 13)
                                    .padding(.top, 2)
                            }
                            if !cells.isEmpty {
                                HStack(spacing: 8) {
                                    ForEach(Array(cells.enumerated()), id: \.offset) { _, cell in
                                        VStack(alignment: .leading, spacing: 2) {
                                            HStack(spacing: 4) {
                                                RoundedRectangle(cornerRadius: 1.5)
                                                    .fill(DUsagePalette.partColor(cell.key))
                                                    .frame(width: 6, height: 6)
                                                Text(Tr.t(cell.label))
                                                    .dui(10.5)
                                                    .foregroundStyle(BackplaneDesign.dim)
                                                    .lineLimit(1)
                                            }
                                            Text(cell.value)
                                                .dmono(12, bold: true)
                                                .monospacedDigit()
                                                .foregroundStyle(BackplaneDesign.text)
                                        }
                                        .frame(maxWidth: .infinity, alignment: .leading)
                                    }
                                }
                                .padding(.horizontal, 8)
                                .padding(.vertical, 6)
                                .dbox(BackplaneDesign.line, fill: BackplaneDesign.raised, radius: DRadius.pill)
                                .padding(.leading, 13)
                                .padding(.top, 3)
                            } else if let tip = mr.tip, !tip.isEmpty {
                                Text(tip)
                                    .dmono(10.5)
                                    .foregroundStyle(BackplaneDesign.dim)
                                    .fixedSize(horizontal: false, vertical: true)
                                    .padding(.leading, 13)
                                    .padding(.top, 2)
                            }
                        }
                    }
                    .padding(.vertical, expandedModelIdx == idx ? 5 : 2)
                    .padding(.horizontal, expandedModelIdx == idx ? 6 : 0)
                    .background(
                        RoundedRectangle(cornerRadius: DRadius.pill)
                            .fill(expandedModelIdx == idx ? BackplaneDesign.raised.opacity(0.6) : .clear)
                    )
                    .contentShape(Rectangle())
                    .onTapGesture {
                        if !DUsagePalette.modelBreakdown(mr).isEmpty || !(mr.tip ?? "").isEmpty {
                            expandedModelIdx = expandedModelIdx == idx ? nil : idx
                        }
                    }

                    if idx < mrs.count - 1 {
                        DLine()
                    }
                }

                if !unpricedNote.isEmpty {
                    Text(Tr.t(unpricedNote))
                        .dui(11.5)
                        .foregroundStyle(BackplaneDesign.dim)
                        .fixedSize(horizontal: false, vertical: true)
                        .padding(.top, 2)
                }
                if let ln = usage.lanesNote, !ln.isEmpty {
                    Text(Tr.t(ln))
                        .dui(11.5)
                        .foregroundStyle(BackplaneDesign.dim)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
        }
    }

    // MARK: Section 6 — Optional Task Budget

    private func budgetCard(_ b: DUsageBudget) -> some View {
        let reached = b.reached == true
        let tone = reached ? BackplaneDesign.warn : BackplaneDesign.accent
        return sectionCard {
            VStack(alignment: .leading, spacing: 8) {
                HStack {
                    sectionHeader("Task budget")
                    Spacer(minLength: 4)
                    Text("\(b.spent ?? "") / \(Tr.t(b.limit ?? ""))")
                        .dmono(12.5, bold: true)
                        .monospacedDigit()
                        .foregroundStyle(reached ? BackplaneDesign.warn : BackplaneDesign.text)
                }
                if b.limit != "Unlimited" {
                    GeometryReader { g in
                        ZStack(alignment: .leading) {
                            RoundedRectangle(cornerRadius: 2.5).fill(BackplaneDesign.line)
                            RoundedRectangle(cornerRadius: 2.5).fill(tone)
                                .frame(width: g.size.width * CGFloat(min(1, max(0, b.frac ?? 0))))
                        }
                    }
                    .frame(height: 5)
                }
                if let btns = b.buttons, !btns.isEmpty {
                    DUsageFlowLayout(spacing: 6, lineSpacing: 6) {
                        ForEach(btns) { btn in
                            Button(streamed(Tr.t(btn.label))) { onBudgetAction(btn.action, btn.value ?? "") }
                                .dui(12, weight: .medium)
                                .foregroundStyle(BackplaneDesign.text)
                                .padding(.horizontal, 10)
                                .padding(.vertical, 6)
                                .dbox(BackplaneDesign.line, fill: BackplaneDesign.raised)
                        }
                    }
                }
            }
        }
    }

    // MARK: Section 7 — Account + Actions + Note

    @ViewBuilder
    private var footerCard: some View {
        let acts = (usage.actions ?? []).filter { $0.id == "compact" || $0.id == "model" }
        let acct = combo?.account ?? ""
        if !acct.isEmpty || !acts.isEmpty || !(usage.note ?? "").isEmpty {
            sectionCard {
                VStack(alignment: .leading, spacing: 8) {
                    if !acct.isEmpty {
                        HStack(spacing: 6) {
                            Image(systemName: "person").font(.system(size: 12)).foregroundStyle(BackplaneDesign.dim)
                            Text(acct).dui(13).foregroundStyle(BackplaneDesign.text)
                            if let left = combo?.left {
                                Text(Tr.gpui_combo_left(pct: String(left))).dmono(12).monospacedDigit().foregroundStyle(BackplaneDesign.dim)
                            }
                            Spacer(minLength: 4)
                        }
                    }
                    if !acts.isEmpty {
                        HStack(spacing: 8) {
                            ForEach(acts) { a in
                                Button(streamed(Tr.t(a.label))) { onAction(a.id) }
                                    .dui(13, weight: .medium)
                                    .foregroundStyle(BackplaneDesign.text)
                                    .padding(.horizontal, 12)
                                    .padding(.vertical, 7)
                                    .dbox(BackplaneDesign.line, fill: BackplaneDesign.raised)
                            }
                            Spacer(minLength: 0)
                        }
                    }
                    if let note = usage.note, !note.isEmpty {
                        Text(Tr.t(note)).dui(11).foregroundStyle(BackplaneDesign.dim).fixedSize(horizontal: false, vertical: true)
                    }
                }
            }
        }
    }

    private func sectionHeader(_ text: String) -> some View {
        Text(Tr.t(text).uppercased())
            .dmono(10.5, bold: true)
            .foregroundStyle(BackplaneDesign.dim)
    }

    private func sectionCard<Content: View>(@ViewBuilder _ content: () -> Content) -> some View {
        content()
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(12)
            .dbox(BackplaneDesign.line, fill: BackplaneDesign.panel, radius: DRadius.card)
    }
}
