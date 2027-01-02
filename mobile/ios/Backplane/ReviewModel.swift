import Foundation

/// The Diff page's model: what the hub sends (`viewer.review`, docs/PHONE-DATA.md; native/host/src/files/codeview.rs) and the few pure
/// functions a client lays it out with (the twin of web/src/viewers/diff-model.ts). The hub reads the diff, colours the lines, marks the
/// changed words, says what is staged and where each comment sits; nothing here reads a diff or compares text.
/// Pure, no SwiftUI: the view only draws what this returns (Tests/ReviewModelTests.swift).
enum ReviewModel {
    // MARK: what the hub sends (decoded forgivingly: a missing field is empty, an extra one ignored)

    /// A run of one colour in a line, on the wire `[class, text]`: class 0 plain, 1 keyword, 2 string, 3 comment, 4 number, 5 type, 6 function,
    /// plus 8 when the run is a word that changed against the line it replaced.
    struct Run: Decodable, Equatable {
        var cls: Int
        var text: String
        init(_ cls: Int, _ text: String) { self.cls = cls; self.text = text }
        init(from d: Decoder) throws {
            var c = try d.unkeyedContainer()
            if let n = try? c.decode(Int.self) { cls = n } else { cls = Int(try c.decode(Double.self)) }
            text = try c.decode(String.self)
        }
        /// the kind of word, 0..6
        var kind: Int { cls & 7 }
        /// a word that changed
        var changed: Bool { cls & 8 != 0 }
    }

    /// One row: k 0 context, 1 added, 2 removed, 3 a note ("\ No newline at end of file"), 4 a hunk's header.
    struct Row: Decodable, Equatable {
        var k: Int
        var t: String
        var o: String
        var n: String
        /// index in its hunk's body (what `viewer.hunk` takes as `lines`)
        var i: Int?
        /// runs of one colour whose texts join to `t` (empty: all plain)
        var g: [Run]
        /// staged already (since the thread began)
        var s: Bool
        /// ids of the comments whose last line this is
        var c: [String]
        /// a header's hunk id, the actions it offers, and how much of it is staged
        var h: String
        var a: [String]
        var st: String
        init(k: Int, t: String, o: String = "", n: String = "", i: Int? = nil, g: [Run] = [], s: Bool = false, c: [String] = [], h: String = "", a: [String] = [], st: String = "") {
            self.k = k; self.t = t; self.o = o; self.n = n; self.i = i; self.g = g; self.s = s; self.c = c; self.h = h; self.a = a; self.st = st
        }
        enum CodingKeys: String, CodingKey { case k, t, o, n, i, g, s, c, h, a, st }
        init(from d: Decoder) throws {
            let x = try d.container(keyedBy: CodingKeys.self)
            k = x.rvInt(.k); t = x.rvStr(.t); o = x.rvStr(.o); n = x.rvStr(.n)
            i = (try? x.decodeIfPresent(Int.self, forKey: .i)) ?? nil
            g = (try? x.decode([Run].self, forKey: .g)) ?? []
            s = x.rvBool(.s)
            c = (try? x.decode([String].self, forKey: .c)) ?? []
            h = x.rvStr(.h)
            a = (try? x.decode([String].self, forKey: .a)) ?? []
            st = x.rvStr(.st)
        }
    }

