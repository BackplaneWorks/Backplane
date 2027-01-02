import ActivityKit
import AppIntents
import SwiftUI
import WidgetKit

@main
struct IslandBundle: WidgetBundle {
    // the widget runs apart from the app: the language chosen there comes over in the vault, else the system's
    init() { WebCache.memoryOnly(); Tr.lang = Tr.resolve(SurfaceVault.share.lang) }
    var body: some Widget {
        IslandWidget()
        VoiceWidget()
        PersonalWidget()
        AgentsWidget()
        NeedsWidget()
        PulseWidget()
        TalkWidget()
        if #available(iOS 18.0, *) { SurfaceControls().body }
    }
}

private typealias Status = IslandAttributes.ContentState
private extension IslandAttributes.ContentState {
    var needsReview: Bool { !(approvalId ?? "").isEmpty }
    var hidden: Bool { `private` == true }
    var wantsReply: Bool { risk == "reply" || kind == "question" || kind == "input" }
    /// Whether Allow may be pressed here: the hub says so (`quick`), and a newer hub also says the risk.
    var oneTap: Bool { !(quick ?? "").isEmpty && (risk ?? "low") == "low" }
    var countLabel: String {
        guard needsReview else { return Tr.surface_active(n: running) }
        return Tr.surface_needs_count(n: pending ?? 1)
    }
    var tint: Color { needsReview ? .orange : running > 0 ? .mint : .green }
    var symbol: String { needsReview ? (wantsReply ? "questionmark.bubble.fill" : "hand.raised.fill") : running > 0 ? "gearshape.2.fill" : "checkmark.circle.fill" }
    func destination(_ hub: String, _ thread: String? = nil) -> URL? {
        guard let id = thread ?? lines.first?.thread else { return nil }
        return SurfaceRoute.thread(hub, id, ask: id == (approvalThread ?? lines.first?.thread) ? approvalId ?? "" : "")
    }
}
private func shown(_ s: Status, stale: Bool) -> (symbol: String, tint: Color) { stale ? ("wifi.exclamationmark", .gray) : (s.symbol, s.tint) }

private struct Elapsed: View {
    let status: Status
    var compact = false
    /// Nothing says it still runs, so nothing counts.
    var stale = false
    var body: some View {
        if !stale, let start = status.startedAt, start > 0 {
            if let end = status.finishedAt {
                Text(Duration.seconds(max(0, end - start)).formatted(.time(pattern: end - start >= 3600 ? .hourMinuteSecond : .minuteSecond)))
                    .font(.subheadline.monospacedDigit())
            } else {
                Text(timerInterval: Date(timeIntervalSince1970: Double(start)) ... Date.distantFuture, countsDown: false)
                    .font(.system(size: compact ? 12 : 14, weight: .semibold).monospacedDigit())
                    .lineLimit(1).minimumScaleFactor(0.7).multilineTextAlignment(.trailing).frame(width: compact ? 44 : 68)
            }
        }
    }
}

private struct Chip: View {
    let text: String
    var symbol = ""
    var strong = false
    var body: some View {
        HStack(spacing: 5) { if !symbol.isEmpty { Image(systemName: symbol) }; Text(text).lineLimit(1).minimumScaleFactor(0.7) }
            .font(.subheadline.bold()).frame(maxWidth: .infinity, minHeight: 40)
            .foregroundStyle(strong ? .black : .white).background(strong ? AnyShapeStyle(.orange) : AnyShapeStyle(.white.opacity(0.16)), in: Capsule())
    }
}

/// The body under the header: what waits, what runs, or what finished. The buttons are laid out first and the words take what is left, so no text length hides them.
private struct Detail: View {
    let status: Status
    let hub: String
    let stale: Bool
    private var first: IslandAttributes.Line? { status.lines.first }

