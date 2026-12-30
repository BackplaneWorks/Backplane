import SwiftUI
import UIKit
import UIKit.UIGestureRecognizerSubclass

// A reference word (`@bot`, `>thread`, `%project`, `#room`, `&model`, `~machine`, `$skill`) drawn as a pill in the word's place (docs/PHONE-DATA.md,
// Pills): in the composer's text view (UIKitField.swift) and in a sent message (DSkillText, below). The characters stay in the text; a pill is
// attributes on them (the sigil in the accent colour, the room at its two ends) and a rounded tint with a border that the layout manager draws
// behind them, so it wraps and scrolls with the text. Every kind is drawn the same; only a word that names no skill is dim and dashed.
// Which words are pills and how the caret treats one is SkillPills.swift.

extension NSAttributedString.Key {
    /// On a pill's characters: 0 a word that names something (of any kind), 1 a `$` word that names no skill.
    static let skillPill = NSAttributedString.Key("backplane.skill.pill")
    /// On the character before a pill: it carries the room for the pill's left edge.
    static let skillPillLead = NSAttributedString.Key("backplane.skill.pill.lead")
    /// A link of a sent message's text (DSkillText draws and opens its links itself).
    static let skillTextLink = NSAttributedString.Key("backplane.skill.text.link")
}

enum SkillPillStyle {
    /// Between a pill's border and its word, each side.
    static let pad: CGFloat = 3
    /// Between a pill's border and a neighbour that is not white space.
    static let gap: CGFloat = 1.5
    static var accent: UIColor { UIColor(BackplaneDesign.accent) }
    static var text: UIColor { UIColor(BackplaneDesign.text) }
    static var dim: UIColor { UIColor(BackplaneDesign.dim) }
    static var faint: UIColor { UIColor(BackplaneDesign.faint) }
    static var line: UIColor { UIColor(BackplaneDesign.line) }

    /// The sigil of a pill: the text's size, semibold.
    static func sigil(_ font: UIFont) -> UIFont { .systemFont(ofSize: font.pointSize, weight: .semibold) }

    private static func isBreak(_ c: unichar) -> Bool { c == 0x0A || c == 0x0D || c == 0x2028 || c == 0x2029 }
    private static func isBlank(_ c: unichar) -> Bool { c == 0x20 || c == 0x09 || c == 0xA0 || c == 0x3000 }
    /// The character before a pill that makes room for its left edge: none at the start of the text or of a line the person broke.
    private static func lead(_ s: NSAttributedString, _ pill: NSRange) -> NSRange? {
        guard pill.location > 0 else { return nil }
        return isBreak((s.string as NSString).character(at: pill.location - 1)) ? nil : NSRange(location: pill.location - 1, length: 1)
    }

    /// Makes `pill` (a whole reference word of `s`, its sigil first) a pill: `font` is the text's.
    static func apply(_ s: NSMutableAttributedString, _ pill: NSRange, missing: Bool, font: UIFont) {
        guard pill.length > 1, NSMaxRange(pill) <= s.length else { return }
        s.addAttributes([.skillPill: NSNumber(value: missing ? 1 : 0), .font: font, .foregroundColor: missing ? dim : text], range: pill)
        s.addAttributes([.font: sigil(font), .foregroundColor: missing ? faint : accent], range: NSRange(location: pill.location, length: 1))
        s.addAttribute(.kern, value: pad + gap, range: NSRange(location: NSMaxRange(pill) - 1, length: 1))
        if let l = lead(s, pill) {
            let blank = isBlank((s.string as NSString).character(at: l.location))
            s.addAttributes([.skillPillLead: NSNumber(value: 1), .kern: blank ? pad : pad + gap], range: l)
        }
    }

    /// The pills of `s` as they are styled now: `[(range, missing)]` in order.
    static func styled(_ s: NSAttributedString) -> [(NSRange, Bool)] {
        var out: [(NSRange, Bool)] = []
        s.enumerateAttribute(.skillPill, in: NSRange(location: 0, length: s.length), options: []) { v, r, _ in
            if let n = v as? NSNumber { out.append((r, n.intValue == 1)) }
        }
        return out
    }
    private static func leads(_ s: NSAttributedString) -> [NSRange] {
        var out: [NSRange] = []
        s.enumerateAttribute(.skillPillLead, in: NSRange(location: 0, length: s.length), options: []) { v, r, _ in if v != nil { out.append(r) } }
        return out
    }

