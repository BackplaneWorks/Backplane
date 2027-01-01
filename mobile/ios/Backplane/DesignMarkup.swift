import SwiftUI
import UIKit

/// The marks of one file while they are made: kept with the viewer's session, so another tab or the thread and back loses none.
@MainActor @Observable final class DesignDraft {
    let key: String
    var book = MarkBook()
    var note = ""
    /// The mark whose words are being typed.
    var writing: Int?
    @ObservationIgnored fileprivate var typed = false
    init(key: String) { self.key = key }

    /// Typing is over: an empty text box goes.
    func written() {
        if let i = writing { book.drop(empty: i) }
        writing = nil; typed = false
    }
    func write(_ text: String) {
        guard let i = writing, book.marks.indices.contains(i) else { return }
        var m = book.marks[i]
        m.label = DesignFocus.clipped(text, bytes: m.tool == .text ? 2000 : 200)
        book.write(i, MarkText.fitted(m), first: !typed)
        typed = true
    }
    /// Larger or smaller letters.
    func letters(_ k: Float) {
        guard let i = book.selected, book.marks.indices.contains(i) else { return }
        var m = book.marks[i]
        m.letter *= k
        m.points[1][0] = m.points[0][0] + (m.points[1][0] - m.points[0][0]) * k
        book.set(i, MarkText.fitted(m))
    }
}

extension DesignMark.Tool {
    var icon: String {
        switch self {
        case .pen: "pencil.tip"
        case .arrow: "arrow.up.right"
        case .pin: "mappin"
        case .box: "rectangle"
        case .zone: "pentagon"
        case .text: "character.textbox"
        }
    }
    var title: String {
        switch self {
        case .pen: Tr.k("ios.pad.pen")
        case .arrow: Tr.k("gpui.redline.arrow")
        case .pin: Tr.k("menu.pin")
        case .box: Tr.k("ios.pad.box")
        case .zone: Tr.k("gpui.redline.keepout")
        case .text: Tr.k("viewer.mode.text")
        }
    }
}

private final class MarkElement: UIAccessibilityElement {
    var act: () -> Void = {}
    override func accessibilityActivate() -> Bool { act(); return true }
}

/// How the words of a text box stand. The letters have a size in mm, so the box is the same at every zoom.
enum MarkText {
    static let pad: CGFloat = 0.4 // of a letter's height
    static func attributes(_ size: CGFloat) -> [NSAttributedString.Key: Any] {
        let p = NSMutableParagraphStyle(); p.lineBreakMode = .byWordWrapping
        return [.font: UIFont.systemFont(ofSize: size, weight: .medium), .foregroundColor: UIColor.white, .paragraphStyle: p]
    }
    /// The box as high as its words need at its width.
    static func fitted(_ m: DesignMark) -> DesignMark {
        guard m.tool == .text, m.letter > 0, m.points.count == 2 else { return m }
        var m = m
        let em: CGFloat = 17, k = em / CGFloat(m.letter) // measured at one size, whatever the zoom
        let w = CGFloat(abs(m.points[1][0] - m.points[0][0])) * k - 2 * pad * em
        let text = (m.label.isEmpty ? " " : m.label) as NSString
        let h = text.boundingRect(with: CGSize(width: max(w, em), height: .greatestFiniteMagnitude), options: [.usesLineFragmentOrigin, .usesFontLeading], attributes: attributes(em), context: nil).height
        m.points[1][1] = m.points[0][1] + Float((ceil(h) + 2 * pad * em) / k)
        return m
    }
}

/// One finger on a mark or with a tool. It waits until the finger has moved, so a second finger still makes it a pinch, and a press still is one.
final class MarkTouches: UIGestureRecognizer {
    /// Whether this place is for the marks at all.
    var takes: (CGPoint) -> Bool = { _ in false }
    private(set) var start = CGPoint.zero
    private(set) var samples: [CGPoint] = []
    private(set) var tapped = false
    private weak var finger: UITouch?