    @ViewBuilder private var decisions: some View {
        let thread = status.approvalThread ?? first?.thread ?? "", id = status.approvalId ?? ""
        HStack(spacing: 6) {
            if let s = status.sending {
                HStack(spacing: 6) { ProgressView().tint(.white); Text(Tr.k(s == "allow" ? "surface.allowing" : s == "deny" ? "surface.denying" : "surface.stopping")) }
                    .font(.subheadline.bold()).frame(maxWidth: .infinity, minHeight: 40).background(.white.opacity(0.12), in: Capsule())
            } else {
                if !stale, status.oneTap, let quick = status.quick {
                    Button(intent: IslandDecision(hub, thread, id, quick, allow: true)) { Chip(text: Tr.t("Allow"), strong: true) }.buttonStyle(.plain)
                }
                if !stale, status.kind == nil ? status.oneTap : status.kind == "approval" {
                    Button(intent: IslandDecision(hub, thread, id, status.quick ?? "", allow: false)) { Chip(text: Tr.t("Deny")) }.buttonStyle(.plain)
                }
                if let to = status.destination(hub, thread) {
                    Link(destination: to) { Chip(text: status.wantsReply ? Tr.t("Reply") : Tr.k("ask.review"), symbol: status.wantsReply ? "arrowshape.turn.up.left.fill" : "arrow.up.right", strong: !status.oneTap || stale) }
                }
            }
        }
    }
    @ViewBuilder private func controls(_ l: IslandAttributes.Line, round: Bool) -> some View {
        if let s = status.sending {
            if round { ProgressView().tint(.white).frame(width: 44, height: 40) }
            else { HStack { ProgressView().tint(.white); Text(Tr.k(s == "stop" ? "surface.stopping" : "surface.sending")) }.font(.subheadline.bold()).frame(maxWidth: .infinity, minHeight: 40) }
        } else if !stale {
            let talk = SurfaceRoute.url("talk", ["hub": hub, "thread": l.thread])
            if round {
                Link(destination: talk) { Image(systemName: "mic.fill").font(.subheadline).frame(width: 44, height: 40).background(.white.opacity(0.16), in: Capsule()) }.accessibilityLabel(Tr.k("surface.voice.reply"))
                Button(intent: IslandStop(hub, l.thread, .ask)) { Text(Tr.t("Stop")).font(.footnote.bold()).lineLimit(1).minimumScaleFactor(0.8).padding(.horizontal, 10).frame(minWidth: 52, minHeight: 40).background(.white.opacity(0.16), in: Capsule()) }.buttonStyle(.plain).fixedSize(horizontal: true, vertical: false)
            } else {
                Link(destination: talk) { Chip(text: Tr.k("surface.voice.reply"), symbol: "mic.fill") }
                Button(intent: IslandStop(hub, l.thread, .ask)) { Chip(text: Tr.t("Stop"), symbol: "stop.fill") }.buttonStyle(.plain)
            }
        }
    }
    @ViewBuilder private func title(_ l: IslandAttributes.Line) -> some View {
        VStack(alignment: .leading, spacing: 0) {
            // one line for whose it is and what to know of it: a line of its own would push the buttons off the card
            HStack(spacing: 8) {
                if !l.owner.isEmpty, !status.hidden { Text(verbatim: l.owner).foregroundStyle(status.tint).layoutPriority(1) }
                if let p = status.problem { Label(p, systemImage: "exclamationmark.triangle.fill").foregroundStyle(.yellow) }
                else if status.needsReview, status.risk == "high", !status.hidden { Label(Tr.k("surface.risk.high"), systemImage: "exclamationmark.shield.fill").foregroundStyle(.yellow) }
            }.font(.caption.bold()).lineLimit(1)
            Text(verbatim: status.hidden ? Tr.k("surface.hidden.thread") : l.title).font(.headline).lineLimit(1)
        }
    }
    var body: some View {
        if let first {
            VStack(alignment: .leading, spacing: 6) {
                if status.needsReview {
                    title(first)
                    Text(verbatim: status.hidden ? Tr.k("surface.ask.hidden") : status.quick ?? status.approvalText ?? "")
                        .font(status.kind == "question" || status.kind == "input" ? .footnote : .footnote.monospaced()).foregroundStyle(.white.opacity(0.9))
                        .lineLimit(2).minimumScaleFactor(0.8)
                    decisions
                } else if status.finishedAt != nil {
                    title(first)
                    let said = status.summary ?? ""
                    Text(verbatim: said.isEmpty ? Tr.t(first.doing) : said).font(.footnote).foregroundStyle(.white.opacity(0.85)).lineLimit(3)
                } else if !stale, status.sending == nil, let l = status.lines.first(where: { $0.thread == status.asking }) {
                    // the second press ends the work, and it is named: a slip of the finger must not
                    Text(Tr.surface_car_stop_ask(title: status.hidden ? Tr.k("surface.hidden.thread") : l.title)).font(.headline).lineLimit(2).minimumScaleFactor(0.8)
                    HStack(spacing: 6) {
                        Button(intent: IslandStop(hub, l.thread, .stop)) { Chip(text: Tr.t("Stop"), symbol: "stop.fill", strong: true) }.buttonStyle(.plain)
                        Button(intent: IslandStop(hub, l.thread, .keep)) { Chip(text: Tr.k("surface.stop.keep")) }.buttonStyle(.plain)
                    }
                } else {
                    let many = status.lines.count > 1
                    HStack(spacing: 8) {
                        VStack(alignment: .leading, spacing: 2) {
                            title(first)
                            Label { Text(verbatim: status.sent ?? Tr.t(first.doing)).lineLimit(1) } icon: { Image(systemName: status.sent == nil ? "wrench.adjustable.fill" : "checkmark") }
                                .font(many ? .footnote : .subheadline).foregroundStyle(.white.opacity(0.85))
                        }.frame(maxWidth: .infinity, alignment: .leading)
                        // with others below, the first thread's buttons sit beside its name: they are its own, and there is no room for a row of them
                        if many { controls(first, round: true) }
                    }
                    ForEach(status.lines.dropFirst().prefix(2), id: \.thread) { l in
                        if let to = status.destination(hub, l.thread) {
                            Link(destination: to) {
                                HStack(spacing: 6) {
                                    Text(verbatim: status.hidden ? Tr.k("surface.hidden.thread") : l.title).lineLimit(1)
                                    Spacer(minLength: 4)
                                    Text(Tr.t(l.doing)).foregroundStyle(.white.opacity(0.6)).lineLimit(1)
                                }.font(.caption.bold()).foregroundStyle(status.tint)
                            }
                        }
                    }
                    if !many { HStack(spacing: 6) { controls(first, round: false) } }
                }
            }.frame(maxWidth: .infinity, alignment: .leading)
        }
    }
}