    /// Whether `s` is styled with exactly the pills `want`, at the text size of `font`: nothing is to do then.
    static func holds(_ s: NSAttributedString, _ want: [(NSRange, Bool)], font: UIFont) -> Bool {
        let have = styled(s)
        guard have.count == want.count else { return false }
        for (h, w) in zip(have, want) {
            guard NSEqualRanges(h.0, w.0), h.1 == w.1 else { return false }
            guard let f = s.attribute(.font, at: w.0.location, effectiveRange: nil) as? UIFont, f.pointSize == font.pointSize,
                  s.attribute(.kern, at: NSMaxRange(w.0) - 1, effectiveRange: nil) != nil else { return false }
        }
        return leads(s) == want.compactMap { lead(s, $0.0) }
    }

    /// Takes every pill's styling off `s`, back to `plain` (the text's own font and colour); the text that is no pill is not touched.
    static func strip(_ s: NSMutableAttributedString, plain: [NSAttributedString.Key: Any]) {
        for (r, _) in styled(s) {
            s.removeAttribute(.skillPill, range: r); s.removeAttribute(.kern, range: r)
            s.addAttributes(plain, range: r)
        }
        for r in leads(s) { s.removeAttribute(.skillPillLead, range: r); s.removeAttribute(.kern, range: r) }
    }
}

/// Lays text out as NSLayoutManager does and draws each pill's tint and border behind its word. A pill is kept on one line while it fits in one.
class SkillPillLayoutManager: NSLayoutManager, NSLayoutManagerDelegate {
    override init() { super.init(); delegate = self }
    required init?(coder: NSCoder) { super.init(coder: coder); delegate = self }

    /// One line's part of a pill, in the text container's coordinates: `first` and `last` say which of its ends are the pill's own.
    struct Part { var rect: CGRect; var first: Bool; var last: Bool }

    // no line break inside a pill (`$skill-creator` would break after its dash, `&claude/opus` after its slash)
    func layoutManager(_ layoutManager: NSLayoutManager, shouldBreakLineByWordBeforeCharacterAt charIndex: Int) -> Bool {
        guard let s = textStorage, charIndex > 0, charIndex < s.length else { return true }
        return s.attribute(.skillPill, at: charIndex, effectiveRange: nil) == nil || s.attribute(.skillPill, at: charIndex - 1, effectiveRange: nil) == nil
    }

    /// Where the pill on the characters `chars` is drawn: one part a line (more than one only when it is wider than a line).
    func parts(_ chars: NSRange) -> [Part] {
        guard let s = textStorage, chars.length > 0, NSMaxRange(chars) <= s.length else { return [] }
        let glyphs = glyphRange(forCharacterRange: chars, actualCharacterRange: nil)
        guard glyphs.length > 0 else { return [] }
        let font = (s.attribute(.font, at: NSMaxRange(chars) - 1, effectiveRange: nil) as? UIFont) ?? .preferredFont(forTextStyle: .body)
        let text = s.string as NSString
        var out: [Part] = []
        enumerateLineFragments(forGlyphRange: glyphs) { rect, _, _, line, _ in
            let part = NSIntersectionRange(line, glyphs)
            guard part.length > 0 else { return }
            let a = part.location, b = NSMaxRange(part) - 1
            let first = a == glyphs.location, last = b == NSMaxRange(glyphs) - 1
            // from the first glyph's origin to the end of the last one's own advance (the room after it is the pill's padding, not its word)
            let end = self.location(forGlyphAt: b)
            let c = self.characterIndexForGlyph(at: b)
            let advance = c < s.length ? text.substring(with: NSRange(location: c, length: 1)).size(withAttributes: [.font: (s.attribute(.font, at: c, effectiveRange: nil) as? UIFont) ?? font]).width : 0
            let x0 = rect.minX + self.location(forGlyphAt: a).x - (first ? SkillPillStyle.pad : 0)
            let x1 = rect.minX + end.x + advance + (last ? SkillPillStyle.pad : 0)
            // on the baseline: a little over the capitals, under the descenders, inside the line's own height
            let base = rect.minY + end.y
            let top = base - font.capHeight - font.pointSize * 0.14, bottom = base + font.pointSize * 0.23
            out.append(Part(rect: CGRect(x: x0, y: top, width: max(0, x1 - x0), height: bottom - top), first: first, last: last))
        }
        return out
    }