    override func touchesBegan(_ touches: Set<UITouch>, with event: UIEvent) {
        if finger != nil || touches.count > 1 || (event.touches(for: self)?.count ?? 1) > 1 { state = state == .possible ? .failed : .cancelled; return }
        guard let t = touches.first else { return }
        start = t.location(in: view)
        guard takes(start) else { state = .failed; return }
        finger = t; samples = [start]; tapped = false
    }
    override func touchesMoved(_ touches: Set<UITouch>, with event: UIEvent) {
        guard let t = finger, touches.contains(t) else { return }
        let p = t.location(in: view)
        if state == .possible {
            guard hypot(p.x - start.x, p.y - start.y) >= MarkTouch.slop else { return }
            samples = [start] + (event.coalescedTouches(for: t) ?? [t]).map { $0.location(in: view) }
            state = .began
        } else {
            samples = (event.coalescedTouches(for: t) ?? [t]).map { $0.location(in: view) }
            state = .changed
        }
    }
    override func touchesEnded(_ touches: Set<UITouch>, with event: UIEvent) {
        guard let t = finger, touches.contains(t) else { return }
        samples = [t.location(in: view)]
        tapped = state == .possible
        state = .ended
    }
    override func touchesCancelled(_ touches: Set<UITouch>, with event: UIEvent) { state = state == .possible ? .failed : .cancelled }
    override func reset() { finger = nil; samples = [] }
}

/// The marks over the plot or the model, drawn through the same camera. It takes no touches itself: `MarkTouches` of the canvas does, and two fingers
/// stay the camera's. Only the small bar of the mark in hand is pressed.
final class DesignInk: UIView {
    weak var draft: DesignDraft?
    var tool: DesignMark.Tool?
    private var stroke: DesignMark?
    private var held: (grip: MarkGrip, from: DesignMark)?
    private let bar = UIStackView()
    private let barBack = UIVisualEffectView(effect: UIBlurEffect(style: .systemThickMaterial))
    private var canvas: PlotCanvas? { superview as? PlotCanvas }
    /// Something changed that the page shows (the mark in hand, a step back).
    private var book: MarkBook { get { draft?.book ?? MarkBook() } set { draft?.book = newValue } }

    init() {
        super.init(frame: .zero)
        isOpaque = false
        contentMode = .redraw
        accessibilityIdentifier = "design.ink"
        bar.axis = .horizontal
        barBack.clipsToBounds = true; barBack.layer.cornerRadius = 12
        barBack.contentView.addSubview(bar)
        barBack.isHidden = true
        addSubview(barBack)
    }
    required init?(coder: NSCoder) { fatalError() }
    /// The plot under it keeps every touch that is not on the bar.
    override func point(inside p: CGPoint, with event: UIEvent?) -> Bool { !barBack.isHidden && barBack.frame.contains(p) }

    private func lens(_ m: DesignMark) -> DesignViewport? { canvas?.lens(m.anchor) }

    /// Each mark by its kind and its words, where it stands; a double tap of VoiceOver takes it in hand, and the small bar follows.
    override var accessibilityElements: [Any]? {
        get {
            // kept: nobody else holds them
            while said.count < book.marks.count { said.append(MarkElement(accessibilityContainer: self)) }
            said.removeLast(said.count - book.marks.count)
            let seen = zip(said, book.marks).enumerated().compactMap { i, pair -> MarkElement? in
                let (e, m) = pair
                guard let v = lens(m) else { return nil }
                e.accessibilityLabel = m.label.isEmpty ? m.tool.title : m.tool.title + ": " + m.label
                e.accessibilityIdentifier = "design.mark.\(i)"
                e.accessibilityTraits = book.selected == i ? [.button, .selected] : .button
                e.accessibilityFrameInContainerSpace = MarkTouch.rect(m, v)
                e.act = { [weak self] in self?.book.selected = i; self?.redraw() }
                return e
            }
            return barBack.isHidden ? seen : seen + [barBack]
        }
        set {}
    }
    private var said: [MarkElement] = []

