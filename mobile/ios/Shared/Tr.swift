import Foundation
import Observation

// The app's words, from the catalogs i18n/en.msg and i18n/ja.msg (TrCatalog.swift, made by scripts/i18n-ios.py).
//   Tr.k("common.cancel")        a message without arguments, by key
//   Tr.thread_count(n: 3)        a message with arguments: a generated function for each such key
//   Tr.t("Cancel")               English text to the language on show: an exact catalog message, or one that fits a templated message
//                                ("3 files changed" fits `{n, plural, one {# file changed} other {# files changed}}`) rendered with what it captured.
//                                Anything else (agent text, file names, what people wrote) comes back unchanged.
// The language is Tr.lang ("en", "ja" or "es"), set at the root from the app's setting. Reading it in a view's body (every Tr call does) is
// what re-renders the view when it changes.
enum Tr {
    /// "en", "ja" or "es": the language the app shows.
    static var lang: String {
        get { TrLang.shared.tag }
        set { if newValue != TrLang.shared.tag { cache.clear(); TrLang.shared.tag = newValue } }
    }

    /// The app's language from the setting: "auto" follows the system.
    static func resolve(_ setting: String, preferred: [String] = Locale.preferredLanguages) -> String {
        if ["en", "ja", "es"].contains(setting) { return setting }
        let p = (preferred.first ?? "en").lowercased()
        return p.hasPrefix("ja") ? "ja" : p.hasPrefix("es") ? "es" : "en"
    }

    /// The locale for dates and numbers the app formats itself.
    static var locale: Locale {
        switch lang {
        case "ja": return Locale(identifier: "ja_JP")
        case "es": return Locale(identifier: "es_ES")
        default:
            let code = Locale.current.language.languageCode?.identifier
            return (code == "ja" || code == "es") ? Locale(identifier: "en_US") : Locale.current
        }
    }

    /// "one" or "other", for the catalog's `{plural, select, one {…} other {…}}` beside a count.
    static func one(_ n: Int) -> String { n == 1 ? "one" : "other" }

    /// A message without arguments; the key itself when the catalog has no such key.
    static func k(_ key: String) -> String {
        guard let m = table.nodes(key, lang) else { return key }
        return render(m, [:], lang)
    }

    /// A message with arguments (numbers as their decimal text).
    static func f(_ key: String, _ args: [String: String]) -> String {
        guard let m = table.nodes(key, lang) else { return key }
        return render(m, args, lang)
    }

    /// English text in the language on show (see the top of this file).
    static func t(_ text: String) -> String {
        let tag = lang
        if tag == "en" || text.isEmpty { return text }
        if let hit = cache.get(text) { return hit }
        let out = translate(text, to: tag) ?? text
        cache.put(text, out)
        return out
    }

    /// The key whose English is this text, or fits it, with what it captured; nil for text the catalog does not have.
    static func match(_ text: String) -> (key: String, args: [String: String])? {
        fitting(text).map { ($0.key, $0.args) }
    }

    /// match, and the names of the text holes it filled (not numbers, not a choice's branch).
    static func fitting(_ text: String) -> (key: String, args: [String: String], holes: [String])? {
        if let key = messages.exact[text] { return (key, [:], []) }
        let may = messages.candidates(text)
        if may.isEmpty { return nil }
        let t = Array(text.unicodeScalars)
        for i in may {
            let tpl = messages.templates[i]
            guard tpl.anchor.isEmpty || text.contains(tpl.anchor) else { continue }
            var caps = tpl.fixed
            // a hole takes no " · " unless the message joins pieces itself: "3 tool calls · Read · 2 design changes" is three pieces, not one long {count}
            let joins = tpl.parts.contains { if case .lit(let s) = $0 { s.contains(" · ") } else { false } }
            if fit(tpl.parts, 0, t, 0, &caps, joins: joins) {
                let holes = tpl.parts.compactMap { p -> String? in if case .cap(let n, false) = p, tpl.fixed[n] == nil { return n }; return nil }
                return (tpl.key, caps, holes)
            }
        }
        return nil
    }

