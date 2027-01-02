import SwiftUI

// Shared Apple-HIG empty, error, offline, reconnecting, callout, and grouped-section views
// built directly on Wing 1's DesignKit (Kit.*, kitCard, KitButton, KitStatusLabel, KitSectionHeader).

enum DStateTone: Equatable {
    case neutral
    case accent
    case good
    case warn
    case bad

    var foreground: Color {
        switch self {
        case .neutral: return Kit.secondary
        case .accent: return Kit.accent
        case .good: return Kit.good
        case .warn: return Kit.warn
        case .bad: return Kit.bad
        }
    }

    var badgeFill: Color {
        switch self {
        case .neutral: return Kit.well
        case .accent: return Kit.accent.opacity(0.14)
        case .good: return Kit.good.opacity(0.14)
        case .warn: return Kit.warn.opacity(0.15)
        case .bad: return Kit.bad.opacity(0.13)
        }
    }

    var bannerFill: Color {
        switch self {
        case .neutral: return Kit.card
        case .accent: return Kit.accent.opacity(0.10)
        case .good: return Kit.good.opacity(0.10)
        case .warn: return Kit.warn.opacity(0.12)
        case .bad: return Kit.bad.opacity(0.10)
        }
    }
}

/// Plain sentence-case section header + `kitCard` container + optional caption footer.
struct DInsetGroup<Content: View>: View {
    var header: String? = nil
    var count: Int? = nil
    var trailingStatus: KitStatus? = nil
    var trailingWord: String? = nil
    var trailingId: String? = nil
    var footer: String? = nil
    var contentPadding: CGFloat = 0
    @ViewBuilder var content: () -> Content

    var body: some View {
        VStack(alignment: .leading, spacing: Kit.Space.small) {
            if let header, !header.isEmpty {
                KitSectionHeader(title: header, count: count) {
                    if let status = trailingStatus, let word = trailingWord, !word.isEmpty {
                        KitStatusLabel(status: status, word: word)
                            .accessibilityIdentifier(trailingId ?? "")
                    }
                }
                .padding(.horizontal, Kit.Space.tight)
            }

            VStack(alignment: .leading, spacing: 0) {
                content()
            }
            .kitCard(padding: contentPadding)

            if let footer, !footer.isEmpty {
                Text(verbatim: footer)
                    .font(Kit.TypeRole.meta)
                    .foregroundStyle(Kit.secondary)
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(.horizontal, Kit.Space.tight)
            }
        }
    }
}

/// Inset hairline divider between rows inside a `DInsetGroup`.
struct DInsetDivider: View {
    var leading: CGFloat = Kit.Space.gutter
    var body: some View {
        Rectangle()
            .fill(Kit.hairline)
            .frame(height: 0.5)
            .padding(.leading, leading)
    }
}

/// Unified inline callout for warnings, errors, info, and confirmations.
/// Depth comes from soft tint on ground; hairline only appears under Increase Contrast.
struct DCalloutBanner: View {
    let tone: DStateTone
    let symbol: String
    let title: String
    var detail: String = ""
    var actionLabel: String? = nil
    var actionId: String? = nil
    var onAction: (() -> Void)? = nil
    var dismissLabel: String? = nil
    var dismissId: String? = nil
    var onDismiss: (() -> Void)? = nil
    @Environment(\.colorSchemeContrast) private var contrast

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: Kit.Corner.card, style: .continuous)
        VStack(alignment: .leading, spacing: Kit.Space.small) {
            HStack(alignment: .top, spacing: Kit.Space.medium) {
                Image(systemName: symbol)
                    .font(.body.weight(.semibold))
                    .foregroundStyle(tone.foreground)
                    .frame(width: 22, alignment: .center)
                    .padding(.top, 1)
                    .accessibilityHidden(true)

                VStack(alignment: .leading, spacing: Kit.Space.hair) {
                    Text(verbatim: title)
                        .font(Kit.TypeRole.detail.weight(.semibold))
                        .foregroundStyle(tone == .bad ? Kit.bad : Kit.ink)
                        .fixedSize(horizontal: false, vertical: true)
                    if !detail.isEmpty {
                        Text(verbatim: detail)
                            .font(Kit.TypeRole.meta)
                            .foregroundStyle(Kit.secondary)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)

                if let onDismiss {
                    KitIconButton(symbol: "xmark", label: dismissLabel ?? "", tint: Kit.secondary, action: onDismiss)
                        .padding(.top, -10)
                        .padding(.trailing, -10)
                        .accessibilityIdentifier(dismissId ?? "")
                }
            }

            if let actionLabel, let onAction {
                Button(action: onAction) {
                    Text(verbatim: actionLabel)
                }
                .buttonStyle(.kitTinted)
                .accessibilityIdentifier(actionId ?? "")
                .padding(.leading, 34)
            }
        }
        .padding(.horizontal, Kit.Space.gutter)
        .padding(.vertical, Kit.Space.medium)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(tone.bannerFill, in: shape)
        .overlay {
            if contrast == .increased {
                shape.strokeBorder(tone.foreground, lineWidth: 1)
            }
        }
    }
}

/// Unified empty, error, offline, and loading state view.
/// Native iOS hierarchy (symbol badge, title, detail, one optional filled CTA + quiet secondary CTA).
struct DStateView: View {
    let symbol: String
    let title: String
    var detail: String = ""
    var tone: DStateTone = .neutral
    var loading: Bool = false
    var compact: Bool = false
    var primaryTitle: String? = nil
    var primaryId: String? = nil
    var onPrimary: (() -> Void)? = nil
    var secondaryTitle: String? = nil
    var secondaryId: String? = nil
    var onSecondary: (() -> Void)? = nil