    /// The pill under `point` (the text container's coordinates), with `slop` around it for a finger: its characters and where it is drawn.
    func pill(at point: CGPoint, slop: CGFloat = 0) -> (chars: NSRange, rect: CGRect)? {
        guard let s = textStorage else { return nil }
        for (r, _) in SkillPillStyle.styled(s) {
            for p in parts(r) where p.rect.insetBy(dx: -slop, dy: -slop).contains(point) { return (r, p.rect) }
        }
        return nil
    }

    override func drawBackground(forGlyphRange glyphsToShow: NSRange, at origin: CGPoint) {
        super.drawBackground(forGlyphRange: glyphsToShow, at: origin)
        guard let s = textStorage, s.length > 0, let ctx = UIGraphicsGetCurrentContext() else { return }
        let shown = characterRange(forGlyphRange: glyphsToShow, actualGlyphRange: nil)
        guard shown.length > 0 else { return }
        s.enumerateAttribute(.skillPill, in: shown, options: []) { v, r, _ in
            guard let n = v as? NSNumber else { return }
            // the whole pill, also when only a part of it is asked for
            var whole = r
            _ = s.attribute(.skillPill, at: r.location, longestEffectiveRange: &whole, in: NSRange(location: 0, length: s.length))
            for p in self.parts(whole) { Self.draw(p, missing: n.intValue == 1, at: origin, in: ctx) }
        }
    }

    private static func draw(_ p: Part, missing: Bool, at origin: CGPoint, in ctx: CGContext) {
        // on whole pixels, the 1 pt border inside the rect
        let scale = max(1, abs(ctx.ctm.a))
        func px(_ v: CGFloat) -> CGFloat { (v * scale).rounded() / scale }
        let x0 = px(p.rect.minX + origin.x), x1 = px(p.rect.maxX + origin.x), y0 = px(p.rect.minY + origin.y), y1 = px(p.rect.maxY + origin.y)
        let r = CGRect(x: x0, y: y0, width: x1 - x0, height: y1 - y0).insetBy(dx: 0.5, dy: 0.5)
        guard r.width > 1, r.height > 1 else { return }
        let radius = min(DRadius.pill, r.height / 2, r.width / 2)
        ctx.saveGState()
        defer { ctx.restoreGState() }
        if !missing {
            var corners: UIRectCorner = []
            if p.first { corners.formUnion([.topLeft, .bottomLeft]) }
            if p.last { corners.formUnion([.topRight, .bottomRight]) }
            SkillPillStyle.accent.withAlphaComponent(0.14).setFill()
            UIBezierPath(roundedRect: r, byRoundingCorners: corners, cornerRadii: CGSize(width: radius, height: radius)).fill()
        }
        // the border: closed at the pill's own ends, open where the pill goes on in the next line
        let path = UIBezierPath()
        if p.first {
            path.move(to: CGPoint(x: p.last ? r.maxX - radius : r.maxX, y: r.minY))
            path.addLine(to: CGPoint(x: r.minX + radius, y: r.minY))
            path.addArc(withCenter: CGPoint(x: r.minX + radius, y: r.minY + radius), radius: radius, startAngle: -.pi / 2, endAngle: .pi, clockwise: false)
            path.addLine(to: CGPoint(x: r.minX, y: r.maxY - radius))
            path.addArc(withCenter: CGPoint(x: r.minX + radius, y: r.maxY - radius), radius: radius, startAngle: .pi, endAngle: .pi / 2, clockwise: false)
        } else {
            path.move(to: CGPoint(x: p.last ? r.maxX - radius : r.maxX, y: r.minY)); path.addLine(to: CGPoint(x: r.minX, y: r.minY))
            path.move(to: CGPoint(x: r.minX, y: r.maxY))
        }
        if p.last {
            path.addLine(to: CGPoint(x: r.maxX - radius, y: r.maxY))
            path.addArc(withCenter: CGPoint(x: r.maxX - radius, y: r.maxY - radius), radius: radius, startAngle: .pi / 2, endAngle: 0, clockwise: false)
            path.addLine(to: CGPoint(x: r.maxX, y: r.minY + radius))
            path.addArc(withCenter: CGPoint(x: r.maxX - radius, y: r.minY + radius), radius: radius, startAngle: 0, endAngle: -.pi / 2, clockwise: false)
            if p.first { path.close() }
        } else {
            path.addLine(to: CGPoint(x: r.maxX, y: r.maxY))
        }
        path.lineWidth = 1
        if missing { SkillPillStyle.line.setStroke(); path.setLineDash([3, 2], count: 2, phase: 0) } else { SkillPillStyle.accent.withAlphaComponent(0.45).setStroke() }
        path.stroke()
    }
}

