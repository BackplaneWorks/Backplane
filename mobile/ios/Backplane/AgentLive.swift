import Observation
import SwiftUI
import UIKit
import simd

// An agent at work on the design on show, and what a person boxed for one: the store of the hub's steps, the outlines over the plot, the status pill,
// the thread's banner and the selection's chip. The rules are in BoxSelect.swift.

// MARK: the steps

@MainActor @Observable final class AgentLive {
    private(set) var steps: [AgentActivity] = []
    @ObservationIgnored private var held = AgentActivities()
    @ObservationIgnored private var ending: Task<Void, Never>?
    private var now: TimeInterval { ProcessInfo.processInfo.systemUptime }

    /// `{"k":"viewer.agent_activity","thread":…,"activity":{…}}`
    func receive(_ o: [String: Any]) {
        guard let raw = o["activity"] as? [String: Any], let step = AgentActivity(raw, thread: o["thread"] as? String ?? "") else { return }
        held.put(step, now: now)
        settle()
    }
    func clear() { held.clear(); settle() }
    private func settle() {
        held.prune(now: now)
        let next = held.all
        if next != steps { steps = next }
        ending?.cancel(); ending = nil
        guard let until = held.next else { return }
        let wait = max(until - now, 0.05)
        ending = Task { [weak self] in
            try? await Task.sleep(for: .seconds(wait))
            if !Task.isCancelled { self?.settle() }
        }
    }
    #if DEBUG
    /// BACKPLANE_LIVE, for a check without a hub: steps as the hub sends them (a JSON list of activities), one every three seconds, over and over
    @ObservationIgnored private var acted = false
    func act(thread: String) {
        guard !acted, let raw = ProcessInfo.processInfo.environment["BACKPLANE_LIVE"],
              let all = (try? JSONSerialization.jsonObject(with: Data(raw.utf8))) as? [[String: Any]], !all.isEmpty else { return }
        acted = true
        Task { [weak self] in
            for n in 0..<200 {
                var step = all[n % all.count]
                step["updated_at"] = Int(Date().timeIntervalSince1970 * 1000)
                self?.receive(["thread": thread, "activity": step])
                try? await Task.sleep(for: .seconds(3))
            }
        }
    }
    #endif
}

/// What one step touches, as the plot on show has it.
struct LiveMark: Equatable {
    var id: String
    /// The pieces of each part (`[chunk, info]` of the frame of `at`), and those of the nets.
    var parts: [[[Int]]] = [], nets: [[Int]] = []
    var at: Date?
    /// x0 y0 x1 y1 in µm, as the hub says it; nil when the step has no place.
    var box: SIMD4<Float>?
}

// MARK: over the plot

/// The marquee and the outlines: layers of their own over the Metal view, so a pulse costs the plot no frame. It takes no touches.
final class PlotOverlay: UIView {
    enum Outline { case part, whole }
    private let casing = CAShapeLayer(), marquee = CAShapeLayer(), picked = CAShapeLayer()
    private let halo = CAShapeLayer(), part = CAShapeLayer(), whole = CAShapeLayer()

    init() {
        super.init(frame: .zero)
        isUserInteractionEnabled = false
        isAccessibilityElement = false
        for l in [halo, whole, part, picked, casing, marquee] {
            l.fillColor = nil; l.lineJoin = .round
            layer.addSublayer(l)
        }
        halo.lineWidth = 7; part.lineWidth = 1.5; whole.lineWidth = 1.5; whole.lineDashPattern = [6, 5]
        picked.lineWidth = 1.5; casing.lineWidth = 3.5; marquee.lineWidth = 1.5
    }
    required init?(coder: NSCoder) { fatalError() }

