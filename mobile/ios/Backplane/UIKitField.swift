import SwiftUI
import UIKit

// Handles IME, hardware Return and pasted images. Drafts grow by whole lines, then scroll.
final class ComposerUITextView: UITextView {
    var dismissHints: (() -> Bool)?
    var commandKeyPress: ((Int) -> Bool)?
    var onTab: (() -> Bool)?
    var onSend: (() -> Void)?
    var onPasteImages: (([UIImage]) -> Void)?

    // reference pills (`@bot >thread %project #room &model ~machine $skill`; SkillPillText.swift): the text is laid out by TextKit 1 with a layout manager that draws them
    private let pillStorage: NSTextStorage
    private let fingers = SkillTouchWatch(target: nil, action: nil)
    /// The text's own font and colour: what a word that is no pill (or no longer one) is drawn in.
    var plain: [NSAttributedString.Key: Any] = [:]
    /// Where pills begin (UTF-16 offsets): the caret there is drawn before the pill's edge, not inside it.
    var pillStarts: Set<Int> = []
    /// The text size or the appearance changed.
    var onTraits: ((_ size: Bool) -> Void)?
    /// A finger is moving the caret (on the text, or on the keyboard's space bar): the caret goes to a pill's nearer edge then, never across it.
    private var floating = false
    var caretHeld: Bool { floating || fingers.down > 0 }
    /// The floating caret was let go: the caret's place is looked at once more.
    var onSettle: (() -> Void)?
    /// Desired `isScrollEnabled` synced outside SwiftUI's `sizeThatFits` measurement pass.
    var wantsScrollEnabled = false
    /// How high the whole text is, as last measured: a page with little room gives the field fewer lines than its own limit, and the text scrolls then too.
    var wholeHeight: CGFloat = 0
    var measuredWidth: CGFloat = 0
    private var shownHeight: CGFloat = 0
    /// The text no longer fits the field (or fits again): told once per change, after the layout pass.
    var onOverflow: ((Bool) -> Void)?
    private var overflows: Bool?
    /// What a press takes over and under the field (the composer's own room there): the accessibility frame counts it.
    var reach: CGFloat = 0
    override var accessibilityFrame: CGRect {
        get { reach > 0 && window != nil ? UIAccessibility.convertToScreenCoordinates(bounds.insetBy(dx: 0, dy: -reach), in: self) : super.accessibilityFrame }
        set { super.accessibilityFrame = newValue }
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        // turned or folded: the same text at another width
        if bounds.width > 1, wholeHeight > 0, abs(bounds.width - measuredWidth) > 0.5 {
            measuredWidth = bounds.width
            wholeHeight = sizeThatFits(CGSize(width: bounds.width, height: .greatestFiniteMagnitude)).height
        }
        let scrolls = wantsScrollEnabled || (bounds.height > 1 && wholeHeight > bounds.height + 1)
        guard bounds.width > 1 else { return }
        if overflows != scrolls {
            overflows = scrolls
            DispatchQueue.main.async { [weak self] in self?.onOverflow?(scrolls) }
        }
        let lower = bounds.height < shownHeight - 1
        shownHeight = bounds.height
        if isScrollEnabled != scrolls { isScrollEnabled = scrolls } else if !lower { return }
        // fewer lines than before (a panel opened, the keyboard came): the line being typed stays one of them
        if scrolls, isFirstResponder { scrollRangeToVisible(selectedRange) }
    }