    /// The line an editor opens a changed file at: its first added line, else where its first removed line was, else 1.
    static func firstChanged(_ lines: [Row]) -> Int {
        let num: (String) -> Int? = { Int($0.trimmingCharacters(in: .whitespaces)).flatMap { $0 > 0 ? $0 : nil } }
        return lines.first(where: { $0.k == 1 }).flatMap { num($0.n) } ?? lines.first(where: { $0.k == 2 }).flatMap { num($0.o) } ?? 1
    }
    struct File: Decodable, Equatable {
        var name: String
        var from: String
        /// added | deleted | modified | renamed | copied
        var status: String
        var add: Int
        var del: Int
        var binary: Bool
        var big: Bool
        /// what may be done to the whole file: stage, unstage, discard
        var acts: [String]
        /// (Thread scope) how much of it is staged: none | some | all
        var st: String
        var lines: [Row]
        init(name: String, from: String = "", status: String = "modified", add: Int = 0, del: Int = 0, binary: Bool = false, big: Bool = false, acts: [String] = [], st: String = "", lines: [Row] = []) {
            self.name = name; self.from = from; self.status = status; self.add = add; self.del = del; self.binary = binary; self.big = big; self.acts = acts; self.st = st; self.lines = lines
        }
        enum CodingKeys: String, CodingKey { case name, from, status, add, del, binary, big, acts, st, lines }
        init(from d: Decoder) throws {
            let x = try d.container(keyedBy: CodingKeys.self)
            name = x.rvStr(.name); from = x.rvStr(.from); status = x.rvStr(.status); add = x.rvInt(.add); del = x.rvInt(.del)
            binary = x.rvBool(.binary); big = x.rvBool(.big)
            acts = (try? x.decode([String].self, forKey: .acts)) ?? []
            st = x.rvStr(.st)
            lines = (try? x.decode([Row].self, forKey: .lines)) ?? []
        }
    }

    struct Reply: Decodable, Equatable, Identifiable {
        var id: String
        var text: String
        var by: String
        var at: Int
        enum CodingKeys: String, CodingKey { case id, text, by, at }
        init(from d: Decoder) throws {
            let x = try d.container(keyedBy: CodingKeys.self)
            id = x.rvStr(.id); text = x.rvStr(.text); by = x.rvStr(.by); at = x.rvInt(.at)
        }
    }

    struct Comment: Decodable, Equatable, Identifiable {
        var id: String
        var file: String
        /// new | old
        var side: String
        var l0: Int
        var l1: Int
        var place: String
        var text: String
        var by: String
        var at: Int
        /// held: in the review being written; open: sent to the agent; resolved
        var state: String
        /// false: its lines are no longer in this diff
        var placed: Bool
        var hunk: String
        /// the diff lines it was written on
        var snip: String
        var replies: [Reply]
        init(id: String, file: String, side: String = "new", l0: Int = 0, l1: Int = 0, place: String = "", text: String = "", by: String = "", at: Int = 0, state: String = "held", placed: Bool = true, hunk: String = "", snip: String = "", replies: [Reply] = []) {
            self.id = id; self.file = file; self.side = side; self.l0 = l0; self.l1 = l1; self.place = place; self.text = text; self.by = by; self.at = at
            self.state = state; self.placed = placed; self.hunk = hunk; self.snip = snip; self.replies = replies
        }
        enum CodingKeys: String, CodingKey { case id, file, side, l0, l1, place, text, by, at, state, placed, hunk, snip, replies }
        init(from d: Decoder) throws {
            let x = try d.container(keyedBy: CodingKeys.self)
            id = x.rvStr(.id); file = x.rvStr(.file); side = x.rvStr(.side); l0 = x.rvInt(.l0); l1 = x.rvInt(.l1); place = x.rvStr(.place)
            text = x.rvStr(.text); by = x.rvStr(.by); at = x.rvInt(.at); state = x.rvStr(.state); placed = x.rvBool(.placed)
            hunk = x.rvStr(.hunk); snip = x.rvStr(.snip)
            replies = (try? x.decode([Reply].self, forKey: .replies)) ?? []
        }
    }

    /// One of the page's scopes: `n` is how many files it holds, nil where the hub gives no count (Thread).
    struct Scope: Decodable, Equatable, Identifiable {
        var id: String
        var label: String
        var n: Int?
        init(id: String, label: String, n: Int? = nil) { self.id = id; self.label = label; self.n = n }
        enum CodingKeys: String, CodingKey { case id, label, n }
        init(from d: Decoder) throws {
            let x = try d.container(keyedBy: CodingKeys.self)
            id = x.rvStr(.id); label = x.rvStr(.label)
            n = (try? x.decodeIfPresent(Int.self, forKey: .n)) ?? nil
        }
    }