    /// Paths in this view's points; nil takes one away.
    func show(marquee m: CGRect?, picked p: UIBezierPath?, parts: UIBezierPath?, whole w: UIBezierPath?) {
        CATransaction.begin(); CATransaction.setDisableActions(true)
        let accent = UIColor(BackplaneDesign.accent).resolvedColor(with: traitCollection)
        let ground = UIColor(BackplaneDesign.background).resolvedColor(with: traitCollection)
        for l in [marquee, part, whole] { l.strokeColor = accent.cgColor }
        halo.strokeColor = accent.withAlphaComponent(0.28).cgColor
        casing.strokeColor = ground.withAlphaComponent(0.7).cgColor
        marquee.fillColor = accent.withAlphaComponent(0.1).cgColor
        picked.strokeColor = UIColor(BackplaneDesign.warn).resolvedColor(with: traitCollection).cgColor
        let box = m.map { UIBezierPath(rect: $0).cgPath }
        casing.path = box; marquee.path = box
        picked.path = p?.cgPath
        part.path = parts?.cgPath; halo.path = parts?.cgPath
        whole.path = w?.cgPath
        CATransaction.commit()
        pulse(halo, parts != nil); pulse(whole, w != nil)
    }
    private func pulse(_ l: CALayer, _ on: Bool) {
        guard on, !UIAccessibility.isReduceMotionEnabled else { l.removeAnimation(forKey: "pulse"); return }
        guard l.animation(forKey: "pulse") == nil else { return }
        let a = CABasicAnimation(keyPath: "opacity")
        a.fromValue = 1; a.toValue = 0.35; a.duration = 0.9; a.autoreverses = true; a.repeatCount = .infinity
        a.timingFunction = CAMediaTimingFunction(name: .easeInEaseOut)
        a.isRemovedOnCompletion = false // the app going away and back does not stop it
        l.add(a, forKey: "pulse")
    }
}

/// A pan of one finger only: a second one before it began is a pan or a pinch of what is under it.
private final class OneFingerPan: UIPanGestureRecognizer {
    override func touchesBegan(_ touches: Set<UITouch>, with event: UIEvent) {
        super.touchesBegan(touches, with: event)
        if state == .possible, numberOfTouches > 1 || (event.touches(for: self)?.count ?? 0) > 1 { state = .failed }
    }
}

/// A one-finger drag as a marquee over any view (the SolidCraft page has no plot of ours under it). Two fingers stay the view's own.
final class MarqueeDrag: NSObject, UIGestureRecognizerDelegate {
    private(set) var pan: UIPanGestureRecognizer!
    private weak var view: UIView?
    private var from = CGPoint.zero
    var moved: (CGRect?) -> Void = { _ in }
    var done: (CGRect) -> Void = { _ in }
    var began: () -> Void = {}

