import ActivityKit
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
    var body: some View {
        if let start = status.startedAt, start > 0, status.running > 0 {
            Text(Date(timeIntervalSince1970: Double(start)), style: .timer)
                .font(.subheadline.monospacedDigit().weight(.semibold))
                .lineLimit(1).multilineTextAlignment(.trailing).frame(width: 78)
        }
    }
}

private struct Detail: View {
    let status: Status
    let hub: String
    var body: some View {
        if let first = status.lines.first {
            VStack(alignment: .leading, spacing: 5) {
                Text(first.title).font(.headline).lineLimit(1).truncationMode(.middle)
                if status.needsReview, let destination = status.destination(hub) {
                    Link(destination: destination) {
                        Label(Tr.t("Review approval"), systemImage: "arrow.up.right")
                            .font(.subheadline.bold()).foregroundStyle(.black)
                            .frame(maxWidth: .infinity, minHeight: 44)
                            .background(.orange, in: Capsule())
                    }
                } else {
                    Text(Tr.t(first.doing)).font(.subheadline.monospaced()).foregroundStyle(.secondary)
                        .lineLimit(1).truncationMode(.middle)
                    if let next = status.lines.dropFirst().first, let url = status.destination(hub, next.thread) {
                        Link(destination: url) {
                            HStack {
                                Text(next.title).lineLimit(1)
                                Spacer()
                                Text(Tr.t(next.doing)).lineLimit(1)
                            }.font(.caption).foregroundStyle(.secondary)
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
                    Image(systemName: s.symbol).foregroundStyle(s.tint)
                    Text(Tr.t(ctx.isStale ? "Not updated lately: open Backplane" : s.headline))
                        .font(.subheadline.bold()).lineLimit(1)
                    if s.running > 0 {
                        Text("\(s.running)").font(.caption.bold().monospacedDigit())
                            .padding(.horizontal, 7).padding(.vertical, 3).background(.white.opacity(0.14), in: Capsule())
                    }
                    Spacer(minLength: 0)
                    Elapsed(status: s)
                }
                Detail(status: s, hub: ctx.attributes.hub)
            }
            .padding(16).foregroundStyle(.white).activityBackgroundTint(Color(white: 0.08))
            .widgetURL(s.destination(ctx.attributes.hub))
        } dynamicIsland: { ctx in
            let s = ctx.state
            return DynamicIsland {
                DynamicIslandExpandedRegion(.leading) {
                    Label("\(s.running)", systemImage: s.symbol).foregroundStyle(s.tint).font(.headline)
                }
                DynamicIslandExpandedRegion(.trailing) { Elapsed(status: s) }
                DynamicIslandExpandedRegion(.center) {
                    Text(Tr.t(s.headline)).font(.subheadline.bold()).lineLimit(1)
                }
                DynamicIslandExpandedRegion(.bottom) {
                    Detail(status: s, hub: ctx.attributes.hub).padding(.horizontal, 6)
                }
            } compactLeading: {
                Image(systemName: s.symbol).foregroundStyle(s.tint)
            } compactTrailing: {
                Text(ctx.isStale ? "?" : "\(s.running)").monospacedDigit().foregroundStyle(s.tint)
            } minimal: {
                Image(systemName: s.symbol).foregroundStyle(s.tint)
            }
            .keylineTint(s.tint)
            .widgetURL(s.destination(ctx.attributes.hub))
        }
    }
}
