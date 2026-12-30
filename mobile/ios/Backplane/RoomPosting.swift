import Foundation
import Observation

/// What a room's composer holds: the draft, and apart from it the one post that is on its way or was not sent. The hub's answer only ever
/// touches that post, never the draft typed meanwhile. It outlives its view (DataClient.roomPosting), so leaving the room loses neither.
@Observable final class RoomPosting {
    /// `id` is the clientId: the hub takes one it already has for the same post, so Retry after a lost answer posts nothing twice.
    struct Post: Equatable { let id: String; let text: String; let images: [Data] }

    let box: String
    @ObservationIgnored private let put: (String, String) -> Void
    var draft: String { didSet { if draft != oldValue { put(box, draft) } } }
    var images: [Data] = []
    private(set) var post: Post?
    private(set) var sending = false
    /// why it was not sent ("": the app ended before the answer)
    private(set) var error = ""

    /// The words on their way are on disk too: an app that ended meanwhile shows them as not sent. (Pictures are only in memory, as the draft's.)
    static func postKey(_ box: String) -> String { box + " post" }

    init(box: String, get: (String) -> String?, put: @escaping (String, String) -> Void) {
        self.box = box; self.put = put
        draft = get(box) ?? ""
        if let kept = get(Self.postKey(box)), let cut = kept.firstIndex(of: "\n") {
            post = Post(id: String(kept[..<cut]), text: String(kept[kept.index(after: cut)...]), images: [])
        }
    }

    /// Post pressed: the draft becomes the post on its way and the field is empty at once. nil: nothing to send, or one is still open.
    func begin(id: String = UUID().uuidString) -> Post? {
        let text = draft.trimmingCharacters(in: .whitespacesAndNewlines)
        guard post == nil, !text.isEmpty || !images.isEmpty else { return nil }
        let p = Post(id: id, text: text, images: images)
        if !text.isEmpty { put(Self.postKey(box), id + "\n" + text) }
        post = p; sending = true; error = ""
        draft = ""; images = []
        return p
    }
    /// The same post again, under the same id.
    func retry() -> Post? {
        guard let post, !sending else { return nil }
        sending = true; error = ""
        return post
    }
    /// The hub's answer for `id` (nil: it has it). One for a post that is no longer open changes nothing.
    func answered(_ id: String, error: String?) {
        guard let post, post.id == id, sending else { return }
        if let error { sending = false; self.error = error } else { close() }
    }
    /// The room shows these posts: ours among them has arrived, whatever was answered. (A swarm that lives on another machine puts that machine's
    /// name before the id.)
    func seen(_ ids: some Sequence<String>) {
        guard let post, ids.contains(where: { $0 == post.id || $0.hasSuffix("." + post.id) }) else { return }
        close()
    }
    /// Remove on a post that was not sent.
    func remove() { if !sending { close() } }

    private func close() { post = nil; sending = false; error = ""; put(Self.postKey(box), "") }
}
