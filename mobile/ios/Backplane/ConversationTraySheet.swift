import SwiftUI

// The unified Conversation Tray sheet opened by tapping the single activity line over the composer.
// Hosts Queue (steer/edit/remove), Background Work & Bot Tasks (with subagent drill-down and stop),
// Plan mode controls, and Context/Usage shortcuts — freeing the chat transcript from stacked chrome.
// Uses Wing 1's DesignKit: native insetGrouped list on Kit.ground, no boxes-around-boxes, 44 pt targets.

struct ConversationTraySheet: View {
    @Bindable var client: DataClient
    let thread: String
    let queued: [DQueueRow]
    var initialSection: ConversationTraySection? = nil
    var onSwitchModel: () -> Void = {}
    var onOpenUsage: () -> Void = {}
    var onOpenContext: () -> Void = {}
    var onCompact: () -> Void = {}

    @Environment(\.dismiss) private var dismiss
    @State private var stopHaptic = 0
    @State private var actionHaptic = 0
    @State private var botTasks: [ConversationBotTasksSection.Row] = []

    private var threadObj: DThread? { client.threads.first { $0.id == thread } }
    private var work: DWork? { client.work[thread] }
    private var bot: DBot? { client.bots.first { $0.thread == thread } }
    private var planMode: DPlanMode? { DPlanMode.effective(for: threadObj) }

    private var trayInput: ConversationTrayInput {
        let refused = queued.filter { $0.tag == "Refused" || $0.delivery?.failed == true }.count
        let pm = planMode
        return ConversationTrayInput(
            queuedCount: queued.count,
            refusedCount: refused,
            hasQueueError: client.queueError[thread] != nil,
            liveWorkCount: work?.live ?? 0,
            totalWorkCount: work?.rows.count ?? 0,
            botTaskCount: bot != nil ? 1 : 0,
            planActive: pm?.isActive == true,
            planPhase: pm?.phase ?? "",
            ctxPct: threadObj?.ctxPct,
            hasMemory: threadObj?.memory != nil,
            memoryHeld: threadObj?.memory?.state == "held"
        )
    }

    private var layout: ConversationTrayLayout {
        ConversationTrayLayout(input: trayInput, focus: initialSection)
    }

