import Foundation

/// One row of a reply still being written. The hub cuts only between blocks, so each piece is drawn by itself: what stands is not parsed again
/// when more comes, and a selection in it stays.
struct LivePara: Equatable, Identifiable {
    let id: String
    var pieces: [String]
}

/// The finished paragraphs of the open thread's unfinished reply (hub feature `paras`, docs/PHONE-DATA.md). They are no entries: the thread's saved
/// copy, find, reply, copy, delete and Siri know the posted message alone. The voice (HandsFree, also in the car) reads its own of the thread it talks to. No UI here: Tests/LiveParasTests.swift runs it by itself.
struct LiveParas {
    private(set) var thread = ""
    private(set) var rows: [LivePara] = []
    private var sub = 0
    private var asks = 0
    private var asking = 0 // the ask whose answer is awaited, 0 for none
    private var held: [[String: Any]] = []

    /// The thread is being asked for; the number goes with the answer. Only the newest ask counts.
    mutating func ask(_ id: String) -> Int {
        if id != thread { clear() }
        thread = id; held = []; asks += 1; asking = asks
        return asking
    }
    /// Everything that shows, as `thread.open` answers it. A push of the new subscription handled before this was called comes after it.
    mutating func answer(_ ask: Int, sub new: Int, rows all: [LivePara]) {
        guard ask != 0, ask == asking else { return }
        asking = 0; sub = new; rows = all
        let late = held.filter { Self.int($0["sub"]) == new }; held = []
        for o in late { apply(o) }
    }
    mutating func failed(_ ask: Int) { if ask != 0, ask == asking { asking = 0; held = [] } }

    /// A `k:"paras"` push, or an `entry` push for its `paras` (the rows that still show beside the message). One without them changes nothing.
    mutating func push(_ o: [String: Any]) {
        guard !thread.isEmpty, o["thread"] as? String == thread else { return }
        let s = Self.int(o["sub"])
        if s != 0, s == sub { apply(o) } else if asking != 0 { held.append(o) }
    }
    /// The thread was left, or the socket is gone.
    mutating func clear() { thread = ""; rows = []; sub = 0; asking = 0; held = [] }
    mutating func leave(_ id: String) { if id == thread { clear() } }

    private mutating func apply(_ o: [String: Any]) {
        let entry = o["k"] as? String == "entry"
        if let still = o[entry ? "paras" : "ids"] as? [String] { rows.removeAll { !still.contains($0.id) } }
        guard !entry, let id = o["id"] as? String, !id.isEmpty else { return }
        let at = rows.firstIndex { $0.id == id }
        if let text = o["text"] as? String {
            if let at { rows[at].pieces = [text] } else { rows.append(LivePara(id: id, pieces: [text])) }
        } else if let at, let more = o["append"] as? String, !more.isEmpty {
            rows[at].pieces.append(more)
        } // an append to a row not held: its start never came, so nothing until the message, not half a reply
    }
    private static func int(_ v: Any?) -> Int { (v as? Int) ?? (v as? Double).map { Int($0) } ?? 0 }
}
