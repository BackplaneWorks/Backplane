import Foundation

// Reference words drawn as pills, in a sent message and in the draft: `@bot`, `>thread`, `%project`, `#room`, `&model`, `~machine`
// and `$skill`. The text keeps its characters, so what is copied, sent and undone is the text as written; these functions only say
// which words are pills and how the caret treats one.
// The same rules as web/src/skill-pills.ts (this is its port), the desktop client (native/gpui/src/screens/pills.rs), the hub
// (agents/skills.rs `mention_tokens`, session/mention.rs `sigil_words`) and the Android app; test/fixtures/skill_pills.json holds
// the cases all of them pass (mobile/ios/Tests/SkillPillsTests.swift). Offsets are UTF-16 units, as NSString and UITextView count.

struct PillToken: Equatable {
    var start: Int
    var end: Int
    /// The word as written, with its sigil.
    var word: String
}

/// `[start, end)` of a pill in its text.
struct PillRange: Equatable {
    var start: Int
    var end: Int
    init(_ start: Int, _ end: Int) { self.start = start; self.end = end }
}

enum SkillPills {
    // JavaScript's `\s`, as the web client's isSpace
    private static func isSpace(_ c: unichar) -> Bool {
        switch c {
        case 0x09, 0x0A, 0x0B, 0x0C, 0x0D, 0x20, 0xA0, 0x1680, 0x2028, 0x2029, 0x202F, 0x205F, 0x3000, 0xFEFF: return true
        default: return c >= 0x2000 && c <= 0x200A
        }
    }
    // ( [ " ' `
    private static func isOpen(_ c: unichar) -> Bool { c == 0x28 || c == 0x5B || c == 0x22 || c == 0x27 || c == 0x60 }
    private static func isAsciiAlnum(_ c: unichar) -> Bool { (c >= 48 && c <= 57) || (c >= 65 && c <= 90) || (c >= 97 && c <= 122) }
    // letters, digits, - _ :
    private static func isNameChar(_ c: unichar) -> Bool { isAsciiAlnum(c) || c == 0x2D || c == 0x5F || c == 0x3A }
    private static func closes(_ u: [unichar], _ at: Int) -> Bool {
        if at >= u.count { return true }
        let c = u[at]
        if isSpace(c) { return true }
        if c == 0x2E { return !(at + 1 < u.count && isAsciiAlnum(u[at + 1])) }   // a `.` no letter or digit follows
        // , ; ! ? ) ] } " ' `
        return c == 0x2C || c == 0x3B || c == 0x21 || c == 0x3F || c == 0x29 || c == 0x5D || c == 0x7D || c == 0x22 || c == 0x27 || c == 0x60
    }

    /// The `$name` words of a text given as its UTF-16 units.
    static func ranges(_ u: [unichar]) -> [PillRange] {
        var out: [PillRange] = []
        var i = 0
        while i < u.count {
            if u[i] != 0x24 || !(i == 0 || isSpace(u[i - 1]) || isOpen(u[i - 1])) { i += 1; continue }
            var end = i + 1
            while end < u.count && isNameChar(u[end]) { end += 1 }
            if end > i + 1 && closes(u, end) { out.append(PillRange(i, end)) }
            i = max(end, i + 1)
        }
        return out
    }
    private static func word(_ u: [unichar], _ r: PillRange) -> String { String(utf16CodeUnits: Array(u[r.start..<r.end]), count: r.end - r.start) }

    /// The `$name` words of `text`: a `$` at the start, after white space or after an opening bracket or quote, then letters,
    /// digits, `-`, `_` and `:`, ended by the end, white space or closing punctuation (`$HOME/x` and `$a.md` are no words).
    static func skillTokens(_ text: String) -> [PillToken] {
        guard text.utf8.contains(0x24) else { return [] }
        let u = Array(text.utf16)
        return ranges(u).map { PillToken(start: $0.start, end: $0.end, word: word(u, $0)) }
    }

    // @ > % # & ~
    private static func isRefSigil(_ c: unichar) -> Bool { c == 0x40 || c == 0x3E || c == 0x25 || c == 0x23 || c == 0x26 || c == 0x7E }
    // . , : ; ! ? ) " ' `
    private static func isRefTail(_ c: unichar) -> Bool {
        c == 0x2E || c == 0x2C || c == 0x3A || c == 0x3B || c == 0x21 || c == 0x3F || c == 0x29 || c == 0x22 || c == 0x27 || c == 0x60
    }
    private static func isSigil(_ c: unichar) -> Bool { c == 0x24 || isRefSigil(c) }