    init() {
        let storage = NSTextStorage(), manager = SkillPillLayoutManager()
        let container = NSTextContainer(size: CGSize(width: 0, height: CGFloat.greatestFiniteMagnitude))
        container.widthTracksTextView = true
        manager.addTextContainer(container)
        storage.addLayoutManager(manager)
        pillStorage = storage
        super.init(frame: .zero, textContainer: container)
        addGestureRecognizer(fingers)
        registerForTraitChanges([UITraitPreferredContentSizeCategory.self]) { (v: ComposerUITextView, _: UITraitCollection) in v.onTraits?(true) }
        registerForTraitChanges([UITraitUserInterfaceStyle.self]) { (v: ComposerUITextView, _: UITraitCollection) in v.onTraits?(false) }
    }
    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }

    override func caretRect(for position: UITextPosition) -> CGRect {
        var r = super.caretRect(for: position)
        if !pillStarts.isEmpty, pillStarts.contains(offset(from: beginningOfDocument, to: position)) {
            r.origin.x = max(bounds.minX, r.origin.x - SkillPillStyle.pad - r.width - 0.5)
        }
        return r
    }
    override func beginFloatingCursor(at point: CGPoint) { floating = true; super.beginFloatingCursor(at: point) }
    override func endFloatingCursor() { super.endFloatingCursor(); floating = false; onSettle?() }

    // Return on a hardware keyboard sends, Shift+Return (and the software keyboard's Return) inserts a newline
    // A press we consume gets none of the later phases passed to UIKit (all phases of a press, or none).
    override var keyCommands: [UIKeyCommand]? {
        guard markedTextRange == nil, dismissHints != nil, MentionToken.at(text, selectedRange) != nil else { return super.keyCommands }
        let escape = UIKeyCommand(input: UIKeyCommand.inputEscape, modifierFlags: [], action: #selector(dismissMentionHints))
        escape.wantsPriorityOverSystemBehavior = true
        return (super.keyCommands ?? []) + [escape]
    }
    @objc private func dismissMentionHints() { _ = dismissHints?() }

    private var consumed = Set<UIPress>()
    override func pressesBegan(_ presses: Set<UIPress>, with event: UIPressesEvent?) {
        if markedTextRange == nil, let p = presses.first(where: { $0.key?.keyCode == .keyboardEscape }), dismissHints?() == true {
            consumed.insert(p)
            let rest = presses.subtracting([p])
            if !rest.isEmpty { super.pressesBegan(rest, with: event) }
            return
        }
        if markedTextRange == nil, let p = presses.first, let key = p.key,
           key.modifierFlags.intersection([.shift, .alternate, .control, .command]).isEmpty {
            let moves: [UIKeyboardHIDUsage: Int] = [.keyboardTab: 0, .keyboardReturnOrEnter: 0, .keypadEnter: 0, .keyboardUpArrow: -1, .keyboardDownArrow: 1]
            if let move = moves[key.keyCode], commandKeyPress?(move) == true || (key.keyCode == .keyboardTab && onTab?() == true) {
                consumed.insert(p)
                let rest = presses.subtracting([p])
                if !rest.isEmpty { super.pressesBegan(rest, with: event) }
                return
            }
        }
        if markedTextRange == nil, onSend != nil,
           let p = presses.first(where: { press in
               guard let key = press.key, key.keyCode == .keyboardReturnOrEnter || key.keyCode == .keypadEnter else { return false }
               return key.modifierFlags.intersection([.shift, .alternate, .control, .command]).isEmpty
           }) {
            consumed.insert(p)
            onSend?()
            let rest = presses.subtracting([p])
            if !rest.isEmpty { super.pressesBegan(rest, with: event) }
            return
        }
        super.pressesBegan(presses, with: event)
    }
    override func pressesEnded(_ presses: Set<UIPress>, with event: UIPressesEvent?) {
        let rest = presses.subtracting(consumed); consumed.subtract(presses)
        if !rest.isEmpty { super.pressesEnded(rest, with: event) }
    }
    override func pressesCancelled(_ presses: Set<UIPress>, with event: UIPressesEvent?) {
        let rest = presses.subtracting(consumed); consumed.subtract(presses)
        if !rest.isEmpty { super.pressesCancelled(rest, with: event) }
    }

    // paste: pictures are attachments; anything else is the system's text paste
    override func paste(_ sender: Any?) {
        let pb = UIPasteboard.general
        if let onPasteImages, pb.hasImages, let imgs = pb.images, !imgs.isEmpty { onPasteImages(imgs); return }
        super.paste(sender)
    }
    override func canPerformAction(_ action: Selector, withSender sender: Any?) -> Bool {
        if action == #selector(UIResponderStandardEditActions.paste(_:)), isEditable, UIPasteboard.general.hasImages { return true }
        return super.canPerformAction(action, withSender: sender)
    }
}

// the composer's text view, for the debug acts that drive an IME composition or an undo (BACKPLANE_ACTS @ime, @imecommit, @undo)
enum ComposerHandle { static weak var view: UITextView? }

struct UIKitField: UIViewRepresentable {
    let text: String
    let placeholder: String
    let editable: Bool
    let onChange: (String) -> Void
    let onSend: () -> Void
    let onPasteImages: ([UIImage]) -> Void
    var font: UIFont? = nil   // the data app's mono; else the system's body
    var caret: (at: Int, rev: Int)? = nil   // dictation puts the caret (UTF-16 offset); each rev once
    var refs: [String: DWordRef] = [:]   // the draft's reference words (every sigil) the hub has a ref for, by the word as written: drawn as pills (SkillPills.swift)