    /// The text in `tag`: the message it is or fits; else, for words joined with " · " (the hub's and the app's rows), each piece the catalog
    /// knows, the rest as it is; nil when nothing in it is the catalog's.
    static func translate(_ text: String, to tag: String) -> String? {
        if text.count > 600 { return nil }
        if let (key, args, holes) = fitting(text), let m = table.nodes(key, tag) {
            // a hole that is itself one of the catalog's plain messages (a state word, a reason) is put in the language too
            var a = args
            for h in holes { if let v = a[h], let k = messages.exact[v], let word = table.nodes(k, tag) { a[h] = render(word, [:], tag) } }
            return render(m, a, tag)
        }
        guard text.contains(" · ") else { return nil }
        let pieces = text.components(separatedBy: " · ")
        let done = pieces.map { translate($0, to: tag) }
        guard done.contains(where: { $0 != nil }) else { return nil }
        return zip(pieces, done).map { $1 ?? $0 }.joined(separator: " · ")
    }

    // MARK: the catalog

    /// Where each message is in the catalog's text. A message is parsed when it is first said, in the language asked for alone, and kept: reading
    /// all of them took a start of the app, a widget and the share window some 70 ms and 9 MB. Any thread may ask.
    final class Table: @unchecked Sendable {
        /// Where each row starts, and the rows by a hash of their key (a row's number + 1; 0 is free).
        private var starts: [Int32] = []
        private var slots: [Int32] = []
        private var parsed: [Int: [TrNode]] = [:]
        private let lock = NSLock()

        init() {
            Table.bytes { b in
                guard let base = b.baseAddress else { return }
                func find(_ c: UInt8, _ from: Int, _ to: Int) -> Int? { memchr(base + from, Int32(c), to - from).map { UnsafeRawPointer($0) - UnsafeRawPointer(base) } }
                var at = 0
                while at < b.count {
                    let end = find(10, at, b.count) ?? b.count
                    // key, English, Japanese, Spanish; a row of another form is not read
                    if let x = find(9, at, end), let y = find(9, x + 1, end), let z = find(9, y + 1, end), find(9, z + 1, end) == nil { starts.append(Int32(at)) }
                    at = end + 1
                }
                var size = 16
                while size < starts.count * 2 { size *= 2 }
                slots = [Int32](repeating: 0, count: size)
                for (i, s) in starts.enumerated() {
                    let from = Int(s), key = UnsafeBufferPointer(rebasing: b[from ..< find(9, from, b.count)!])
                    slots[slot(key, b)] = Int32(i + 1) // (the later of two rows with one key)
                }
            }
        }
        /// The catalog's text as it is in the program, not copied.
        private static func bytes<R>(_ body: (UnsafeBufferPointer<UInt8>) -> R) -> R {
            if let r = catalog.utf8.withContiguousStorageIfAvailable(body) { return r }
            var c = catalog
            return c.withUTF8(body)
        }
        /// The slot of the row with this key, or the free one where it would be.
        private func slot(_ key: UnsafeBufferPointer<UInt8>, _ b: UnsafeBufferPointer<UInt8>) -> Int {
            var h: UInt32 = 0x811c9dc5
            for x in key { h = (h ^ UInt32(x)) &* 0x01000193 }
            var k = Int(h) & (slots.count - 1)
            while slots[k] != 0 {
                let s = Int(starts[Int(slots[k]) - 1])
                if s + key.count < b.count, b[s + key.count] == 9, memcmp(b.baseAddress! + s, key.baseAddress!, key.count) == 0 { break }
                k = (k + 1) & (slots.count - 1)
            }
            return k
        }

