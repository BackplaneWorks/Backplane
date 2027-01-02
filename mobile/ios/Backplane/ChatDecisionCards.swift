import SwiftUI

// The cards that want something from the person: an approval, a question, a plan, and work handed over.
// Open, a card is one surface with one filled answer, pressed once. Answered, it is a line that opens again with a tap.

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
    private var git: String {
        let st = switch handoff.gitStatus { case "applied": "patch applied"; case "saved_patch": "patch saved"; case "clean": ""; default: handoff.gitStatus }
        return [handoff.gitBranch, st].filter { !$0.isEmpty }.joined(separator: " · ")
    }
    private func symbol(_ kind: String) -> String {
        switch kind { case "thread": "bubble.left"; case "message": "text.quote"; case "board": "cpu"; default: "doc" }
    }
    var body: some View {
        VStack(alignment: .leading, spacing: Kit.Space.small) {
            Button { if let u = URL(string: "backplane://thread/\(handoff.from)") { client.openLink(u, thread: thread) } } label: {
                Label(handoff.fromMachine.isEmpty ? Tr.ios_handoff_from(title: handoff.title) : Tr.mobile_handoff_moved(machine: handoff.fromMachine, title: handoff.title),
                      systemImage: "arrow.turn.down.right")
                    .font(Kit.TypeRole.detail.weight(.medium)).foregroundStyle(Kit.accent).multilineTextAlignment(.leading).lineLimit(2).dTapArea(height: 24)
            }.buttonStyle(.plain).accessibilityIdentifier("handoff.back")
            Text(handoff.summary).dui(15).foregroundStyle(Kit.ink).textSelection(.enabled).accessibilityIdentifier("handoff.summary")
            if !handoff.note.isEmpty { Text(Tr.ios_handoff_note(note: handoff.note)).font(Kit.TypeRole.detail).foregroundStyle(Kit.secondary) }
            if !git.isEmpty { Text(git).dmono(12).foregroundStyle(Kit.secondary).accessibilityIdentifier("handoff.git") }
            if !handoff.refs.isEmpty { refs }
        }
        .kitCard(padding: 14).padding(.vertical, 4).accessibilityElement(children: .contain).accessibilityIdentifier("handoff.card")
    }
    private var refs: some View {
        VStack(spacing: 0) {
            ForEach(Array(handoff.refs.enumerated()), id: \.offset) { i, r in
                Rectangle().fill(Kit.hairline).frame(height: 1)
                Button { open(r) } label: {
                    HStack(spacing: Kit.Space.small) {
                        Image(systemName: symbol(r.kind)).font(.footnote).foregroundStyle(Kit.secondary).frame(width: 20)
                        Text(r.label).dui(14).foregroundStyle(Kit.ink).lineLimit(2).multilineTextAlignment(.leading)
                        Spacer(minLength: 0)
                        Image(systemName: "chevron.right").font(.caption2.weight(.semibold)).foregroundStyle(Kit.tertiary)
                    }.frame(minHeight: Kit.touch)
                }.buttonStyle(KitRowPress()).accessibilityIdentifier("handoff.ref.\(i)")
            }
        }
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
    /// Under this thread's own title the card need not say it again; a bot's request still says who asks and for whom.
    func summary(inside title: String) -> String? {
        let v = DPresenceArg.vars(args)
        guard label_key == "approval.thread.action", !title.isEmpty, v["thread"] == title, let tool, !tool.isEmpty, let machine = v["machine"], !machine.isEmpty else { return summary }
        return Tr.ask_allow_on(tool: tool, machine: machine)
    }
    var tool: String? { DPresenceArg.vars(args)["action"]?.trimmingCharacters(in: .whitespacesAndNewlines) }
    var expiry: String? {
        expiry_label_key.flatMap { DPresenceArg.line($0, values: DPresenceArg.vars(expiry_args ?? [])) }
    }
    var outcome: String? {
        outcome_label_key.flatMap { DPresenceArg.line($0, values: DPresenceArg.vars(outcome_args ?? [])) }
    }
    var presets: [Preset] { scopes.first { $0.scope == "until_time" }?.presets ?? [] }
}