    var body: some View {
        NavigationStack {
            List {
                ForEach(layout.sections) { section in
                    switch section {
                    case .queue:
                        queueSection
                    case .work:
                        workSection
                    case .plan:
                        if let pm = planMode, pm.isActive {
                            planSection(pm)
                        }
                    case .context:
                        contextSection
                    }
                }
            }
            .kitList()
            .navigationTitle(Tr.k("conversation.tray.open"))
            .navigationBarTitleDisplayMode(.inline)
            .navigationDestination(for: DSubRoute.self) { DataSubView(client: client, route: $0) }
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(Tr.k("common.close")) { dismiss() }
                        .accessibilityIdentifier("conversation.tray.close")
                }
            }
            .kitHaptic(.stopped, trigger: stopHaptic)
            .kitHaptic(.pick, trigger: actionHaptic)
        }
        // here, not on the section: that draws nothing until there are tasks, and a task on nothing never starts
        .task(id: "\(client.conn.rawValue):\(threadObj?.state ?? ""):\(bot?.id ?? "")") {
            guard let bot else { botTasks = []; return }
            if let now = await ConversationBotTasksSection.load(client, bot: bot.id) { botTasks = now }
        }
        .presentationDetents([.medium, .large])
        .presentationDragIndicator(.visible)
        .dataSheet()
    }

    // MARK: - Queue Section

    @ViewBuilder
    private var queueSection: some View {
        Section {
            ForEach(Array(queued.enumerated()), id: \.element.id) { index, row in
                queueRow(row, isFirst: index == 0)
                    .kitListRow()
            }
            if let err = client.queueError[thread] {
                VStack(alignment: .leading, spacing: Kit.Space.small) {
                    HStack(alignment: .firstTextBaseline, spacing: Kit.Space.small) {
                        KitStatusLabel(status: .failed, word: Tr.t(err), showsWord: true)
                            .accessibilityIdentifier("queue.error")
                    }
                    if DNoProvider.isSendError(err) {
                        Button(Tr.t("Open Settings → Accounts")) {
                            dismiss()
                            client.openAccounts = true
                        }
                        .buttonStyle(.kitTinted)
                        .accessibilityIdentifier("queue.error.accounts")
                    }
                }
                .padding(.vertical, Kit.Space.small)
                .kitListRow()
            }
        } header: {
            KitSectionHeader(title: Tr.k("queue.queued"), count: layout.badge(for: .queue))
        }
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("thread.queue")
    }

    private func queueRow(_ row: DQueueRow, isFirst: Bool) -> some View {
        let deliveryLine = row.delivery?.line(bot: bot?.name, machine: bot?.mark?.name)
        let failed = row.tag == "Refused" || row.delivery?.failed == true
        let status: KitStatus = failed ? .failed : (row.tag == "Sending" ? .running : .waiting)
        let acts = row.buttons.filter { ConversationQueueActionRole.classify(action: $0.action) != .hidden }
        let removeBtn = acts.first { ConversationQueueActionRole.classify(action: $0.action) == .destructive }
        let steerBtn = acts.first { ConversationQueueActionRole.classify(action: $0.action) == .primary }

        return VStack(alignment: .leading, spacing: Kit.Space.small) {
            if deliveryLine == nil {
                KitStatusLabel(status: status, word: Tr.t(row.tag))
                    .accessibilityIdentifier("queue.tag")
            }
            Text(verbatim: streamed(row.preview))
                .font(Kit.TypeRole.row)
                .foregroundStyle(Kit.ink)
                .fixedSize(horizontal: false, vertical: true)
                .frame(maxWidth: .infinity, alignment: .leading)
                .accessibilityIdentifier("queue.text")
            if let deliveryLine {
                KitStatusLabel(status: failed ? .failed : .waiting, word: deliveryLine)
                    .accessibilityIdentifier("queue.delivery")
            }
            if !acts.isEmpty {
                FlowRow(spacing: Kit.Space.small) {
                    ForEach(acts, id: \.self) { button in
                        let role = ConversationQueueActionRole.classify(action: button.action)
                        let useFilled = isFirst && role == .primary
                        Button {
                            if role == .destructive { stopHaptic += 1 } else { actionHaptic += 1 }
                            Task { await client.queueAct(thread, button) }
                        } label: {
                            Text(Tr.t(button.label))
                        }
                        .buttonStyle(KitButton(
                            kind: useFilled ? .filled : (role == .primary ? .tinted : .plain),
                            destructive: role == .destructive
                        ))
                        .accessibilityIdentifier("queue.\(button.action)")
                    }
                }
            }
        }
        .padding(.vertical, Kit.Space.small)
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("queue.row")
        .swipeActions(edge: .trailing, allowsFullSwipe: true) {
            if let removeBtn {
                Button(role: .destructive) {
                    stopHaptic += 1
                    Task { await client.queueAct(thread, removeBtn) }
                } label: {
                    Label(Tr.t(removeBtn.label), systemImage: "trash")
                }
            }
        }
        .swipeActions(edge: .leading, allowsFullSwipe: false) {
            if let steerBtn {
                Button {
                    actionHaptic += 1
                    Task { await client.queueAct(thread, steerBtn) }
                } label: {
                    Label(Tr.t(steerBtn.label), systemImage: "arrow.turn.up.right")
                }
                .tint(Kit.accent)
            }
        }
    }

    // MARK: - Work & Bot Tasks Section

    @ViewBuilder
    private var workSection: some View {
        if let work, !work.rows.isEmpty {
            Section {
                #if DEBUG && targetEnvironment(simulator)
                if LinkGate.active?.candidate == true {
                    ForEach(LinkGate.targets(work.rows), id: \.id) { item in
                        workRow(item.row).kitListRow().onAppear { LinkGate.active?.appearances += 1 }
                    }
                } else {
                    ForEach(work.rows, id: \.self) { row in
                        workRow(row).kitListRow().onAppear { LinkGate.active?.appearances += 1 }
                    }
                }
                #else
                ForEach(work.rows, id: \.self) { row in
                    workRow(row)
                        .kitListRow()
                }
                #endif
            } header: {
                KitSectionHeader(
                    title: Tr.ios_work_head(word: Tr.t(work.word)),
                    count: work.live > 0 ? work.live : work.rows.count
                )
                .accessibilityIdentifier("data.work.head")
            }
        }
        if let bot {
            ConversationBotTasksSection(
                client: client,
                bot: bot.id,
                rows: $botTasks
            )
        }
    }

    private func workStatus(_ row: DWorkRow) -> KitStatus {
        switch ConversationWorkTone.classify(state: row.state, kind: row.kind) {
        case .running: return .running
        case .waiting: return .waiting
        case .done: return .done
        case .failed: return .failed
        case .idle: return .idle
        }
    }

    private func workRow(_ row: DWorkRow) -> some View {
        let status = workStatus(row)
        let detailLine = row.doing.isEmpty ? (Tr.t(row.kind) + " · " + Tr.t(row.state)) : Tr.t(row.doing)
        let hasSub = !row.subKey.isEmpty && client.has("subview")
        let destructive = ConversationWorkTone.isDestructiveAction(row.act, label: row.label)

        return HStack(spacing: Kit.Space.small) {
            if hasSub {
                NavigationLink(value: DSubRoute(thread: thread, key: row.subKey)) {
                    workRowContent(row, status: status, detail: detailLine)
                }
                .accessibilityIdentifier("data.work.sub.\(row.subKey)")
            } else {
                workRowContent(row, status: status, detail: detailLine)
            }
            if let label = row.label, !label.isEmpty {
                Button {
                    if destructive { stopHaptic += 1 } else { actionHaptic += 1 }
                    if row.act == "open-thread", let u = URL(string: "backplane://thread/\(row.value ?? "")") {
                        dismiss()
                        client.openLink(u, thread: thread)
                    } else {
                        client.workAct(thread, row)
                    }
                } label: {
                    Text(Tr.t(label))
                }
                .buttonStyle(KitButton(kind: .plain, destructive: destructive))
                .accessibilityIdentifier("data.work.\(row.act ?? "").\(row.value ?? "")")
            }
        }
    }

    private func workRowContent(_ row: DWorkRow, status: KitStatus, detail: String) -> some View {
        KitRow(title: streamed(row.title), strong: status == .running || status == .failed) {
            KitStatusLabel(status: status, word: Tr.t(row.state), showsWord: false)
        } detail: {
            if let meta = row.meta, !meta.isEmpty {
                Text(verbatim: streamed(meta + " · " + detail))
            } else {
                Text(verbatim: streamed(detail))
            }
        }
    }

    // MARK: - Plan Mode Section

    private func planSection(_ pm: DPlanMode) -> some View {
        let tint: Color = pm.phase == "executing" ? Kit.good : PhaseColor.input
        let text = planPhaseDescription(pm)

        return Section {
            VStack(alignment: .leading, spacing: Kit.Space.medium) {
                HStack(alignment: .firstTextBaseline, spacing: Kit.Space.small) {
                    Image(systemName: pm.phase == "executing" ? "play.circle.fill" : "list.bullet.rectangle")
                        .foregroundStyle(tint)
                    Text(verbatim: text)
                        .font(Kit.TypeRole.detail)
                        .foregroundStyle(Kit.ink)
                        .fixedSize(horizontal: false, vertical: true)
                }
                if pm.phase == "armed" || pm.phase == "planning" {
                    let isOnce = pm.scope == "once"
                    FlowRow(spacing: Kit.Space.small) {
                        Button(Tr.k(isOnce ? "gpui.planmode.scope.always" : "gpui.planmode.scope.once")) {
                            actionHaptic += 1
                            Task { try? await client.setPlanMode(thread, target: isOnce ? .always : .once) }
                        }
                        .buttonStyle(.kitTinted)
                        .accessibilityIdentifier("conversation.tray.plan.scope")

                        Button(Tr.k("settings.lang.off")) {
                            stopHaptic += 1
                            Task { try? await client.setPlanMode(thread, target: .off) }
                        }
                        .buttonStyle(KitButton(kind: .plain, destructive: true))
                        .accessibilityIdentifier("conversation.tray.plan.off")
                    }
                }
            }
            .padding(.vertical, Kit.Space.small)
            .kitListRow()
        } header: {
            KitSectionHeader(title: Tr.k("gpui.mgmt.plan.tab"))
        }
    }

    private func planPhaseDescription(_ pm: DPlanMode) -> String {
        switch pm.phase {
        case "armed": return pm.scope == "once" ? Tr.k("gpui.planmode.bar.once") : Tr.k("gpui.planmode.bar.always")
        case "planning": return Tr.k("gpui.planmode.bar.planning")
        case "pending": return Tr.k("gpui.planmode.bar.pending")
        case "executing": return Tr.k("gpui.planmode.bar.executing")
        default: return pm.label
        }
    }

    // MARK: - Context & Controls Section

    private var contextSection: some View {
        let pct = threadObj?.ctxPct
        let memory = threadObj?.memory
        let tone = ConversationContextTone.classify(percent: pct, memoryHeld: memory?.state == "held")
        let barColor: Color = tone == .critical ? Kit.bad : (tone == .elevated ? Kit.warn : Kit.accent)

        return Section {
            if let pct {
                VStack(alignment: .leading, spacing: Kit.Space.small) {
                    HStack {
                        Text(Tr.k("queue.context"))
                            .font(Kit.TypeRole.row)
                            .foregroundStyle(Kit.ink)
                        Spacer()
                        Text(verbatim: "\(pct)%")
                            .font(Kit.TypeRole.detail.weight(.semibold))
                            .monospacedDigit()
                            .foregroundStyle(barColor)
                    }
                    GeometryReader { geo in
                        ZStack(alignment: .leading) {
                            Capsule().fill(Kit.well)
                            Capsule().fill(barColor)
                                .frame(width: max(pct > 0 ? 4 : 0, geo.size.width * CGFloat(min(max(pct, 0), 100)) / 100))
                        }
                    }
                    .frame(height: 6)
                    if let memory {
                        MemoryBar(m: memory)
                            .padding(.top, Kit.Space.tight)
                    }
                }
                .padding(.vertical, Kit.Space.small)
                .kitListRow()
            } else if let memory {
                MemoryBar(m: memory)
                    .padding(.vertical, Kit.Space.small)
                    .kitListRow()
            }

            trayActionRow(
                title: Tr.k("native.thread.model"),
                symbol: "sparkles",
                trailing: streamed(ModelWords.short(model: threadObj?.model ?? "")),
                id: "conversation.tray.model"
            ) {
                dismiss()
                onSwitchModel()
            }

            trayActionRow(
                title: Tr.k("settings.usage"),
                symbol: "chart.bar",
                id: "conversation.tray.usage"
            ) {
                dismiss()
                onOpenUsage()
            }

            trayActionRow(
                title: Tr.k("thread.context.title"),
                symbol: "doc.text.magnifyingglass",
                id: "conversation.tray.context"
            ) {
                dismiss()
                onOpenContext()
            }

            if client.conn == .online {
                trayActionRow(
                    title: Tr.k("gpui.usage.compact"),
                    symbol: "arrow.down.right.and.arrow.up.left",
                    id: "conversation.tray.compact"
                ) {
                    dismiss()
                    onCompact()
                }
            }
        } header: {
            KitSectionHeader(title: Tr.k("queue.context"))
        }
    }

    private func trayActionRow(
        title: String,
        symbol: String,
        trailing: String = "",
        id: String,
        action: @escaping () -> Void
    ) -> some View {
        Button(action: action) {
            HStack(spacing: Kit.Space.medium) {
                Image(systemName: symbol)
                    .font(.body)
                    .foregroundStyle(Kit.accent)
                    .frame(width: 24)
                Text(verbatim: title)
                    .font(Kit.TypeRole.row)
                    .foregroundStyle(Kit.ink)
                Spacer(minLength: Kit.Space.small)
                if !trailing.isEmpty {
                    Text(verbatim: trailing)
                        .font(Kit.TypeRole.detail)
                        .foregroundStyle(Kit.secondary)
                        .lineLimit(1)
                        .truncationMode(.tail)
                }
                Image(systemName: "chevron.right")
                    .font(.footnote.weight(.semibold))
                    .foregroundStyle(Kit.tertiary)
            }
            .frame(minHeight: Kit.touch)
            .contentShape(Rectangle())
        }
        .buttonStyle(KitRowPress())
        .accessibilityIdentifier(id)
        .kitListRow()
    }
}

