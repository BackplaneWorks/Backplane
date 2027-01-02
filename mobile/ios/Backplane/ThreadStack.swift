import SwiftUI

/// A conversation's page, top to bottom: the head, the panels under it, the chat, the panels over the composer, the composer. ThreadRoom shares the
/// height out. The composer stands on the bottom edge whatever happens above it. Exactly these five children, in this order.
struct ThreadStack: Layout {
    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        proposal.replacingUnspecifiedDimensions(by: CGSize(width: 320, height: 480))
    }
    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        guard subviews.count == 5 else { assertionFailure("ThreadStack takes five children"); return }
        func tall(_ i: Int, _ height: CGFloat?) -> CGFloat { subviews[i].sizeThatFits(ProposedViewSize(width: bounds.width, height: height)).height }
        // (never the chat: its whole height would lay out every message)
        let least = tall(4, 0), head = tall(0, nil), above = tall(1, nil), below = tall(3, nil), whole = tall(4, nil)
        // the draft takes whole lines of its share: what it leaves is the chat's
        let first = ThreadRoom(height: bounds.height, head: head, above: above, below: below, composer: whole, least: least)
        let taken = first.composer < whole ? min(first.composer, max(least, tall(4, first.composer))) : whole
        let spare = first.composer - taken
        var y = bounds.minY
        func put(_ i: Int, _ height: CGFloat) {
            subviews[i].place(at: CGPoint(x: bounds.minX, y: y), anchor: .topLeading, proposal: ProposedViewSize(width: bounds.width, height: height))
            y += height
        }
        put(0, head); put(1, first.above); put(2, first.chat + spare)
        y = bounds.maxY - taken - first.below
        put(3, first.below); put(4, taken)
    }
}

/// Panels that are as high as what they hold, and scroll when they get less.
struct ThreadPanels<Content: View>: View {
    @ViewBuilder let content: () -> Content
    var body: some View {
        ScrollView(.vertical) {
            VStack(spacing: 0) { content() }.frame(maxWidth: .infinity).background(StatusBarTapIsForTheChat())
        }
        .scrollBounceBehavior(.basedOnSize)
        .scrollDismissesKeyboard(.never)
    }
}

/// A tap on the status bar goes to the top of the one scroll view that takes it, and of none when two do.
private struct StatusBarTapIsForTheChat: UIViewRepresentable {
    final class Finder: UIView {
        override func didMoveToWindow() {
            super.didMoveToWindow()
            var v = superview
            while let p = v, !(p is UIScrollView) { v = p.superview }
            (v as? UIScrollView)?.scrollsToTop = false
        }
    }
    func makeUIView(context: Context) -> UIView { let v = Finder(); v.isUserInteractionEnabled = false; v.isAccessibilityElement = false; return v }
    func updateUIView(_ v: UIView, context: Context) {}
}

/// A panel while the keyboard is up: one line that says what it holds, and opens it.
struct PanelLine: View {
    let text: String
    var more = 0
    var open = false
    let id: String
    let press: () -> Void
    var body: some View {
        Button(action: press) {
            HStack(spacing: 6) {
                Image(systemName: open ? "chevron.down" : "chevron.right").font(.system(size: 10, weight: .semibold)).frame(width: 12)
                Text(text).dui(13).lineLimit(1).truncationMode(.tail)
                if more > 0 { Text(verbatim: "+\(more)").dui(13).fixedSize() }
                Spacer(minLength: 0)
            }
            .foregroundStyle(BackplaneDesign.dim).padding(.horizontal, 14)
            .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading).contentShape(Rectangle())
        }
        .buttonStyle(.plain).dChromeCap()
        .accessibilityValue(Tr.t(open ? "open" : "shut")).accessibilityIdentifier(id)
    }
}
