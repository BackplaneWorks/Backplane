import SwiftUI

// The viewer's modes and the rest of its buttons, in the system's own bars: at the bottom of a phone, and in the bar at the side where the system stands it
// up (an iPhone Duo's cover, and the unfolded one on its side). Only system bar items move there, and each needs a word and a symbol
// (developer.apple.com/documentation/technologyoverviews/adjusting-bar-behavior-on-iphone-duo).

extension EnvironmentValues {
    /// The side the system's bars stand at; nil while they lie at the top and the bottom.
    var barEdge: HorizontalEdge? {
        #if compiler(>=6.4)
        if #available(iOS 27.1, *) { return toolbarVerticalEdge }
        #endif
        return nil
    }
}

extension ToolbarContent {
    /// The last to go into the system's overflow menu.
    @ToolbarContentBuilder func keptInBar() -> some ToolbarContent {
        #if compiler(>=6.4)
        if #available(iOS 27.0, *) { visibilityPriority(.high) } else { self }
        #else
        self
        #endif
    }
}

extension ToolbarItemPlacement {
    /// What finishes the page's task: right under Back in a bar at the side.
    static var finishing: ToolbarItemPlacement {
        #if compiler(>=6.4)
        if #available(iOS 27.0, *) { return .topBarPinnedTrailing }
        #endif
        return .topBarTrailing
    }
}

/// The ground of a page's bar. Lying at the top it is the system's bar in the panel colour. Standing at the side it is one surface: the title row, the
/// corner with the camera and the clock, and the column of buttons, with one line along the page. Before, the title row's fill ended at the column and the
/// system's own bar background lay across it: blocks of different shades around the camera.
struct BarGround: ViewModifier {
    /// The system shows a title over the page; else the page draws its own head (`barHead`), or has none.
    var title = true
    @Environment(\.barEdge) private var barEdge
    @Environment(DuoDeck.self) private var deck: DuoDeck?
    /// Open on its side the parts begin at one height: a page with a head of its own goes up into the few points the empty bar keeps at the top.
    private var toTop: Bool { !title && deck?.wide == true && deck?.landscape == true }
    func body(content: Content) -> some View {
        if let barEdge {
            content.toolbarBackground(.hidden, for: .navigationBar)
                .overlayPreferenceValue(BarHeadKey.self) { head in
                    GeometryReader { g in
                        let i = g.safeAreaInsets, left = barEdge == .leading, side = left ? i.leading : i.trailing
                        let wide = g.size.width + side, x = left ? -side : 0
                        let from = head.map { g[$0].maxY } ?? (title ? 0 : -i.top)
                        if side > 0 {
                            BackplaneDesign.panel.frame(width: side, height: g.size.height + i.top + i.bottom).offset(x: left ? -side : g.size.width, y: -i.top)
                            if title || head != nil { BackplaneDesign.panel.frame(width: wide, height: i.top).offset(x: x, y: -i.top) }
                            if title && head == nil { BackplaneDesign.line.frame(width: g.size.width, height: 1) }
                            BackplaneDesign.line.frame(width: 1, height: max(0, g.size.height + i.bottom - from)).offset(x: left ? -1 : g.size.width, y: from)
                        }
                    }.allowsHitTesting(false).accessibilityHidden(true)
                }
                .ignoresSafeArea(.container, edges: toTop ? .top : [])
        } else {
            content.toolbarBackground(BackplaneDesign.panel, for: .navigationBar).toolbarBackground(.visible, for: .navigationBar)
        }
    }
}
private struct BarHeadKey: PreferenceKey {
    static let defaultValue: Anchor<CGRect>? = nil
    static func reduce(value: inout Anchor<CGRect>?, nextValue: () -> Anchor<CGRect>?) { value = value ?? nextValue() }
}
extension View {
    func barGround(title: Bool = true) -> some View { modifier(BarGround(title: title)) }
    /// The page's own head: the bar's ground goes on from it at the side.
    func barHead() -> some View { anchorPreference(key: BarHeadKey.self, value: .bounds) { $0 } }
}

/// A pane's Close, where the system looks for it: never in the overflow menu. (A page's Back is the system's own there: one of ours in this place was
/// left out of the bar as soon as a prominent button came, measured on iOS 27.2.)
struct BarClose: ToolbarContent {
    let act: () -> Void
    var body: some ToolbarContent {
        ToolbarItem(placement: .cancellationAction) {
            Button(action: act) { Label(Tr.k("duo.viewer.close"), systemImage: "xmark") }.accessibilityIdentifier("duo.pane.close")
        }
    }
}

