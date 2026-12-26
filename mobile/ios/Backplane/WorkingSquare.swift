import Foundation

/// The working square's breath, the desktop's to the pose (native/gpui/src/part.rs `pulse`): eased, there and back in 1.2 s, in five steps a second.
/// Drawn by Core Animation, so the app itself does nothing between or at the steps, and the screen is drawn only when a pose changes.
enum WorkingSquare {
    static let side = 12.0, step = 0.2, breath = 1.2

    /// 0 (smallest, palest) to 1 (whole), one a step.
    static let poses: [Double] = (0..<Int((breath / step).rounded())).map { i in
        let t = Double(i) * step / breath, d = t < 0.5 ? t * 2 : (1 - t) * 2
        return d < 0.5 ? 2 * d * d : 1 - 2 * (1 - d) * (1 - d)
    }
    static func size(_ pose: Double) -> Double { 5 + 7 * pose }
    static func opacity(_ pose: Double) -> Double { 0.45 + 0.55 * pose }
}

#if canImport(UIKit)
import SwiftUI

/// `still`: the system asks for less motion, and the square stays whole.
struct DWorkingSquare: UIViewRepresentable {
    let still: Bool

    final class Square: UIView {
        var still = false { didSet { if still != oldValue { breathe() } } }

        override init(frame: CGRect) {
            super.init(frame: frame)
            backgroundColor = UIColor(BackplaneDesign.ok)
            isUserInteractionEnabled = false
        }
        required init?(coder: NSCoder) { nil }

        // a layer's animations are gone once its view leaves the window
        override func didMoveToWindow() { super.didMoveToWindow(); breathe() }

        private func breathe() {
            layer.removeAllAnimations()
            guard window != nil, !still else { return }
            let poses = WorkingSquare.poses
            for (key, values) in [("transform.scale", poses.map { WorkingSquare.size($0) / WorkingSquare.side }), ("opacity", poses.map(WorkingSquare.opacity))] {
                let a = CAKeyframeAnimation(keyPath: key)
                a.values = values
                a.keyTimes = (0...poses.count).map { NSNumber(value: Double($0) / Double(poses.count)) } // discrete: one more time than values
                a.calculationMode = .discrete
                a.duration = WorkingSquare.breath
                a.repeatCount = .infinity
                a.isRemovedOnCompletion = false // or the system takes it away when the app goes to the background
                layer.add(a, forKey: key)
            }
        }
    }

    func makeUIView(context: Context) -> Square { Square() }
    func updateUIView(_ v: Square, context: Context) { v.still = still }
}
#endif