    init(on view: UIView) {
        super.init()
        self.view = view
        pan = OneFingerPan(target: self, action: #selector(dragged(_:)))
        pan.maximumNumberOfTouches = 1
        pan.isEnabled = false
        pan.delegate = self
        view.addGestureRecognizer(pan)
    }
    /// A second finger came down: it is a pan or a pinch after all.
    func cancel() {
        guard pan.state == .began || pan.state == .changed else { return }
        pan.isEnabled = false; pan.isEnabled = true
    }
    @objc private func dragged(_ g: UIPanGestureRecognizer) {
        guard let view else { return }
        let p = g.location(in: view)
        switch g.state {
        case .began:
            let t = g.translation(in: view) // where the finger went down, not where the drag was recognised
            from = CGPoint(x: p.x - t.x, y: p.y - t.y)
            began()
            moved(CGRect(x: min(from.x, p.x), y: min(from.y, p.y), width: abs(p.x - from.x), height: abs(p.y - from.y)))
        case .changed:
            moved(CGRect(x: min(from.x, p.x), y: min(from.y, p.y), width: abs(p.x - from.x), height: abs(p.y - from.y)))
        case .ended:
            if let r = ModelView.dragged(from, p, in: view.bounds.size) { moved(r); done(r) } else { moved(nil) }
        default: moved(nil)
        }
    }
    func gestureRecognizer(_ g: UIGestureRecognizer, shouldReceive touch: UITouch) -> Bool { !(touch.view is UIControl) }
    func gestureRecognizer(_ g: UIGestureRecognizer, shouldRecognizeSimultaneouslyWith other: UIGestureRecognizer) -> Bool { inside(other) }
    /// The view's own recognizers, and those of what is in it (a web page's touches are its content view's).
    private func inside(_ other: UIGestureRecognizer) -> Bool { view.map { v in other.view?.isDescendant(of: v) == true } ?? false }
    /// The page under a pane never scrolls or goes back while a box is drawn.
    func gestureRecognizer(_ g: UIGestureRecognizer, shouldBeRequiredToFailBy other: UIGestureRecognizer) -> Bool { other.view !== view }
}

// MARK: the pill

/// What an agent is doing, over the viewer's corner: `Editing · Moving U3 (24.50, 18.20 mm)`. `go`: the step is on another page or file, and a press opens it.
struct AgentPill: View {
    let steps: [AgentActivity]
    @Binding var follow: FollowState
    /// Nothing here to follow (a step on another page).
    var follows = true
    var go: ((AgentActivity) -> Void)?
    var body: some View {
        if let a = steps.first {
            HStack(spacing: 6) {
                Group {
                    if let go { Button { go(a) } label: { what(a, away: true) }.buttonStyle(.plain).accessibilityHint(Tr.k("viewer.live.open")) }
                    else { what(a, away: false) }
                }
                .background(BackplaneDesign.panel.opacity(0.94), in: RoundedRectangle(cornerRadius: DRadius.control))
                .overlay(RoundedRectangle(cornerRadius: DRadius.control).strokeBorder(BackplaneDesign.accent.opacity(0.55), lineWidth: 1))
                .accessibilityElement(children: .combine).accessibilityIdentifier("viewer.live.pill")
                if follows { control }
            }
            .dChromeCap()
            .transition(.opacity)
        }
    }
    private func what(_ a: AgentActivity, away: Bool) -> some View {
        HStack(spacing: 7) {
            LiveDot()
            Text(verbatim: streamed(AgentPill.words(a))).dmono(12, bold: true).foregroundStyle(BackplaneDesign.text).lineLimit(1).truncationMode(.middle)
            if steps.count > 1 { Text(verbatim: "+\(steps.count - 1)").dmono(11).foregroundStyle(BackplaneDesign.dim).fixedSize() }
            if away { Image(systemName: "arrow.right").font(.system(size: 11, weight: .bold)).foregroundStyle(BackplaneDesign.accent) }
        }
        .padding(.horizontal, 10).frame(minHeight: 36).contentShape(Rectangle())
    }
    @ViewBuilder private var control: some View {
        if follow.paused {
            Button { follow.recenter(); Haptics.impact(.light) } label: {
                Label(Tr.k("viewer.live.recenter"), systemImage: "scope").dui(12, weight: .semibold).foregroundStyle(BackplaneDesign.onAccent).lineLimit(1).fixedSize()
                    .padding(.horizontal, 10).frame(minHeight: 36)
                    .background(BackplaneDesign.accent, in: RoundedRectangle(cornerRadius: DRadius.control)).dTapArea(height: 36)
            }.buttonStyle(.plain).accessibilityIdentifier("viewer.live.recenter")
        } else {
            Button { follow.toggle(); UserDefaults.standard.set(follow.on, forKey: AgentPill.followKey) } label: {
                Image(systemName: follow.on ? "location.viewfinder" : "viewfinder").font(.system(size: 15, weight: .medium))
                    .foregroundStyle(follow.on ? BackplaneDesign.accent : BackplaneDesign.dim)
                    .frame(width: 40, height: 36)
                    .background(BackplaneDesign.panel.opacity(0.94), in: RoundedRectangle(cornerRadius: DRadius.control))
                    .overlay(RoundedRectangle(cornerRadius: DRadius.control).strokeBorder(BackplaneDesign.line, lineWidth: 1)).dTapArea(height: 36)
            }.buttonStyle(.plain).accessibilityLabel(Tr.k("viewer.live.follow")).accessibilityAddTraits(follow.on ? .isSelected : []).accessibilityIdentifier("viewer.live.follow")
        }
    }
    static let followKey = "viewer.autofollow"
    static var followStart: FollowState { FollowState(on: UserDefaults.standard.object(forKey: followKey) as? Bool ?? true) }