/// A command as code: whole when it is short, else its first lines and a button that says there is more.
private struct DecisionCommand: View {
    let text: String
    @State private var whole = false
    private var long: Bool { ChatDecisionModel.isLong(text) }
    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            Text(text).dmono(13).foregroundStyle(Kit.ink).textSelection(.enabled)
                .lineLimit(whole || !long ? nil : ChatDecisionModel.commandLines)
                .fixedSize(horizontal: false, vertical: true)
                .frame(maxWidth: .infinity, alignment: .leading)
                .accessibilityIdentifier("data.ask.command")
            if long {
                Button(Tr.k(whole ? "push.card.less" : "push.card.more")) { whole.toggle() }
                    .buttonStyle(.plain).font(Kit.TypeRole.meta.weight(.semibold)).foregroundStyle(Kit.accent).frame(minHeight: Kit.touch)
                    .accessibilityIdentifier("data.ask.command.more")
            }
        }
        .padding(.horizontal, 10).padding(.top, 8).padding(.bottom, long ? 0 : 8)
        .background(Kit.well, in: RoundedRectangle(cornerRadius: Kit.Corner.inner, style: .continuous))
    }
}

/// Answers side by side, each as wide as the other; one under the other when a word would be cut, the last (the yes) then on top.
private struct DecisionRow<Item: Identifiable, Answer: View>: View {
    let items: [Item]
    @ViewBuilder let answer: (Item) -> Answer
    var body: some View {
        ViewThatFits(in: .horizontal) {
            HStack(spacing: Kit.Space.small) { ForEach(items) { answer($0).lineLimit(1).fixedSize(horizontal: false, vertical: true) } }
            VStack(spacing: Kit.Space.small) { ForEach(items.reversed()) { answer($0) } }
        }
    }
}

struct DataAskCard: View {
    let client: DataClient
    let thread: String
    let entry: DEntry
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var answer = ""
    @State private var selected: Set<String> = []
    @State private var revising = false
    @State private var revision = ""
    @State private var expanded = false
    @State private var planHeight: CGFloat = 0
    @State private var copied = false
    @State private var reopened = false   // an answered card, opened to be read again
    @State private var sent = 0           // answers given here, for the touch that says so

    @State private var projectedApproval: DApprovalCard?
    @State private var approvalBusy = false
    @State private var approvalStale = false
    @State private var approvalNotice: String?

