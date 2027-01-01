import SwiftUI

// Compact, accessible pills for threads kicked off by `thread_launch` during a turn (replaces DataLaunchedPills).
// Soft Kit.well surface (outline only at Increase Contrast), system footnote face, 44 pt touch targets, and
// automatic overflow collapsing so swarm fan-outs never eat the transcript.

typealias DataLaunchedPills = ConversationLaunchedPills

struct ConversationLaunchedPills: View {
    let client: DataClient
    let thread: String
    let items: [DLaunchedThread]

    @State private var expanded = false
    @Environment(\.dynamicTypeSize) private var typeSize
    @Environment(\.colorSchemeContrast) private var contrast

    private var deduped: [DLaunchedThread] { DLaunchedThread.dedupe(items) }

    private var slice: ConversationLaunchedSlice<DLaunchedThread> {
        let limit = typeSize.isAccessibilitySize
            ? ConversationLaunchedSlice<DLaunchedThread>.accessibilityLimit
            : ConversationLaunchedSlice<DLaunchedThread>.defaultLimit
        return ConversationLaunchedSlice(items: deduped, expanded: expanded, limit: limit)
    }

    var body: some View {
        let current = slice
        if !current.visible.isEmpty {
            FlowRow(spacing: Kit.Space.small) {
                ForEach(current.visible) { item in
                    pillButton(item)
                }
                if current.hasOverflow {
                    Button {
                        expanded = true
                    } label: {
                        Text(verbatim: "+\(current.overflowCount)")
                            .font(Kit.TypeRole.meta.weight(.semibold))
                            .monospacedDigit()
                            .foregroundStyle(Kit.accent)
                            .padding(.horizontal, Kit.Space.medium)
                            .frame(minWidth: Kit.touch, minHeight: 30)
                            .background(Kit.well, in: Capsule())
                            .overlay {
                                if contrast == .increased {
                                    Capsule().strokeBorder(Kit.hairline, lineWidth: 1)
                                }
                            }
                            .dTapArea(height: 30)
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel(Tr.k("push.card.more"))
                    .accessibilityIdentifier("data.entry.launched.more")
                } else if expanded && deduped.count > ConversationLaunchedSlice<DLaunchedThread>.defaultLimit {
                    Button {
                        expanded = false
                    } label: {
                        Text(Tr.k("push.card.less"))
                            .font(Kit.TypeRole.meta.weight(.medium))
                            .foregroundStyle(Kit.secondary)
                            .padding(.horizontal, Kit.Space.small)
                            .frame(minWidth: Kit.touch, minHeight: 30)
                            .dTapArea(height: 30)
                    }
                    .buttonStyle(.plain)
                    .accessibilityIdentifier("data.entry.launched.less")
                }
            }
            .padding(.top, Kit.Space.tight)
            .kitAnimation(Kit.Motion.quick, value: expanded)
        }
    }

    private func pillButton(_ item: DLaunchedThread) -> some View {
        Button {
            let raw = item.openUrl
            if let u = URL(string: raw) ?? raw.addingPercentEncoding(withAllowedCharacters: .urlQueryAllowed).flatMap(URL.init(string:)) {
                client.openLink(u, thread: thread)
            }
        } label: {
            HStack(spacing: Kit.Space.tight) {
                Image(systemName: "arrow.triangle.branch")
                    .font(.caption2.weight(.semibold))
                    .foregroundStyle(Kit.accent)
                Text(verbatim: streamed(item.displayLabel))
                    .font(Kit.TypeRole.meta.weight(.medium))
                    .foregroundStyle(Kit.ink)
                    .lineLimit(1)
                    .truncationMode(.tail)
                Image(systemName: "arrow.up.right")
                    .font(.caption2.weight(.semibold))
                    .foregroundStyle(Kit.tertiary)
            }
            .padding(.horizontal, Kit.Space.medium)
            .frame(minHeight: 30)
            .background(Kit.well, in: Capsule())
            .overlay {
                if contrast == .increased {
                    Capsule().strokeBorder(Kit.hairline, lineWidth: 1)
                }
            }
            .dTapArea(height: 30)
        }
        .buttonStyle(.plain)
        .accessibilityLabel(streamed(item.displayLabel))
        .accessibilityIdentifier("data.entry.launched")
    }
}