    static func words(_ a: AgentActivity) -> String {
        // the hub's line opens with its verb in English: the catalog says it in the app's language
        let parts = a.summary.split(separator: " ", maxSplits: 1).map(String.init)
        let verb = parts.first.flatMap { AgentActivity.verbs[$0] }.map { Tr.k($0) } ?? parts.first ?? Tr.k(a.phaseKey)
        let rest = parts.isEmpty ? (a.refs + a.nets + a.bodies).prefix(4).joined(separator: ", ") : parts.dropFirst().joined()
        let what = [verb, rest].filter { !$0.isEmpty }.joined(separator: " ")
        if a.kind == "mech" { return "SolidCraft · " + what }
        return a.phase == "move" || a.phase == "route" ? Tr.k("viewer.live.edit") + " · " + what : what
    }
}

/// A small steady square that breathes while an agent works.
private struct LiveDot: View {
    @Environment(\.accessibilityReduceMotion) private var still
    @State private var dim = false
    var body: some View {
        RoundedRectangle(cornerRadius: 1.5).fill(BackplaneDesign.accent).frame(width: 8, height: 8).opacity(dim ? 0.35 : 1)
            .onAppear { if !still { withAnimation(.easeInOut(duration: 0.9).repeatForever(autoreverses: true)) { dim = true } } }
            .accessibilityHidden(true)
    }
}

/// Over the conversation while its agent edits a design and the viewer is not beside it: what it does now, and one press to see it.
struct AgentLiveBanner: View {
    let step: AgentActivity
    let open: () -> Void
    var body: some View {
        Button(action: open) {
            VStack(spacing: 0) {
                HStack(spacing: 8) {
                    LiveDot()
                    Text(verbatim: streamed(AgentPill.words(step))).dmono(12, bold: true).foregroundStyle(BackplaneDesign.text).lineLimit(1).truncationMode(.middle)
                    Spacer(minLength: 6)
                    Text(Tr.k("viewer.live.watch")).dui(12, weight: .semibold).foregroundStyle(BackplaneDesign.accent).lineLimit(1).fixedSize()
                    Image(systemName: "chevron.right").font(.system(size: 10, weight: .bold)).foregroundStyle(BackplaneDesign.accent)
                }
                .padding(.horizontal, 12).frame(minHeight: 44).background(BackplaneDesign.panel).contentShape(Rectangle())
                DLine()
            }
        }
        .buttonStyle(.plain).dChromeCap()
        .accessibilityElement(children: .combine).accessibilityAddTraits(.isButton).accessibilityIdentifier("thread.live")
        .transition(.opacity)
    }
}

// MARK: the selection in the composer

extension DataClient {
    /// The box select needs a composer to go to: not on a project's own viewer page.
    func boxSelects(_ thread: DThread) -> Bool { has("boxSelect") && !thread.id.hasPrefix("project-home-") && threads.contains { $0.id == thread.id } }

