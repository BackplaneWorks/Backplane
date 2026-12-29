import Foundation

/// Pure refresh-token and response-application rules for `DataRoomView`.
/// Active room polling runs only while the scene is active and the hub socket is online;
/// a transient failure or stale read preserves the last posts so backgrounding/reconnecting
/// never blanks the room, while an authoritative empty page or explicit room deletion clears it.
struct RoomRefresh: Equatable {
    enum Outcome<Post> {
        case posts([Post])
        case deleted
        case transientFailure
    }

    let room: String
    let connection: Int
    let revision: Int

    static func token(
        room: String,
        active: Bool,
        online: Bool,
        connection: Int,
        revision: Int
    ) -> RoomRefresh? {
        guard active, online else { return nil }
        return RoomRefresh(room: room, connection: connection, revision: revision)
    }

    /// True only when the hub confirmed the room was deleted (`ROOM_DELETED`),
    /// never on ambiguous `unknown room` (which can occur during startup or mirror sync),
    /// offline, timeout, network, or decode failures.
    static func isRoomDeleted(code: String) -> Bool {
        code == "ROOM_DELETED"
    }

    static func apply<Post>(
        existing: [Post],
        outcome: Outcome<Post>,
        started: RoomRefresh,
        current: RoomRefresh?
    ) -> [Post] {
        guard started == current else { return existing }
        switch outcome {
        case .posts(let page): return page
        case .deleted: return []
        case .transientFailure: return existing
        }
    }
}
