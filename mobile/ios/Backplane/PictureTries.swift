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
    mutating func ended(_ id: String?, on: Int, ok: Bool) {
        got = ok ? id : nil
        failed = ok ? nil : id.map { ($0, on) }
    }
}