    /// Into the thread's composer, its picture among the message's pictures (at most four: without room the words go alone). False when it was left out.
    @discardableResult func attachSelection(_ selection: DesignSelection, picture: Data?, to tid: String) -> Bool {
        var s = selection
        let was = pendingSelections[tid] ?? []
        for old in DesignSelection.put(s, in: was).dropped { dropPicture(old, tid) }
        var pictured = picture == nil
        if let picture, canSendImages, (pendingImages[tid] ?? []).count < 4 {
            s.image = picture; pictured = true
            pendingImages[tid, default: []].append(picture)
        }
        pendingSelections[tid] = DesignSelection.put(s, in: was).kept
        return pictured
    }
    func dropSelection(_ s: DesignSelection, from tid: String) {
        dropPicture(s, tid)
        let left = (pendingSelections[tid] ?? []).filter { $0.id != s.id }
        pendingSelections[tid] = left.isEmpty ? nil : left
    }
    private func dropPicture(_ s: DesignSelection, _ tid: String) {
        guard let d = s.image, var all = pendingImages[tid], let i = all.firstIndex(of: d) else { return }
        all.remove(at: i)
        pendingImages[tid] = all.isEmpty ? nil : all
    }
    func takeSelections(_ tid: String) -> [DesignSelection] { pendingSelections.removeValue(forKey: tid) ?? [] }
}

struct SelectionChips: View {
    let client: DataClient
    let thread: String
    var body: some View {
        if let all = client.pendingSelections[thread], !all.isEmpty {
            Group {
                if all.count == 1 { chip(all[0], most: 420) } // in the width there is: its × stays on screen
                else { ScrollView(.horizontal, showsIndicators: false) { HStack(spacing: 8) { ForEach(all) { s in chip(s, most: 220) } } } }
            }
        }
    }
    private func chip(_ s: DesignSelection, most: CGFloat) -> some View {
        HStack(spacing: 7) {
            Image(systemName: s.kind == .mech || s.kind == .solidcraft ? "cube" : "rectangle.dashed").font(.system(size: 13, weight: .medium)).foregroundStyle(BackplaneDesign.accent)
            Text(verbatim: streamed(s.chip)).dmono(12).foregroundStyle(BackplaneDesign.text).lineLimit(1).truncationMode(.middle).frame(maxWidth: most, alignment: .leading).fixedSize(horizontal: false, vertical: true)
            Button { client.dropSelection(s, from: thread) } label: {
                Image(systemName: "xmark").font(.system(size: 10, weight: .bold)).foregroundStyle(BackplaneDesign.dim).frame(width: 36, height: 36).contentShape(Rectangle())
            }.buttonStyle(.plain).accessibilityLabel(Tr.k("viewer.box.drop")).accessibilityIdentifier("composer.selection.drop")
        }
        .padding(.leading, 9).frame(minHeight: 36)
        .background(BackplaneDesign.raised, in: RoundedRectangle(cornerRadius: DRadius.control))
        .overlay(RoundedRectangle(cornerRadius: DRadius.control).strokeBorder(BackplaneDesign.accent.opacity(0.5), lineWidth: 1))
        .accessibilityElement(children: .contain).accessibilityIdentifier("composer.selection")
    }
}

/// With no composer beside the viewer: what was boxed and a line to say what to do with it. The words are the thread's own draft, so leaving loses none.
struct SelectionPrompt: View {
    let client: DataClient
    let thread: String
    /// The composer is never beside this page (the SolidCraft page covers the screen).
    var always = false
    @Environment(DuoDeck.self) private var deck: DuoDeck?
    @State private var words = ""
    @FocusState private var writing: Bool
    static func shows(_ client: DataClient, _ thread: String, _ deck: DuoDeck?, always: Bool = false) -> Bool {
        !(client.pendingSelections[thread] ?? []).isEmpty && (always || deck?.isOpen(thread) != true)
    }
    var body: some View {
        if SelectionPrompt.shows(client, thread, deck, always: always) {
            let command = client.commandOf(words) != nil
            VStack(alignment: .leading, spacing: 8) {
                SelectionChips(client: client, thread: thread)
                HStack(alignment: .bottom, spacing: 8) {
                    TextField(Tr.k("viewer.box.ask"), text: $words, axis: .vertical).dui(15).lineLimit(1...4).focused($writing)
                        .padding(.horizontal, 10).padding(.vertical, 10).frame(minHeight: 44).dbox()
                        .onChange(of: words) { _, now in if now != client.drafts[thread] ?? "" { client.setDraft(thread, now) } }
                        .accessibilityIdentifier("viewer.box.prompt")
                    Button(Tr.t("Send")) { send() }.buttonStyle(DButton(primary: true))
                        .disabled(words.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || command || client.hasActiveUploads(thread))
                        .accessibilityIdentifier("viewer.box.send")
                }
                if command { Text(Tr.t("Remove attachments before running a command.")).dui(12).foregroundStyle(BackplaneDesign.warn) }
            }
            .padding(10).background(BackplaneDesign.panel)
            .overlay(alignment: .top) { DLine() }
            .onAppear { words = client.drafts[thread] ?? "" }
            .transition(.move(edge: .bottom).combined(with: .opacity))
        }
    }
    private func send() {
        let text = words
        guard !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty, client.commandOf(text) == nil else { return }
        let (images, files) = client.takePendingAttachments(thread)
        client.send(thread, text, images: images, reply: client.replying[thread], files: files, selections: client.takeSelections(thread))
        client.voice.sent(thread, draft: "")
        words = ""; writing = false
        Haptics.success()
    }
}

// MARK: one viewer page

/// One plot or model on show: what was boxed on it, the steps drawn over it, and whether the view goes along with them.
@MainActor @Observable final class DesignWatch {
    /// One finger draws a box.
    var boxing = false { didSet { if boxing != oldValue { note = "" } } }
    private(set) var note = ""
    var follow = AgentPill.followStart
    private(set) var marks: [LiveMark] = []
    /// Asking the hub what the box holds, and the selection it became.
    private var asking = false
    private var boxed: UUID?
    @ObservationIgnored private var ask: Task<Void, Never>?
    /// Someone works on what is on show: only then is a finger on it a pause.
    @ObservationIgnored fileprivate var busy = false