        var count: Int { starts.count }
        func row(_ key: String) -> Int? {
            var key = key
            if key.isEmpty { return nil }
            let r = key.withUTF8 { k in Table.bytes { b in Int(slots[slot(k, b)]) } }
            return r == 0 ? nil : r - 1
        }
        /// A row's column as the catalog has it: 0 the key, 1 English, 2 Japanese, 3 Spanish.
        func text(_ row: Int, _ column: Int) -> String {
            Table.bytes { b in
                var from = Int(starts[row]), left = column
                while left > 0 { if b[from] == 9 { left -= 1 }; from += 1 }
                var to = from
                while to < b.count, b[to] != 9, b[to] != 10 { to += 1 }
                return String(decoding: b[from ..< to], as: UTF8.self)
            }
        }
        /// The message of a key in a language; nil when the catalog has no such key.
        func nodes(_ key: String, _ tag: String) -> [TrNode]? {
            guard let row = row(key) else { return nil }
            let column = tag == "ja" ? 2 : tag == "es" ? 3 : 1, id = row * 4 + column
            lock.lock()
            let had = parsed[id]
            lock.unlock()
            if let had { return had }
            let m = TrParse.message(text(row, column))
            lock.lock(); parsed[id] = m; lock.unlock()
            return m
        }

        /// Every message, all parsed: for the tests, which look at each.
        var byKey: [String: Entry] {
            Dictionary((0 ..< count).map { i in (text(i, 0), Entry(en: TrParse.message(text(i, 1)), ja: TrParse.message(text(i, 2)), es: TrParse.message(text(i, 3)))) }, uniquingKeysWith: { $1 })
        }
    }
    struct Entry { let en: [TrNode]; let ja: [TrNode]; let es: [TrNode] }
    static let table = Table()

    struct Template { let key: String; let parts: [TrPart]; let fixed: [String: String]; let anchor: String; let weight: Int }
    /// The English messages, to know a text by: made when Tr.t (not in English), match or fitting first asks.
    struct Messages {
        /// The key of a message without arguments (the first with these words).
        private(set) var exact: [String: String] = [:]
        /// The others in every way they come out, the most specific first: more words of its own; equal ones in the catalog's order.
        private(set) var templates: [Template] = []
        /// Each template under four bytes in a row that every text it fits holds, those few others have where it has a choice; `short`: those with
        /// no four such bytes, looked at for every text.
        private var by4: [UInt32: [Int]] = [:]
        private var short: [Int] = []

        init(_ table: Table) {
            for row in 0 ..< table.count {
                let raw = table.text(row, 1)
                // (most are plain words, which are what the parser makes of them)
                let plain = !raw.utf8.contains { $0 == UInt8(ascii: "{") || $0 == UInt8(ascii: "'") || $0 == UInt8(ascii: "\\") }
                let en = plain ? [.lit(raw)] : TrParse.message(raw)
                if en.allSatisfy({ if case .lit = $0 { true } else { false } }) {
                    let s = en.map { if case .lit(let s) = $0 { s } else { "" } }.joined()
                    if exact[s] == nil { exact[s] = table.text(row, 0) }
                    continue
                }
                add(table.text(row, 0), en)
            }
            // (sort alone promises no order for equal weights)
            templates = templates.enumerated().sorted { ($0.element.weight, $1.offset) > ($1.element.weight, $0.offset) }.map(\.element)
            index()
        }
        private mutating func add(_ key: String, _ en: [TrNode]) {
            for v in TrParse.variants(en, fixed: [:], hashArg: nil) {
                let parts = TrParse.merge(v.parts)
                let lits = parts.compactMap { if case .lit(let s) = $0 { s } else { nil } }
                let words = lits.joined()
                let caps = parts.filter { if case .cap = $0 { true } else { false } }
                if caps.isEmpty {
                    templates.append(Template(key: key, parts: parts, fixed: v.fixed, anchor: words, weight: Int.max))
                    continue
                }
                let letters = words.unicodeScalars.filter { $0.isASCII ? ("a"..."z").contains($0) || ("A"..."Z").contains($0) : CharacterSet.letters.contains($0) }.count
                let textCaps = parts.filter { if case .cap(_, false) = $0 { true } else { false } }.count
                // a template that is mostly a hole would take people's text for a message: it needs words of its own
                let marks = words.unicodeScalars.filter { !CharacterSet.whitespacesAndNewlines.contains($0) }.count
                if letters < 3 && !(textCaps == 0 && letters >= 1) && !(letters >= 1 && marks >= 4) { continue }
                templates.append(Template(key: key, parts: parts, fixed: v.fixed, anchor: lits.max(by: { $0.count < $1.count }) ?? "", weight: words.count))
            }
        }
        private mutating func index() {
            let grams = templates.map { t in t.parts.flatMap { p -> [UInt32] in if case .lit(let s) = p { return Messages.fours(s) }; return [] } }
            var often: [UInt32: Int] = [:]
            for g in grams { for x in g { often[x, default: 0] += 1 } }
            for (i, g) in grams.enumerated() {
                if let rare = g.min(by: { often[$0]! < often[$1]! }) { by4[rare, default: []].append(i) } else { short.append(i) }
            }
        }
        private static func fours(_ s: String) -> [UInt32] {
            var s = s
            return s.withUTF8 { b in
                guard b.count >= 4 else { return [] }
                var x = UInt32(b[0]) << 16 | UInt32(b[1]) << 8 | UInt32(b[2])
                return (3 ..< b.count).map { x = x << 8 | UInt32(b[$0]); return x }
            }
        }
        /// The templates this text may fit, in their order: every other one has words the text has not.
        func candidates(_ text: String) -> [Int] {
            var found = short
            for x in Messages.fours(text) { if let l = by4[x] { found += l } }
            if found.count == short.count { return found }
            found.sort()
            var out: [Int] = []
            for i in found where out.last != i { out.append(i) }
            return out
        }
    }
    static let messages = Messages(table)

