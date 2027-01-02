import SwiftUI

extension ConversationActivity.Kind: Identifiable { var id: Int { rawValue } }

/// The one line over the composer: the most urgent thing in words with its own button, the rest as a symbol and a count. A press anywhere else opens
/// the sheet that has all of it, at that part.
struct ConversationActivityLine: View {
    let activity: ConversationActivity
    let facts: ConversationActivity.Facts
    /// The plan mode's word and its colour.
    var planWord = ""
    var planTint: Color = Kit.accent
    /// The lead's own action, where one press settles it (Steer, Allow); nil for none.
    var act: (label: String, id: String, run: () -> Void)?
    let open: (ConversationActivity.Kind) -> Void

    private var words: String {
        switch activity.lead {
        case .asks: facts.asks
        case .refused: Tr.conversation_line_refused(n: facts.refused)
        case .queue: facts.queue.first ?? ""
        case .elsewhere: facts.elsewhere.first ?? ""
        case .work: facts.work.first ?? ""
        case .plan: planWord
        case .context: Tr.conversation_line_context(pct: String(facts.context ?? 0))
        }
    }

    private func tint(_ kind: ConversationActivity.Kind) -> Color {
        switch kind {
        case .asks, .refused, .context: Kit.bad
        case .queue: Kit.secondary
        case .elsewhere: Kit.warn
        case .work: Kit.accent
        case .plan: planTint
        }
    }

    private func symbol(_ kind: ConversationActivity.Kind) -> String {
        switch kind {
        case .asks: KitStatus.needs.symbol
        case .refused: KitStatus.failed.symbol
        case .queue: "text.append"
        case .elsewhere: "hand.raised.fill"
        case .work: KitStatus.running.symbol
        case .plan: "list.bullet.rectangle"
        case .context: "gauge.with.dots.needle.100percent"
        }
    }

    /// How many there are, where it is more than the one in words.
    private func count(_ kind: ConversationActivity.Kind) -> Int {
        switch kind {
        case .refused: facts.refused
        case .queue: facts.queue.count - facts.refused
        case .elsewhere: facts.elsewhere.count
        case .work: facts.work.count
        case .asks, .plan, .context: 1
        }
    }

    private func spoken(_ kind: ConversationActivity.Kind) -> String {
        switch kind {
        case .asks: Tr.t("Needs you")
        case .refused: Tr.conversation_line_refused(n: facts.refused)
        case .queue: Tr.conversation_line_queued(n: count(.queue))
        case .elsewhere: Tr.surface_needs_waiting(n: count(.elsewhere))
        case .work: Tr.surface_active(n: count(.work))
        case .plan: planWord
        case .context: Tr.conversation_line_context(pct: String(facts.context ?? 0))
        }
    }

    var body: some View {
        HStack(spacing: Kit.Space.small) {
            if activity.lead == .asks, act != nil {
                // what is allowed is read whole first: cut, the answer is on its card, where the press goes
                ViewThatFits(in: .horizontal) {
                    HStack(spacing: Kit.Space.small) { leadButton(whole: true); actButton }
                    leadButton(whole: false)
                }
            } else {
                leadButton(whole: false)
                actButton
            }
            ForEach(activity.rest, id: \.self) { kind in
                Button { open(kind) } label: { mark(kind) }
                    .buttonStyle(.plain)
                    .accessibilityLabel(streamed(spoken(kind)))
                    .accessibilityIdentifier("conversation.line.\(kind)")
            }
        }
        .padding(.leading, Kit.Space.medium).padding(.trailing, Kit.Space.tight)
        .frame(minHeight: ComposerShape.line)
        .dChromeCap()
        .accessibilityElement(children: .contain)
    }

    /// What VoiceOver reads for the lead: what it is before its words, where the words alone do not say it.
    private var leadSpoken: String {
        switch activity.lead {
        case .queue, .work, .asks, .elsewhere: spoken(activity.lead) + ": " + words
        case .refused, .plan, .context: words
        }
    }

    private func leadButton(whole: Bool) -> some View {
        Button { open(activity.lead) } label: { lead(whole: whole) }
            .buttonStyle(.plain)
            .accessibilityLabel(streamed(leadSpoken))
            .accessibilityHint(activity.lead == .asks ? "" : Tr.k("conversation.line.hint"))
            .accessibilityIdentifier("conversation.line")
    }

    @ViewBuilder private var actButton: some View {
        if let act {
            Button(action: act.run) {
                Text(verbatim: act.label).font(Kit.TypeRole.meta.weight(.semibold)).foregroundStyle(Kit.accent).lineLimit(1).fixedSize()
                    .padding(.horizontal, Kit.Space.small).frame(minWidth: Kit.touch).dTapArea(height: ComposerShape.line)
            }
            .buttonStyle(.plain).accessibilityIdentifier(act.id)
        }
    }

    private func lead(whole: Bool) -> some View {
        HStack(spacing: 6) {
            Image(systemName: symbol(activity.lead)).imageScale(.small).foregroundStyle(tint(activity.lead))
            if count(activity.lead) > 1, activity.lead != .refused {
                Text(verbatim: "\(count(activity.lead))").monospacedDigit().foregroundStyle(tint(activity.lead))
            }
            Text(verbatim: streamed(words)).foregroundStyle(activity.lead == .plan ? planTint : Kit.ink).lineLimit(1).truncationMode(.tail)
                .fixedSize(horizontal: whole, vertical: false)
            Spacer(minLength: 0)
        }
        .font(Kit.TypeRole.meta.weight(.medium))
        .frame(maxWidth: .infinity, alignment: .leading)
        .dTapArea(height: ComposerShape.line)
    }

    private func mark(_ kind: ConversationActivity.Kind) -> some View {
        HStack(spacing: 3) {
            Image(systemName: symbol(kind)).imageScale(.small)
            if count(kind) > 1 { Text(verbatim: "\(count(kind))").monospacedDigit() }
        }
        .font(Kit.TypeRole.meta.weight(.medium)).foregroundStyle(tint(kind))
        .frame(minWidth: Kit.touch).dTapArea(height: ComposerShape.line)
    }

    /// The same facts as one badge (ChatDockB.swift).
    var badge: ConversationBadge {
        let kinds = [activity.lead] + activity.rest
        return ConversationBadge(symbol: symbol(activity.lead), tint: tint(activity.lead), count: kinds.reduce(0) { $0 + count($1) },
                                 spoken: kinds.map(spoken).joined(separator: ", ")) { open(activity.lead) }
    }
}
