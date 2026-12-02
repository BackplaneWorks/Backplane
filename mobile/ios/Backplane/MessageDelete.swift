import Foundation

// Delete message on the phone (docs/PHONE-DATA.md, feature `delete`): which messages and room posts offer it in their long-press menu, what the
// hub is sent, and what an open thread does with the hub's `entry.removed`. The app asks first (a confirmation dialog); the hub decides and says
// why not (a reply still being written, a message of the running turn). Pure: no UI, no socket (test: Tests/MessageDeleteTests.swift;
// scripts/mobile/ios-unit-tests.sh). Android: MessageDelete.kt; desktop: native/gpui/src/screens/msgdel.rs.
enum MessageDelete {
    /// A logged message of the person's or an agent's: not the reply being streamed, not one still sending, no tool row, ask or note.
    static func of(id: String, kind: String, live: Bool = false, sending: Bool = false) -> Bool {
        (kind == "user" || kind == "assistant") && !live && !sending && !id.isEmpty && !id.hasPrefix("local:") && !id.hasPrefix("live:") && !id.hasPrefix("@")
    }
    /// A room's post of the person's or a bot's, in a room of this hub (a guard's own note, `hub`, stays).
    static func post(room: String, id: String, from: String) -> Bool { !room.isEmpty && !room.contains("~") && !id.isEmpty && from != "hub" }
    /// `message.delete`.
    static func param(thread: String, id: String) -> [String: String] { ["thread": thread, "id": id] }
    /// `room.post.delete`.
    static func postParam(room: String, id: String) -> [String: String] { ["room": room, "id": id] }
    /// What a refused delete says: the hub's sentence, or (it gave none) that the message or post is not there. In English: the note translates it.
    static func refusal(_ said: String, post: Bool) -> String {
        let s = said.trimmingCharacters(in: .whitespacesAndNewlines)
        return s.isEmpty ? (post ? noPost : noMessage) : s
    }
    static let noMessage = "That message is not in this thread (it may already be deleted)."
    static let noPost = "That post is not in this room (it may already be deleted)."
    /// The ids without the one the hub removed; nil when it was not there (nothing to redraw or save).
    static func without<T>(_ l: [T], id: String, idOf: (T) -> String) -> [T]? {
        let n = l.filter { idOf($0) != id }
        return n.count == l.count ? nil : n
    }
}