/// The sidebar's button at the head of a page's bar at the side, where there is a sidebar to bring back.
struct BarLeading: ToolbarContent {
    let deck: DuoDeck?
    /// The first page beside the sidebar: nothing is behind it, and it shows no Back.
    static func first(_ deck: DuoDeck?) -> Bool { deck?.wide == true && (deck?.depth ?? 0) <= 1 }
    var body: some ToolbarContent {
        if let deck, deck.wide, !deck.sidebarShown, !deck.railShown {
            ToolbarItem(placement: .topBarLeading) {
                Button { deck.toggleSidebar() } label: { Label(Tr.k("duo.sidebar.show"), systemImage: "sidebar.leading") }.accessibilityIdentifier("duo.sidebar.toggle")
            }
        }
    }
}

extension View {
    /// The page's less used actions in the system's own overflow menu, where there is one.
    @ViewBuilder func barOverflow<C: View>(_ on: Bool, @ViewBuilder _ items: () -> C) -> some View {
        #if compiler(>=6.4)
        if #available(iOS 27.0, *), on { toolbarOverflowMenu(content: items) } else { self }
        #else
        self
        #endif
    }
}

extension ViewerMode {
    var icon: String {
        switch self {
        case .move: "hand.draw"
        case .select: "cursorarrow.rays"
        case .mark(let t): t.icon
        }
    }
    var title: String {
        switch self {
        case .move: Tr.k("gpui.redline.move")
        case .select: Tr.k("viewer.mode.select")
        case .mark(let t): t.title
        }
    }
    /// What a finger does now, said for a moment when the mode changes.
    func hint(model: Bool, boxes: Bool) -> String {
        switch self {
        case .move: Tr.k(model ? "viewer.mode.turn.hint" : "viewer.mode.move.hint")
        case .select: Tr.k(boxes ? "viewer.mode.select.hint" : "viewer.mode.tap.hint")
        case .mark(.text): Tr.k("viewer.mode.text.hint")
        case .mark(.box): Tr.k("viewer.mode.box.hint")
        case .mark(.arrow): Tr.k("viewer.mode.arrow.hint")
        case .mark(.pen): Tr.k("ios.pad.hint.pen")
        case .mark(.pin): Tr.k("viewer.mode.pin.hint")
        case .mark(.zone): Tr.k("viewer.mode.zone.hint")
        }
    }
}

/// One of the viewer's own actions, for the bar at the side.
struct ViewerAction: Identifiable {
    let id: String
    let title: String
    let icon: String
    var on = false
    let act: () -> Void
}

/// A design page's modes: the bar's buttons, the marks' own actions, the line to type in, and the sheet that sends them.
struct ViewerModes: ViewModifier {
    let client: DataClient
    let thread: String
    /// The modes with a button; one alone is no choice, and shows none.
    let modes: [ViewerMode]
    @Binding var mode: ViewerMode
    let draft: DesignDraft?
    var model = false
    var boxes = false
    /// The page shows a card at its lower end: the marks' Undo and Send come back when it is closed.
    var covered = false
    /// The page's other actions: they stand in the bar at the side, and stay on the page where the bars lie.
    var actions: [ViewerAction] = []
    let camera: PlotCameraController
    let send: (DesignDraft) async throws -> Void
    let sent: () -> Void
    @Environment(\.barEdge) private var barEdge
    @Environment(\.verticalSizeClass) private var low
    @State private var words = ""
    @State private var reviewing = false
    @State private var hint = ""
    @FocusState private var typing: Bool

    /// A Duo on its side: its bar is too short for the modes, and the system would put the last ones, and with them the mode that is on, behind "…". They stand in a strip under the page then.
    private var strip: Bool { barEdge != nil && low == .compact && modes.count > 1 }
    private var marked: Bool { draft?.book.marks.isEmpty == false }
    private var canUndo: Bool { draft?.book.canUndo == true }
    private func undo() { draft?.book.undo(); camera.canvas?.redrawMarks(); Haptics.impact(.light) }
    private func pick(_ m: ViewerMode) {
        draft?.written()
        draft?.book.selected = nil
        mode = m
        camera.canvas?.redrawMarks()
        hint = mode.hint(model: model, boxes: boxes)
        Haptics.impact(.light)
    }