/// A sent message's layout: `spacing` between its lines and none after the last (SwiftUI's lineSpacing, which the other messages have).
final class SkillMessageLayoutManager: SkillPillLayoutManager {
    var spacing: CGFloat = 0
    @objc(layoutManager:lineSpacingAfterGlyphAtIndex:withProposedLineFragmentRect:)
    func layoutManager(_ layoutManager: NSLayoutManager, lineSpacingAfterGlyphAt glyphIndex: Int, withProposedLineFragmentRect rect: CGRect) -> CGFloat {
        glyphIndex < numberOfGlyphs - 1 ? spacing : 0
    }
}

/// Says whether a finger is on the view, and never takes a touch from it: while one is moving the caret, the caret goes to a pill's nearer
/// edge and is not thrown across the pill (SkillPills.snapCaret's one step is for a key).
final class SkillTouchWatch: UIGestureRecognizer {
    private(set) var down = 0
    override init(target: Any?, action: Selector?) {
        super.init(target: target, action: action)
        cancelsTouchesInView = false; delaysTouchesBegan = false; delaysTouchesEnded = false
    }
    override func touchesBegan(_ touches: Set<UITouch>, with event: UIEvent) { down += touches.count }
    override func touchesEnded(_ touches: Set<UITouch>, with event: UIEvent) { lift(touches.count) }
    override func touchesCancelled(_ touches: Set<UITouch>, with event: UIEvent) { lift(touches.count) }
    private func lift(_ n: Int) { down = max(0, down - n); if down == 0 { state = .failed } }
    override func reset() { super.reset(); down = 0 }
    override func canPrevent(_ preventedGestureRecognizer: UIGestureRecognizer) -> Bool { false }
    override func canBePrevented(by preventingGestureRecognizer: UIGestureRecognizer) -> Bool { false }
}

// MARK: a sent message

/// A person's message whose reference words are pills: the text of DLinkText (its links too), drawn by TextKit so each pill sits in its word's
/// place and wraps with the line. A tap on a pill says what the word points at.
final class SkillTextUIView: UIView {
    /// Room at the left and right for a pill's edge at a line's start and end; DSkillText takes it back, so the words line up with the bubble's other text.
    static let inset: CGFloat = 6
    private let storage = NSTextStorage()
    private let manager = SkillMessageLayoutManager()
    private let container = NSTextContainer(size: .zero)
    private var tap: UITapGestureRecognizer?
    var onPill: ((String, CGRect) -> Void)?   // the word as written, and where its pill is in this view
    var onLink: ((URL) -> Void)?

    init() {
        super.init(frame: .zero)
        container.lineFragmentPadding = 0
        manager.spacing = 3
        manager.addTextContainer(container)
        storage.addLayoutManager(manager)
        isOpaque = false; backgroundColor = .clear; contentMode = .redraw
        isAccessibilityElement = true; accessibilityTraits = .staticText
        let tap = UITapGestureRecognizer(target: self, action: #selector(tapped(_:)))
        addGestureRecognizer(tap)
        self.tap = tap
    }
    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }

    func set(_ text: NSAttributedString) {
        guard !storage.isEqual(to: text) else { return }
        storage.setAttributedString(text)
        setNeedsDisplay(); invalidateIntrinsicContentSize()
    }
    private func fit(_ width: CGFloat) {
        let size = CGSize(width: max(0, width - 2 * Self.inset), height: .greatestFiniteMagnitude)
        if container.size != size { container.size = size }
    }
    /// The size of the text broken to `width`: as wide as its longest line (with the room at both sides), as tall as its lines.
    func measure(_ width: CGFloat) -> CGSize {
        fit(width)
        manager.ensureLayout(for: container)
        let used = manager.usedRect(for: container)
        // the room of a pill's end at a line's end may be outside the used rect: kept, so the same lines fit when this size is given back
        let w = min(width, ceil(used.maxX) + SkillPillStyle.pad + SkillPillStyle.gap + 2 * Self.inset)
        return CGSize(width: w, height: ceil(used.maxY) + 1)
    }
    override func draw(_ rect: CGRect) {
        fit(bounds.width)
        let glyphs = manager.glyphRange(for: container)
        let origin = CGPoint(x: Self.inset, y: 0)
        manager.drawBackground(forGlyphRange: glyphs, at: origin)
        manager.drawGlyphs(forGlyphRange: glyphs, at: origin)
    }

    private enum Hit { case pill(String, CGRect), link(URL) }
    private func hit(_ at: CGPoint) -> Hit? {
        fit(bounds.width)
        let p = CGPoint(x: at.x - Self.inset, y: at.y)
        if let (chars, rect) = manager.pill(at: p, slop: 6) {
            return .pill((storage.string as NSString).substring(with: chars), rect.offsetBy(dx: Self.inset, dy: 0))
        }
        guard storage.length > 0 else { return nil }
        let glyph = manager.glyphIndex(for: p, in: container)
        guard manager.boundingRect(forGlyphRange: NSRange(location: glyph, length: 1), in: container).insetBy(dx: -2, dy: -4).contains(p) else { return nil }
        let i = manager.characterIndexForGlyph(at: glyph)
        guard i < storage.length, let u = storage.attribute(.skillTextLink, at: i, effectiveRange: nil) as? URL else { return nil }
        return .link(u)
    }
    // only a tap on a pill or a link is this view's; any other touch is the row's (its long-press menu, its swipe), whose recognizers ask here too
    override func gestureRecognizerShouldBegin(_ g: UIGestureRecognizer) -> Bool {
        g === tap ? hit(g.location(in: self)) != nil : super.gestureRecognizerShouldBegin(g)
    }
    @objc private func tapped(_ g: UITapGestureRecognizer) {
        switch hit(g.location(in: self)) {
        case .pill(let word, let rect): onPill?(word, rect)
        case .link(let url): onLink?(url)
        case nil: break
        }
    }

    /// The pill of the word `word`, for VoiceOver's action on it: the first one drawn.
    func firstPill(_ word: String) -> CGRect? {
        fit(bounds.width)
        let s = storage.string as NSString
        for (r, _) in SkillPillStyle.styled(storage) where s.substring(with: r) == word {
            if let p = manager.parts(r).first { return p.rect.offsetBy(dx: Self.inset, dy: 0) }
        }
        return nil
    }
}

private struct SkillTextRep: UIViewRepresentable {
    let text: String
    let size: CGFloat
    let refs: [String: DWordRef]
    let lang: String
    var links: [DNamedLink] = []
    let onPill: (DWordRef, CGRect) -> Void
    let onLink: (URL) -> Void