    /// The other sigils' words of a text given as its UTF-16 units.
    static func refRanges(_ u: [unichar]) -> [PillRange] {
        var out: [PillRange] = []
        func separator(_ c: unichar) -> Bool { isSpace(c) || c == 0x2C || c == 0x3B }
        var i = 0
        while i < u.count {
            if separator(u[i]) { i += 1; continue }
            var stop = i
            while stop < u.count && !separator(u[stop]) { stop += 1 }
            var start = i
            while start < stop && (isOpen(u[start]) || u[start] == 0x7B) { start += 1 }
            var end = stop
            while end > start {
                if isRefTail(u[end - 1]) || u[end - 1] == 0x7D { end -= 1; continue }
                if u[end - 1] == 0x5D {   // a `]` no `[` opens
                    var open = 0, shut = 0
                    for k in start..<end { if u[k] == 0x5B { open += 1 } else if u[k] == 0x5D { shut += 1 } }
                    if shut > open { end -= 1; continue }
                }
                break
            }
            if end - start > 1 && isRefSigil(u[start]) { out.append(PillRange(start, end)) }
            i = stop
        }
        return out
    }

    /// The other reference words of `text` (`@bot`, `>thread`, `%project`, `#room`, `&model`, `~machine`), as the hub cuts them
    /// (session/mention.rs `sigil_words`): a run with no white space, its opening brackets and quotes off the front, its
    /// punctuation (and a `]` no `[` opens) off the end, that starts with a sigil and has something after it.
    static func refTokens(_ text: String) -> [PillToken] {
        let u = Array(text.utf16)
        guard u.contains(where: isRefSigil) else { return [] }
        return refRanges(u).map { PillToken(start: $0.start, end: $0.end, word: word(u, $0)) }
    }

    /// Every reference word of a text given as its UTF-16 units, in order: its `$skill` words and the words of the other sigils.
    static func allRanges(_ u: [unichar]) -> [PillRange] {
        let refs = refRanges(u)
        guard u.contains(0x24) else { return refs }
        let skills = ranges(u)
        if refs.isEmpty { return skills }
        // (a stable sort by the start, the skills first, as the web client's)
        return (skills + refs).enumerated().sorted { $0.element.start != $1.element.start ? $0.element.start < $1.element.start : $0.offset < $1.offset }.map(\.element)
    }

    /// Every reference word of `text`, in order.
    static func pillTokens(_ text: String) -> [PillToken] {
        let u = Array(text.utf16)
        guard u.contains(where: isSigil) else { return [] }
        return allRanges(u).map { PillToken(start: $0.start, end: $0.end, word: word(u, $0)) }
    }

    /// The word being typed (its start), which stays plain text until the caret leaves it: `prev` is the one before this change.
    /// A change that types inside a word (no white space, not the whole word at once) makes that word live; a deletion keeps the
    /// live word live; anything else (a paste of a whole word, a pick, the caret going elsewhere) ends it.
    static func nextLive(_ prev: Int?, _ oldText: String, _ newText: String, _ caret: Int) -> Int? {
        let new = Array(newText.utf16)
        guard new.contains(where: isSigil) else { return nil }   // no word at all
        let old = Array(oldText.utf16)
        let tokens = allRanges(new)
        func holds(_ t: PillRange?) -> Bool { guard let t else { return false }; return caret > t.start && caret <= t.end }
        func kept() -> Int? {
            guard let prev, let t = tokens.first(where: { $0.start == prev }), holds(t) else { return nil }
            return t.start
        }
        if old == new { return kept() }
        var p = 0
        let limit = min(old.count, new.count)
        while p < limit && old[p] == new[p] { p += 1 }
        var s = 0
        while s < limit - p && old[old.count - 1 - s] == new[new.count - 1 - s] { s += 1 }
        let ins = new[p..<(new.count - s)]
        if ins.isEmpty { return kept() }
        if ins.contains(where: isSpace) { return nil }
        guard let t = tokens.first(where: { $0.start <= p && p + ins.count <= $0.end }), holds(t), ins.count < t.end - t.start else { return nil }
        return t.start
    }

    /// The words drawn as pills: those the hub has a word about (`known`), but for the one being typed.
    static func pillRanges(_ text: String, known: (String) -> Bool, live: Int?) -> [PillRange] {
        pillTokens(text).filter { $0.start != live && known($0.word) }.map { PillRange($0.start, $0.end) }
    }

    private static func inside(_ pills: [PillRange], _ at: Int) -> PillRange? { pills.first { at > $0.start && at < $0.end } }

    /// A place inside a pill goes to its nearer edge (its end when as near).
    static func snapNearest(_ pills: [PillRange], _ at: Int) -> Int {
        guard let p = inside(pills, at) else { return at }
        return at - p.start < p.end - at ? p.start : p.end
    }

    /// The caret moved from `prev` to `next`: one step into a pill from an edge crosses it, any other place inside goes to the nearer edge.
    static func snapCaret(_ pills: [PillRange], _ prev: Int, _ next: Int) -> Int {
        guard let p = inside(pills, next) else { return next }
        if prev == p.end && next == p.end - 1 { return p.start }
        if prev == p.start && next == p.start + 1 { return p.end }
        return snapNearest(pills, next)
    }

    /// A selection never ends inside a pill: each end goes outward to take the whole pill.
    static func snapSelection(_ pills: [PillRange], _ start: Int, _ end: Int) -> PillRange {
        if start == end { let at = snapNearest(pills, start); return PillRange(at, at) }
        return PillRange(inside(pills, start)?.start ?? start, inside(pills, end)?.end ?? end)
    }