    // MARK: rendering

    static func render(_ nodes: [TrNode], _ args: [String: String], _ tag: String, hash: String? = nil) -> String {
        var out = ""
        for n in nodes {
            switch n {
            case .lit(let s): out += s
            case .arg(let name, let num):
                if let v = args[name] { out += num ? number(v) : v } else { out += "{" + name + "}" }
            case .hash: out += hash.map(number) ?? "#"
            case .choice(let name, let plural, let branches):
                let v = args[name] ?? "other"
                if plural {
                    let n = Int(v.replacingOccurrences(of: ",", with: "")) ?? 0
                    let pick = branches.first { $0.0 == "=\(n)" } ?? branches.first { $0.0 == category(n, tag) } ?? branches.first { $0.0 == "other" }
                    out += render(pick?.1 ?? [], args, tag, hash: v)
                } else {
                    let pick = branches.first { $0.0 == v } ?? branches.first { $0.0 == "other" }
                    out += render(pick?.1 ?? [], args, tag, hash: hash)
                }
            }
        }
        return out
    }

    /// The plural category: English has one and other, Japanese only other.
    static func category(_ n: Int, _ tag: String) -> String { (tag == "en" || tag == "es") && n == 1 ? "one" : "other" }

    /// Grouped digits ("12,345") for a whole number; any other text as it is.
    static func number(_ v: String) -> String {
        let raw = v.replacingOccurrences(of: ",", with: "")
        guard let n = Int(raw) else { return v }
        var digits = String(abs(n)), out = ""
        while digits.count > 3 { out = "," + digits.suffix(3) + out; digits.removeLast(3) }
        return (n < 0 ? "-" : "") + digits + out
    }

    // MARK: values the hub hands over typed (docs/PHONE-DATA.md, "What the hub hands a client to say")

    /// Money the hub sends as minor units of `currency` (cents for USD; maybe fractional: 1.8 is $0.018), as `locale` writes it. A whole
    /// number of minor units keeps the currency's own digits ($13.14, ¥1,314); a fraction of one keeps the digits it needs, at most three more,
    /// so $0.018 is never rounded to $0.02.
    static func money(minor: Double, currency: String, locale: Locale = Tr.locale) -> String {
        let f = NumberFormatter()
        f.locale = locale; f.numberStyle = .currency; f.currencyCode = currency.isEmpty ? "USD" : currency
        let digits = f.maximumFractionDigits   // the currency's own: 2 for USD, 0 for JPY
        var extra = 0, scaled = minor
        while extra < 3, abs(scaled - scaled.rounded()) > 1e-6 { scaled *= 10; extra += 1 }
        f.minimumFractionDigits = digits + extra; f.maximumFractionDigits = digits + extra
        let major = minor / pow(10, Double(digits))
        return f.string(from: NSNumber(value: major)) ?? ""
    }

