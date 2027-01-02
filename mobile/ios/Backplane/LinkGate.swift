#if DEBUG && targetEnvironment(simulator)
import SwiftUI
import UIKit
import UIKit.UIGestureRecognizerSubclass

/// Observe the app and system dispatch boundaries without leaving the
/// conversation. Only the two link test scenes install a recorder.
@MainActor @Observable final class LinkGate {
    static var active: LinkGate?
    let candidate = ProcessInfo.processInfo.environment["BP_LINK_CANDIDATE"] == "1"
    @ObservationIgnored var tick = 0
    @ObservationIgnored var appearances = 0
    @ObservationIgnored var received = 0
    var finger = "-"
    private(set) var count = 0
    private(set) var last = ""

    static func targets(_ rows: [DWorkRow]) -> [(id: [String], row: DWorkRow)] {
        var seen: [[String]: Int] = [:]
        return rows.map { row in
            let target = [row.kind, row.key ?? "", row.act ?? "", row.value ?? ""]
            let occurrence = seen[target, default: 0]
            seen[target] = occurrence + 1
            return (target + [String(occurrence)], row)
        }
    }

    func record(_ url: URL) {
        count += 1
        last = url.absoluteString
    }
}

struct LinkGateView: View {
    let client: DataClient
    let tray: Bool
    @State private var gate = LinkGate()

    var body: some View {
        Group {
            if tray {
                ConversationTraySheet(client: client, thread: "preview", queued: [], initialSection: .work)
            } else {
                NavigationStack { DataThreadView(client: client, id: "preview") }
            }
        }
        .background(LinkTouchProbe())
        .overlay(alignment: .top) {
            LinkReadout(client: client, gate: gate)
        }
        .task {
            LinkGate.active = gate
            defer { LinkGate.active = nil }
            await client.streamGateLinks()
        }
    }
}

private struct LinkReadout: View {
    let client: DataClient
    let gate: LinkGate
    var body: some View {
        VStack {
            Text(verbatim: "\(gate.count) \(gate.last)").accessibilityIdentifier("gate.opens")
            let pieces = client.paras("preview").first?.pieces.count ?? 0
            if pieces > 0 && client.work["preview"] != nil {
                Text(verbatim: String(pieces)).accessibilityIdentifier("gate.stream")
            }
            Text(verbatim: gate.finger).accessibilityIdentifier("gate.finger")
        }.font(.caption2).allowsHitTesting(false)
    }
}

/// A passive observer at the window. No view invalidation between down and up.
private struct LinkTouchProbe: UIViewRepresentable {
    final class Finger: UIGestureRecognizer {
        private var start = ""
        private weak var scroller: UIScrollView?
        private var y: CGFloat = 0
        override func canPrevent(_: UIGestureRecognizer) -> Bool { false }
        override func canBePrevented(by _: UIGestureRecognizer) -> Bool { false }

        override func touchesBegan(_ touches: Set<UITouch>, with _: UIEvent) {
            guard let gate = LinkGate.active else { return }
            var parent = touches.first?.view
            while let node = parent, !(node is UIScrollView) { parent = node.superview }
            scroller = parent as? UIScrollView
            y = scroller?.contentOffset.y ?? 0
            gate.received += 1
            start = "\(gate.received) t\(gate.tick) r\(gate.appearances)"
        }
        override func touchesEnded(_: Set<UITouch>, with _: UIEvent) { finish("up") }
        override func touchesCancelled(_: Set<UITouch>, with _: UIEvent) { finish("cancel") }
        private func finish(_ result: String) {
            if let gate = LinkGate.active {
                let dy = Int(((scroller?.contentOffset.y ?? y) - y).rounded())
                gate.finger = "\(start) \(result) t\(gate.tick) r\(gate.appearances) dy\(dy)"
            }
            state = .failed
        }
    }
    final class Anchor: UIView {
        let finger = Finger()
        override func didMoveToWindow() {
            super.didMoveToWindow()
            finger.view?.removeGestureRecognizer(finger)
            finger.cancelsTouchesInView = false
            finger.delaysTouchesEnded = false
            window?.addGestureRecognizer(finger)
        }
    }
    func makeUIView(context: Context) -> UIView { Anchor() }
    func updateUIView(_ view: UIView, context: Context) {}
}
#endif
