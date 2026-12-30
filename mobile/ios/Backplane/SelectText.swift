import SwiftUI
import UIKit

// Select text, as in Messages: touch and hold a message, press "Select text", and its words stand where they were, all selected, with the system's
// handles to drag and its Copy, Look Up, Translate and Share. A tap anywhere else, a Copy, or a tap that clears the selection puts the message back.
// SwiftUI's own `textSelection` only takes a whole Text on iOS, and a reply is many of them, so the words are drawn once in a UITextView.

/// How `dMdInline` styled a run, kept beside its SwiftUI font (which UIKit cannot read back).
struct DRunStyle: OptionSet, Hashable, Sendable {
    let rawValue: Int
    static let bold = DRunStyle(rawValue: 1), italic = DRunStyle(rawValue: 2), code = DRunStyle(rawValue: 4), strike = DRunStyle(rawValue: 8), link = DRunStyle(rawValue: 16)
}
enum DRunStyleKey: AttributedStringKey { typealias Value = DRunStyle; static let name = "dev.backplane.run" }

@MainActor enum DSelectable {
    /// A message's Markdown as one text: what is read on screen (no `**`, no `#`), a table's cells apart by tabs. Pictures are left out.
    static func markdown(_ blocks: [DMdBlock], slots: Int = 0, size: CGFloat, color: Color, mono: Bool, paths: Bool) -> NSAttributedString {
        let out = NSMutableAttributedString()
        add(blocks, to: out, slots: slots, size: size, color: UIColor(color), mono: mono, paths: paths, indent: 0)
        return out
    }

    static func plain(_ text: String, size: CGFloat, color: Color) -> NSAttributedString {
        let p = NSMutableParagraphStyle(); p.lineSpacing = 3
        return NSAttributedString(string: text, attributes: [.font: UIFont.systemFont(ofSize: size), .foregroundColor: UIColor(color), .paragraphStyle: p])
    }

    private static func add(_ blocks: [DMdBlock], to out: NSMutableAttributedString, slots: Int, size: CGFloat, color: UIColor, mono: Bool, paths: Bool, indent: CGFloat) {
        func para(_ body: NSAttributedString, hang: CGFloat = 0, line: CGFloat = 3) {
            // the space between two blocks belongs to the paragraph before: a newline of its own would be copied
            if out.length > 0 { out.append(NSAttributedString(string: "\n", attributes: out.attributes(at: out.length - 1, effectiveRange: nil))) }
            let p = NSMutableParagraphStyle()
            p.lineSpacing = line; p.paragraphSpacing = 6; p.firstLineHeadIndent = indent; p.headIndent = indent + hang
            let m = NSMutableAttributedString(attributedString: body)
            m.addAttribute(.paragraphStyle, value: p, range: NSRange(location: 0, length: m.length))
            out.append(m)
        }
        func words(_ s: String, _ size: CGFloat, bold: Bool = false, color: UIColor) -> NSAttributedString {
            styled(dMdInline(s, size: size, bold: bold, ui: !mono, allowRelativePaths: paths), size: size, color: color, mono: mono)
        }
        for b in blocks {
            switch b {
            case .p(let s):
                if ReplyImages.slot(s, count: slots) == nil { para(words(s, size, color: color)) }
            case .h(let n, let s):
                let up: CGFloat = n <= 1 ? 18 : n == 2 ? 16 : n == 3 ? 14 : 13
                para(words(s, size * up / 13, bold: true, color: color))
            case .li(let depth, let marker, let task, let s):
                let mark = (task < 0 ? marker : task == 1 ? "☑" : "☐") + " "
                let font = mono ? Mono.uiFont(size: size) : UIFont.systemFont(ofSize: size)
                let line = NSMutableAttributedString(string: String(repeating: "  ", count: depth) + mark, attributes: [.font: font, .foregroundColor: UIColor(BackplaneDesign.dim)])
                let hang = line.size().width
                line.append(words(s, size, color: task == 1 ? UIColor(BackplaneDesign.dim) : color))
                para(line, hang: hang)
            case .code(_, let s):   // no ground behind code: it would cover the selection
                para(NSAttributedString(string: s, attributes: [.font: Mono.uiFont(size: size - 1), .foregroundColor: UIColor(BackplaneDesign.text)]), line: 2)
            case .quote(let inner):
                add(inner, to: out, slots: slots, size: size, color: UIColor(BackplaneDesign.dim), mono: mono, paths: paths, indent: indent + 12)
            case .table(let head, _, let rows):
                for (i, r) in ([head] + rows).enumerated() {
                    let line = NSMutableAttributedString()
                    for (c, cell) in r.enumerated() {
                        if c > 0 { line.append(NSAttributedString(string: "\t", attributes: [.font: UIFont.systemFont(ofSize: size)])) }
                        line.append(words(cell, size - 1, bold: i == 0, color: color))
                    }
                    if line.length > 0 { para(line) }
                }
            case .image, .rule: break
            }
        }
    }