    struct Page: Decodable, Equatable {
        var summary: String
        var scope: String
        var scopes: [Scope]
        var context: Int
        var files: [File]
        var comments: [Comment]
        /// comments written and waiting in the review / sent to the agent
        var held: Int
        var open: Int
        /// the last Discard that can be undone ("": none)
        var undo: String
        /// changed files the page does not show
        var more: Int
        init(summary: String = "", scope: String = "thread", scopes: [Scope] = [], context: Int = 3, files: [File] = [], comments: [Comment] = [], held: Int = 0, open: Int = 0, undo: String = "", more: Int = 0) {
            self.summary = summary; self.scope = scope; self.scopes = scopes; self.context = context; self.files = files; self.comments = comments
            self.held = held; self.open = open; self.undo = undo; self.more = more
        }
        enum CodingKeys: String, CodingKey { case summary, scope, scopes, context, files, comments, held, open, undo, more }
        init(from d: Decoder) throws {
            let x = try d.container(keyedBy: CodingKeys.self)
            summary = x.rvStr(.summary); scope = x.rvStr(.scope)
            scopes = (try? x.decode([Scope].self, forKey: .scopes)) ?? []
            context = x.contains(.context) ? x.rvInt(.context) : 3
            files = (try? x.decode([File].self, forKey: .files)) ?? []
            comments = (try? x.decode([Comment].self, forKey: .comments)) ?? []
            held = x.rvInt(.held); open = x.rvInt(.open); undo = x.rvStr(.undo); more = x.rvInt(.more)
        }
    }

    /// `viewer.review` → `{review}` and `viewer.hunk` → `{text, review}`: the page (nil when the answer holds none) and git's words.
    struct Answer: Decodable {
        var review: Page?
        var text: String
        enum CodingKeys: String, CodingKey { case review, text }
        init(from d: Decoder) throws {
            let x = try d.container(keyedBy: CodingKeys.self)
            review = try? x.decode(Page.self, forKey: .review)
            text = x.rvStr(.text)
        }
    }

    struct CommentSave {
        private(set) var busy = false
        private(set) var refusal: String?
        mutating func begin() -> Bool {
            guard !busy else { return false }
            busy = true
            refusal = nil
            return true
        }
        mutating func finish(error: String?) -> Bool {
            busy = false
            refusal = error
            return error == nil
        }
    }

    /// `review.code` → `{id?, sent?}`: the comment written, the ids a review sent.
    struct CodeAnswer: Decodable {
        var id: String
        var sent: [String]
        enum CodingKeys: String, CodingKey { case id, sent }
        init(from d: Decoder) throws {
            guard let x = try? d.container(keyedBy: CodingKeys.self) else { id = ""; sent = []; return }
            id = x.rvStr(.id)
            sent = (try? x.decode([String].self, forKey: .sent)) ?? []
        }
    }

    // MARK: two columns

    /// A row of the two-column layout: a removed line beside the line that replaced it, or a row across both.
    /// `li`/`ri`: the rows' indices in the file's lines (-1 for an empty side).
    struct SplitRow: Equatable {
        var left: Row?
        var right: Row?
        var full: Row?
        var li: Int
        var ri: Int
    }