    /// A moment that may be days away (unix ms): the day and the time, as `locale` writes them ("Dec 7, 3:04 PM", "12月7日 15:04"),
    /// adding the year only when it differs from `now` in `timeZone`.
    static func dateTime(ms: Double, locale: Locale = Tr.locale, timeZone: TimeZone = .current, now: Date = Date()) -> String {
        let d = Date(timeIntervalSince1970: ms / 1000.0)
        return StampFormatCache.formatDateTime(d, locale: locale, timeZone: timeZone, now: now)
    }

    /// A line the hub names by key, with its values: nil for a key this build has no words for and for a line left with an unfilled
    /// `{name}`, so that neither a key nor a brace is ever drawn.
    static func said(_ key: String, _ args: [String: String] = [:]) -> String? {
        guard !key.isEmpty, table.row(key) != nil else { return nil }
        let text = f(key, args)
        return text.isEmpty || text.contains("{") ? nil : text
    }

    // MARK: matching

    /// Does text[ti...] fit parts[pi...]? A hole takes the shortest text that lets the rest fit (a number hole only digits).
    static func fit(_ parts: [TrPart], _ pi: Int, _ t: [Unicode.Scalar], _ ti: Int, _ caps: inout [String: String], joins: Bool = true) -> Bool {
        if pi == parts.count { return ti == t.count }
        switch parts[pi] {
        case .lit(let s):
            let l = Array(s.unicodeScalars)
            guard t.count - ti >= l.count, Array(t[ti..<ti + l.count]) == l else { return false }
            return fit(parts, pi + 1, t, ti + l.count, &caps, joins: joins)
        case .cap(let name, let num):
            var end = ti + 1
            while end <= t.count {
                let piece = String(String.UnicodeScalarView(t[ti..<end]))
                if num, let last = piece.unicodeScalars.last, !(("0"..."9").contains(last) || last == "," || last == "-") { return false }
                if num, !isNumber(piece) { end += 1; continue }
                if !joins, piece.hasSuffix(" · ") { return false }
                if let old = caps[name], old != piece { end += 1; continue }
                let had = caps[name]
                caps[name] = piece
                if fit(parts, pi + 1, t, end, &caps, joins: joins) { return true }
                caps[name] = had
                end += 1
            }
            return false
        }
    }

    static func isNumber(_ s: String) -> Bool {
        !s.isEmpty && s.first != "," && s.last != "," && s.unicodeScalars.allSatisfy { ("0"..."9").contains($0) || $0 == "," || $0 == "-" } && !s.dropFirst().contains("-")
    }

    // MARK: cache

    final class Cache: @unchecked Sendable {
        private var map: [String: String] = [:]
        private let lock = NSLock()
        func get(_ k: String) -> String? { lock.lock(); defer { lock.unlock() }; return map[k] }
        func put(_ k: String, _ v: String) { lock.lock(); defer { lock.unlock() }; if map.count > 4000 { map.removeAll() }; map[k] = v }
        func clear() { lock.lock(); map.removeAll(); lock.unlock() }
    }
    static let cache = Cache()
}

/// The language on show, observed: a view whose body asked Tr for words draws again when it changes.
@Observable
final class TrLang: @unchecked Sendable {
    static let shared = TrLang()
    var tag = "en"
}

indirect enum TrNode: Equatable {
    case lit(String)
    case arg(String, Bool)                       // name, a number
    case hash                                    // the nearest plural's number
    case choice(String, Bool, [(String, [TrNode])]) // name, plural (else select), branches in order

    static func == (a: TrNode, b: TrNode) -> Bool {
        switch (a, b) {
        case (.lit(let x), .lit(let y)): x == y
        case (.arg(let x, let p), .arg(let y, let q)): x == y && p == q
        case (.hash, .hash): true
        case (.choice(let x, let p, let u), .choice(let y, let q, let v)):
            x == y && p == q && u.count == v.count && zip(u, v).allSatisfy { $0.0 == $1.0 && $0.1 == $1.1 }
        default: false
        }
    }
}

enum TrPart: Equatable {
    case lit(String)
    case cap(String, Bool)                       // name, a number
}

