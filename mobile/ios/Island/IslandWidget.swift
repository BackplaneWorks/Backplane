import ActivityKit
import AppIntents
import SwiftUI
import WidgetKit

@main
struct IslandBundle: WidgetBundle {
    // the widget runs apart from the app and cannot read its setting: it follows the system's language
    init() { Tr.lang = Tr.resolve("auto") }
    var body: some Widget {
        IslandWidget()
    }
}

private typealias Status = IslandAttributes.ContentState
private extension IslandAttributes.ContentState {
    var countLabel: String {
        guard needsReview else { return "\(running) active" }
        return (pending ?? 1) > 1 ? "\(pending ?? 1) need you" : "1 needs you"
    }
    var needsReview: Bool { !(approvalId ?? "").isEmpty }
    var tint: Color { needsReview ? .orange : running > 0 ? .mint : .green }
    var symbol: String { needsReview ? "hand.raised.fill" : running > 0 ? "cpu" : "checkmark.circle.fill" }
    func destination(_ hub: String, _ thread: String? = nil) -> URL? {
        guard let id = thread ?? lines.first?.thread else { return nil }
        var c = URLComponents()
        c.scheme = Bundle.main.object(forInfoDictionaryKey: "BPScheme") as? String ?? "backplane"
        c.host = "island"
        c.queryItems = [URLQueryItem(name: "thread", value: id),
                        URLQueryItem(name: "hub", value: hub),
                        URLQueryItem(name: "ask", value: id == lines.first?.thread ? approvalId : nil)]
        return c.url
    }
}

private struct Elapsed: View {
    let status: Status
    var compact = false
    var body: some View {
        if let start = status.startedAt, start > 0 {
            if let end = status.finishedAt {
                Text(Duration.seconds(max(0, end - start)).formatted(.time(pattern: .minuteSecond)))
                    .font(.subheadline.monospacedDigit())
            } else {
                Text(timerInterval: Date(timeIntervalSince1970: Double(start)) ... Date.distantFuture, countsDown: false)
                    .font(.system(size: compact ? 12 : 14, weight: .semibold).monospacedDigit())
                    .lineLimit(1).multilineTextAlignment(.trailing).frame(width: compact ? 44 : 68)
            }
        }
    }
}

private struct Detail: View {
    let status: Status
    let hub: String
    let stale: Bool
    private func decisions(_ first: IslandAttributes.Line, _ destination: URL, inline: Bool) -> some View {
        HStack(spacing: 6) {
            if inline, !stale, let quick = status.quick, !quick.isEmpty, let id = status.approvalId {
                Button(intent: IslandDecision(hub, first.thread, id, quick, allow: true)) {
                    Text(Tr.t("Allow")).frame(maxWidth: .infinity, minHeight: 44)
                        .background(.orange, in: Capsule()).foregroundStyle(.black)
                }.buttonStyle(.plain)
                Button(intent: IslandDecision(hub, first.thread, id, quick, allow: false)) {
                    Text(Tr.t("Deny")).frame(maxWidth: .infinity, minHeight: 44)
                        .background(.white.opacity(0.16), in: Capsule())
                }.buttonStyle(.plain)
            }
            Link(destination: destination) {
                Label(Tr.t("Review"), systemImage: "arrow.up.right")
                    .frame(maxWidth: .infinity, minHeight: 44)
                    .background(.white.opacity(0.16), in: Capsule())
            }
        }.font(.subheadline.bold()).foregroundStyle(.white).lineLimit(1)
    }