    /// Two columns from the rows: context on both sides, the i-th of a run of removals beside the i-th of the additions after it.
    static func splitRows(_ lines: [Row]) -> [SplitRow] {
        var out: [SplitRow] = []
        var i = 0
        while i < lines.count {
            let r = lines[i]
            if r.k == 0 { out.append(SplitRow(left: r, right: r, full: nil, li: i, ri: i)); i += 1; continue }
            if r.k != 1 && r.k != 2 { out.append(SplitRow(left: nil, right: nil, full: r, li: i, ri: i)); i += 1; continue }
            var dels: [Int] = [], adds: [Int] = [], notes: [Int] = []
            while i < lines.count && (lines[i].k == 2 || (lines[i].k == 3 && !dels.isEmpty && adds.isEmpty)) {
                if lines[i].k == 2 { dels.append(i) } else { notes.append(i) }
                i += 1
            }
            while i < lines.count && (lines[i].k == 1 || (lines[i].k == 3 && !adds.isEmpty)) {
                if lines[i].k == 1 { adds.append(i) } else { notes.append(i) }
                i += 1
            }
            for j in 0..<max(dels.count, adds.count) {
                let l = j < dels.count ? dels[j] : -1
                let a = j < adds.count ? adds[j] : -1
                out.append(SplitRow(left: l < 0 ? nil : lines[l], right: a < 0 ? nil : lines[a], full: nil, li: l, ri: a))
            }
            for x in notes { out.append(SplitRow(left: nil, right: nil, full: lines[x], li: x, ri: x)) }
        }
        return out
    }

    // MARK: unchanged stretches

    /// A stretch of unchanged lines put away: rows `from...to` of the file's lines.
    struct Fold: Equatable {
        var from: Int
        var to: Int
        var count: Int { to - from + 1 }
    }

    /// The unchanged stretches worth putting away: a run of context longer than `2 * keep + min` keeps `keep` lines at each end (at one end
    /// only when it touches a hunk's header or the file's end). A row with a comment is never put away.
    static func foldContext(_ lines: [Row], keep: Int = 3, min: Int = 4) -> [Fold] {
        var out: [Fold] = []
        var i = 0
        while i < lines.count {
            if lines[i].k != 0 { i += 1; continue }
            var j = i
            while j < lines.count && lines[j].k == 0 { j += 1 }
            // [i, j) is a run of context
            let top = i > 0 && lines[i - 1].k == 4 ? 0 : keep
            let bottom = j >= lines.count || lines[j].k == 4 ? 0 : keep
            var from = i + top
            let to = j - 1 - bottom
            // cut around commented rows: fold only stretches free of them
            if from <= to + 1 {
                for x in from...(to + 1) {
                    let stop = x > to || !lines[x].c.isEmpty
                    if !stop { continue }
                    if x - from >= min { out.append(Fold(from: from, to: x - 1)) }
                    from = x + 1
                }
            }
            i = j
        }
        return out
    }

    /// What a file draws, top to bottom: a row of its lines, a pair of the two-column layout, or a stretch put away.
    enum Item: Equatable {
        case row(Int)
        case pair(SplitRow)
        case fold(Fold)
    }

    /// The file's rows in one column: every row, the stretches of `foldContext` put away as one item unless opened (`opened`: their `from`).
    static func unifiedItems(_ lines: [Row], opened: Set<Int> = []) -> [Item] {
        let folds = foldContext(lines).filter { !opened.contains($0.from) }
        var out: [Item] = []
        var i = 0, f = 0
        while i < lines.count {
            if f < folds.count && folds[f].from == i { out.append(.fold(folds[f])); i = folds[f].to + 1; f += 1; continue }
            out.append(.row(i)); i += 1
        }
        return out
    }

    /// The file's rows in two columns, with the same stretches put away (a stretch is context, one row on both sides).
    static func splitItems(_ lines: [Row], opened: Set<Int> = []) -> [Item] {
        let folds = foldContext(lines).filter { !opened.contains($0.from) }
        var out: [Item] = []
        for s in splitRows(lines) {
            let first = s.li >= 0 ? s.li : s.ri
            if let f = folds.first(where: { first >= $0.from && first <= $0.to }) {
                if f.from == first { out.append(.fold(f)) }
                continue
            }
            out.append(.pair(s))
        }
        return out
    }

    // MARK: what a selection names

    /// The hunk a row belongs to: the index of its header row, -1 before the first.
    static func hunkOf(_ lines: [Row], _ row: Int) -> Int {
        var i = Swift.min(row, lines.count - 1)
        while i >= 0 { if lines[i].k == 4 { return i }; i -= 1 }
        return -1
    }