    var body: some View {
        VStack(spacing: compact ? Kit.Space.medium : Kit.Space.gutter) {
            ZStack {
                Circle()
                    .fill(tone.badgeFill)
                    .frame(width: compact ? 44 : 56, height: compact ? 44 : 56)
                if loading {
                    ProgressView().tint(tone.foreground)
                } else {
                    Image(systemName: symbol)
                        .font(compact ? .title3.weight(.medium) : .title2.weight(.medium))
                        .foregroundStyle(tone.foreground)
                }
            }
            .accessibilityHidden(true)

            VStack(spacing: Kit.Space.tight) {
                Text(verbatim: title)
                    .font(compact ? Kit.TypeRole.rowStrong : Kit.TypeRole.title)
                    .foregroundStyle(Kit.ink)
                    .multilineTextAlignment(.center)
                    .fixedSize(horizontal: false, vertical: true)
                if !detail.isEmpty {
                    Text(verbatim: detail)
                        .font(compact ? Kit.TypeRole.meta : Kit.TypeRole.detail)
                        .foregroundStyle(Kit.secondary)
                        .multilineTextAlignment(.center)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
            .frame(maxWidth: 320)

            if primaryTitle != nil || secondaryTitle != nil {
                ViewThatFits(in: .horizontal) {
                    HStack(spacing: Kit.Space.small) { stateButtons }
                    VStack(spacing: Kit.Space.small) { stateButtons }
                }
                .padding(.top, Kit.Space.tight)
            }
        }
        .padding(.horizontal, compact ? Kit.Space.gutter : Kit.Space.large)
        .padding(.vertical, compact ? Kit.Space.gutter : Kit.Space.section)
        .frame(maxWidth: .infinity)
    }

    @ViewBuilder
    private var stateButtons: some View {
        if let primaryTitle, let onPrimary {
            Button(action: onPrimary) {
                Text(verbatim: primaryTitle)
            }
            .buttonStyle(.kitFilled)
            .accessibilityIdentifier(primaryId ?? "")
        }
        if let secondaryTitle, let onSecondary {
            Button(action: onSecondary) {
                Text(verbatim: secondaryTitle)
            }
            .buttonStyle(.kitTinted)
            .accessibilityIdentifier(secondaryId ?? "")
        }
    }
}

/// Refined offline / reconnecting / hub-restart status strip.
/// Calm semantic tint, live spinner while connecting (respecting Reduce Motion), and 44 pt targets.
struct DConnectionStrip: View {
    let tone: DStateTone
    let symbol: String
    let title: String
    var detail: String = ""
    var connecting: Bool = false
    var hubLabel: String? = nil
    var onRetry: (() -> Void)? = nil
    var retryLabel: String? = nil
    @Environment(\.accessibilityReduceMotion) private var still
    @Environment(\.colorSchemeContrast) private var contrast
    @Environment(\.dynamicTypeSize) private var typeSize

    var body: some View {
        Group {
            if typeSize.isAccessibilitySize {
                VStack(alignment: .leading, spacing: Kit.Space.small) {
                    HStack(alignment: .top, spacing: Kit.Space.medium) {
                        leadingIcon
                        labels
                    }
                    actions
                }
            } else {
                HStack(spacing: Kit.Space.medium) {
                    leadingIcon
                    labels
                    actions
                }
            }
        }
        .padding(.horizontal, Kit.Space.gutter)
        .padding(.vertical, Kit.Space.small)
        .background(tone.bannerFill)
        .overlay(alignment: .bottom) {
            Rectangle()
                .fill(contrast == .increased ? tone.foreground : Kit.hairline)
                .frame(height: contrast == .increased ? 1 : 0.5)
        }
    }

    @ViewBuilder
    private var leadingIcon: some View {
        if connecting && !still {
            ProgressView()
                .controlSize(.small)
                .tint(tone.foreground)
                .frame(width: 20, height: 20)
        } else {
            Image(systemName: symbol)
                .font(.subheadline.weight(.semibold))
                .foregroundStyle(tone.foreground)
                .frame(width: 20, height: 20)
                .accessibilityHidden(true)
        }
    }

    private var labels: some View {
        VStack(alignment: .leading, spacing: Kit.Space.hair) {
            Text(verbatim: title)
                .font(Kit.TypeRole.detail.weight(.medium))
                .foregroundStyle(Kit.ink)
                .lineLimit(typeSize.isAccessibilitySize ? nil : 2)
                .fixedSize(horizontal: false, vertical: true)
            if !detail.isEmpty {
                Text(verbatim: detail)
                    .font(Kit.TypeRole.meta)
                    .foregroundStyle(Kit.secondary)
                    .lineLimit(typeSize.isAccessibilitySize ? nil : 2)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private var actions: some View {
        HStack(spacing: Kit.Space.small) {
            if let hubLabel {
                NavigationLink(value: DPage(name: "hub")) {
                    Text(verbatim: hubLabel)
                        .font(Kit.TypeRole.detail.weight(.semibold))
                        .foregroundStyle(Kit.accent)
                        .padding(.horizontal, Kit.Space.small)
                        .frame(minWidth: Kit.touch, minHeight: Kit.touch)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityIdentifier("conn.hub")
            }
            if let onRetry, let retryLabel {
                Button(action: onRetry) {
                    Text(verbatim: retryLabel)
                }
                .buttonStyle(.kitTinted)
                .accessibilityIdentifier("conn.retry")
            }
        }
    }
}