    func touched() { if busy, follow.moves { follow.touched() } }
    /// The marquee stays as long as its selection waits in the composer.
    func kept(_ client: DataClient, _ thread: String) -> Bool { asking || boxed.map { id in (client.pendingSelections[thread] ?? []).contains { $0.id == id } } ?? false }

    private func hold(_ work: @escaping @MainActor (DesignWatch) async throws -> DesignSelection?, _ client: DataClient, _ thread: String, picture: @escaping @MainActor () -> Data?) {
        ask?.cancel()
        asking = true; note = ""
        ask = Task { [weak self] in
            guard let self else { return }
            do {
                let s = try await work(self)
                guard !Task.isCancelled else { return }
                if let s {
                    if !client.attachSelection(s, picture: picture(), to: thread) { note = Tr.k("viewer.box.nopicture") }
                    boxed = s.id
                    Haptics.success()
                }
            } catch {
                guard !Task.isCancelled else { return }
                note = error.localizedDescription
            }
            asking = false
        }
    }

    /// The box on a board or schematic. `hidden`: the layers that are off.
    func box(_ r: CGRect, on canvas: PlotCanvas, frame: PlotFrame, kind: DesignSelection.Kind, file: String, layers: DLayers?, client: DataClient, thread: String) {
        let a = canvas.viewport.mm(CGPoint(x: r.minX, y: r.minY)), b = canvas.viewport.mm(CGPoint(x: r.maxX, y: r.maxY))
        guard a.count == 2, b.count == 2 else { return }
        let mm = [Double(min(a[0], b[0])), Double(min(a[1], b[1])), Double(max(a[0], b[0])), Double(max(a[1], b[1]))]
        var p: [String: Any] = ["key": frame.key, "min_x": mm[0], "min_y": mm[1], "max_x": mm[2], "max_y": mm[3]]
        if let off = layers?.off, off != 0 { p["layer_bits"] = Int(~off) }
        hold({ [weak canvas] _ in
            var frame = frame, reply = BoxSelectReply(), same = false
            // an agent may save while the hub looks: the pieces are numbered by the revision asked about, so another one on show is asked again
            for _ in 0..<4 {
                if let now = client.plots.frame, now.key == frame.key { frame = now }
                reply = try await client.call("viewer.box_select", p)
                guard let canvas else { return nil }
                same = canvas.shownAt == frame.at && client.plots.frame?.at == frame.at
                if same { break }
                try await Task.sleep(for: .milliseconds(150))
            }
            if !same { reply.pieces = [] } // the names hold; which pieces they are is not known
            canvas?.showBoxed(pieces: reply.pieces)
            var on: [String] = []
            if kind == .board, let rows = layers?.layerList {
                let hit = Set(reply.pieces.compactMap { p in frame.chunks.indices.contains(p[0]) ? frame.chunks[p[0]].layer : nil })
                let names = rows.filter { hit.contains($0.layer) }.map(\.name), copper = names.filter { $0.hasSuffix(".Cu") }
                on = copper.isEmpty ? names : copper
            }
            return DesignSelection.plot(kind: kind, file: file, reply: reply, box: mm, layers: on)
        }, client, thread, picture: { [weak canvas] in canvas?.picture(of: r) })
    }

    /// The box on a model: what the frustum behind it holds, without the bodies that are hidden.
    func box(_ r: CGRect, on canvas: PlotCanvas, mesh: MeshFrame, file: String, client: DataClient, thread: String) {
        let size = canvas.bounds.size
        let ndc = ModelView.ndc(r, size)
        guard ndc.count == 4 else { return }
        let camera = ModelView.columns(canvas.renderer.orbit.mvp(Float(size.width / size.height))), hidden = canvas.renderer.hiddenBodies
        let p: [String: Any] = ["key": mesh.key, "camera_pose": camera, "min_x": ndc[0], "min_y": ndc[1], "max_x": ndc[2], "max_y": ndc[3]]
        hold({ [weak canvas] _ in
            var reply: MechSelectReply = try await client.call("viewer.mech_select", p)
            guard client.plots.mesh?.at == mesh.at else { return nil }
            // the faces are the mesh's own runs and do not say their body: with some hidden they would name what is not seen
            if !hidden.isEmpty { reply.bodies.removeAll { hidden.contains($0) }; reply.faces = [] }
            canvas?.showBoxed(bodies: reply.bodies)
            let known = mesh.mesh?.bodies ?? []
            return DesignSelection.mech(file: file, bodies: reply.bodies.map { id in known.first { $0.id == id }?.name ?? "Body \(id)" }, reply: reply, camera: camera)
        }, client, thread, picture: { [weak canvas] in canvas?.picture(of: r) })
    }

