import SwiftUI

@MainActor @Observable final class DesignDraft {
    let key: String
    var tool = DesignMark.Tool.pen
    var marks: [DesignMark] = []
    var note = ""
    var used: Int { marks.reduce(0) { $0 + $1.points.count } }
    init(key: String) { self.key = key }
}

extension DesignMark.Tool {
    var icon: String {
        switch self {
        case .pen: "pencil.tip"
        case .arrow: "arrow.up.right"
        case .pin: "mappin"
        case .box: "rectangle"
        case .zone: "pentagon"
        }
    }
    var title: String {
        switch self {
        case .pen: Tr.k("ios.pad.pen")
        case .arrow: Tr.k("gpui.redline.arrow")
        case .pin: Tr.k("menu.pin")
        case .box: Tr.k("ios.pad.box")
        case .zone: Tr.k("gpui.redline.keepout")
        }
    }
}

/// A transparent, non-Metal child. In-flight pencil samples stay local until lift.
/// Every redraw projects stored mm through the same camera as the PCB and pins.
final class DesignInk: UIView {
    weak var draft: DesignDraft?
    private var stroke: DesignMark?
    private var camera: DesignViewport? { (superview as? PlotCanvas)?.viewport }

    init() {
        super.init(frame: .zero)
        isOpaque = false
        isMultipleTouchEnabled = true
        contentMode = .redraw
        accessibilityIdentifier = "design.ink"
    }
    required init?(coder: NSCoder) { fatalError() }

    override func touchesBegan(_ touches: Set<UITouch>, with event: UIEvent?) {
        guard event?.allTouches?.count == 1, let draft, let t = touches.first, let camera,
              draft.marks.count < 99, draft.used < 8192 else { cancel(); return }
        stroke = DesignMark(tool: draft.tool, points: [camera.mm(t.location(in: self))])
        setNeedsDisplay()
    }

    private func extend(_ t: UITouch) {
        guard let camera, let tool = stroke?.tool, let last = stroke?.points.last else { return }
        let p = t.location(in: self)
        let q = camera.screen(last)
        switch tool {
        case .pin: break
        case .arrow, .box:
            if stroke?.points.count == 1 { stroke?.points.append(camera.mm(p)) }
            else { stroke?.points[1] = camera.mm(p) }
        case .zone, .pen:
            guard hypot(p.x - q.x, p.y - q.y) >= (tool == .zone ? 4 : 1),
                  (stroke?.points.count ?? 0) < 1024 else { return }
            stroke?.points.append(camera.mm(p))
        }
    }

    override func touchesMoved(_ touches: Set<UITouch>, with event: UIEvent?) {
        guard let t = touches.first else { return }
        for sample in event?.coalescedTouches(for: t) ?? [t] { extend(sample) }
        setNeedsDisplay()
    }
    override func touchesCancelled(_ touches: Set<UITouch>, with event: UIEvent?) { cancel() }
    private func cancel() { stroke = nil; setNeedsDisplay() }
    override func touchesEnded(_ touches: Set<UITouch>, with event: UIEvent?) {
        defer { cancel() }
        if let t = touches.first { extend(t) }
        guard let mark = stroke?.completed(), let draft else { return }
        guard draft.used + mark.points.count <= 8192 else { return }
        draft.marks.append(mark)
    }

    override func draw(_ rect: CGRect) {
        guard let camera, let draft else { return }
        var marks = draft.marks
        if let stroke { marks.append(stroke.completed() ?? stroke) }
        var number = 0
        for mark in marks {
            let points = mark.points.map(camera.screen)
            guard let a = points.first, let b = points.last else { continue }
            let color = mark.tool == .zone ? UIColor.systemOrange : UIColor.systemRed
            let path = UIBezierPath()
            path.lineWidth = 2.6
            path.lineCapStyle = .round
            path.lineJoinStyle = .round
            path.move(to: a)
            switch mark.tool {
            case .pin:
                number += 1
                color.setFill()
                UIBezierPath(ovalIn: CGRect(x: a.x - 12, y: a.y - 12, width: 24, height: 24)).fill()
                let attrs: [NSAttributedString.Key: Any] = [.foregroundColor: UIColor.white, .font: UIFont.boldSystemFont(ofSize: 13)]
                let n = String(number) as NSString
                n.draw(at: CGPoint(x: a.x - n.size(withAttributes: attrs).width / 2, y: a.y - 8), withAttributes: attrs)
            case .arrow:
                path.addLine(to: b)
                let angle = atan2(b.y - a.y, b.x - a.x)
                for delta in [-0.48, 0.48] as [CGFloat] {
                    path.move(to: b)
                    path.addLine(to: CGPoint(x: b.x - 14 * cos(angle + delta), y: b.y - 14 * sin(angle + delta)))
                }
            case .box:
                path.append(UIBezierPath(rect: CGRect(x: a.x, y: a.y, width: b.x - a.x, height: b.y - a.y).standardized))
            case .zone, .pen:
                if points.count == 1 { path.addLine(to: a) }
                for p in points.dropFirst() { path.addLine(to: p) }
                if mark.tool == .zone { path.close(); color.withAlphaComponent(0.19).setFill(); path.fill() }
            }
            color.setStroke()
            path.stroke()
        }
    }
}