/// The catalogs' message syntax (docs/i18n/README.md): `\s` `\n` `\\`, {name}, {n, number}, {n, plural, =0 {…} one {# …} other {…}},
/// {x, select, a {…} other {…}}, and apostrophes that quote before {}#| ('' is an apostrophe).
enum TrParse {
    static func message(_ raw: String) -> [TrNode] {
        let s = Array(unescape(raw))
        var i = 0
        return nodes(s, &i, inPlural: false, depth: 0)
    }

    static func unescape(_ v: String) -> String {
        guard v.contains("\\") else { return v }
        var out = "", esc = false
        for c in v {
            if esc { out.append(c == "s" ? " " : c == "n" ? "\n" : c); esc = false } else if c == "\\" { esc = true } else { out.append(c) }
        }
        return out
    }

    static func nodes(_ s: [Character], _ i: inout Int, inPlural: Bool, depth: Int) -> [TrNode] {
        var out: [TrNode] = [], buf = ""
        func flush() { if !buf.isEmpty { out.append(.lit(buf)); buf = "" } }
        while i < s.count {
            let c = s[i]
            if c == "'" {
                if i + 1 < s.count, s[i + 1] == "'" { buf.append("'"); i += 2; continue }
                if i + 1 < s.count, "{}#|".contains(s[i + 1]) {
                    var j = i + 1
                    while j < s.count {
                        if s[j] == "'" { if j + 1 < s.count, s[j + 1] == "'" { buf.append("'"); j += 2; continue }; break }
                        buf.append(s[j]); j += 1
                    }
                    i = j + 1; continue
                }
                buf.append(c); i += 1; continue
            }
            if c == "}" { if depth > 0 { break }; buf.append(c); i += 1; continue }
            if c == "#", inPlural { flush(); out.append(.hash); i += 1; continue }
            if c == "{" {
                flush(); i += 1
                let name = word(s, &i)
                skip(s, &i)
                if i < s.count, s[i] == "}" { i += 1; out.append(.arg(name, false)); continue }
                if i < s.count, s[i] == "," { i += 1 }
                let kind = word(s, &i)
                skip(s, &i)
                if kind == "number" { if i < s.count, s[i] == "}" { i += 1 }; out.append(.arg(name, true)); continue }
                if i < s.count, s[i] == "," { i += 1 }
                var branches: [(String, [TrNode])] = []
                while true {
                    skip(s, &i)
                    if i >= s.count { break }
                    if s[i] == "}" { i += 1; break }
                    var b = ""
                    while i < s.count, s[i] != "{", !s[i].isWhitespace { b.append(s[i]); i += 1 }
                    skip(s, &i)
                    guard i < s.count, s[i] == "{" else { break }
                    i += 1
                    let sub = nodes(s, &i, inPlural: inPlural || kind == "plural", depth: depth + 1)
                    if i < s.count, s[i] == "}" { i += 1 }
                    branches.append((b, sub))
                }
                out.append(.choice(name, kind == "plural", branches))
                continue
            }
            buf.append(c); i += 1
        }
        flush()
        return out
    }

    static func word(_ s: [Character], _ i: inout Int) -> String {
        skip(s, &i)
        var w = ""
        while i < s.count, s[i].isLetter || s[i].isNumber || s[i] == "_" { w.append(s[i]); i += 1 }
        return w
    }

    static func skip(_ s: [Character], _ i: inout Int) { while i < s.count, s[i].isWhitespace { i += 1 } }

    /// Every way the message can come out in English: its pieces of text and holes, and what each choice was set to.
    struct Variant { var parts: [TrPart]; var fixed: [String: String] }