    var dismissHints: (() -> Bool)? = nil
    var onSelection: ((NSRange) -> Void)? = nil
    var commandKeyPress: ((Int) -> Bool)? = nil
    var onTab: (() -> Bool)? = nil // Tab with no list over the box: whether it did something (the predicted prompt)

    var mode: ComposerSizing.Mode = .regular
    /// Room over and under the field where a press is a press of it: the composer gives it, outside the text, so a text that scrolls shows whole lines only.
    var reach: CGFloat = 0
    var onOverflow: ((Bool) -> Void)? = nil
    private static let over: CGFloat = 2
    /// With it one line is 44 pt high.
    static let reach: CGFloat = 9

    func makeUIView(context: Context) -> UITextView {
        let v = ComposerUITextView()
        v.commandKeyPress = commandKeyPress; v.onTab = onTab
        v.dismissHints = dismissHints
        v.onSend = onSend
        v.onPasteImages = onPasteImages
        v.delegate = context.coordinator
        v.font = font ?? UIFont.preferredFont(forTextStyle: .body)
        v.adjustsFontForContentSizeCategory = true
        v.backgroundColor = .clear
        // 4 + 2 at each side: room for a pill's edge, and the caret before it, at a line's start (the composer's own padding is 2 less for it)
        v.textContainerInset = UIEdgeInsets(top: Self.over, left: 4, bottom: Self.over, right: 4)
        v.textContainer.lineFragmentPadding = 2
        v.isScrollEnabled = false
        // TextKit lays out only the visible part of a long text
        v.layoutManager.allowsNonContiguousLayout = true
        v.autocorrectionType = .default
        v.accessibilityIdentifier = "thread.composer"
        v.plain = [.font: v.font ?? UIFont.preferredFont(forTextStyle: .body), .foregroundColor: (v.typingAttributes[.foregroundColor] as? UIColor) ?? v.textColor ?? UIColor.label]
        let c = context.coordinator
        v.onTraits = { [weak v, weak c] size in if let v { c?.traits(v, size: size) } }
        v.onSettle = { [weak v, weak c] in if let v { c?.moved(v, step: false) } }
        let label = UILabel()
        label.text = placeholder
        label.font = font ?? UIFont.preferredFont(forTextStyle: .body)
        label.adjustsFontForContentSizeCategory = true
        label.numberOfLines = 1
        label.lineBreakMode = .byTruncatingTail
        label.textColor = UIColor(BackplaneDesign.secondaryText)
        label.tag = 77
        label.isAccessibilityElement = false   // the field's own label says it
        label.translatesAutoresizingMaskIntoConstraints = false
        v.addSubview(label)
        NSLayoutConstraint.activate([
            label.leadingAnchor.constraint(equalTo: v.leadingAnchor, constant: 6), label.topAnchor.constraint(equalTo: v.topAnchor, constant: Self.over),
            label.trailingAnchor.constraint(lessThanOrEqualTo: v.frameLayoutGuide.trailingAnchor, constant: -6),
        ])
        v.reach = reach; v.onOverflow = onOverflow
        ComposerHandle.view = v
        return v
    }

    func updateUIView(_ v: UITextView, context: Context) {
        context.coordinator.parent = self
        (v as? ComposerUITextView)?.commandKeyPress = commandKeyPress
        (v as? ComposerUITextView)?.onTab = onTab
        (v as? ComposerUITextView)?.dismissHints = dismissHints
        (v as? ComposerUITextView)?.onSend = onSend
        (v as? ComposerUITextView)?.onPasteImages = onPasteImages
        (v as? ComposerUITextView)?.reach = reach
        (v as? ComposerUITextView)?.onOverflow = onOverflow
        if let label = v.viewWithTag(77) as? UILabel, label.text != placeholder { label.text = placeholder }   // a language change
        // The model's text differs from the view's only when something other than the person's typing changed it (Send cleared
        // it, a restore, another device): a composition in progress is ended first, the selection is kept (clamped), and the
        // undo history, which points at the old ranges, is dropped (shake-to-undo crashed on those).
        if v.text != text {
            // unmarkText() and the text change both tell the delegate; the model is what is being applied here, so the
            // coordinator must not send either back as an edit (that wrote the old text over the new one)
            context.coordinator.applying = true
            defer { context.coordinator.applying = false }
            if v.markedTextRange != nil { v.unmarkText() }
            let wasEmpty = v.text.isEmpty
            let sel = v.selectedRange
            v.text = text
            let n = (text as NSString).length
            if wasEmpty && n > 0 {
                v.selectedRange = NSRange(location: n, length: 0)
            } else {
                v.selectedRange = NSRange(location: min(sel.location, n), length: min(sel.length, max(0, n - min(sel.location, n))))
            }
            v.undoManager?.removeAllActions()
            // a text written here is no typing: its known words are pills at once, and the caret is not left inside one
            context.coordinator.wrote(v)
        }
        context.coordinator.know(refs, v)
        if let c = caret, c.rev != context.coordinator.caretRev {
            context.coordinator.caretRev = c.rev
            let n = (v.text as NSString).length
            context.coordinator.place(v, min(c.at, n))
        }
        v.isEditable = editable
        v.viewWithTag(77)?.isHidden = !text.isEmpty
        syncScrollEnabled(v)
    }