    private static func styled(_ a: AttributedString, size: CGFloat, color: UIColor, mono: Bool) -> NSAttributedString {
        let out = NSMutableAttributedString()
        for run in a.runs {
            let s = run[DRunStyleKey.self] ?? []
            let weight: UIFont.Weight = s.contains(.bold) ? .bold : .regular
            var font = mono || s.contains(.code) ? Mono.uiFont(size: s.contains(.code) ? size - 0.5 : size, weight: weight) : UIFont.systemFont(ofSize: size, weight: weight)
            if s.contains(.italic) {
                if !mono, !s.contains(.code), let d = font.fontDescriptor.withSymbolicTraits(font.fontDescriptor.symbolicTraits.union(.traitItalic)) { font = UIFont(descriptor: d, size: 0) }
                else { font = UIFont(descriptor: font.fontDescriptor.withMatrix(CGAffineTransform(a: 1, b: 0, c: 0.21, d: 1, tx: 0, ty: 0)), size: font.pointSize) }
            }
            var at: [NSAttributedString.Key: Any] = [.font: font, .foregroundColor: s.contains(.link) ? UIColor(BackplaneDesign.accent) : color]
            if s.contains(.strike) { at[.strikethroughStyle] = NSUnderlineStyle.single.rawValue }
            out.append(NSAttributedString(string: String(a[run.range].characters), attributes: at))
        }
        return out
    }
}

/// "Select text" in a message's touch-and-hold menu.
struct DSelectButton: View {
    @Binding var on: Bool
    var body: some View {
        // after the menu has gone: while it closes it hands the keyboard focus back, which would end the selection at once
        Button(Tr.k("native.text.select.action"), systemImage: "selection.pin.in.out") {
            Task { try? await Task.sleep(nanoseconds: 350_000_000); on = true }
        }.accessibilityIdentifier("data.entry.select")
    }
}

/// The words of a message, selected. `on` goes false when the selection ends.
struct DSelectText: View {
    let text: NSAttributedString
    @Binding var on: Bool
    var fill = true
    /// room inside the view for the handles, which stand outside the first and the last line
    static let edge: CGFloat = 12
    var body: some View {
        DSelectTextView(text: text, end: { on = false }).padding(-Self.edge)
            .frame(maxWidth: fill ? .infinity : nil, alignment: .leading)
    }
}

private struct DSelectTextView: UIViewRepresentable {
    let text: NSAttributedString
    let end: () -> Void
    func makeUIView(context: Context) -> DSelectUIView {
        let v = DSelectUIView(frame: .zero, textContainer: nil)
        v.isEditable = false; v.isSelectable = true; v.isScrollEnabled = false; v.backgroundColor = .clear
        v.textContainerInset = UIEdgeInsets(top: DSelectText.edge, left: DSelectText.edge, bottom: DSelectText.edge, right: DSelectText.edge)
        v.textContainer.lineFragmentPadding = 0
        v.tintColor = UIColor(BackplaneDesign.accent)
        v.attributedText = text; v.delegate = v; v.end = end
        v.accessibilityIdentifier = "data.select.text"
        return v
    }
    func updateUIView(_ v: DSelectUIView, context: Context) {
        v.end = end
        // the message changed under the selection (an edit, streamer mode going on): what is selected is no longer what it says
        if v.attributedText.string != text.string { v.attributedText = text; v.finish() }
    }
    func sizeThatFits(_ p: ProposedViewSize, uiView v: DSelectUIView, context: Context) -> CGSize? {
        let w = min(p.width ?? 10_000, 10_000)
        let s = v.sizeThatFits(CGSize(width: w, height: .greatestFiniteMagnitude))
        return CGSize(width: min(ceil(s.width), w), height: ceil(s.height))
    }
    static func dismantleUIView(_ v: DSelectUIView, coordinator: ()) { v.close() }
}