    /// The message as DLinkText draws it (the system face, links in the accent colour and underlined), its reference words as pills.
    static func attributed(_ named: DNamedText, size: CGFloat, refs: [String: DWordRef]) -> NSAttributedString {
        let font = UIFont.systemFont(ofSize: size)
        let out = NSMutableAttributedString()
        for run in named.runs {
            var a: [NSAttributedString.Key: Any] = [.font: font, .foregroundColor: SkillPillStyle.text]
            if let u = run.url { a[.skillTextLink] = u; a[.foregroundColor] = SkillPillStyle.accent; if dRefKind(u.absoluteString).isEmpty { a[.underlineStyle] = NSUnderlineStyle.single.rawValue } else { a[.backgroundColor] = SkillPillStyle.accent.withAlphaComponent(0.14) } }
            out.append(NSAttributedString(string: run.text, attributes: a))
        }
        var at = 0   // (never one pill inside another)
        for t in SkillPills.pillTokens(out.string) where t.start >= at {
            // A named link can start with the same %word as a separate project pill.
            guard let r = refs[t.word], out.attribute(.skillTextLink, at: t.start, effectiveRange: nil) == nil else { continue }
            SkillPillStyle.apply(out, NSRange(location: t.start, length: t.end - t.start), missing: r.missing, font: font)
            at = t.end
        }
        return out
    }

    func makeUIView(context: Context) -> SkillTextUIView {
        let v = SkillTextUIView()
        v.accessibilityIdentifier = "data.entry.skilltext"
        return v
    }
    func updateUIView(_ v: SkillTextUIView, context: Context) {
        let named = dNameText(text, links: links, projects: text.contains("%") ? DataClient.shared.projectLinks : DProjectLinks(), pills: Set(refs.keys), words: dRefWords)
        v.set(Self.attributed(named, size: size, refs: refs))
        v.onLink = onLink
        v.onPill = { word, rect in if let r = refs[word] { onPill(r, rect) } }
        // VoiceOver: the message with each pill said as its kind and name ("Thread Fix the lag", "Skill pdf"), and an action a pill that opens its card
        let pieces = named.runs.flatMap { run in SkillPills.pieces(run.text, known: { run.url == nil && refs[$0] != nil }) }
        v.accessibilityLabel = pieces.map { p in p.pill ? (refs[p.text]?.said ?? p.text) : p.text }.joined()
        var said: [String] = []
        let actions = named.runs.compactMap { run -> UIAccessibilityCustomAction? in
            guard let url = run.url else { return nil }
            return UIAccessibilityCustomAction(name: run.text) { _ in onLink(url); return true }
        }
        v.accessibilityCustomActions = actions + pieces.compactMap { p in
            guard p.pill, let r = refs[p.text], !said.contains(p.text) else { return nil }
            said.append(p.text)
            return UIAccessibilityCustomAction(name: r.said) { [weak v] _ in
                guard let v, let rect = v.firstPill(r.word) else { return false }
                onPill(r, rect); return true
            }
        }
    }
    func sizeThatFits(_ proposal: ProposedViewSize, uiView v: SkillTextUIView, context: Context) -> CGSize? {
        let w = proposal.width.map { $0.isFinite ? $0 : 10_000 } ?? 10_000
        return v.measure(w)
    }
}

extension DWordRef {
    /// What VoiceOver says for the pill: the kind and the name ("Bot Bub", "Skill pdf"); a kind this app has no word for is said as written.
    var said: String {
        switch kind {
        case "skill": Tr.skill_pill_label(name: shown)
        case "bot": Tr.pill_label_bot(name: shown)
        case "thread": Tr.pill_label_thread(name: shown)
        case "project": Tr.pill_label_project(name: shown)
        case "room": Tr.pill_label_room(name: shown)
        case "model": Tr.pill_label_model(name: shown)
        case "machine": Tr.pill_label_machine(name: shown)
        default: word
        }
    }
    /// The lower-case word for what it is, on its card ("thread", "skill"); "" for a kind this app has no word for.
    var kindWord: String {
        switch kind {
        case "skill": Tr.k("skill.pill.kind")
        case "bot": Tr.k("pill.kind.bot")
        case "thread": Tr.k("pill.kind.thread")
        case "project": Tr.k("pill.kind.project")
        case "room": Tr.k("pill.kind.room")
        case "model": Tr.k("pill.kind.model")
        case "machine": Tr.k("pill.kind.machine")
        default: ""
        }
    }
}