    /// Computes `isScrollEnabled` outside `sizeThatFits` so SwiftUI's layout pass stays pure and never triggers
    /// `invalidateIntrinsicContentSize()` mid-measurement.
    private func syncScrollEnabled(_ v: UITextView) {
        let width = ComposerSizing.resolveWidth(proposed: nil, currentBoundsWidth: v.bounds.width)
        let line = v.font?.lineHeight ?? 20
        let insetV = v.textContainerInset.top + v.textContainerInset.bottom
        let fit = mode == .expanded || (Self.fast && text.utf8.count > ComposerSizing.fastByteThreshold)
            ? 0
            : v.sizeThatFits(CGSize(width: width, height: .greatestFiniteMagnitude)).height
        let res = ComposerSizing.measure(width: width, fitHeight: fit, lineHeight: line, insetVertical: insetV, utf8Count: text.utf8.count, fast: Self.fast, mode: mode)
        guard let field = v as? ComposerUITextView else { return }
        // Only unmeasured text always scrolls. For measured text the actual
        // bounds decide, even when unfolding makes the whole draft fit again.
        field.wantsScrollEnabled = fit == 0 && res.scrollEnabled
        field.wholeHeight = fit; field.measuredWidth = width
        if v.bounds.width > 1, res.scrollEnabled, !v.isScrollEnabled { v.isScrollEnabled = true }
        // off again, or on in a field that got fewer lines than it has: once its new height is known
        v.setNeedsLayout()
    }

    // BACKPLANE_UIKIT_FAST=0 (debug) restores the full measurement, for the A/B in results/ios/keys
    static let fast: Bool = {
        #if DEBUG
        return ProcessInfo.processInfo.environment["BACKPLANE_UIKIT_FAST"] != "0"
        #else
        return true
        #endif
    }()

    func sizeThatFits(_ proposal: ProposedViewSize, uiView v: UITextView, context: Context) -> CGSize? {
        let width = ComposerSizing.resolveWidth(proposed: proposal.width, currentBoundsWidth: v.bounds.width)
        let line = v.font?.lineHeight ?? 20
        let insetV = v.textContainerInset.top + v.textContainerInset.bottom
        #if DEBUG
        let t0 = CACurrentMediaTime()
        defer { if Stall.on { NSLog("Backplane field sizeThatFits %.1f ms bytes=%d fast=%@", (CACurrentMediaTime() - t0) * 1000, text.utf8.count, String(Self.fast)) } }
        #endif
        // the least it can be: one line, whatever it holds (the page asks this at every pass, so nothing is laid out for it)
        if let h = proposal.height, h <= line + insetV { return CGSize(width: width, height: ComposerSizing.room(h, lineHeight: line, insetVertical: insetV)) }
        // Full-screen and long drafts only lay out visible text.
        let fit = mode == .expanded || (Self.fast && text.utf8.count > ComposerSizing.fastByteThreshold)
            ? 0
            : v.sizeThatFits(CGSize(width: width, height: .greatestFiniteMagnitude)).height
        let res = ComposerSizing.measure(width: width, fitHeight: fit, lineHeight: line, insetVertical: insetV, utf8Count: text.utf8.count, fast: Self.fast, mode: mode, proposedHeight: proposal.height)
        return CGSize(width: res.width, height: res.height)
    }

    func makeCoordinator() -> Coordinator { Coordinator(self) }