final class DSelectUIView: UITextView, UITextViewDelegate, UIGestureRecognizerDelegate, UIEditMenuInteractionDelegate {
    var end: () -> Void = {}
    private var started = false, armed = false, ended = false
    private var first: UIEditMenuInteraction?
    private weak var outside: UITapGestureRecognizer?

    override func didMoveToWindow() {
        super.didMoveToWindow()
        guard let window, !started else { return }
        started = true
        let tap = UITapGestureRecognizer(target: self, action: #selector(tappedOutside))
        tap.cancelsTouchesInView = false; tap.delegate = self
        window.addGestureRecognizer(tap); outside = tap
        DispatchQueue.main.async { [weak self] in
            guard let self, self.window != nil, !self.ended else { return }
            self.becomeFirstResponder()
            self.selectAll(nil)
            // taking the focus says an empty selection first: only one after this ends it
            DispatchQueue.main.async { self.armed = true }
            // once the row has its new height
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.15) { [weak self] in self?.offer() }
        }
    }

    /// The system's menu (Copy, Look Up, Translate, Share) over the selection at once, as Messages does; later ones it shows itself.
    private func offer() {
        guard !ended, isFirstResponder, let range = selectedTextRange else { return }
        let r = firstRect(for: range)
        guard !r.isNull, !r.isInfinite else { return }
        let menu = UIEditMenuInteraction(delegate: self)
        addInteraction(menu); first = menu
        menu.presentEditMenu(with: UIEditMenuConfiguration(identifier: nil, sourcePoint: CGPoint(x: r.midX, y: r.minY)))
    }
    func editMenuInteraction(_ i: UIEditMenuInteraction, menuFor c: UIEditMenuConfiguration, suggestedActions: [UIMenuElement]) -> UIMenu? { UIMenu(children: suggestedActions) }
    func editMenuInteraction(_ i: UIEditMenuInteraction, willDismissMenuFor c: UIEditMenuConfiguration, animator: any UIEditMenuInteractionAnimating) {
        // once: the text view's own menu takes over
        animator.addCompletion { [weak self] in if let self, let first = self.first { self.removeInteraction(first); self.first = nil } }
    }

    func close() { ended = true; if let outside { outside.view?.removeGestureRecognizer(outside) } }
    func finish() {
        guard started, !ended else { return }
        close()
        let end = end
        DispatchQueue.main.async { end() }
    }

    @objc private func tappedOutside() { finish() }
    /// Only the app's own screen counts as outside: the system's menu stands in the same window, beside it.
    func gestureRecognizer(_ g: UIGestureRecognizer, shouldReceive touch: UITouch) -> Bool {
        guard g === outside else { return true }
        guard let v = touch.view, let screen = window?.rootViewController?.view else { return false }
        return v.isDescendant(of: screen) && !v.isDescendant(of: self)
    }
    func gestureRecognizer(_ g: UIGestureRecognizer, shouldRecognizeSimultaneouslyWith other: UIGestureRecognizer) -> Bool { g === outside }

    func textViewDidChangeSelection(_ v: UITextView) { if armed, isFirstResponder, selectedRange.length == 0 { finish() } }
    override func resignFirstResponder() -> Bool {
        let gone = super.resignFirstResponder()
        if gone { finish() }
        return gone
    }
    /// The words alone: with their colours a dark screen's white text would paste white on white.
    override func copy(_ sender: Any?) {
        guard selectedRange.length > 0 else { return }
        UIPasteboard.general.string = (text as NSString).substring(with: selectedRange)
        finish()
    }
}
