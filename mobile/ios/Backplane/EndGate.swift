import SwiftUI

// How far a conversation is from its end after it was opened, for the checks that open threads over and over (StreamerUI/OpenAtEndUITests). Simulator debug
// builds only, and only with BP_END_LOG=<file>: a line of JSON for each opening at 0.5, 1, 3 and 10 s and every second from then on,
// and one each time the list leaves or reaches its end.
#if DEBUG && targetEnvironment(simulator)
@MainActor final class EndGate: NSObject {
    static let path = ProcessInfo.processInfo.environment["BP_END_LOG"]
    private static var opens = 0
    private let thread: String, position: DPrependPosition, run: Int
    private var link: CADisplayLink?
    private var painted = false
    /// Since the first frame with rows: the furthest it was from the end, and how many frames it was visibly off it.
    private var worst = 0.0, off = 0, frames = 0

    init(thread: String, position: DPrependPosition) {
        self.thread = thread; self.position = position
        Self.opens += 1; run = Self.opens
        super.init()
    }
    /// Above zero: the newest message is below the edge. Under zero: past it.
    private var gap: Double? {
        guard let s = position.probe?.scroller, s.window != nil, s.contentSize.height > 1, s.bounds.height > 1 else { return nil }
        let end = ThreadScrollLogic.maxOffset(contentHeight: s.contentSize.height, viewportHeight: s.bounds.height,
                                              topInset: s.adjustedContentInset.top, bottomInset: s.adjustedContentInset.bottom)
        return end - s.contentOffset.y
    }
    @objc private func frame() {
        guard let g = gap else { return }
        painted = true; frames += 1
        if abs(g) > 8 { off += 1 }
        if abs(g) > abs(worst) { worst = g }
    }
    private func write(_ o: [String: Any]) {
        var o = o; o["open"] = run; o["thread"] = thread
        guard let p = Self.path, let d = try? JSONSerialization.data(withJSONObject: o, options: .sortedKeys) else { return }
        if !FileManager.default.fileExists(atPath: p) { FileManager.default.createFile(atPath: p, contents: nil) }
        guard let f = FileHandle(forWritingAtPath: p) else { return }
        defer { try? f.close() }
        _ = try? f.seekToEnd(); try? f.write(contentsOf: d + Data("\n".utf8))
    }
    func measure(_ why: String, atEnd: @escaping () -> Bool) async {
        let t0 = ProcessInfo.processInfo.systemUptime
        link = CADisplayLink(target: self, selector: #selector(frame)); link?.add(to: .main, forMode: .common)
        defer { link?.invalidate(); link = nil }
        write(["why": why])
        for t in [0.5, 1, 3, 10] {
            guard (try? await Task.sleep(for: .seconds(max(0, t0 + t - ProcessInfo.processInfo.systemUptime)))) != nil else { return }
            write(["t": t, "gap": (gap ?? -99999).rounded(), "end": atEnd(), "worst": worst.rounded(), "off": off, "frames": frames,
                   "height": Double(position.probe?.scroller?.contentSize.height ?? 0).rounded()])
        }
        while (try? await Task.sleep(for: .seconds(1))) != nil { write(["now": (gap ?? -99999).rounded(), "end": atEnd()]) }
    }
    func changed(_ atEnd: Bool) {
        let s = position.probe?.scroller
        write(["left": !atEnd, "gap": (gap ?? -99999).rounded(), "finger": s.map { $0.isTracking || $0.isDragging || $0.isDecelerating } ?? false])
    }
}

private struct DEndGate: ViewModifier {
    let thread: String, position: DPrependPosition, atEnd: Bool, why: String
    private final class Now { var atEnd = false; var gate: EndGate? }
    @State private var now = Now()
    @State private var shown = 0
    @Environment(\.scenePhase) private var phase
    func body(content: Content) -> some View {
        content
            .onChange(of: atEnd, initial: true) { old, new in now.atEnd = new; if old != new { now.gate?.changed(new) } }
            .onChange(of: phase) { old, new in if new == .background { shown = -abs(shown) - 1 } else if new == .active, shown < 0 { shown = -shown } }
            .task(id: shown) {
                guard shown >= 0 else { return }
                let g = EndGate(thread: thread, position: position); now.gate = g
                if shown == 0 { NotificationCenter.default.post(name: DDebugFrame.opened, object: nil) }
                await g.measure(shown == 0 ? why : "foreground") { now.atEnd }
            }
    }
}
#endif

extension View {
    @ViewBuilder func dEndGate(_ thread: String, _ position: DPrependPosition, atEnd: Bool, why: String = "open") -> some View {
        #if DEBUG && targetEnvironment(simulator)
        if EndGate.path != nil { modifier(DEndGate(thread: thread, position: position, atEnd: atEnd, why: why)) } else { self }
        #else
        self
        #endif
    }
}

#if DEBUG
/// BACKPLANE_DUO_FRAME's box. With BP_END_FOLD=1 the phone is folded or unfolded a moment after each thread is opened (the size changes, the view stays).
struct DDebugFrame: ViewModifier {
    let box: CGSize
    @State private var unfolded = false
    private static let folds = ProcessInfo.processInfo.environment["BP_END_FOLD"] == "1"
    static let opened = Notification.Name("bp.end.opened")
    func body(content: Content) -> some View {
        content.frame(width: unfolded ? 626 : box.width, height: unfolded ? 890 : box.height)
            .onReceive(NotificationCenter.default.publisher(for: Self.opened)) { _ in
                guard Self.folds else { return }
                DispatchQueue.main.asyncAfter(deadline: .now() + 0.25) { unfolded.toggle() }
            }
    }
}
#endif
