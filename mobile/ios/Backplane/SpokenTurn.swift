import Foundation

/// What is left to say of everything an agent writes after a spoken message, until its turn is over: each message in the order it was written, each by
/// `SpokenAnswer` (its words, its limit), and each finished paragraph as soon as the voice is free. It is fed with looks at the thread, not with pushes: a look
/// holds all that stands, so one that was missed leaves nothing out and one that comes again adds nothing. No UI and no sound: Tests/SpokenTurnTests.swift.
struct SpokenTurn {
    struct Said: Equatable { var id: String; var text: String }
    private struct Item {
        let key: Int
        /// The row it is shown by while it is written, and the message once that is posted.
        var row: String?, entry: String?
        var text = "", words = SpokenAnswer(), finished = false
        /// Its row is gone and no message came: thrown away by the agent's program, which may write it again.
        var lost = false
        /// Looks at which a later reply was being written and this one still had no message.
        var passed = 0
        /// Words that came after their reply was cut off by a new message: no message will hold them, so nothing waits for more of them.
        var left: Bool { entry == nil && passed >= 2 }
        /// Whether `t` goes on from these words. A row with nothing to say in it (a table) is compared as it is written, or it would be the start of any message.
        func fits(_ t: String) -> Bool { Briefing.lines(text).isEmpty ? t.hasPrefix(text) : words.fits(t) }
    }
    private var items: [Item] = [], keys = 0, current: Int?
    private(set) var over = false
    private var stopped = false, any = false

    /// The words on screen: the message being said, else the newest.
    var shown: String { (items.first { $0.key == current } ?? items.last { !$0.lost })?.text ?? "" }
    var started: Bool { !items.isEmpty }
    var speaking: Bool { current != nil }

    /// What stands in the thread since the message: the posted ones, and the rows of those still being written (nil: a hub that sends none, so only the last
    /// message is said, once the turn is over). Both from one reading, oldest first; a posted message may be left out once it was given. Whether anything is new.
    @discardableResult mutating func look(posted: [Said], rows: [Said]?, over end: Bool = false) -> Bool {
        guard !over, !stopped else { return false }
        let before = items.map(\.text)
        guard let rows else {
            if let last = posted.last { items = [fresh(entry: last)] }
            if end { over = true; if let last = posted.last { items[0].words.done(last.text) } }
            return items.map(\.text) != before
        }
        for m in posted {
            if let i = items.firstIndex(where: { $0.entry == m.id }) { if !items[i].finished { items[i].text = m.text; items[i].words.done(m.text) }; continue }
            if let i = items.firstIndex(where: { $0.entry == nil && $0.fits(m.text) }) {
                items[i].entry = m.id; items[i].lost = false; items[i].text = m.text; items[i].words.done(m.text)
                // the hub posts them in the order they were written: an older one still without a message will have none
                let key = items[i].key; var past = false
                items.removeAll { past = past || $0.key == key; return !past && $0.entry == nil }
            } else {
                var n = fresh(entry: m); n.words.done(m.text)
                items.insert(n, at: items.firstIndex { $0.entry == nil } ?? items.count)
            }
        }
        for i in items.indices where items[i].entry == nil { items[i].lost = !rows.contains { $0.id == items[i].row } }
        for r in rows {
            if let i = items.firstIndex(where: { $0.row == r.id }) { if items[i].entry == nil { items[i].text = r.text; items[i].words.grew(r.text) }; continue }
            // written again after it was thrown away: goes on behind what was said when it starts the same, else it is said from its start
            if let i = items.firstIndex(where: { $0.lost && $0.fits(r.text) }) { items[i].row = r.id; items[i].lost = false; items[i].text = r.text; items[i].words.grew(r.text); continue }
            items.removeAll { $0.lost }
            keys += 1; var n = Item(key: keys, row: r.id, text: r.text); n.words.grew(r.text); items.append(n)
        }
        if let newest = items.lastIndex(where: { $0.entry == nil && !$0.lost }) { for i in items.indices { items[i].passed = items[i].entry == nil && i < newest ? items[i].passed + 1 : 0 } }
        if end { over = true; items.removeAll { $0.entry == nil } }
        return items.map(\.text) != before
    }
    private mutating func fresh(entry m: Said) -> Item { keys += 1; return Item(key: keys, entry: m.id, text: m.text) }

    /// The piece `next` gave was said to its end.
    mutating func finished() {
        if let i = items.firstIndex(where: { $0.key == current }) { items[i].words.finished() }
        current = nil
    }
    /// The person pressed, left, wrote, stopped the agent or was called: nothing more is said, whatever still arrives.
    mutating func stop() { stopped = true }

    /// Asked when the voice is free and whenever something changed.
    mutating func next(hidden: Bool) -> SpokenAnswer.Step {
        if stopped || speaking { return .wait }
        if hidden {
            guard over else { return .wait }
            // that something came is said once, however many messages it is
            var probe = self
            guard case .say = probe.next(hidden: false) else { return .end }
            any = true; for i in items.indices { items[i].finished = true }
            current = 0
            return .say(Tr.k("surface.siri.hidden"))
        }
        for i in items.indices where !items[i].finished && !items[i].lost && !items[i].left {
            switch items[i].words.next(hidden: false) {
            case .wait: return .wait
            case .end: items[i].finished = true
            case .say(let t):
                // a message with nothing to say in it (a table alone) is passed over
                if t.isEmpty { items[i].finished = true; continue }
                any = true; current = items[i].key
                return .say(t)
            }
        }
        guard over else { return .wait }
        if any { return .end }
        any = true; current = 0
        return .say("")
    }
}