    // MARK: fingers

    /// Whether a finger here is the marks': anywhere with a tool, else only on the mark in hand.
    func takes(_ p: CGPoint) -> Bool {
        guard let draft else { return false }
        return draft.writing != nil || tool != nil || MarkTouch.grip(p, book.marks, selected: book.selected, only: true, lens) != nil
    }
    /// A tap while the finger moves the view or selects: a mark under it is taken in hand, and a tap beside them lets go.
    func tapped(at p: CGPoint) -> Bool {
        guard draft != nil else { return false }
        if draft?.writing != nil { draft?.written(); redraw(); return true }
        if let g = MarkTouch.grip(p, book.marks, selected: book.selected, lens) { take(g.mark); return true }
        guard book.selected != nil else { return false }
        book.selected = nil; redraw()
        return true
    }
    private func take(_ i: Int) {
        if book.selected == i, book.marks[i].tool == .text { edit() } else { book.selected = i; Haptics.impact(.light) }
        redraw()
    }

    @objc func touched(_ g: MarkTouches) {
        guard let canvas, draft != nil else { return }
        switch g.state {
        case .began:
            if draft?.writing != nil { return }
            if let grip = MarkTouch.grip(g.start, book.marks, selected: book.selected, only: true, lens) { held = (grip, book.marks[grip.mark]) }
            else if let tool, !book.full, let v = canvas.lens(canvas.place(under: g.start)) {
                book.selected = nil
                stroke = DesignMark(tool: tool, points: [v.mm(g.start)], anchor: canvas.place(under: g.start))
            }
            go(g)
        case .changed: go(g)
        case .ended:
            if g.tapped { tap(g.start) } else { go(g); finish() }
            held = nil; stroke = nil
        default:
            if let h = held { var b = book; b.drag(h.grip.mark, h.from); book = b }
            held = nil; stroke = nil
        }
        redraw()
    }
    private func go(_ g: MarkTouches) {
        guard let p = g.samples.last else { return }
        if let h = held, let v = lens(h.from) {
            let d = CGSize(width: p.x - g.start.x, height: p.y - g.start.y)
            var b = book; b.drag(h.grip.mark, MarkText.fitted(MarkTouch.dragged(h.from, h.grip, by: d, v))); book = b
        } else if var s = stroke, let v = lens(s) {
            switch s.tool {
            case .pin: s.points = [v.mm(p)]
            case .arrow, .box, .text: s.points = [s.points[0], v.mm(p)]
            case .zone, .pen:
                for q in g.samples {
                    let last = v.screen(s.points.last!)
                    if hypot(q.x - last.x, q.y - last.y) >= (s.tool == .zone ? 4 : 1.5), s.points.count < 1024 { s.points.append(v.mm(q)) }
                }
            }
            stroke = s
        }
    }
    private func finish() {
        guard let canvas else { return }
        if let h = held {
            var b = book; let now = b.marks[h.grip.mark]
            b.drag(h.grip.mark, h.from); b.set(h.grip.mark, canvas.settled(now)); book = b
        } else if var s = stroke, let v = lens(s) {
            if s.tool == .text {
                let r = MarkTouch.rect(s, v), w = max(r.width, 96)
                s.points = [v.mm(r.origin), v.mm(CGPoint(x: r.minX + w, y: r.minY + 30))]
                s.letter = MarkTouch.letters / (v.scale * 1000)
                s = MarkText.fitted(s)
            }
            guard let done = s.completed() else { return }
            add(canvas.settled(done))
        }
    }
    private func tap(_ p: CGPoint) {
        guard let canvas else { return }
        if draft?.writing != nil { draft?.written(); return }
        if let g = MarkTouch.grip(p, book.marks, selected: book.selected, lens) { take(g.mark); return }
        // with a mark in hand a tap beside it only lets go: no mark nobody meant
        if book.selected != nil { book.selected = nil; return }
        let at = canvas.place(under: p)
        guard let tool, !book.full, let v = canvas.lens(at) else { return }
        var m = MarkTouch.placed(tool, at: p, v); m.anchor = at
        add(canvas.settled(MarkText.fitted(m)))
    }
    private func add(_ m: DesignMark) {
        guard book.add(m) != nil else { return }
        Haptics.impact(.light)
        if m.tool == .text { edit() }
    }