    func body(content: Content) -> some View {
        content
            .padding(.bottom, strip && draft?.writing == nil ? 58 : 0) // (the strip's own room: it hides nothing of the page)
            .overlay(alignment: low == .compact && !strip ? .bottomLeading : .bottom) { foot } // (a phone on its side: the middle is the board's)
            .toolbar { items }
            .toolbar(modes.count > 1 && !strip ? .visible : .automatic, for: .bottomBar)
            .task(id: hint) {
                guard !hint.isEmpty else { return }
                try? await Task.sleep(for: .seconds(3.5))
                if !Task.isCancelled { withAnimation { hint = "" } }
            }
            .onChange(of: draft?.writing) { _, now in typing = now != nil; if now == nil { camera.canvas?.unreveal(); camera.canvas?.redrawMarks() } }
            #if DEBUG
            .task(id: draft == nil) { await demo() }
            .task { // a simulator without a window does not pass a test's rotation on (journey viewer-side)
                guard ProcessInfo.processInfo.environment["BACKPLANE_VIEWER_SIDE"] == "1" else { return }
                for _ in 0..<4 {
                    for s in UIApplication.shared.connectedScenes { (s as? UIWindowScene)?.requestGeometryUpdate(.iOS(interfaceOrientations: .landscapeRight)) { NSLog("viewer side: %@", "\($0)") } }
                    try? await Task.sleep(for: .seconds(1))
                }
            }
            #endif
            .sheet(isPresented: $reviewing) {
                if let draft { MarkSendSheet(draft: draft, send: send, sent: { reviewing = false; sent() }, changed: { camera.canvas?.redrawMarks() }) }
            }
    }

    #if DEBUG
    @State private var shown = false
    /// Headless checks: BACKPLANE_MODE=box starts in that mode; BACKPLANE_MARKS=1 puts a text box, a box and an arrow down as taps would (=type: with the words open).
    private func demo() async {
        let env = ProcessInfo.processInfo.environment
        guard !shown, let want = env["BACKPLANE_MODE"] else { return }
        let marks = env["BACKPLANE_MARKS"] ?? ""
        if draft == nil, !marks.isEmpty { mode = .mark(.box); return }
        shown = true
        try? await Task.sleep(for: .seconds(3))
        if let draft, let c = camera.canvas, !marks.isEmpty {
            for (tool, x, y, words) in [(DesignMark.Tool.box, 0.66, 0.55, ""), (.arrow, 0.36, 0.63, ""), (.text, 0.16, 0.26, "Move this connector closer to the edge")] {
                let p = CGPoint(x: c.bounds.width * x, y: c.bounds.height * y), at = c.place(under: p)
                guard let v = c.lens(at) else { continue }
                var m = MarkTouch.placed(tool, at: p, v); m.anchor = at; m.label = words
                draft.book.add(c.settled(MarkText.fitted(m)))
            }
            draft.writing = marks == "type" ? draft.book.selected : nil
        }
        if let m = (ViewerMode.main(selects: true, marks: true) + ViewerMode.more).first(where: { $0.id == want }) { mode = m; if marks.isEmpty { hint = m.hint(model: model, boxes: boxes) } }
        camera.canvas?.redrawMarks()
    }
    #endif