    static func variants(_ nodes: [TrNode], fixed: [String: String], hashArg: String?) -> [Variant] {
        var acc = [Variant(parts: [], fixed: fixed)]
        for n in nodes {
            switch n {
            case .lit(let s): for i in acc.indices { acc[i].parts.append(.lit(s)) }
            case .arg(let name, let num): for i in acc.indices { acc[i].parts.append(.cap(name, num)) }
            case .hash:
                for i in acc.indices { acc[i].parts.append(hashArg.map { .cap($0, true) } ?? .lit("#")) }
            case .choice(let name, let plural, let branches):
                var next: [Variant] = []
                for v in acc {
                    for (b, sub) in branches {
                        var f = v.fixed
                        if plural {
                            // =N fixes the number; one and other leave it to the # (or to another hole for it)
                            if b.hasPrefix("=") { f[name] = String(b.dropFirst()) } else if b == "one" { f[name] = "1" }
                        } else {
                            if let old = f[name], old != b { continue }
                            f[name] = b
                        }
                        for w in variants(sub, fixed: f, hashArg: plural ? name : hashArg) {
                            next.append(Variant(parts: v.parts + w.parts, fixed: w.fixed))
                        }
                        if next.count > 64 { break }
                    }
                }
                acc = next
            }
        }
        return acc
    }

    /// Neighbouring pieces of text as one.
    static func merge(_ parts: [TrPart]) -> [TrPart] {
        var out: [TrPart] = []
        for p in parts {
            if case .lit(let s) = p, s.isEmpty { continue }
            if case .lit(let s) = p, case .lit(let prev)? = out.last { out[out.count - 1] = .lit(prev + s) } else { out.append(p) }
        }
        return out
    }
}

/// A typed argument in a keyed line from the hub.
struct DPresenceArg: Codable, Hashable {
    let k: String; let text: String?; let number: Int64?
    /// The value as a number, whole or not (money in minor units may be a fraction of one: 1.8).
    let amount: Double?
    /// How the value is written: "" as it is, "time", "datetime", "money" (docs/PHONE-DATA.md).
    let kind: String; let currency: String
    enum CodingKeys: String, CodingKey { case k, v, `as`, currency }
    init(from d: Decoder) throws {
        let c = try d.container(keyedBy: CodingKeys.self)
        k = try c.decode(String.self, forKey: .k); number = try? c.decode(Int64.self, forKey: .v); text = try? c.decode(String.self, forKey: .v)
        kind = (try? c.decode(String.self, forKey: .as)) ?? ""; currency = (try? c.decode(String.self, forKey: .currency)) ?? ""
        // (a typed value that came as the number's text, "1.8", is that number)
        amount = (try? c.decode(Double.self, forKey: .v)) ?? (kind.isEmpty ? nil : text.flatMap { Double($0) })
    }
    func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: CodingKeys.self)
        try c.encode(k, forKey: .k)
        if let text { try c.encode(text, forKey: .v) }
        else if let number { try c.encode(number, forKey: .v) }
        else if let amount { try c.encode(amount, forKey: .v) }
        if !kind.isEmpty { try c.encode(kind, forKey: .as) }
        if !currency.isEmpty { try c.encode(currency, forKey: .currency) }
    }

    /// The value as the catalog takes it: a time as this phone's clock writes it, a day and time and money as its locale does. Nil when the
    /// hub sent none this build can write (the line then keeps its `{name}` and is not drawn).
    var written: String? {
        switch kind {
        case "time":
            guard let ms = amount else { return nil }
            let fmt = DateFormatter(); fmt.timeZone = .current; fmt.dateFormat = "HH:mm"
            return fmt.string(from: Date(timeIntervalSince1970: ms / 1000.0))
        case "datetime": return amount.map { Tr.dateTime(ms: $0) }
        case "money": return amount.map { Tr.money(minor: $0, currency: currency) }
        default:
            if let text { return text }
            if let number { return String(number) }
            return amount.map { String($0) }
        }
    }
    var value: String { written ?? "" }
    /// Localize a wire line only when its values are present.
    static func line(_ key: String, values: [String: String]) -> String? {
        Tr.said(key, values.filter { !$0.value.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty })
    }

    /// The values of a line by name; a value that cannot be written is left out, so its `{name}` stays and the line is not drawn.
    static func vars(_ args: [DPresenceArg]) -> [String: String] {
        Dictionary(args.compactMap { a in a.written.map { (a.k, $0) } }, uniquingKeysWith: { a, _ in a })
    }
}

