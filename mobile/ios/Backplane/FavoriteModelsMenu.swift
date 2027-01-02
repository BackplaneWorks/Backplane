import SwiftUI
import UIKit

// The composer's model: a tap opens the full picker; held, the favorite models come up beside it, and the same finger slides onto one and lets go.
// Everything after the press is UIKit: the menu lies on the window, over the keyboard's room and clear of the composer, so the composer's own view type
// stays as it is (a deep one overflowed a phone's 1 MB main stack), and a long press that has begun keeps its touch from every scroll view.

/// The model's chip or mark with its presses. `drawn` is what it looks like; the press area is 44 pt without taking the room for it.
struct FavoriteModelsChip: View {
    let client: DataClient
    let thread: String
    let drawn: AnyView
    var square = false
    let full: () -> Void
    /// What the hub said when it refused the model; "" when a switch begins.
    let said: (String) -> Void
    /// Where it is drawn, on the thread's page: the full picker stands there where there is room.
    let at: (CGRect) -> Void
    @State private var pressed = false
    @State private var asked = 0
    var body: some View {
        drawn.opacity(pressed ? 0.6 : 1)
            .onGeometryChange(for: CGRect.self) { $0.frame(in: .named(ModelPicker.space)) } action: { at($0) }
            .frame(minWidth: square ? 44 : nil, minHeight: 44)
            .overlay(FavoriteHold(client: client, thread: thread, asked: asked, pressed: $pressed, full: full, said: said).accessibilityHidden(true))
            .padding(.vertical, -max(0, 44 - ComposerShape.item) / 2).padding(.horizontal, square ? -max(0, 44 - ComposerShape.item) / 2 : 0)
            .accessibilityElement(children: .combine).accessibilityAddTraits(.isButton)
            .accessibilityAction { full() }
            .accessibilityAction(named: Tr.k("gpui.picker.favorites")) { asked += 1 }
            .accessibilityIdentifier("data.thread.model")
    }
}

private struct FavoriteHold: UIViewRepresentable {
    let client: DataClient
    let thread: String
    let asked: Int
    @Binding var pressed: Bool
    let full: () -> Void
    let said: (String) -> Void