struct IslandWidget: Widget {
    var body: some WidgetConfiguration {
        ActivityConfiguration(for: IslandAttributes.self) { ctx in
            let s = ctx.state, look = shown(s, stale: ctx.isStale)
            VStack(alignment: .leading, spacing: 8) {
                HStack(spacing: 7) {
                    Image(systemName: look.symbol).foregroundStyle(look.tint).symbolRenderingMode(.hierarchical)
                    Text(ctx.isStale ? Tr.k("surface.stale") : Tr.t(s.headline)).font(.subheadline.bold()).lineLimit(1)
                    if s.running > 1 || (s.pending ?? 0) > 1 {
                        Text(s.countLabel).font(.caption.bold().monospacedDigit()).lineLimit(1)
                            .padding(.horizontal, 7).padding(.vertical, 3).background(.white.opacity(0.14), in: Capsule())
                    }
                    Spacer(minLength: 0)
                    Elapsed(status: s, stale: ctx.isStale)
                }
                Detail(status: s, hub: ctx.attributes.hub, stale: ctx.isStale).opacity(ctx.isStale ? 0.7 : 1)
            }
            // the card has a fixed height: past this size the words would push the buttons out
            .dynamicTypeSize(...DynamicTypeSize.xxxLarge)
            .padding(.horizontal, 16).padding(.vertical, 12).foregroundStyle(.white).activityBackgroundTint(Color(white: 0.08)).activitySystemActionForegroundColor(.white)
            .widgetURL(s.destination(ctx.attributes.hub))
        } dynamicIsland: { ctx in
            let s = ctx.state, look = shown(s, stale: ctx.isStale)
            return DynamicIsland {
                DynamicIslandExpandedRegion(.leading) {
                    Label(ctx.isStale ? Tr.k("surface.stale.short") : s.running == 1 && !s.needsReview ? Tr.t(s.headline) : s.finishedAt != nil ? Tr.t(s.headline) : s.countLabel, systemImage: look.symbol)
                        .foregroundStyle(look.tint).font(.caption.bold()).lineLimit(1).padding(.leading, 8)
                }
                DynamicIslandExpandedRegion(.trailing) { Elapsed(status: s, stale: ctx.isStale).padding(.trailing, 10) }
                DynamicIslandExpandedRegion(.bottom) {
                    Detail(status: s, hub: ctx.attributes.hub, stale: ctx.isStale)
                        .opacity(ctx.isStale ? 0.7 : 1).padding(.horizontal, 6).dynamicTypeSize(...DynamicTypeSize.xLarge)
                }
            } compactLeading: {
                Image(systemName: look.symbol).foregroundStyle(look.tint).accessibilityLabel(ctx.isStale ? Tr.k("surface.stale") : s.countLabel)
            } compactTrailing: {
                if ctx.isStale { Text(Tr.k("surface.stale.short")).font(.caption2.bold()).foregroundStyle(.gray).lineLimit(1).minimumScaleFactor(0.6).frame(maxWidth: 52) }
                else if s.needsReview { Text(s.pending ?? 1, format: .number).font(.caption.bold()).monospacedDigit().foregroundStyle(.black).padding(.horizontal, 7).padding(.vertical, 1).background(.orange, in: Capsule()) }
                else if s.finishedAt != nil { Text(Tr.k("surface.done.short")).font(.caption2.bold()).foregroundStyle(s.tint).lineLimit(1) }
                else if s.running > 1 { Text(Tr.surface_active(n: s.running)).font(.caption2.bold()).foregroundStyle(s.tint).lineLimit(1).minimumScaleFactor(0.6).frame(maxWidth: 58) }
                else { Elapsed(status: s, compact: true).foregroundStyle(s.tint) }
            } minimal: {
                if s.needsReview, !ctx.isStale { Text(s.pending ?? 1, format: .number).font(.caption.bold()).foregroundStyle(.orange) }
                else { Image(systemName: look.symbol).foregroundStyle(look.tint) }
            }
            .keylineTint(look.tint)
            .widgetURL(s.destination(ctx.attributes.hub))
        }
    }
}