/// A person's message with reference words (`refs`, by the word as written): DLinkText with each of them a pill. A tap on a pill shows its card;
/// `open` goes to what a card's Open names (a thread, a project, a bot's chat, a room).
struct DSkillText: View {
    let text: String
    let refs: [String: DWordRef]
    var links: [DNamedLink] = []
    var thread = ""
    var open: (DWordRef) -> Void = { _ in }
    var body: some View {
        DSkillTextBody(text: text, refs: refs, links: links, open: open)
            .environment(\.openURL, OpenURLAction { url in dMdOpen(url, thread: thread) })
    }
}

private struct DSkillTextBody: View {
    let text: String
    let refs: [String: DWordRef]
    let links: [DNamedLink]
    let open: (DWordRef) -> Void
    @ScaledMetric(relativeTo: .footnote) private var size: CGFloat = 15
    @Environment(\.openURL) private var openURL
    @State private var shown = false
    @State private var card: DWordRef?   // the pill tapped last: kept while its card closes
    @State private var at = CGRect.zero
    @State private var going: DWordRef?   // Open was pressed on its card: gone to once the card is off the screen
    var body: some View {
        SkillTextRep(text: text, size: size, refs: refs, lang: Tr.lang, links: links, onPill: { r, rect in at = rect; card = r; shown = true }, onLink: { openURL($0) })
            .popover(isPresented: $shown, attachmentAnchor: .rect(.rect(at)), arrowEdge: .bottom) {
                if let r = card {
                    // Open: the card goes first, and the screen it names is shown once the card is gone (a project's page replaces this thread's,
                    // which the card hangs from: while the card was still closing that left an empty page)
                    DSkillCard(ref: r, open: r.opens ? { going = r; shown = false } : nil)
                        .onDisappear { if let g = going { going = nil; DispatchQueue.main.async { open(g) } } }
                        .presentationCompactAdaptation(.popover).presentationBackground(BackplaneDesign.panel)
                }
            }
            .padding(.horizontal, -SkillTextUIView.inset)
    }
}

/// What a tap on a pill says: the name of what the word points at and what kind of thing it is; a skill's how the thread's agent has it; the hub's
/// line about it; and Open for a thread, a project, a bot or a room.
struct DSkillCard: View {
    let ref: DWordRef
    var open: (() -> Void)? = nil
    private var state: String { Tr.k(ref.missing ? "skill.pill.missing" : ref.state == "file" ? "skill.pill.file" : "skill.pill.ok") }
    private var title: Text {
        ref.isSkill
            ? Text(verbatim: streamed("$")).foregroundStyle(ref.missing ? BackplaneDesign.faint : BackplaneDesign.accent) + Text(verbatim: ref.shown).foregroundStyle(ref.missing ? BackplaneDesign.dim : BackplaneDesign.text)
            : Text(verbatim: streamed(ref.shown)).foregroundStyle(BackplaneDesign.text)
    }
    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            VStack(alignment: .leading, spacing: 6) {
                HStack(alignment: .firstTextBaseline, spacing: 8) {
                    title.dui(15, weight: .semibold).fixedSize(horizontal: false, vertical: true)
                    Spacer(minLength: 0)
                    Text(ref.kindWord).dmono(11).foregroundStyle(BackplaneDesign.faint)
                }
                if ref.isSkill { Text(state).dui(13).foregroundStyle(BackplaneDesign.dim).fixedSize(horizontal: false, vertical: true) }
                if !ref.desc.isEmpty { Text(verbatim: streamed(ref.desc)).dui(13).foregroundStyle(BackplaneDesign.text).fixedSize(horizontal: false, vertical: true) }
            }
            .accessibilityElement(children: .combine).accessibilityIdentifier("data.skill.card")
            if let open {
                Button(action: open) {
                    Text(Tr.k("pill.open")).dui(14, weight: .medium).foregroundStyle(BackplaneDesign.accent)
                        .frame(maxWidth: .infinity, minHeight: 36).dbox(radius: DRadius.control)
                }
                .buttonStyle(.plain).padding(.top, 4).accessibilityIdentifier("data.pill.open")
            }
        }
        .padding(12).frame(width: 280, alignment: .leading)
    }
}