    struct Anchor: Equatable {
        /// new | old
        var side: String
        var l0: Int
        var l1: Int
    }

    /// The lines a comment written on rows a..b (any order) is about: the new side's, or the old side's when only removed lines were picked.
    static func commentAnchor(_ lines: [Row], _ a: Int, _ b: Int) -> Anchor? {
        let lo = Swift.max(0, Swift.min(a, b)), hi = Swift.min(lines.count - 1, Swift.max(a, b))
        guard lo <= hi else { return nil }
        let rows = lines[lo...hi].filter { $0.k == 0 || $0.k == 1 || $0.k == 2 }
        if rows.isEmpty { return nil }
        let side = rows.allSatisfy { $0.k == 2 } ? "old" : "new"
        let nums = rows.map { Int(side == "old" ? $0.o : $0.n) ?? 0 }.filter { $0 > 0 }
        guard let l0 = nums.min(), let l1 = nums.max() else { return nil }
        return Anchor(side: side, l0: l0, l1: l1)
    }

    struct Target: Equatable {
        var hunk: String
        var acts: [String]
        var lines: [Int]
    }

    /// What Stage, Unstage or Discard of rows a..b names: the hunk and the indices of the changed lines picked in it.
    /// Nil when the rows hold no change or reach into another hunk (one patch is one hunk).
    static func lineTarget(_ lines: [Row], _ a: Int, _ b: Int) -> Target? {
        let lo = Swift.max(0, Swift.min(a, b)), hi = Swift.min(lines.count - 1, Swift.max(a, b))
        guard lo <= hi else { return nil }
        let h = hunkOf(lines, lo)
        if h < 0 || hunkOf(lines, hi) != h { return nil }
        let picked = lines[lo...hi].filter { $0.k == 1 || $0.k == 2 }.compactMap { $0.i }
        let head = lines[h]
        if picked.isEmpty || head.h.isEmpty || head.a.isEmpty { return nil }
        return Target(hunk: head.h, acts: head.a, lines: picked)
    }

    /// The lines picked in a file: rows a..b of its lines (a the first tapped, b the last; any order).
    struct Pick: Equatable {
        var file: String
        var a: Int
        var b: Int
        var lo: Int { Swift.min(a, b) }
        var hi: Int { Swift.max(a, b) }
        func survives(_ old: [File], _ new: [File]) -> Bool {
            guard let prior = old.first(where: { $0.name == file }),
                  let next = new.first(where: { $0.name == file }) else { return false }
            return lo >= 0 && hi < next.lines.count && prior.lines == next.lines
        }
        func holds(_ file: String, _ row: Int) -> Bool { file == self.file && row >= lo && row <= hi }
    }

    /// A tap on a line number: it picks that line; with one line picked, a tap on another of the same file picks the lines between; a tap on
    /// the one picked line lets it go; with a range picked, a tap starts again. A header or a note is no line (the pick stays as it was).
    static func tap(_ pick: Pick?, file: String, row: Int, lines: [Row]) -> Pick? {
        guard row >= 0, row < lines.count, lines[row].k == 0 || lines[row].k == 1 || lines[row].k == 2 else { return pick }
        if let p = pick, p.file == file, p.a == p.b {
            return p.a == row ? nil : Pick(file: file, a: p.a, b: row)
        }
        return Pick(file: file, a: row, b: row)
    }

    /// The pick one line up (`by` -1) or down (1): a single line moves, of a range the end picked last. Headers, notes and the lines
    /// of a stretch still put away are passed over. Nil when there is no such line.
    static func nudge(_ pick: Pick, by: Int, lines: [Row], opened: Set<Int> = []) -> Pick? {
        let step = by < 0 ? -1 : 1
        let away = foldContext(lines).filter { !opened.contains($0.from) }
        var row = pick.b + step
        while row >= 0 && row < lines.count {
            let here = row
            if lines[here].k <= 2 && !away.contains(where: { here >= $0.from && here <= $0.to }) {
                return Pick(file: pick.file, a: pick.a == pick.b ? here : pick.a, b: here)
            }
            row += step
        }
        return nil
    }