// MARK: - Bot Tasks Section (replaces inline DataBotTasks)

private struct ConversationBotTasksSection: View {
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
    /// The tray's, which asks for them.
    @Binding var rows: [Row]
    @State private var busy: String?
    @State private var failed = false
    @State private var recent = false

    private var activeRows: [Row] { rows.filter { !$0.finished } }
    private var finishedRows: [Row] { rows.filter { $0.finished } }

    var body: some View {
        Group {
            if !rows.isEmpty || failed {
                Section {
                    ForEach(activeRows) { row in
                        taskRow(row).kitListRow()
                    }
                    if !finishedRows.isEmpty {
                        DisclosureGroup(Tr.k("task.history"), isExpanded: $recent) {
                            ForEach(finishedRows) { row in taskRow(row) }
                        }
                        .kitListRow()
                    }
                    if failed {
                        Text(Tr.k("gpui.c.kicad.try.again"))
                            .font(Kit.TypeRole.detail)
                            .foregroundStyle(Kit.bad)
                            .kitListRow()
                    }
                }
            }
        }
    }

    /// nil: no answer, and what is shown stays.
    static func load(_ client: DataClient, bot: String) async -> [Row]? {
        guard client.conn == .online else { return nil }
        let reply: Reply? = try? await client.call("bot.tasks.get", ["bot_id": bot])
        return Task.isCancelled ? nil : reply?.tasks
    }