    func makeCoordinator() -> FavoriteHolder { FavoriteHolder(client: client, asked: asked) }
    func makeUIView(context: Context) -> FavoritePressView {
        let v = FavoritePressView(), c = context.coordinator
        c.chip = v
        v.down = { [weak c] on in c?.pressed?(on); if on { c?.load() } }
        v.addGestureRecognizer(UITapGestureRecognizer(target: c, action: #selector(FavoriteHolder.tapped)))
        let hold = UILongPressGestureRecognizer(target: c, action: #selector(FavoriteHolder.held))
        hold.minimumPressDuration = 0.35
        v.addGestureRecognizer(hold)
        return v
    }
    func updateUIView(_ v: FavoritePressView, context: Context) {
        let c = context.coordinator
        if c.thread != thread { c.close(); c.thread = thread }
        c.full = full; c.said = said
        c.pressed = { [pressed = $pressed] on in if pressed.wrappedValue != on { pressed.wrappedValue = on } }
        if c.asked != asked { c.asked = asked; DispatchQueue.main.async { c.load(); c.open(from: nil) } }
    }
    static func dismantleUIView(_ v: FavoritePressView, coordinator: FavoriteHolder) { coordinator.close() }
}

final class FavoritePressView: UIView {
    var down: ((Bool) -> Void)?
    override func touchesBegan(_ t: Set<UITouch>, with e: UIEvent?) { super.touchesBegan(t, with: e); down?(true) }
    override func touchesEnded(_ t: Set<UITouch>, with e: UIEvent?) { super.touchesEnded(t, with: e); down?(false) }
    override func touchesCancelled(_ t: Set<UITouch>, with e: UIEvent?) { super.touchesCancelled(t, with: e); down?(false) }
}

/// One chip's presses, and the menu while it is up.
@MainActor final class FavoriteHolder: NSObject {
    private let client: DataClient
    var thread = ""
    var asked: Int
    var full: () -> Void = {}, said: (String) -> Void = { _ in }
    var pressed: ((Bool) -> Void)?
    weak var chip: UIView?
    private var menu: FavoriteMenu?
    private var loading: Task<Void, Never>?
    /// Why the last listing failed; with none before it there is nothing to show but that.
    private var lost: String?
    private let tick = UISelectionFeedbackGenerator()

    init(client: DataClient, asked: Int) { self.client = client; self.asked = asked }

    /// Asked as the finger comes down, so the list is there when the hold is long enough. What was listed last is shown until then.
    func load() {
        loading?.cancel()
        let id = thread
        lost = nil
        loading = Task { [weak self] in
            do { try await self?.client.loadFavorites(id) } catch {
                guard !Task.isCancelled, let self, id == self.thread else { return }
                self.lost = error.localizedDescription
                if self.menu != nil, self.client.favoriteRows(id) == nil { self.close(); self.said(error.localizedDescription) }
                return
            }
            guard !Task.isCancelled, let self, id == self.thread else { return }
            self.menu?.heard(self.client.favoriteRows(id))
        }
    }
    @objc func tapped() { full() }
    @objc func held(_ g: UILongPressGestureRecognizer) {
        switch g.state {
        case .began:
            Haptics.impact(.medium); tick.prepare()
            open(from: g.location(in: nil))
        case .changed: menu?.slide(to: g.location(in: nil))
        case .ended: menu?.letGo(at: g.location(in: nil))
        case .cancelled, .failed: close()
        default: break
        }
    }
    /// `from`: where the finger is, which goes on to choose; none when it was asked for by name (VoiceOver), and then it waits for a tap.
    func open(from: CGPoint?) {
        close()
        guard let chip, let window = chip.window else { return }
        let rows = client.favoriteRows(thread)
        if rows == nil, let lost { said(lost); return }
        let m = FavoriteMenu(chip: chip, rows: rows, finger: from)
        m.ticked = { [weak self] in
            guard let self, Haptics.on else { return }
            self.tick.selectionChanged(); self.tick.prepare()
        }
        m.closed = { [weak self, weak m] in if self?.menu === m { self?.menu = nil } }
        m.full = { [weak self] in self?.full() }
        m.picked = { [weak self] row in self?.pick(row) }
        menu = m
        m.show(in: window)
    }
    func close() { menu?.close(); menu = nil }
    private func pick(_ row: FavoriteRow) {
        guard !row.on else { return }
        let id = thread, client = client, said = said
        said("")
        Task { do { try await client.switchModel(id, provider: row.provider, model: row.model) } catch { said(error.localizedDescription) } }
    }
}

/// The menu on the window: a small card of rows at the chip. A finger that is down already drives it (`slide`, `letGo`); left open, its rows are buttons.
final class FavoriteMenu: UIView {
    var ticked: () -> Void = {}, closed: () -> Void = {}, full: () -> Void = {}
    var picked: (FavoriteRow) -> Void = { _ in }

    private weak var chip: UIView?
    private let anchor: CGRect
    private var rows: [FavoriteRow]?
    private var place: FavoritePlace
    private var touch: FavoriteTouch?
    private var at: CGPoint = .zero
    private let card = UIView(), scroll = UIScrollView()
    private var lines: [FavoriteLine] = []
    private let rowHeight: CGFloat
    private var link: CADisplayLink?
    private var speed: CGFloat = 0
    private var up = true
    private var keyboard: NSObjectProtocol?

    init(chip: UIView, rows: [FavoriteRow]?, finger: CGPoint?) {
        self.chip = chip; self.rows = rows
        let window = chip.window!
        let size = min(chip.traitCollection.preferredContentSizeCategory, .accessibilityMedium)
        let traits = UITraitCollection(preferredContentSizeCategory: size)
        rowHeight = max(44, (UIFontMetrics(forTextStyle: .footnote).scaledValue(for: 31, compatibleWith: traits) + 10).rounded())
        anchor = chip.convert(chip.bounds, to: window)
        place = FavoritePlace(box: window.bounds.inset(by: window.safeAreaInsets), anchor: anchor, rows: rows?.count ?? 1, row: rowHeight)
        super.init(frame: window.bounds)
        touch = finger.map { FavoriteTouch(from: $0) }; at = finger ?? .zero
        overrideUserInterfaceStyle = chip.traitCollection.userInterfaceStyle
        traitOverrides.preferredContentSizeCategory = size
        autoresizingMask = [.flexibleWidth, .flexibleHeight]
        accessibilityViewIsModal = true
        accessibilityIdentifier = "data.favorites"
        card.layer.shadowColor = UIColor.black.cgColor; card.layer.shadowOpacity = 0.28; card.layer.shadowRadius = 18; card.layer.shadowOffset = CGSize(width: 0, height: 6)
        scroll.layer.cornerRadius = DRadius.card; scroll.layer.cornerCurve = .continuous; scroll.clipsToBounds = true
        scroll.layer.borderWidth = 1
        scroll.backgroundColor = UIColor(BackplaneDesign.panel)
        scroll.contentInsetAdjustmentBehavior = .never; scroll.alwaysBounceVertical = false; scroll.delaysContentTouches = false
        card.addSubview(scroll); addSubview(card)
        fill()
    }
    required init?(coder: NSCoder) { nil }

    private var kind: FavoriteTouch.Lines { rows.map { $0.isEmpty ? .none : .rows($0.map(\.ok)) } ?? .loading }

    private func fill() {
        lines.forEach { $0.removeFromSuperview() }
        card.frame = place.frame; scroll.frame = card.bounds
        card.layer.shadowPath = UIBezierPath(roundedRect: card.bounds, cornerRadius: DRadius.card).cgPath
        let contents: [FavoriteLine.Words] = rows.map { $0.isEmpty ? [.none] : $0.map { .row($0) } } ?? [.loading]
        lines = contents.enumerated().map { i, words in
            let l = FavoriteLine(words: words, height: rowHeight)
            l.frame = CGRect(x: 0, y: FavoritePlace.pad + CGFloat(place.slot(i)) * rowHeight, width: place.frame.width, height: rowHeight)
            l.addAction(UIAction { [weak self] _ in self?.press(i) }, for: .touchUpInside)
            scroll.addSubview(l)
            return l
        }
        scroll.contentSize = CGSize(width: place.frame.width, height: CGFloat(place.rows) * rowHeight + 2 * FavoritePlace.pad)
        scroll.contentOffset.y = place.start
        scroll.isScrollEnabled = place.scroll > 0
        accessibilityElements = lines
    }

    func show(in window: UIWindow) {
        scroll.layer.borderColor = UIColor(BackplaneDesign.line).resolvedColor(with: chip?.traitCollection ?? traitCollection).cgColor
        window.addSubview(self)
        // a keyboard that comes or goes moves the chip away from under it
        keyboard = NotificationCenter.default.addObserver(forName: UIResponder.keyboardWillChangeFrameNotification, object: nil, queue: .main) { [weak self] n in
            let from = n.userInfo?[UIResponder.keyboardFrameBeginUserInfoKey] as? CGRect, to = n.userInfo?[UIResponder.keyboardFrameEndUserInfoKey] as? CGRect
            MainActor.assumeIsolated { if from != to { self?.close() } }
        }
        if touch == nil { UIAccessibility.post(notification: .screenChanged, argument: lines.first) }
        card.alpha = 0
        let still = UIAccessibility.isReduceMotionEnabled
        if !still {
            // it grows out of the chip
            let dx = min(max(anchor.midX, place.frame.minX), place.frame.maxX) - place.frame.midX, dy = (place.above ? 1 : -1) * place.frame.height / 2
            card.transform = CGAffineTransform(translationX: dx * 0.1, y: dy * 0.1).scaledBy(x: 0.9, y: 0.9)
        }
        UIView.animate(withDuration: still ? 0.1 : 0.16, delay: 0, options: [.curveEaseOut, .allowUserInteraction]) { self.card.alpha = 1; self.card.transform = .identity }
    }

    func close() {
        guard up else { return }
        up = false
        link?.invalidate(); link = nil
        if let keyboard { NotificationCenter.default.removeObserver(keyboard) }
        isUserInteractionEnabled = false; accessibilityElementsHidden = true
        UIView.animate(withDuration: 0.1, animations: { self.card.alpha = 0 }, completion: { _ in self.removeFromSuperview() })
        if touch == nil { UIAccessibility.post(notification: .screenChanged, argument: chip?.superview) }
        closed()
    }

    /// The hub's list. Rows on show never change places (a finger may be on its way to one): only their state does; another list shows the next time.
    func heard(_ now: [FavoriteRow]?) {
        guard up, let now, now != rows else { return }
        if let rows, rows.map(\.key) != now.map(\.key) { return }
        let first = rows == nil
        rows = now
        if first {
            place = FavoritePlace(box: bounds.inset(by: window?.safeAreaInsets ?? .zero), anchor: anchor, rows: now.count, row: rowHeight)
            fill()
            if touch == nil { UIAccessibility.post(notification: .layoutChanged, argument: lines.first) }
        } else { for (l, r) in zip(lines, now) { l.words = .row(r) } }
    }

    func slide(to p: CGPoint) {
        guard up, touch != nil else { return }
        at = p
        follow()
        speed = touch?.moved == true ? place.scrolls(at: p, offset: scroll.contentOffset.y) : 0
        if speed == 0 { link?.invalidate(); link = nil }
        else if link == nil { let l = CADisplayLink(target: self, selector: #selector(run)); l.add(to: .main, forMode: .common); link = l }
    }
    private func follow() {
        let moved = touch?.move(at, place, kind, offset: scroll.contentOffset.y) == true
        for (i, l) in lines.enumerated() { l.lit = touch?.hover == i }
        if moved { ticked() }
    }
    @objc private func run(_ l: CADisplayLink) {
        let y = min(max(scroll.contentOffset.y + speed * CGFloat(l.targetTimestamp - l.timestamp), 0), place.scroll)
        scroll.contentOffset.y = y
        follow()
        if place.scrolls(at: at, offset: y) == 0 { l.invalidate(); link = nil }
    }
    func letGo(at p: CGPoint) {
        guard up, let t = touch else { return }
        if p != at { slide(to: p) }
        link?.invalidate(); link = nil
        switch (touch ?? t).end(kind) {
        case .pick(let i): press(i)
        case .full: press(0)
        case .cancel: close()
        case .stay: touch = nil; lines.forEach { $0.lit = false }
        }
    }
    private func press(_ i: Int) {
        guard up else { return }
        switch kind {
        case .loading: return
        case .none: close(); full()
        case .rows(let ok):
            guard ok.indices.contains(i), ok[i], let row = rows?[i] else { return }
            close(); picked(row)
        }
    }

    override func touchesBegan(_ t: Set<UITouch>, with e: UIEvent?) { if touch == nil, t.contains(where: { !place.frame.contains($0.location(in: self)) }) { close() } } // left open: a touch beside it puts it away
    override func accessibilityPerformEscape() -> Bool { close(); return true }
    override func layoutSubviews() {
        super.layoutSubviews()
        if let w = window, w.bounds.size != lastSize { if lastSize != .zero { close() }; lastSize = w.bounds.size } // folded, unfolded or turned
    }
    private var lastSize = CGSize.zero
}

final class FavoriteLine: UIControl {
    enum Words: Equatable { case loading, none, row(FavoriteRow) }
    var words: Words { didSet { if words != oldValue { draw() } } }
    var lit = false { didSet { if lit != oldValue { tint() } } }
    override var isHighlighted: Bool { didSet { if isHighlighted != oldValue { tint() } } }
    private let height: CGFloat
    private var content: (UIView & UIContentView)?

    init(words: Words, height: CGFloat) {
        self.words = words; self.height = height
        super.init(frame: .zero)
        isAccessibilityElement = true
        draw()
    }
    required init?(coder: NSCoder) { nil }

    private func draw() {
        let config = UIHostingConfiguration { FavoriteLineView(words: words, height: height) }.margins(.all, 0)
        if let content { content.configuration = config } else {
            let v = config.makeContentView()
            v.isUserInteractionEnabled = false; v.backgroundColor = .clear
            v.frame = bounds; v.autoresizingMask = [.flexibleWidth, .flexibleHeight]
            addSubview(v); content = v
        }
        accessibilityTraits = .button
        switch words {
        case .loading: accessibilityLabel = Tr.t("Loading…"); accessibilityIdentifier = "data.fav.loading"; isEnabled = false
        case .none: accessibilityLabel = Tr.k("model.favorites.none"); accessibilityIdentifier = "data.fav.none"; isEnabled = true
        case .row(let r):
            accessibilityLabel = streamed([r.provider, r.name, Tr.t(r.sub)].filter { !$0.isEmpty }.joined(separator: ", "))
            accessibilityIdentifier = "data.fav." + r.key
            isEnabled = r.ok
            if r.on { accessibilityTraits.insert(.selected) }
            if !r.ok { accessibilityTraits.insert(.notEnabled) }
        }
    }
    private func tint() { backgroundColor = lit || isHighlighted ? UIColor(BackplaneDesign.accent).withAlphaComponent(0.18) : .clear }
}

private struct FavoriteLineView: View {
    let words: FavoriteLine.Words
    let height: CGFloat
    var body: some View {
        HStack(spacing: 10) {
            switch words {
            case .loading: Text(Tr.t("Loading…")).dui(13).foregroundStyle(BackplaneDesign.faint)
            case .none:
                Image(systemName: "star").font(.system(size: 14)).foregroundStyle(BackplaneDesign.dim)
                Text(Tr.k("model.favorites.none")).dui(13).foregroundStyle(BackplaneDesign.text).lineLimit(2).minimumScaleFactor(0.8)
            case .row(let r):
                ProviderMark(provider: r.provider, size: 18).frame(width: 20).opacity(r.ok ? 1 : 0.45)
                VStack(alignment: .leading, spacing: 1) {
                    Text(streamed(r.name)).dui(15, weight: r.on ? .semibold : .regular).foregroundStyle(r.ok ? BackplaneDesign.text : BackplaneDesign.faint)
                    if !r.sub.isEmpty { Text(streamed(Tr.t(r.sub))).dui(11).foregroundStyle(BackplaneDesign.faint) }
                }.lineLimit(1).truncationMode(.tail)
            }
            Spacer(minLength: 4)
            if case .row(let r) = words, r.on { Image(systemName: "checkmark").font(.system(size: 14, weight: .semibold)).foregroundStyle(BackplaneDesign.accent) }
        }
        .padding(.horizontal, 12).frame(height: height)
    }
}