    // MARK: the bar of the mark in hand

    /// The view got another size (the keyboard): what is being written stays in sight.
    func resized() {
        guard let i = draft?.writing, book.marks.indices.contains(i), let v = lens(book.marks[i]) else { return }
        canvas?.reveal(MarkTouch.rect(book.marks[i], v))
    }
    private func edit() {
        draft?.writing = book.selected
        guard let i = book.selected, let v = lens(book.marks[i]) else { return }
        canvas?.reveal(MarkTouch.rect(book.marks[i], v))
    }
    private func button(_ icon: String, _ label: String, _ id: String, _ act: @escaping () -> Void) -> UIButton {
        var c = UIButton.Configuration.plain()
        c.image = UIImage(systemName: icon, withConfiguration: UIImage.SymbolConfiguration(pointSize: 18, weight: .medium))
        c.contentInsets = .zero
        let b = UIButton(configuration: c, primaryAction: UIAction { [weak self] _ in act(); self?.redraw() })
        b.tintColor = id == "design.mark.delete" ? .systemRed : .label
        b.accessibilityLabel = label; b.accessibilityIdentifier = id
        b.widthAnchor.constraint(equalToConstant: 48).isActive = true
        b.heightAnchor.constraint(equalToConstant: 46).isActive = true
        return b
    }
    private var barKind: DesignMark.Tool?
    private func layoutBar() {
        guard let i = book.selected, book.marks.indices.contains(i), draft?.writing == nil, held == nil, stroke == nil, let v = lens(book.marks[i]) else {
            barBack.isHidden = true; return
        }
        let m = book.marks[i]
        if barKind != m.tool {
            barKind = m.tool
            bar.arrangedSubviews.forEach { $0.removeFromSuperview() }
            if m.tool == .text {
                bar.addArrangedSubview(button("character.cursor.ibeam", Tr.k("viewer.mark.edit"), "design.mark.edit") { [weak self] in self?.edit() })
                bar.addArrangedSubview(button("textformat.size.smaller", Tr.k("viewer.mark.smaller"), "design.mark.smaller") { [weak self] in self?.draft?.letters(1 / 1.2) })
                bar.addArrangedSubview(button("textformat.size.larger", Tr.k("viewer.mark.larger"), "design.mark.larger") { [weak self] in self?.draft?.letters(1.2) })
            }
            bar.addArrangedSubview(button("trash", Tr.k("common.delete"), "design.mark.delete") { [weak self] in
                guard let self, let i = self.book.selected else { return }
                var b = self.book; b.remove(i); self.book = b
            })
        }
        let size = CGSize(width: CGFloat(bar.arrangedSubviews.count) * 48, height: 46)
        let r = MarkTouch.rect(m, v), room = bounds.inset(by: canvas?.barRoom ?? .zero)
        let y = MarkTouch.barY(r, height: size.height, top: room.minY, bottom: room.maxY)
        let x = min(max(r.midX - size.width / 2, room.minX + 6), max(room.minX + 6, room.maxX - size.width - 6))
        barBack.frame = CGRect(origin: CGPoint(x: x, y: y), size: size)
        bar.frame = barBack.contentView.bounds
        barBack.isHidden = !r.intersects(bounds)
    }
    func redraw() { layoutBar(); setNeedsDisplay() }

    // MARK: drawing

    override func draw(_ rect: CGRect) { paint(hands: true) }