    /// "src/a.rs:12-14", "src/a.rs:7 (old)": where a comment goes, as the hub writes a comment's `place`.
    static func place(_ file: String, _ at: Anchor) -> String {
        file + ":" + (at.l0 == at.l1 ? String(at.l1) : "\(at.l0)-\(at.l1)") + (at.side == "old" ? " (old)" : "")
    }

    // MARK: words and places

    /// The header rows of a page in order, for "next change" and "previous change": (file index, row index).
    static func hunkStops(_ files: [File]) -> [[Int]] {
        var out: [[Int]] = []
        for (fi, f) in files.enumerated() { for (ri, r) in f.lines.enumerated() where r.k == 4 { out.append([fi, ri]) } }
        return out
    }

    /// "@@ -12,3 +14,4 @@ fn main()" as its range and what follows it.
    static func headerParts(_ t: String) -> (range: String, context: String) {
        let c = Array(t)
        guard c.count >= 6, c[0] == "@", c[1] == "@", c[2] == " " else { return (t, "") }
        // the first "@" after "@@ " must open the closing " @@"
        guard let p = (3..<c.count).first(where: { c[$0] == "@" }), p >= 4, c[p - 1] == " ", p + 1 < c.count, c[p + 1] == "@" else { return (t, "") }
        var rest = p + 2
        if rest < c.count && c[rest] == " " { rest += 1 }
        return (String(c[0...(p + 1)]), String(c[rest...]))
    }

    /// One letter for a file's status, and its tone: add | del | mod.
    static func statusBadge(_ status: String) -> (letter: String, tone: String) {
        switch status {
        case "added": return ("A", "add")
        case "deleted": return ("D", "del")
        case "renamed": return ("R", "mod")
        case "copied": return ("C", "mod")
        default: return ("M", "mod")
        }
    }

    /// The button's words (English, the catalog's own: the view shows them through Tr.t) for an action: one word, Discard, for the one that
    /// loses work, in every scope and on every client (what it goes back to is said when it asks). `what`: hunk | lines | file.
    static func actLabel(_ act: String, _ scope: String, _ what: String = "hunk") -> String {
        let noun = what == "lines" ? " lines" : what == "file" ? " file" : ""
        switch act {
        case "stage": return "Stage" + noun
        case "unstage": return "Unstage" + noun
        case "discard": return "Discard" + noun
        default: return act
        }
    }

    /// The comments of a file that sit on none of its rows (their lines left the diff), and (file nil) those of files not in the page.
    static func unplaced(_ page: Page, _ file: String?) -> [Comment] {
        let names = Set(page.files.map { $0.name })
        return page.comments.filter { c in !c.placed && (file == nil ? !names.contains(c.file) : c.file == file) }
    }

    /// Whether two columns fit: under this width a split page is drawn in one column.
    static let splitMinWidth: Double = 720
    static func effectiveMode(_ pref: String, _ width: Double) -> String {
        pref == "split" && width >= splitMinWidth ? "split" : "unified"
    }

    /// The lines of context a person may ask for: 3, 10, 25, or the whole file.
    static let contexts = [3, 10, 25, 100000]
    static func wholeFile(_ context: Int) -> Bool { context > 25 }
}

private extension KeyedDecodingContainer {
    func rvStr(_ k: Key) -> String { (try? decode(String.self, forKey: k)) ?? "" }
    func rvInt(_ k: Key) -> Int {
        if let v = try? decode(Int.self, forKey: k) { return v }
        if let d = try? decode(Double.self, forKey: k), d.isFinite { return Int(d) }
        return 0
    }
    func rvBool(_ k: Key) -> Bool { (try? decode(Bool.self, forKey: k)) ?? false }
}