    var body: some View {
        if let first = status.lines.first {
            VStack(alignment: .leading, spacing: 5) {
                Text(first.title).font(.headline).lineLimit(1).truncationMode(.middle)
                if status.needsReview, let destination = status.destination(hub) {
                    ViewThatFits(in: .vertical) {
                        VStack(alignment: .leading, spacing: 4) {
                            Text(status.quick ?? status.approvalText ?? "")
                                .font(.footnote).foregroundStyle(.white.opacity(0.9))
                                .fixedSize(horizontal: false, vertical: true)
                            decisions(first, destination, inline: true)
                        }
                        VStack(alignment: .leading, spacing: 4) {
                            Text(status.approvalText ?? "").font(.footnote).lineLimit(1)
                            decisions(first, destination, inline: false)
                        }
                    }
                } else {
                    Text(Tr.t(first.doing)).font(.subheadline.monospaced()).foregroundStyle(.white.opacity(0.85))
                        .lineLimit(1).truncationMode(.middle)
                    if status.running > 1, status.lines.count > 1,
                       let link = status.destination(hub, status.lines[1].thread) {
                        Link(destination: link) {
                            HStack {
                                Text(status.lines[1].title).lineLimit(1).truncationMode(.middle)
                                Spacer(minLength: 4)
                                if status.running > 2 { Text(Tr.ios_island_more(n: status.running - 2)) }
                            }.font(.caption.bold()).foregroundStyle(status.tint)
                        }
                    }
                }
            }.frame(maxWidth: .infinity, alignment: .leading)
        }
    }
}

struct IslandWidget: Widget {
    var body: some WidgetConfiguration {
        ActivityConfiguration(for: IslandAttributes.self) { ctx in
            let s = ctx.state
            VStack(alignment: .leading, spacing: 10) {
                HStack(spacing: 7) {
                    Image(systemName: ctx.isStale ? "clock.badge.exclamationmark" : s.symbol).foregroundStyle(ctx.isStale ? .gray : s.tint)
                    Text(ctx.isStale ? Tr.k("ios.island.overdue") : Tr.t(s.headline))
                        .font(.subheadline.bold()).lineLimit(1)
                    if s.running > 0 {
                        Text(s.countLabel).font(.caption.bold().monospacedDigit())
                            .padding(.horizontal, 7).padding(.vertical, 3).background(.white.opacity(0.14), in: Capsule())
                    }
                    Spacer(minLength: 0)
                    Elapsed(status: s)
                }
                Detail(status: s, hub: ctx.attributes.hub, stale: ctx.isStale)
                    .opacity(ctx.isStale ? 0.61 : 1)
            }
            .padding(.horizontal, 16).padding(.vertical, 10).foregroundStyle(.white).activityBackgroundTint(Color(white: 0.08))
            .widgetURL(s.destination(ctx.attributes.hub))
        } dynamicIsland: { ctx in
            let s = ctx.state
            return DynamicIsland {
                DynamicIslandExpandedRegion(.leading) {
                    Label(ctx.isStale ? Tr.k("ios.island.outdated") : s.countLabel, systemImage: ctx.isStale ? "clock.badge.exclamationmark" : s.symbol)
                        .foregroundStyle(ctx.isStale ? .gray : s.tint).font(.caption.bold()).padding(.leading, 10)
                }
                DynamicIslandExpandedRegion(.trailing) { Elapsed(status: s).padding(.trailing, 14) }
                DynamicIslandExpandedRegion(.bottom) {
                    Detail(status: s, hub: ctx.attributes.hub, stale: ctx.isStale)
                        .opacity(ctx.isStale ? 0.61 : 1).padding(.horizontal, 6)
                }
            } compactLeading: {
                Image(systemName: ctx.isStale ? "clock.badge.exclamationmark" : s.symbol).foregroundStyle(ctx.isStale ? .gray : s.tint)
            } compactTrailing: {
                if ctx.isStale { Text("?") }
                else if s.needsReview { Text("\(s.pending ?? 1)").monospacedDigit().foregroundStyle(s.tint) }
                else { Elapsed(status: s, compact: true).foregroundStyle(s.tint) }
            } minimal: {
                Image(systemName: ctx.isStale ? "clock.badge.exclamationmark" : s.symbol).foregroundStyle(ctx.isStale ? .gray : s.tint)
            }
            .keylineTint(s.tint)
            .widgetURL(s.destination(ctx.attributes.hub))
        }
    }
}