struct DesignMarkupBar: View {
    let client: DataClient
    let thread: String
    let camera: PlotCameraController
    let layers: DLayers?
    @Bindable var draft: DesignDraft
    let close: () -> Void
    @Environment(\.colorScheme) private var scheme
    @State private var confirm = false
    @State private var discard = false
    @State private var sending = false
    @State private var failure = ""

    var body: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 0) {
                Button { if draft.marks.isEmpty { close() } else { discard = true } } label: {
                    Image(systemName: "xmark").frame(width: 44, height: 44)
                }.accessibilityLabel(Tr.k("common.cancel"))
                ForEach(DesignMark.Tool.allCases, id: \.self) { tool in
                    Button { draft.tool = tool } label: {
                        Image(systemName: tool.icon).frame(width: 44, height: 44)
                            .background(tool == draft.tool ? BackplaneDesign.accent.opacity(0.2) : Color.clear)
                    }.accessibilityLabel(tool.title).accessibilityIdentifier("design.tool." + tool.rawValue)
                        .accessibilityAddTraits(tool == draft.tool ? .isSelected : [])
                }
                Button { _ = draft.marks.popLast(); camera.canvas?.drawReview(draft) } label: {
                    Image(systemName: "arrow.uturn.backward").frame(width: 44, height: 44)
                }.disabled(draft.marks.isEmpty).accessibilityLabel(Tr.k("ios.pad.undo"))
                Button { confirm = true } label: {
                    Image(systemName: "paperplane.fill").frame(width: 44, height: 44)
                }.disabled(draft.marks.isEmpty).accessibilityLabel(Tr.k("gpui.redline.send")).accessibilityIdentifier("design.review")
            }
        }.background(BackplaneDesign.panel)
        .confirmationDialog(Tr.k("teach.discard"), isPresented: $discard) {
            Button(Tr.k("teach.discard"), role: .destructive) { close() }
        }
        .sheet(isPresented: $confirm) {
            NavigationStack {
                Form {
                    Text(Tr.gpui_redline_count(n: String(draft.marks.count)))
                    ForEach(draft.marks.indices, id: \.self) { i in
                        HStack {
                            Image(systemName: draft.marks[i].tool.icon)
                            TextField(Tr.k("gpui.redline.label"), text: $draft.marks[i].label)
                                .onChange(of: draft.marks[i].label) { _, text in
                                    draft.marks[i].label = DesignFocus.clipped(text, bytes: 200)
                                }
                                .accessibilityIdentifier("design.label.\(i)")
                        }
                    }
                    TextField(Tr.k("review.note"), text: $draft.note, axis: .vertical)
                        .lineLimit(2...6).accessibilityIdentifier("design.note")
                        .onChange(of: draft.note) { _, text in draft.note = DesignFocus.clipped(text, bytes: 16384) }
                    if !failure.isEmpty { Text(failure).foregroundStyle(BackplaneDesign.bad) }
                    Button(Tr.k("gpui.redline.send")) { send() }
                        .disabled(sending).accessibilityIdentifier("design.send")
                }
                .toolbar { ToolbarItem(placement: .cancellationAction) { Button(Tr.k("common.cancel")) { confirm = false }.disabled(sending) } }
            }.presentationDetents([.medium, .large]).interactiveDismissDisabled(sending)
        }
    }

    private func send() {
        guard let canvas = camera.canvas, !sending else { return }
        var request = canvas.viewport.fields
        request["thread"] = thread
        request["key"] = draft.key
        request["note"] = draft.note
        request["labels"] = draft.marks.map(\.label)
        request["marks"] = draft.marks.map(\.fields)
        request["off"] = layers?.off ?? 0
        request["dim"] = layers?.dim ?? 0
        request["lift"] = layers?.lift ?? 255
        request["light"] = scheme == .light
        sending = true
        Task {
            defer { sending = false }
            do {
                let _: DEmpty = try await client.call("viewer.redline", request)
                confirm = false
                close()
            } catch { failure = error.localizedDescription }
        }
    }
}