    final class Coordinator: NSObject, UITextViewDelegate {
        var parent: UIKitField
        var applying = false
        var caretRev = 0
        init(_ p: UIKitField) { parent = p }
        func textViewDidChange(_ v: UITextView) {
            if applying { v.viewWithTag(77)?.isHidden = !v.text.isEmpty; return }
            v.viewWithTag(77)?.isHidden = !v.text.isEmpty
            changed = true
            // a composition in progress (IME) is left alone: the text is looked at when it is committed
            if v.markedTextRange == nil { look(v) }
            parent.onChange(v.text)
            parent.onSelection?(v.selectedRange)
        }

        // MARK: reference pills. The text keeps its characters; these only style the words that are pills and keep the caret out of them
        // (the rules: SkillPills.swift, the same on every client).
        private var refs: [String: DWordRef] = [:]
        private var live: Int?                 // the word being typed (its start): plain text until the caret leaves it
        private var seen = ""                  // the text the rules last looked at
        private var pills: [PillRange] = []    // the pills of `seen`
        private var last = NSRange(location: 0, length: 0)   // the selection before this one
        private var snapping = false, removing = false, changed = false
        // a pill was in the text since the typing attributes were last set plain: the text view takes them from the characters at the caret
        // and from what was just deleted, so the next thing typed would come out in a pill's colour, weight and spacing
        private var tainted = false

        private func plain(_ v: UITextView) -> [NSAttributedString.Key: Any] {
            var a = (v as? ComposerUITextView)?.plain ?? [:]
            // a text style's font at the size of now (the text size setting may have changed since the view was made)
            // (the view's own, which the app's text size setting decides, as the text view's own scaling of its font reads it)
            if let f = a[.font] as? UIFont, let style = f.fontDescriptor.object(forKey: .textStyle) as? String {
                a[.font] = UIFont.preferredFont(forTextStyle: UIFont.TextStyle(rawValue: style), compatibleWith: v.traitCollection)
            }
            return a
        }

        /// The text changed (and no composition is in progress): which word is being typed, which words are pills.
        private func look(_ v: UITextView) {
            let now = v.text ?? ""
            let sel = v.selectedRange
            live = SkillPills.nextLive(live, seen, now, sel.location + sel.length)
            seen = now
            restyle(v)
            last = v.selectedRange
        }

        /// Styles the pills of `seen` when they are not the ones styled now; `all` first sets the whole text back to its own font and colour.
        private func restyle(_ v: UITextView, all: Bool = false) {
            let s = v.textStorage
            // only ever on the text the rules looked at: a range past the end would raise
            guard v.markedTextRange == nil, s.length == (seen as NSString).length else { return }
            let text = seen as NSString
            let want: [(NSRange, Bool)] = refs.isEmpty ? [] : SkillPills.pillRanges(seen, known: { refs[$0] != nil }, live: live).map { p in
                let r = NSRange(location: p.start, length: p.end - p.start)
                return (r, refs[text.substring(with: r)]?.missing ?? false)
            }.reduce(into: []) { out, w in if (out.last.map { NSMaxRange($0.0) } ?? 0) <= w.0.location { out.append(w) } }   // (never one pill inside another)
            pills = want.map { PillRange($0.0.location, NSMaxRange($0.0)) }
            if !pills.isEmpty { tainted = true }
            (v as? ComposerUITextView)?.pillStarts = Set(pills.map(\.start))
            let base = plain(v)
            guard let font = base[.font] as? UIFont else { return }
            if !all && SkillPillStyle.holds(s, want, font: font) { return }
            s.beginEditing()
            if all { s.setAttributes(base, range: NSRange(location: 0, length: s.length)) } else { SkillPillStyle.strip(s, plain: base) }
            for (r, missing) in want { SkillPillStyle.apply(s, r, missing: missing, font: font) }
            s.endEditing()
            v.typingAttributes = base
            v.invalidateIntrinsicContentSize()   // a pill is a little wider than its word: the box may gain or lose a line
        }

