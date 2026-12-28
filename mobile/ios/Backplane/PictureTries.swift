import CoreGraphics
import Foundation

/// When a row asks the hub for its picture: once when it is drawn (`id`), and after a failure once more on each new connection, until it
/// has it. So a lasting refusal is no loop, and a download under way outlives the connection its question went over. Pure
/// (Tests/PictureTriesTests.swift); `dPictureTask` runs it.
struct DPictureTries {
    struct Key: Equatable { let id: String?; let again: Int? }
    private var got: String?
    private var failed: (id: String, on: Int)?
    /// Changes when it is time to look again: another picture, or, once it failed, another connection.
    func key(_ id: String?, _ connection: Int) -> Key { Key(id: id, again: id != nil && failed?.id == id ? connection : nil) }
    func due(_ id: String?, _ connection: Int) -> Bool { id == nil || (id != got && !(failed?.id == id && failed?.on == connection)) }
    /// `on`: the connection there was when it was asked, not the one there is now.
    /// `cancelled`: the row went on to something else meanwhile, so the picture is not here.
    mutating func ended(_ id: String, on: Int, ok: Bool, cancelled: Bool = false) {
        guard !cancelled else { return }
        got = ok ? id : nil
        failed = ok ? nil : (id, on)
    }
    /// The row is out of the way and lets go of its picture: it asks when it comes back. Said as that begins, never at its end: a late end
    /// wiped out that the picture had failed meanwhile, and the row did not ask again on the next connection.
    mutating func away() { got = nil; failed = nil }
}

/// Whether a row is on the screen or within one screen of it. SwiftUI can lose a change that is taken back within a frame, as when a thread
/// is opened from the phone's own copy and its rows find their places. A row that is near says where it is too, so its next move tells again.
struct DNearby: Equatable {
    let near: Bool
    private let at: CGFloat?
    init(viewport: CGRect?, row: CGSize) {
        near = viewport.map { $0.insetBy(dx: 0, dy: -$0.height).intersects(CGRect(origin: .zero, size: row)) } ?? true
        at = near ? viewport?.minY : nil
    }
}
