import Foundation

/// Pure video attachment classification and formatting helpers (tested outside UIKit/AVKit via swiftc).
enum VideoMediaCore {
    static let videoExtensions: Set<String> = ["mp4", "mov", "m4v", "webm", "3gp", "mkv"]

    static func isVideo(name: String) -> Bool {
        let ext = (name as NSString).pathExtension.lowercased()
        return !ext.isEmpty && videoExtensions.contains(ext)
    }

    static func formatDuration(_ seconds: Double) -> String {
        guard seconds.isFinite, seconds > 0 else { return "" }
        let total = Int(seconds.rounded())
        let h = total / 3600
        let m = (total % 3600) / 60
        let s = total % 60
        if h > 0 { return String(format: "%d:%02d:%02d", h, m, s) }
        return String(format: "%d:%02d", m, s)
    }
}