    /// The pieces of what the steps touch, read from the plot on show; their place at once, before the hub has answered.
    func resolve(_ steps: [AgentActivity], frame: PlotFrame?, client: DataClient) async {
        busy = !steps.isEmpty
        var next = steps.map { a in
            LiveMark(id: a.id, box: a.focus.count == 4 ? SIMD4(Float(a.focus[0]), Float(a.focus[1]), Float(a.focus[2]), Float(a.focus[3])) * 1000 : nil)
        }
        for i in next.indices { // what is known of the same plot already stays until the new answer
            if let old = marks.first(where: { $0.id == next[i].id && $0.at == frame?.at && $0.box == next[i].box }) { next[i].parts = old.parts; next[i].nets = old.nets; next[i].at = old.at }
        }
        marks = next
        guard let frame, frame.none.isEmpty else { return }
        func ask(_ name: String, _ value: String) async -> [[Int]] {
            ((try? await client.call("viewer.probe", ["key": frame.key, "name": name, "value": value], as: DesignMatches.self))?.matches ?? [])
        }
        for (i, a) in steps.enumerated() {
            var parts: [[[Int]]] = [], nets: [[Int]] = []
            for r in a.refs.prefix(12) { let m = await ask("ref", r); if Task.isCancelled { return }; if !m.isEmpty { parts.append(m) } }
            for n in a.nets.prefix(4) { nets += await ask("net", n); if Task.isCancelled { return } }
            next[i].parts = parts; next[i].nets = nets; next[i].at = frame.at
        }
        if marks != next { marks = next }
    }
    /// What a new answer is needed for: not the clock of a step that only goes on.
    struct Key: Equatable {
        var at: Date?
        var steps: [[String]]
        init(_ all: [AgentActivity], at: Date?) { self.at = at; steps = all.map { [$0.id, $0.refs.joined(separator: "\u{1}"), $0.nets.joined(separator: "\u{1}"), $0.focus.map { "\($0)" }.joined(separator: " ")] } }
    }
}

/// The steps on what is on show, and a thread's own on another page or file.
typealias LiveSteps = (here: [AgentActivity], away: [AgentActivity])

extension AgentLive {
    /// The steps on what is on show, and this thread's on another page or file.
    func steps(kind: String, file: String, root: String, thread: String) -> LiveSteps {
        let here = steps.filter { $0.concerns(kind: kind, file: file, root: root, thread: thread) }
        return (here, here.isEmpty ? steps.filter { $0.thread == thread && !$0.tab.isEmpty } : [])
    }
}

/// The viewer's corner: the agent's pill, and what went wrong with a box.
struct DesignCorner: View {
    let live: LiveSteps
    @Bindable var watch: DesignWatch
    var top: CGFloat = 8
    var follows = true
    var go: ((AgentActivity) -> Void)?
    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            if !live.here.isEmpty { AgentPill(steps: live.here, follow: $watch.follow, follows: follows) }
            else if let go, !live.away.isEmpty { AgentPill(steps: live.away, follow: $watch.follow, follows: false, go: go) }
            if !watch.note.isEmpty {
                Text(verbatim: watch.note).dui(12).foregroundStyle(BackplaneDesign.warn).padding(.horizontal, 10).padding(.vertical, 7)
                    .background(BackplaneDesign.panel.opacity(0.94), in: RoundedRectangle(cornerRadius: DRadius.control)).allowsHitTesting(false).accessibilityIdentifier("viewer.box.note")
            }
        }
        .padding(.top, top).padding(.horizontal, 8)
        .frame(maxWidth: 520, alignment: .leading)
        .animation(.easeInOut(duration: 0.25), value: live.here.isEmpty && live.away.isEmpty)
    }
}