    /// `hands`: with the handles of the mark in hand (never in the picture that is sent).
    func paint(hands: Bool) {
        guard draft != nil else { return }
        var number = 0
        for (i, mark) in (book.marks + (stroke.map { [$0] } ?? [])).enumerated() {
            guard let v = lens(mark) else { continue }
            if mark.tool == .pin { number += 1 }
            draw(mark.tool == .zone ? mark.completed() ?? mark : mark, v, number: number)
            if hands, i == book.selected, draft?.writing == nil { drawHands(mark, v) }
        }
    }
    private func draw(_ mark: DesignMark, _ v: DesignViewport, number: Int) {
        let points = mark.points.map(v.screen)
        guard let a = points.first, let b = points.last else { return }
        let color = mark.tool == .zone ? UIColor.systemOrange : UIColor.systemRed
        let path = UIBezierPath()
        path.lineCapStyle = .round
        path.lineJoinStyle = .round
        path.move(to: a)
        switch mark.tool {
        case .pin:
            color.setFill()
            UIBezierPath(ovalIn: CGRect(x: a.x - 12, y: a.y - 12, width: 24, height: 24)).fill()
            let attrs: [NSAttributedString.Key: Any] = [.foregroundColor: UIColor.white, .font: UIFont.boldSystemFont(ofSize: 13)]
            let n = String(number) as NSString
            n.draw(at: CGPoint(x: a.x - n.size(withAttributes: attrs).width / 2, y: a.y - 8), withAttributes: attrs)
            return
        case .text:
            let size = CGFloat(mark.letter * v.scale * 1000), box = MarkTouch.rect(mark, v)
            let back = UIBezierPath(roundedRect: box, cornerRadius: min(6, size * 0.3))
            UIColor(red: 0.06, green: 0.09, blue: 0.13, alpha: 0.9).setFill(); back.fill()
            color.setStroke(); back.lineWidth = 1.5; back.stroke()
            guard size >= 2, size < 2000 else { return }
            (mark.label as NSString).draw(with: box.insetBy(dx: MarkText.pad * size, dy: MarkText.pad * size).insetBy(dx: -0.5, dy: -0.5),
                                          options: [.usesLineFragmentOrigin, .usesFontLeading], attributes: MarkText.attributes(size), context: nil)
            return
        case .arrow:
            path.addLine(to: b)
            let angle = atan2(b.y - a.y, b.x - a.x)
            for delta in [-0.48, 0.48] as [CGFloat] {
                path.move(to: b)
                path.addLine(to: CGPoint(x: b.x - 14 * cos(angle + delta), y: b.y - 14 * sin(angle + delta)))
            }
        case .box:
            path.append(UIBezierPath(rect: MarkTouch.rect(mark, v)))
        case .zone, .pen:
            if points.count == 1 { path.addLine(to: a) }
            for p in points.dropFirst() { path.addLine(to: p) }
            if mark.tool == .zone { path.close(); color.withAlphaComponent(0.19).setFill(); path.fill() }
        }
        // a light edge, so a red line is seen on red copper and on a dark board
        UIColor.white.withAlphaComponent(0.75).setStroke(); path.lineWidth = 5; path.stroke()
        color.setStroke(); path.lineWidth = 2.8; path.stroke()
    }
    private func drawHands(_ m: DesignMark, _ v: DesignViewport) {
        let accent = UIColor(BackplaneDesign.accent).resolvedColor(with: traitCollection)
        accent.setStroke()
        if m.tool != .arrow {
            let frame = UIBezierPath(rect: MarkTouch.rect(m, v).insetBy(dx: m.tool == .pin ? -16 : -5, dy: m.tool == .pin ? -16 : -5))
            frame.setLineDash([5, 4], count: 2, phase: 0); frame.lineWidth = 1.5; frame.stroke()
        }
        for h in MarkTouch.handles(m, v) {
            let dot = UIBezierPath(ovalIn: CGRect(x: h.x - 9, y: h.y - 9, width: 18, height: 18))
            UIColor.white.setFill(); dot.fill(); dot.lineWidth = 3; dot.stroke()
        }
    }
}