    private var isPlan: Bool { entry.ask?.kind == "plan" }
    private var isInput: Bool { entry.ask?.kind == "input" }
    private var isOpen: Bool { entry.ask?.isOpen == true }
    private var question: String { entry.ask?.question ?? entry.text }
    /// The words typed here are on disk as they are typed, as a thread's draft: scrolling, Back and an app that ended keep them, until the question is answered.
    private var box: String { client.box(BoxDraft.ask(thread, entry.ask?.id ?? "")) }
    private func keep(_ words: String) { if isOpen, words != client.drafts[box] ?? "" { client.putDraft(box, words) } }
    private func give(_ option: String) {
        guard let ask = entry.ask else { return }
        sent += 1
        Task { await client.answer(thread, ask: ask.id, option: option) }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            if isOpen {
                if let card = projectedApproval, let summary = card.summary(inside: client.threads.first { $0.id == thread }?.title ?? "") { approvalBody(card, summary: summary) }
                else if isPlan { planBody }
                else { standardBody }
            } else { closed }
            if !isOpen, entry.ask != nil, let words = client.drafts[box] { // closed without an answer while the message field had words of its own
                Text(Tr.k("surface.not.sent")).font(Kit.TypeRole.meta.weight(.semibold)).foregroundStyle(Kit.bad)
                Text(words).dui(15).foregroundStyle(Kit.ink).textSelection(.enabled).accessibilityIdentifier("data.ask.stayed")
            }
        }
        .modifier(DecisionSurface(on: isOpen || reopened))
        .padding(.vertical, isOpen ? 4 : 0)
        .kitHaptic(.sent, trigger: sent)
        .accessibilityElement(children: .contain).accessibilityIdentifier("data.entry.ask")
        .onAppear {
            guard isOpen, let words = client.drafts[box] else { return }
            if isPlan { revision = words; revising = true } else { answer = words }
        }
        .onChange(of: answer) { keep(answer) }
        .onChange(of: revision) { keep(revision) }
        .onChange(of: entry.ask?.isOpen, initial: true) { if let a = entry.ask, !a.isOpen { client.askClosed(thread, box, a.answered) } }
        .task(id: "\(client.usingKey):\(client.conn.rawValue):\(entry.ask?.id ?? ""):\(entry.ask?.state ?? "")") {
            guard let ask = entry.ask, ask.kind == "approval", ask.isOpen, client.has("approvalcards"), client.conn == .online else { return }
            projectedApproval = nil
            approvalStale = false
            approvalNotice = nil
            let reply: DApprovalCard.ListReply? = try? await client.call("approval.cards.get")
            guard !Task.isCancelled else { return }
            projectedApproval = reply?.cards.first { $0.approval_id == ask.id }
        }
    }

    // MARK: answered

    /// What was asked and what was said, in a line.
    @ViewBuilder private var closed: some View {
        let said = projectedApproval?.outcome ?? closedAnswer
        Button { withAnimation(reduceMotion ? nil : Kit.Motion.quick) { reopened.toggle() } } label: {
            HStack(alignment: .firstTextBaseline, spacing: 8) {
                Image(systemName: dismissed ? "minus.circle" : "checkmark.circle").font(.system(size: 12)).foregroundStyle(Kit.tertiary).frame(width: 18)
                VStack(alignment: .leading, spacing: 1) {
                    Text(closedTitle).dui(13).foregroundStyle(Kit.secondary).lineLimit(reopened ? nil : 1)
                    if !said.isEmpty { Text(said).dui(13, weight: .medium).foregroundStyle(Kit.ink).lineLimit(reopened ? nil : 2) }
                }.multilineTextAlignment(.leading)
                Spacer(minLength: 0)
                Image(systemName: "chevron.right").font(.system(size: 9, weight: .semibold)).foregroundStyle(Kit.tertiary).rotationEffect(.degrees(reopened ? 90 : 0))
            }.dTapArea(height: 40)
        }
        .buttonStyle(.plain).accessibilityValue(Tr.t(reopened ? "open" : "shut")).accessibilityIdentifier("data.ask.closed")
        if reopened {
            if isPlan { DataMarkdown(text: question, thread: thread, entry: entry.id, images: [], copy: []); copyButton }
            else if let parts = ChatDecisionModel.split(question) { DecisionCommand(text: parts.detail) }
            else { Text(question).dui(15).foregroundStyle(Kit.ink).textSelection(.enabled) }
        }
    }
    private var dismissed: Bool { let a = entry.ask?.answered ?? ""; return a.isEmpty || ChatDecisionModel.role(a) == .no }
    private var closedAnswer: String {
        guard let a = entry.ask?.answered else { return "" }
        return a.isEmpty || a == "dismiss" ? Tr.k("ask.dismissed") : Tr.ios_ask_answered(answer: Tr.t(a))
    }
    private var closedTitle: String {
        if isPlan { return Tr.k("ask.plan") }
        if entry.ask?.kind == "approval", let parts = ChatDecisionModel.split(question) { return parts.tool + ": " + parts.detail.replacingOccurrences(of: "\n", with: " ") }
        return question
    }

    // MARK: an approval as the hub's card says it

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

    private func approvalBody(_ card: DApprovalCard, summary: String) -> some View {
        Group {
            title(summary, symbol: "hand.raised.fill", tone: Kit.warn)
            if let parts = ChatDecisionModel.split(question) { DecisionCommand(text: parts.detail) }
            if let notice = approvalNotice { Text(notice).font(Kit.TypeRole.detail).foregroundStyle(Kit.secondary) }
            if let outcome = card.outcome {
                Text(outcome).dui(14).foregroundStyle(Kit.secondary)
            } else if !approvalStale {
                approvalActions(card).disabled(approvalBusy || client.conn != .online)
                if let expiry = card.expiry { Text(expiry).font(Kit.TypeRole.meta).foregroundStyle(Kit.secondary) }
            } else if approvalNotice == nil {
                Text(Tr.k("approval.stale")).font(Kit.TypeRole.detail).foregroundStyle(Kit.secondary)
            }
        }
    }

    @ViewBuilder private func approvalActions(_ card: DApprovalCard) -> some View {
        let known = card.allowed_actions.filter { $0.label != nil }
        let pair = ["deny", "allow_once"].compactMap { id in known.first { $0.id == id } }
        DecisionRow(items: pair) { a in
            Button(streamed(a.label ?? "")) { sent += 1; answerApproval(card, deny: a.id == "deny") }
                .buttonStyle(KitButton(kind: a.id == "deny" ? .tinted : .filled, destructive: a.id == "deny", wide: true))
                .accessibilityIdentifier("data.ask." + a.id)
        }
        if let tool = card.tool, !tool.isEmpty {
            VStack(spacing: 0) {
                ForEach(known) { action in
                    switch action.id {
                    case "allow_session":
                        Button { sent += 1; answerApproval(card, scope: "session") } label: { wider(streamed(Tr.approval_action_session_tool(tool: tool))) }
                            .buttonStyle(KitRowPress()).accessibilityIdentifier("data.ask.allow_session")
                    case "allow_project":
                        if let project = DPresenceArg.vars(action.args)["project"], !project.isEmpty {
                            Button { sent += 1; answerApproval(card, scope: "this_project") } label: { wider(streamed(Tr.approval_action_project_tool(tool: tool, project: project))) }
                                .buttonStyle(KitRowPress()).accessibilityIdentifier("data.ask.allow_project")
                        }
                    case "allow_until":
                        if !card.presets.isEmpty { longer(card, action, tool) }
                    default: EmptyView()
                    }
                }
            }
        }
    }

    /// A yes that reaches further than this one call: a row under the two answers, quieter than they are.
    private func wider(_ words: String, menu: Bool = false) -> some View {
        VStack(spacing: 0) {
            Rectangle().fill(Kit.hairline).frame(height: 1)
            HStack(spacing: 8) {
                Text(words).dui(14, weight: .medium).foregroundStyle(Kit.ink).multilineTextAlignment(.leading).frame(maxWidth: .infinity, alignment: .leading)
                if menu { Image(systemName: "chevron.up.chevron.down").font(.caption2.weight(.semibold)).foregroundStyle(Kit.tertiary) }
            }.padding(.vertical, 6).frame(minHeight: Kit.touch)
        }
    }

    private func longer(_ card: DApprovalCard, _ action: DApprovalCard.Action, _ tool: String) -> some View {
        Menu {
            Section(streamed(Tr.approval_action_longer_tool(tool: tool))) {
                ForEach(card.presets) { preset in
                    if let title = DPresenceArg.line(action.label_key, values: DPresenceArg.vars(preset.args)) {
                        Button(streamed(title)) { sent += 1; answerApproval(card, scope: "until_time", until: preset.until_ms) }
                    }
                }
            }
        } label: { wider(Tr.k("approval.action.allow.longer"), menu: true) }
            .buttonStyle(KitRowPress()).accessibilityIdentifier("data.ask.allow_until")
    }

    // MARK: an approval or a question

    private func title(_ words: String, symbol: String, tone: Color) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: 8) {
            Image(systemName: symbol).font(.system(size: 14, weight: .semibold)).foregroundStyle(tone).accessibilityHidden(true)
            Text(words).dui(16, weight: .semibold).foregroundStyle(Kit.ink).fixedSize(horizontal: false, vertical: true)
                .frame(maxWidth: .infinity, alignment: .leading).accessibilityAddTraits(.isHeader)
        }
    }

    @ViewBuilder private var standardBody: some View {
        if let ask = entry.ask {
            if ask.kind == "approval", let parts = ChatDecisionModel.split(question) {
                title(streamed(Tr.ask_allow(tool: parts.tool)), symbol: "hand.raised.fill", tone: Kit.warn)
                DecisionCommand(text: parts.detail)
            } else {
                HStack(alignment: .firstTextBaseline, spacing: 8) {
                    title(Tr.t(ask.head.isEmpty ? "Asks" : ask.head), symbol: isInput ? "questionmark.bubble.fill" : "hand.raised.fill", tone: isInput ? Kit.accent : Kit.warn)
                    // a sign-in card has its own Cancel; an approval's Deny is its way out
                    if isInput, ask.authServer.isEmpty {
                        DDismissX(label: Tr.k("approval.dismiss")) { give("") }.accessibilityIdentifier("data.ask.dismiss")
                    }
                }
                Text(question).dui(15).foregroundStyle(Kit.ink).textSelection(.enabled)
            }
            if !ask.multi, let order = ChatDecisionModel.split(ids: ask.options.map(\.id)) { buttons(ask, order.pair, order.rest) }
            else if !ask.options.isEmpty { choices(ask) }
            typed(ask)
        }
    }

    @ViewBuilder private func buttons(_ ask: DAsk, _ pair: [String], _ rest: [String]) -> some View {
        DecisionRow(items: pair.compactMap { id in ask.options.first { $0.id == id } }) { optionButton($0) }
        ForEach(rest.compactMap { id in ask.options.first { $0.id == id } }) { optionButton($0) }
    }
    private func optionButton(_ o: DOption) -> some View {
        let role = ChatDecisionModel.role(o.id)
        return Button { give(o.id) } label: {
            VStack(spacing: 2) {
                Text(Tr.t(o.label))
                if !o.description.isEmpty { Text(o.description).font(Kit.TypeRole.meta).lineLimit(nil) }
            }
        }
        .buttonStyle(KitButton(kind: role == .yes ? .filled : .tinted, destructive: role == .no && !isPlan, wide: true))
        .accessibilityIdentifier("data.ask." + o.id)
    }

    /// The agent's own choices: rows of the card, one tap each; with several allowed, ticks and one Submit.
    private func choices(_ ask: DAsk) -> some View {
        VStack(spacing: 0) {
            ForEach(ask.options) { o in
                let on = selected.contains(o.id)
                Rectangle().fill(Kit.hairline).frame(height: 1)
                Button {
                    if !ask.multi { give(o.id) } else if on { selected.remove(o.id) } else { selected.insert(o.id) }
                } label: {
                    HStack(spacing: 12) {
                        if ask.multi { Image(systemName: on ? "checkmark.circle.fill" : "circle").font(.system(size: 20)).foregroundStyle(on ? Kit.accent : Kit.tertiary) }
                        VStack(alignment: .leading, spacing: 2) {
                            Text(Tr.t(o.label)).dui(15, weight: .medium).foregroundStyle(Kit.ink)
                            if !o.description.isEmpty { Text(o.description).dui(13).foregroundStyle(Kit.secondary) }
                        }.multilineTextAlignment(.leading).frame(maxWidth: .infinity, alignment: .leading)
                        if !ask.multi { Image(systemName: "chevron.right").font(.caption2.weight(.semibold)).foregroundStyle(Kit.tertiary) }
                    }.padding(.vertical, 8).frame(minHeight: 48)
                }
                .buttonStyle(KitRowPress()).accessibilityAddTraits(on ? .isSelected : []).accessibilityIdentifier("data.ask." + o.id)
            }
        }
    }

    @ViewBuilder private func typed(_ ask: DAsk) -> some View {
        let multi = ask.multi && !ask.options.isEmpty
        let words = multi ? ChatDecisionModel.combined(ask.options.map(\.id), selected: selected, typed: answer) : answer.trimmingCharacters(in: .whitespacesAndNewlines)
        if ask.options.isEmpty || ask.allowOther {
            let hint = Tr.t(ask.options.isEmpty ? "Your answer" : multi ? "Or type another answer" : "Or type an answer")
            field(hint, text: $answer, send: multi ? nil : { give(words) })
        }
        if multi { Button(streamed(Tr.t("Submit"))) { give(words) }.buttonStyle(KitButton(kind: .filled, wide: true)).disabled(words.isEmpty) }
    }

    /// Words of one's own: it grows to five lines; its Send stands in it once there is something to send.
    private func field(_ hint: String, text: Binding<String>, id: String = "data.ask.field", send: (() -> Void)?) -> some View {
        let empty = text.wrappedValue.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        return HStack(alignment: .bottom, spacing: 0) {
            TextField(hint, text: text, prompt: Text(hint).foregroundStyle(Kit.secondary), axis: .vertical).lineLimit(1...5).dui(15).foregroundStyle(Kit.ink)
                .padding(.leading, 12).padding(.vertical, 11).frame(minHeight: Kit.touch).accessibilityIdentifier(id)
            if let send {
                Button(action: send) {
                    Image(systemName: "arrow.up.circle.fill").font(.system(size: 28)).symbolRenderingMode(.palette)
                        .foregroundStyle(empty ? Kit.tertiary : Kit.onAccent, empty ? Kit.hairline : Kit.accentFill)
                        .frame(width: Kit.touch, height: Kit.touch).contentShape(Rectangle())
                }.buttonStyle(.plain).disabled(empty).accessibilityLabel(Tr.t("Send")).accessibilityIdentifier(id + ".send")
            }
        }.background(Kit.well, in: RoundedRectangle(cornerRadius: Kit.touch / 2, style: .continuous))
    }

    // MARK: a plan

    private static let planPeek: CGFloat = 240
    private var planCut: Bool { !expanded && planHeight > Self.planPeek + 40 }

    private var copyButton: some View {
        Button {
            UIPasteboard.general.string = question
            copied = true
            Task { try? await Task.sleep(for: .seconds(1.5)); copied = false }
        } label: {
            Image(systemName: copied ? "checkmark" : "doc.on.doc").font(.system(size: 14)).foregroundStyle(Kit.secondary).dTapSquare(28)
        }
        .buttonStyle(.plain).accessibilityLabel(Tr.k(copied ? "mobile.plan.copied" : "common.copy")).accessibilityIdentifier("data.ask.copy")
    }

    @ViewBuilder private var planBody: some View {
        if let ask = entry.ask {
            HStack(alignment: .firstTextBaseline, spacing: 8) {
                title(Tr.t(ask.head.isEmpty ? "Proposed plan" : ask.head), symbol: "checklist", tone: Kit.accent)
                copyButton
            }
            // the whole plan is laid out and measured; a long one shows its beginning and says there is more
            DataMarkdown(text: question, thread: thread, entry: entry.id, images: [], copy: [], baseSize: ChatType.words)
                .frame(maxWidth: .infinity, alignment: .leading)
                .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { planHeight = $0 }
                .frame(height: planCut ? Self.planPeek : nil, alignment: .top).clipped()
                .mask { if planCut { LinearGradient(stops: [.init(color: .black, location: 0.8), .init(color: .clear, location: 1)], startPoint: .top, endPoint: .bottom) } else { Rectangle() } }
            if planHeight > Self.planPeek + 40 {
                Button(streamed(Tr.k(expanded ? "push.card.less" : "push.card.more"))) { withAnimation(reduceMotion ? nil : Kit.Motion.quick) { expanded.toggle() } }
                    .buttonStyle(.plain).dui(14, weight: .semibold).foregroundStyle(Kit.accent).dTapArea(height: 28).accessibilityIdentifier("data.ask.expand")
            }
            if revising && ask.revise {
                field(Tr.k("gpui.ask.plan.reviseph"), text: $revision, id: "data.ask.revision", send: {
                    let words = revision.trimmingCharacters(in: .whitespacesAndNewlines)
                    if !words.isEmpty { give("revise:" + words) } // (the field and its words stay until the hub has them)
                })
                Button(Tr.k("common.cancel")) { revising = false; revision = "" }.buttonStyle(KitButton(kind: .plain))
            } else {
                let yes = ask.options.filter { ChatDecisionModel.role($0.id) == .yes }
                ForEach(yes) { optionButton($0) }
                planOthers(ask, ask.options.filter { o in !yes.contains { $0.id == o.id } })
            }
        }
    }
    private func planOthers(_ ask: DAsk, _ others: [DOption]) -> some View {
        ViewThatFits(in: .horizontal) {
            HStack(spacing: Kit.Space.small) { planOtherButtons(ask, others) }
            VStack(spacing: Kit.Space.small) { planOtherButtons(ask, others) }
        }
    }
    @ViewBuilder private func planOtherButtons(_ ask: DAsk, _ others: [DOption]) -> some View {
        ForEach(others) { optionButton($0) }
        if ask.revise {
            Button(Tr.k("gpui.ask.plan.revise")) { withAnimation(reduceMotion ? nil : Kit.Motion.quick) { revising = true } }
                .buttonStyle(KitButton(wide: true)).accessibilityIdentifier("data.ask.revise")
        }
    }
}

/// An open card lies on the ground; an answered one is a line among the others.
private struct DecisionSurface: ViewModifier {
    let on: Bool
    func body(content: Content) -> some View {
        if on { content.kitCard(padding: 14) } else { content.frame(maxWidth: .infinity, alignment: .leading) }
    }
}