    @ToolbarContentBuilder private var items: some ToolbarContent {
        if barEdge != nil {
            if marked {
                ToolbarItem(placement: .finishing) {
                    Button { draft?.written(); reviewing = true } label: { Label(Tr.k("gpui.redline.send"), systemImage: "paperplane.fill") }
                        .buttonStyle(.borderedProminent).tint(BackplaneDesign.accent).accessibilityIdentifier("design.review")
                }
            }
            ToolbarItemGroup(placement: .topBarTrailing) {
                ForEach(actions) { a in
                    Button(action: a.act) { Label(a.title, systemImage: a.icon) }.tint(a.on ? BackplaneDesign.accent : nil)
                        .accessibilityAddTraits(a.on ? .isSelected : []).accessibilityIdentifier(a.id)
                }
            }
        }
        if modes.count > 1, !strip {
            ToolbarItemGroup(placement: .bottomBar) {
                ForEach(modes, id: \.self) { m in button(m) }
                if modes.contains(where: { $0.tool != nil }) {
                    more { Label(other ? mode.title : Tr.k("viewer.mode.more"), systemImage: other ? mode.icon : "pencil.and.scribble") }.tint(other ? BackplaneDesign.accent : nil)
                }
            }.keptInBar()
        }
    }
    private var other: Bool { ViewerMode.more.contains(mode) }
    private func more<L: View>(@ViewBuilder _ label: () -> L) -> some View {
        Menu {
            ForEach(ViewerMode.more, id: \.self) { m in
                Button { pick(mode == m ? .move : m) } label: { Label(m.title, systemImage: mode == m ? "checkmark" : m.icon) }.accessibilityIdentifier("viewer.mode." + m.id)
            }
        } label: { label() }.accessibilityIdentifier("viewer.mode.more")
    }
    private var modeStrip: some View {
        func face(_ icon: String, _ on: Bool) -> some View {
            Image(systemName: icon).font(.system(size: 19, weight: .medium)).foregroundStyle(on ? Color.white : BackplaneDesign.accent).frame(width: 48, height: 44)
                .background(on ? BackplaneDesign.accent : .clear, in: Capsule()).contentShape(Rectangle())
        }
        return HStack(spacing: 2) {
            ForEach(modes, id: \.self) { m in
                Button { pick(mode == m ? .move : m) } label: { face(m.icon, mode == m) }.buttonStyle(.plain)
                    .accessibilityLabel(m.title).accessibilityAddTraits(mode == m ? .isSelected : []).accessibilityIdentifier("viewer.mode." + m.id)
            }
            if modes.contains(where: { $0.tool != nil }) { more { face(other ? mode.icon : "pencil.and.scribble", other) }.accessibilityLabel(other ? mode.title : Tr.k("viewer.mode.more")) }
        }
        .padding(3).background(BackplaneDesign.panel, in: Capsule()).overlay(Capsule().stroke(BackplaneDesign.line, lineWidth: 1))
    }
    private func button(_ m: ViewerMode) -> some View {
        Toggle(isOn: Binding(get: { mode == m }, set: { pick($0 ? m : .move) })) { Label(m.title, systemImage: m.icon) } // pressed again: back to moving
            .tint(BackplaneDesign.accent).accessibilityIdentifier("viewer.mode." + m.id)
    }

    private var undoButton: some View {
        Button(action: undo) { Label(Tr.k("ios.pad.undo"), systemImage: "arrow.uturn.backward") }
            .buttonStyle(DButton()).disabled(!canUndo).fixedSize().accessibilityIdentifier("design.undo")
    }
    /// Over the page's lower end: the words being typed; else what the mode does, and the marks' Undo and Send where the bars lie.
    @ViewBuilder private var foot: some View {
        if let draft, let i = draft.writing, draft.book.marks.indices.contains(i) {
            HStack(alignment: .bottom, spacing: 8) {
                TextField(Tr.k("viewer.mark.words"), text: $words, axis: .vertical) // (the field keeps its own text: nothing is written back into it while it is typed in)
                    .dui(16).lineLimit(1...4).focused($typing).padding(.horizontal, 10).padding(.vertical, 10).frame(minHeight: 44).dbox()
                    .accessibilityIdentifier("design.mark.words")
                Button(Tr.k("tour.done")) { draft.written(); camera.canvas?.redrawMarks() }.buttonStyle(DButton(primary: true)).accessibilityIdentifier("design.mark.done")
            }
            .padding(10).background(BackplaneDesign.panel).overlay(alignment: .top) { DLine() }
            .onAppear { words = draft.book.marks.indices.contains(i) ? draft.book.marks[i].label : ""; typing = true }
            .onChange(of: words) { _, now in draft.write(now); camera.canvas?.redrawMarks() }
            .id(i)
        } else if !covered {
            VStack(spacing: 8) {
                if !hint.isEmpty, draft?.book.selected == nil { // (a mark in hand has its bar there)
                    Text(verbatim: hint).dui(13, weight: .medium).foregroundStyle(BackplaneDesign.text).multilineTextAlignment(.center)
                        .padding(.horizontal, 12).padding(.vertical, 8).background(BackplaneDesign.panel.opacity(0.95), in: Capsule())
                        .overlay(Capsule().stroke(BackplaneDesign.line, lineWidth: 1)).allowsHitTesting(false).transition(.opacity).accessibilityIdentifier("viewer.mode.hint")
                }
                // (Undo is on the page at the side too: the bar there holds Back, Send and the modes, and no more)
                if strip {
                    modeStrip.frame(maxWidth: .infinity).overlay(alignment: .leading) { if canUndo { undoButton } }
                } else if barEdge == nil ? marked || canUndo : canUndo {
                    HStack(spacing: 8) {
                        undoButton
                        if marked, barEdge == nil {
                            Button { reviewing = true } label: { Label(Tr.k("gpui.redline.send"), systemImage: "paperplane.fill") }
                                .buttonStyle(DButton(primary: true)).accessibilityIdentifier("design.review")
                        }
                    }.fixedSize()
                }
            }
            .padding(.bottom, strip ? 4 : model ? 66 : 12).padding(.horizontal, 12).dChromeCap()
        }
    }
}