    /// Backspace with the caret after a pill removes the pill.
    static func backspaceRange(_ pills: [PillRange], _ caret: Int) -> PillRange? { pills.first { $0.end == caret } }

    /// Delete with the caret before a pill removes the pill.
    static func deleteRange(_ pills: [PillRange], _ caret: Int) -> PillRange? { pills.first { $0.start == caret } }

    /// Left (`dir` -1) or Right (1) from `caret`: across a pill in one step, else nil (the key does what it does).
    static func stepOver(_ pills: [PillRange], _ caret: Int, _ dir: Int) -> Int? {
        if dir < 0 { return pills.first { $0.end == caret }?.start }
        return pills.first { $0.start == caret }?.end
    }

    // MARK: what the phone adds for its own drawing (not in the shared rules)

    /// Machine tags change which project and thread words belong to this hub.
    static func machineScope(_ text: String) -> String {
        guard text.contains("~") else { return "" }
        let words = pillTokens(text).map(\.word)
        guard words.contains(where: { $0.hasPrefix("~") }) else { return "" }
        return words.filter { $0.hasPrefix("~") || $0.hasPrefix("%") || $0.hasPrefix(">") }.joined(separator: " ")
    }

    /// The reference words of a draft the composer has no answer for yet, each once, in the order written: what `mentions.resolve` is asked.
    static func unknown(_ text: String, known: (String) -> Bool) -> [String] {
        var out: [String] = []
        for t in pillTokens(text) where !known(t.word) && !out.contains(t.word) { out.append(t.word) }
        return out
    }

    /// A sent message cut for drawing: its text in order, each occurrence of a word the hub gave a ref for (`known`) a piece of its own.
    struct Piece: Equatable { var text: String; var pill: Bool; var start: Int }
    static func pieces(_ text: String, known: (String) -> Bool) -> [Piece] {
        let u = Array(text.utf16)
        func cut(_ a: Int, _ b: Int) -> String { String(utf16CodeUnits: Array(u[a..<b]), count: b - a) }
        var out: [Piece] = []
        var at = 0
        for t in pillTokens(text) where t.start >= at && known(t.word) {
            if t.start > at { out.append(Piece(text: cut(at, t.start), pill: false, start: at)) }
            out.append(Piece(text: t.word, pill: true, start: t.start))
            at = t.end
        }
        if at < u.count { out.append(Piece(text: cut(at, u.count), pill: false, start: at)) }
        return out
    }
}

/// A composer query ending at a collapsed UIKit selection, measured in UTF-16.
struct MentionToken {
    let sigil: String
    let query: String
    let range: Range<String.Index>

    static func at(_ text: String, _ selection: NSRange) -> MentionToken? {
        guard selection.length == 0, let cursor = Range(selection, in: text)?.lowerBound else { return nil }
        var start = cursor
        while start > text.startIndex {
            start = text.index(before: start)
            let c = text[start]
            if c.isWhitespace { break }
            guard "@>%#&~$".contains(c) else { continue }
            if start != text.startIndex {
                let previous = text[text.index(before: start)]
                guard previous.isWhitespace || "([{\"'`,;".contains(previous) else { continue }
            }
            let query = String(text[text.index(after: start)..<cursor])
            guard query.utf16.count <= 64, query.allSatisfy({ valid($0, for: c) }) else { return nil }
            var end = cursor
            while end < text.endIndex && !text[end].isWhitespace && !",;)]}\"'`".contains(text[end]) { end = text.index(after: end) }
            return MentionToken(sigil: String(c), query: query, range: start..<end)
        }
        return nil
    }

    func completing(_ text: String, with word: String) -> (text: String, caret: Int) {
        let suffix = text[range.upperBound...]
        let space = suffix.first?.isWhitespace == true ? "" : " "
        let before = String(text[..<range.lowerBound]) + word + space
        return (before + suffix, before.utf16.count + (suffix.first == " " ? 1 : 0))
    }

    private static func valid(_ c: Character, for sigil: Character) -> Bool {
        (c.isASCII && (c.isLetter || c.isNumber)) || "_-".contains(c)
            || (sigil == "~" && c == ".") || (sigil == "&" && "/.:+[]".contains(c)) || (sigil == "$" && c == ":")
    }
}

/// A hub-selected edit in the same UTF-16 coordinates as the composer's selection.
struct CommandMenu: Decodable {
    struct Item: Decodable, Equatable { let label, desc, insert: String }
    let start, end: Int
    let hint: String
    let showError, mentions: Bool?
    let error: String?
    let items: [Item]
    func pick(_ text: String, _ index: Int) -> (String, Int)? {
        guard items.indices.contains(index), start >= 0, end >= start, end <= text.utf16.count,
              let range = Range(NSRange(location: start, length: end - start), in: text) else { return nil }
        let insert = items[index].insert
        return (text.replacingCharacters(in: range, with: insert), start + insert.utf16.count)
    }
}