/// Cached `DateFormatter` and `Calendar` store keyed by `(language/locale, form, timeZone.identifier)` so scrolling 2,000 rows
/// never allocates a `DateFormatter` per row. Cleared on locale (12/24-hour clock, region) and system time zone changes.
enum StampFormatCache {
    private static let lock = NSLock()
    private static var calendars: [String: Calendar] = [:]
    private static var formatters: [String: DateFormatter] = [:]
    private static func clear() {
        lock.lock()
        formatters.removeAll()
        calendars.removeAll()
        lock.unlock()
    }

    private static let observers: [NSObjectProtocol] = {
        let nc = NotificationCenter.default
        return [
            nc.addObserver(forName: NSLocale.currentLocaleDidChangeNotification, object: nil, queue: nil) { _ in clear() },
            nc.addObserver(forName: .NSSystemTimeZoneDidChange, object: nil, queue: nil) { _ in clear() },
        ]
    }()

    static var cachedFormatterCount: Int {
        lock.lock(); defer { lock.unlock() }
        return formatters.count
    }

    static var cachedCalendarCount: Int {
        lock.lock(); defer { lock.unlock() }
        return calendars.count
    }

    private static func calendar(for timeZone: TimeZone) -> Calendar {
        let id = timeZone.identifier
        if let c = calendars[id] { return c }
        var c = Calendar(identifier: .gregorian)
        c.timeZone = timeZone
        calendars[id] = c
        return c
    }

    static func formatDateTime(_ d: Date, locale: Locale, timeZone: TimeZone, now: Date) -> String {
        _ = observers
        lock.lock(); defer { lock.unlock() }
        let cal = calendar(for: timeZone)
        let otherYear = cal.component(.year, from: d) != cal.component(.year, from: now)
        let template = otherYear ? "yMMMdjmm" : "MMMdjmm"
        let key = "dt|\(locale.identifier)|\(template)|\(timeZone.identifier)"
        let f: DateFormatter
        if let existing = formatters[key] {
            f = existing
        } else {
            let made = DateFormatter()
            made.locale = locale
            made.timeZone = timeZone
            made.setLocalizedDateFormatFromTemplate(template)
            formatters[key] = made
            f = made
        }
        return f.string(from: d)
    }

    static func formatStamp(_ d: Date, lang: String, timeZone: TimeZone, now: Date) -> String {
        _ = observers
        lock.lock(); defer { lock.unlock() }
        let cal = calendar(for: timeZone)
        let form: String
        let localeId: String
        let pattern: String
        if cal.isDate(d, inSameDayAs: now) {
            form = "hm"; localeId = ""; pattern = "HH:mm"
        } else {
            let otherYear = cal.component(.year, from: d) != cal.component(.year, from: now)
            if lang == "ja" {
                form = otherYear ? "jay" : "ja"
                localeId = "ja_JP"
                pattern = otherYear ? "yyyy年M月d日(EEE) HH:mm" : "M月d日(EEE) HH:mm"
            } else if lang == "es" {
                form = otherYear ? "esy" : "es"
                localeId = "es_ES"
                pattern = otherYear ? "EEE d MMM yyyy HH:mm" : "EEE d MMM HH:mm"
            } else {
                form = otherYear ? "eny" : "en"
                localeId = "en_US_POSIX"
                pattern = otherYear ? "EEE d MMM yyyy HH:mm" : "EEE d MMM HH:mm"
            }
        }
        let key = "st|\(form)|\(timeZone.identifier)"
        let f: DateFormatter
        if let existing = formatters[key] {
            f = existing
        } else {
            let made = DateFormatter()
            if !localeId.isEmpty { made.locale = Locale(identifier: localeId) }
            made.timeZone = timeZone
            made.dateFormat = pattern
            formatters[key] = made
            f = made
        }
        return f.string(from: d)
    }
}

/// A message's time: the clock today, the day too on another day of the same year, and the year when it differs from `now` in `timeZone`.
func dStampFormat(ms: Int, lang: String = Tr.lang, timeZone: TimeZone = .current, now: Date = Date()) -> String {
    guard ms > 0 else { return "" }
    return StampFormatCache.formatStamp(Date(timeIntervalSince1970: Double(ms) / 1000), lang: lang, timeZone: timeZone, now: now)
}