/// The voice conversation in the Island and on the Lock Screen, while the phone is locked or another app is in front.
struct VoiceWidget: Widget {
    private func symbol(_ p: String) -> String { p == "speaking" ? "speaker.wave.2.fill" : p == "thinking" ? "ellipsis.bubble.fill" : "waveform" }
    private func tint(_ p: String) -> Color { p == "speaking" ? .cyan : p == "thinking" ? .purple : .red }
    private func word(_ p: String) -> String { p == "speaking" ? Tr.k("surface.voice.speaking") : p == "thinking" ? Tr.k("surface.voice.thinking") : Tr.k("surface.voice.listening") }
    var body: some WidgetConfiguration {
        ActivityConfiguration(for: VoiceAttributes.self) { ctx in
            HStack(spacing: 12) {
                Image(systemName: symbol(ctx.state.phase)).font(.title2).foregroundStyle(tint(ctx.state.phase))
                VStack(alignment: .leading, spacing: 1) {
                    Text(word(ctx.state.phase)).font(.headline)
                    Text(verbatim: ctx.state.words.isEmpty ? ctx.attributes.name : ctx.state.words).font(.footnote).foregroundStyle(.white.opacity(0.8)).lineLimit(2)
                }
                Spacer(minLength: 0)
                Button(intent: VoiceEnd()) { Image(systemName: "xmark").font(.headline).frame(width: 44, height: 44).background(.white.opacity(0.16), in: Circle()) }.buttonStyle(.plain).accessibilityLabel(Tr.t("Stop"))
            }.padding(16).foregroundStyle(.white).activityBackgroundTint(Color(white: 0.08)).widgetURL(SurfaceRoute.url("talk"))
        } dynamicIsland: { ctx in
            DynamicIsland {
                DynamicIslandExpandedRegion(.leading) { Label(word(ctx.state.phase), systemImage: symbol(ctx.state.phase)).font(.caption.bold()).foregroundStyle(tint(ctx.state.phase)).padding(.leading, 8) }
                DynamicIslandExpandedRegion(.trailing) { Button(intent: VoiceEnd()) { Image(systemName: "xmark").frame(width: 40, height: 32).background(.white.opacity(0.16), in: Capsule()) }.buttonStyle(.plain).accessibilityLabel(Tr.t("Stop")) }
                DynamicIslandExpandedRegion(.bottom) { Text(verbatim: ctx.state.words.isEmpty ? ctx.attributes.name : ctx.state.words).font(.subheadline).lineLimit(3).frame(maxWidth: .infinity, alignment: .leading).padding(.horizontal, 8) }
            } compactLeading: { Image(systemName: symbol(ctx.state.phase)).foregroundStyle(tint(ctx.state.phase)) }
            compactTrailing: { Text(timerInterval: ctx.state.since ... Date.distantFuture, countsDown: false).font(.caption2.monospacedDigit()).foregroundStyle(tint(ctx.state.phase)).frame(width: 40) }
            minimal: { Image(systemName: symbol(ctx.state.phase)).foregroundStyle(tint(ctx.state.phase)) }
            .keylineTint(tint(ctx.state.phase)).widgetURL(SurfaceRoute.url("talk"))
        }
    }
}