        /// The selection moved and the text did not: the word being typed ends when the caret leaves it, and the selection never rests inside a pill.
        /// `step`: one step into a pill from its edge crosses it (a key); else the caret goes to the nearer edge (a finger, a place the hub set).
        func moved(_ v: UITextView, step: Bool) {
            guard v.markedTextRange == nil else { return }
            let sel = v.selectedRange
            if let was = live {
                live = SkillPills.nextLive(was, seen, seen, sel.location + sel.length)
                if live != was { restyle(v) }
            }
            guard !pills.isEmpty else { last = sel; return }
            v.typingAttributes = plain(v)   // what is typed beside a pill is no part of it
            var to = sel
            if sel.length == 0 {
                let at = step && last.length == 0 ? SkillPills.snapCaret(pills, last.location, sel.location) : SkillPills.snapNearest(pills, sel.location)
                to = NSRange(location: at, length: 0)
            } else {
                let r = SkillPills.snapSelection(pills, sel.location, sel.location + sel.length)
                to = NSRange(location: r.start, length: r.end - r.start)
            }
            if !NSEqualRanges(to, sel), NSMaxRange(to) <= v.textStorage.length { snapping = true; v.selectedRange = to; snapping = false }
            last = v.selectedRange
        }

        func textViewDidChangeSelection(_ v: UITextView) {
            if applying || snapping || removing { return }
            // with a change of the text, textViewDidChange looks (it comes after this, with the caret where the change left it)
            guard (v.textStorage.string as NSString).isEqual(to: seen) else { return }
            moved(v, step: !((v as? ComposerUITextView)?.caretHeld ?? false))
            parent.onSelection?(v.selectedRange)
        }

        func textView(_ v: UITextView, shouldChangeTextIn range: NSRange, replacementText text: String) -> Bool {
            if applying || removing || v.markedTextRange != nil { return true }
            if tainted { v.typingAttributes = plain(v); tainted = !pills.isEmpty }
            if pills.isEmpty { return true }
            // Backspace with the caret after a pill, Delete with it before one: the whole pill goes, as one edit (one undo)
            let sel = v.selectedRange
            guard text.isEmpty, range.length == 1, sel.length == 0 else { return true }
            let gone = range.location + 1 == sel.location ? SkillPills.backspaceRange(pills, sel.location)
                : range.location == sel.location ? SkillPills.deleteRange(pills, sel.location) : nil
            // (replaced, not selected and deleted: deleting a selected word takes the space before it too, the keyboard's smart delete)
            guard let p = gone, p.end <= v.textStorage.length, let a = v.position(from: v.beginningOfDocument, offset: p.start),
                  let b = v.position(from: v.beginningOfDocument, offset: p.end), let r = v.textRange(from: a, to: b) else { return true }
            removing = true; changed = false
            v.replace(r, withText: "")
            v.selectedRange = NSRange(location: p.start, length: 0)
            removing = false
            if changed { last = v.selectedRange } else { textViewDidChange(v) }
            return false
        }

        /// updateUIView wrote the text (the hub's draft, a pick, Send's clearing): nothing is being typed, and the caret is not left inside a pill.
        func wrote(_ v: UITextView) {
            seen = v.text ?? ""; live = nil
            // setting `text` styles all of it as its first character was: back to the text's own font and colour when that was a pill's
            restyle(v, all: !pills.isEmpty || !SkillPillStyle.styled(v.textStorage).isEmpty)
            let sel = v.selectedRange
            let r = SkillPills.snapSelection(pills, sel.location, sel.location + sel.length)
            if r.start != sel.location || r.end != sel.location + sel.length { v.selectedRange = NSRange(location: r.start, length: r.end - r.start) }
            last = v.selectedRange
        }

        /// The words the hub has a ref for changed (an answer of mentions.resolve, a pick): the draft's pills with them.
        func know(_ now: [String: DWordRef], _ v: UITextView) {
            guard now != refs else { return }
            refs = now
            guard v.markedTextRange == nil else { return }   // styled when the composition ends (textViewDidChange)
            if !(v.textStorage.string as NSString).isEqual(to: seen) { seen = v.text ?? ""; live = nil }
            restyle(v)
            moved(v, step: false)
        }

        /// The hub put the caret (dictation, a pick, a draft handed back).
        func place(_ v: UITextView, _ at: Int) {
            snapping = true; v.selectedRange = NSRange(location: at, length: 0); snapping = false
            moved(v, step: false)
        }

        /// The text size or the appearance changed: the pills at the new size, in the new colours.
        func traits(_ v: UITextView, size: Bool) {
            guard !pills.isEmpty, v.markedTextRange == nil else { return }
            if size { restyle(v, all: true) }
            v.layoutManager.invalidateDisplay(forCharacterRange: NSRange(location: 0, length: v.textStorage.length))
        }
    }
}
