import SwiftUI

// The foot of a conversation: what waits to go with the message, then one row in one soft field: +, the model, the words, and the mic, Send or Stop.
// It is drawn here; what its parts do is the thread's (DataThreadView) or the room's. The parts come as AnyView on purpose: the composer's own type is deep,
// and a deep one overflowed a phone's 1 MB main stack.

struct ConversationDock: View {
    /// Plan mode's colour round the field; nil for none.
    var tint: Color?
    /// Pictures, files, a reply, a notice: over the words, in the same field. nil takes no height.
    var above: AnyView?
    let plus: AnyView
    var model: AnyView?
    let field: AnyView
    /// The field is 44 pt with its own room and takes every press in it (the thread's draftField); one that is not gets its room here.
    var fills = false
    let buttons: AnyView
    /// The draft does not fit the field: opens it over the whole screen.
    var expand: (() -> Void)?

    private var shape: RoundedRectangle { RoundedRectangle(cornerRadius: 22, style: .continuous) }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            if let above { above.padding(.horizontal, Kit.Space.medium).padding(.top, Kit.Space.small) }
            HStack(alignment: .bottom, spacing: 0) {
                plus
                if let model { model }
                field
                    .padding(.trailing, expand == nil ? 0 : 26) // the button's corner: no word goes under it
                    .padding(.horizontal, Kit.Space.tight).padding(.vertical, fills ? -ComposerShape.pad : 7)
                    .frame(maxWidth: .infinity, minHeight: ComposerShape.item, alignment: .leading)
                    .overlay(alignment: .topTrailing) { if let expand { expandButton(expand) } }
                buttons
            }
            .padding(ComposerShape.pad)
        }
        .background(Kit.card, in: shape)
        .overlay { shape.strokeBorder(tint ?? Kit.hairline, lineWidth: tint == nil ? 0.5 : 1.5).allowsHitTesting(false) }
    }

    private func expandButton(_ act: @escaping () -> Void) -> some View {
        Button(action: act) {
            Image(systemName: "arrow.up.left.and.arrow.down.right").font(.system(size: 12, weight: .semibold)).foregroundStyle(Kit.secondary)
                .frame(width: 28, height: 28).background(Kit.card, in: Circle())
                // 44 pt to press, downwards only: over the dock is the activity line's
                .frame(width: 44, height: 44, alignment: .top).contentShape(Rectangle()).padding(.horizontal, -8)
        }
        .buttonStyle(.plain)
        .accessibilityLabel(Tr.t("Full screen")).accessibilityIdentifier("data.composer.expand")
    }
}

/// The model in the composer: its maker's mark, and round it how full the context is.
struct ConversationModelMark: View {
    let provider: String
    var context: Int?
    /// The memory waits for the person, or is behind.
    var held = false

    private var color: Color {
        guard let context else { return .clear }
        return context >= ConversationActivity.contextFull ? Kit.bad : context >= 60 || held ? Kit.warn : Kit.tertiary
    }

    var body: some View {
        Group {
            if provider.isEmpty { Image(systemName: "sparkles").font(.system(size: 13, weight: .medium)).foregroundStyle(Kit.secondary) }
            else { ProviderMark(provider: provider, size: 15) }
        }
        .frame(width: 28, height: 28)
        .background {
            if let context {
                Circle().strokeBorder(Kit.hairline, lineWidth: 2)
                Circle().inset(by: 1).trim(from: 0, to: CGFloat(min(max(context, 0), 100)) / 100)
                    .stroke(color, style: StrokeStyle(lineWidth: 2, lineCap: .round)).rotationEffect(.degrees(-90))
            }
        }
        .frame(width: ComposerShape.item, height: ComposerShape.item)
    }
}

/// The round button at the end of the field. `filled` is Send; the others lie on the field.
struct ConversationRoundLabel: View {
    enum Look { case filled, quiet, stop }
    let symbol: String
    var look = Look.quiet
    var tint: Color = Kit.secondary
    @Environment(\.isEnabled) private var enabled
    var body: some View {
        Image(systemName: symbol)
            .font(.system(size: look == .quiet ? 17 : look == .stop ? 13 : 16, weight: look == .quiet ? .regular : .bold))
            .foregroundStyle(look == .filled ? (enabled ? Kit.onAccent : Kit.tertiary) : look == .stop ? Kit.ink : tint)
            .frame(width: 32, height: 32)
            .background(look == .filled ? (enabled ? Kit.accentFill : Kit.well) : look == .stop ? Kit.well : .clear, in: Circle())
            .frame(width: ComposerShape.item, height: ComposerShape.item)
    }
}

/// Send with a word of its own (a command's, the plan's).
struct ConversationSendWord: View {
    let word: String
    @Environment(\.isEnabled) private var enabled
    var body: some View {
        Text(verbatim: word).font(.subheadline.weight(.semibold)).lineLimit(1)
            .foregroundStyle(enabled ? Kit.onAccent : Kit.tertiary)
            .padding(.horizontal, 12).frame(minHeight: 32)
            .background(enabled ? Kit.accentFill : Kit.well, in: Capsule())
            .padding(.horizontal, 4).frame(minHeight: ComposerShape.item)
    }
}

/// A long draft over the whole screen: to read and edit it in one piece. Send and Done are at the top, clear of the keyboard.
struct ConversationFullDraft: View {
    let title: String
    let canSend: Bool
    let field: AnyView
    let send: () -> Void
    @Environment(\.dismiss) private var dismiss
    var body: some View {
        NavigationStack {
            field.padding(.horizontal, Kit.Space.medium).padding(.top, Kit.Space.small)
                .frame(maxWidth: 720, maxHeight: .infinity, alignment: .top).frame(maxWidth: .infinity)
                .background(Kit.card)
                .navigationTitle(streamed(title)).navigationBarTitleDisplayMode(.inline)
                .toolbar {
                    ToolbarItem(placement: .cancellationAction) { Button(Tr.t("Done")) { dismiss() }.accessibilityIdentifier("data.draft.done") }
                    ToolbarItem(placement: .confirmationAction) {
                        Button(Tr.t("Send")) { dismiss(); send() }.fontWeight(.semibold).disabled(!canSend).accessibilityIdentifier("data.draft.send")
                    }
                }
        }
    }
}

/// The row's own text view, while the full-screen draft's is the one in use.
final class ComposerKeep { weak var view: UITextView? }