/// What goes to the thread: each mark with its words, a note, and Send.
struct MarkSendSheet: View {
    @Bindable var draft: DesignDraft
    let send: (DesignDraft) async throws -> Void
    let sent: () -> Void
    let changed: () -> Void
    @Environment(\.dismiss) private var dismiss
    @State private var sending = false
    @State private var failure = ""
    var body: some View {
        NavigationStack {
            Form {
                Section {
                    TextField(Tr.k("review.note"), text: $draft.note, axis: .vertical)
                        .lineLimit(2...6).accessibilityIdentifier("design.note")
                        .onChange(of: draft.note) { _, text in draft.note = DesignFocus.clipped(text, bytes: 16384) }
                    if !failure.isEmpty { Text(failure).foregroundStyle(BackplaneDesign.bad) }
                    Button(Tr.k("gpui.redline.send")) { go() }.disabled(sending).accessibilityIdentifier("design.send")
                }
                Section {
                    ForEach(draft.book.marks.indices, id: \.self) { i in
                        HStack {
                            Image(systemName: draft.book.marks[i].tool.icon).frame(width: 28)
                            TextField(Tr.k("gpui.redline.label"), text: Binding(get: { draft.book.marks.indices.contains(i) ? draft.book.marks[i].label : "" }, set: { text in
                                draft.writing = i; draft.write(text); draft.writing = nil; changed()
                            }), axis: .vertical).lineLimit(1...4).accessibilityIdentifier("design.label.\(i)")
                        }
                    }
                }
                Section {
                    Button(Tr.k("viewer.mark.clear"), role: .destructive) { draft.book.clear(); changed(); dismiss() }.disabled(sending).accessibilityIdentifier("design.clear")
                }
            }
            .navigationTitle(Tr.k("gpui.redline.send")).navigationBarTitleDisplayMode(.inline)
            .toolbar { ToolbarItem(placement: .cancellationAction) { Button(Tr.k("common.cancel")) { dismiss() }.disabled(sending) } }
        }.presentationDetents([.medium, .large]).interactiveDismissDisabled(sending)
    }
    private func go() {
        guard !sending else { return }
        sending = true; failure = ""
        Task {
            defer { sending = false }
            do { try await send(draft); Haptics.success(); sent() } catch { failure = error.localizedDescription }
        }
    }
}

extension DataClient {
    /// A plot's marks: the hub draws them on the design itself and names what they touch.
    func sendMarks(_ draft: DesignDraft, on canvas: PlotCanvas, to thread: String, layers: DLayers?, light: Bool) async throws {
        let knows = has("textMarks")
        let (marks, note) = knows ? (draft.book.marks, draft.note) : MarkupWords.plain(draft.book.marks, note: draft.note)
        var request = canvas.viewport.fields
        request["thread"] = thread
        request["key"] = draft.key
        request["note"] = note
        request["labels"] = marks.map(\.label)
        request["marks"] = marks.map(\.fields)
        request["off"] = layers?.off ?? 0
        request["dim"] = layers?.dim ?? 0
        request["lift"] = layers?.lift ?? 255
        request["light"] = light
        let _: DEmpty = try await call("viewer.redline", request)
    }
    /// Where the hub draws none (a model, the fabrication files): the view as it is, with the marks in it, and their places in words.
    func sendPicture(_ draft: DesignDraft, on canvas: PlotCanvas, to thread: String, view: String, file: String) throws {
        guard conn == .online else { throw NSError(domain: "marks", code: 1, userInfo: [NSLocalizedDescriptionKey: Tr.t("Not connected to the hub.")]) }
        guard canSendImages, let png = canvas.markedPicture() else { throw NSError(domain: "marks", code: 2, userInfo: [NSLocalizedDescriptionKey: Tr.k("gpui.redline.error")]) }
        let words = [draft.note.trimmingCharacters(in: .whitespacesAndNewlines), MarkupWords.block(draft.book.marks, view: view, file: file)].filter { !$0.isEmpty }.joined(separator: "\n\n")
        send(thread, words, images: [png])
    }
}