    @ViewBuilder
    private func taskRow(_ row: Row) -> some View {
        if let status = row.status {
            VStack(alignment: .leading, spacing: Kit.Space.tight) {
                if let title = row.title {
                    Text(verbatim: streamed(title))
                        .font(Kit.TypeRole.rowStrong)
                        .foregroundStyle(Kit.ink)
                }
                Text(verbatim: status)
                    .font(Kit.TypeRole.detail)
                    .foregroundStyle(row.tone == "danger" ? Kit.bad : Kit.secondary)
                if let key = row.reason_code, let reason = DPresenceArg.line(key, values: [:]) {
                    Text(verbatim: reason)
                        .font(Kit.TypeRole.detail)
                        .foregroundStyle(Kit.secondary)
                }
                if !row.allowed_actions.isEmpty {
                    FlowRow(spacing: Kit.Space.small) {
                        ForEach(row.allowed_actions, id: \.id) { action in
                            if let label = DPresenceArg.line(action.label_key, values: [:]),
                               row.state != "outcome_unknown" || action.id != "run_again" {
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
                                        if let now = await Self.load(client, bot: bot) { rows = now }
                                    }
                                }
                                .buttonStyle(KitButton(kind: .tinted, destructive: action.id == "cancel" || action.id == "request_stop"))
                                .disabled(busy != nil || client.conn != .online)
                            }
                        }
                    }
                    .padding(.top, Kit.Space.tight)
                }
            }
            .padding(.vertical, Kit.Space.small)
            .fixedSize(horizontal: false, vertical: true)
        }
    }
}
