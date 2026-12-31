// Tr (the catalog's ICU subset and the English-to-key match) against hand-made messages and the real catalogs. Compiled with Shared/Tr.swift and
// Shared/TrCatalog.swift alone, outside the app: scripts/mobile/ios-unit-tests.sh.
import Foundation

var failed = 0, passed = 0
func check(_ ok: Bool, _ name: String, _ got: Any) { if ok { passed += 1 } else { failed += 1; print("FAIL \(name): got \(got)") } }
func r(_ m: String, _ a: [String: String] = [:], _ tag: String = "en") -> String { Tr.render(TrParse.message(m), a, tag) }

// the very first use, from eight threads at once: words by key and by their English
do {
    let lock = NSLock(); var wrong: [String] = []
    DispatchQueue.concurrentPerform(iterations: 8) { i in
        let a = Tr.table.nodes("files.changed", ["en", "ja"][i % 2]).map { Tr.render($0, ["n": "\(i + 2)"], "ja") } ?? "", b = Tr.translate("\(i + 2) files changed", to: "ja") ?? ""
        if a != ["\(i + 2) files changed", "変更ファイル\(i + 2)件"][i % 2] || b != "変更ファイル\(i + 2)件" { lock.lock(); wrong.append(a + " " + b); lock.unlock() }
    }
    check(wrong.isEmpty, "eight threads at the first use", wrong)
}

// the ICU subset
check(r("Plain") == "Plain", "plain", r("Plain"))
check(r("\\sa\\nb\\\\c") == " a\nb\\c", "escapes", r("\\sa\\nb\\\\c"))
check(r("Delete {title}?", ["title": "x"]) == "Delete x?", "argument", "")
check(r("{title}", [:]) == "{title}", "a missing argument shows its name", r("{title}"))
check(r("{n, number} lines", ["n": "12345"]) == "12,345 lines", "number", r("{n, number} lines", ["n": "12345"]))
let files = "{n, plural, =0 {No files changed} one {# file changed} other {# files changed}}"
check(r(files, ["n": "0"]) == "No files changed", "plural =0", r(files, ["n": "0"]))
check(r(files, ["n": "1"]) == "1 file changed", "plural one", r(files, ["n": "1"]))
check(r(files, ["n": "1200"]) == "1,200 files changed", "plural other", r(files, ["n": "1200"]))
check(r("{n, plural, one {# 件} other {# 件s}}", ["n": "1"], "ja") == "1 件s", "Japanese has no one", r("{n, plural, one {# 件} other {# 件s}}", ["n": "1"], "ja"))
let who = "{who, select, you {You} agent {Agent} other {Someone}}"
check(r(who, ["who": "agent"]) == "Agent" && r(who, ["who": "zz"]) == "Someone", "select", "")
check(r("{a, select, x {{n, plural, one {# x} other {# xs}}} other {none}}", ["a": "x", "n": "2"]) == "2 xs", "nested", "")
check(r("Create ''{name}'' here", ["name": "p"]) == "Create 'p' here", "'' is an apostrophe", r("Create ''{name}'' here", ["name": "p"]))
check(r("don't '{x}' '#'", [:]) == "don't {x} #", "quoting", r("don't '{x}' '#'"))
check(r("# outside", [:]) == "# outside", "# outside a plural", "")
check(Tr.number("-1234567") == "-1,234,567" && Tr.number("abc") == "abc", "grouping", Tr.number("-1234567"))

// the language and its setting
check(Tr.resolve("auto", preferred: ["ja-JP", "en-US"]) == "ja", "auto, Japanese first", "")
check(Tr.resolve("auto", preferred: ["en-US", "ja-JP"]) == "en", "auto, English first", "")
check(Tr.resolve("auto", preferred: []) == "en", "auto, nothing", "")
check(Tr.resolve("ja", preferred: ["en"]) == "ja" && Tr.resolve("en", preferred: ["ja"]) == "en", "chosen", "")
check(Tr.resolve("auto", preferred: ["es-MX", "en-US"]) == "es" && Tr.resolve("es", preferred: ["ja"]) == "es" && Tr.resolve("en", preferred: ["es"]) == "en", "Spanish", "")

// the real catalogs: every message renders whole in both languages
var bad: [String] = []
for (key, e) in Tr.table.byKey {
    var args: [String: String] = [:]
    for n in TrParse.variants(e.en, fixed: [:], hashArg: nil).flatMap(\.parts) { if case .cap(let a, _) = n { args[a] = "2" } }
    for (tag, m) in [("en", e.en), ("ja", e.ja), ("es", e.es)] {
        let out = Tr.render(m, args.merging(["plural": "other"]) { a, _ in a }, tag)
        if out.contains("{") && !out.contains("{}") && !key.hasPrefix("i18n.") { bad.append("\(tag) \(key): \(out)") }
    }
}
check(bad.isEmpty, "every message renders without a hole", bad.prefix(5))
check(Tr.table.byKey.count > 1000, "the catalog loaded", Tr.table.byKey.count)

// the templates looked at for a text are enough: the first of ALL of them that fits is the one found
bad = []
for (i, tpl) in Tr.messages.templates.enumerated() {
    let text = tpl.parts.map { p -> String in switch p { case .lit(let s): s; case .cap(_, let num): num ? "42" : ["U3", "a new board"][i % 2] } }.joined()
    let scalars = Array(text.unicodeScalars)
    let first = Tr.messages.exact[text] ?? Tr.messages.templates.first { t in
        guard t.anchor.isEmpty || text.contains(t.anchor) else { return false }
        var caps = t.fixed
        return Tr.fit(t.parts, 0, scalars, 0, &caps, joins: t.parts.contains { if case .lit(let s) = $0 { s.contains(" · ") } else { false } })
    }?.key
    if Tr.match(text)?.key != first { bad.append("\(text): \(Tr.match(text)?.key ?? "nil"), not \(first ?? "nil")") }
}
check(bad.isEmpty && Tr.messages.templates.count > 1000, "the first template that fits", bad.prefix(5))
let order = Tr.messages.templates
check(zip(order, order.dropFirst()).allSatisfy { $0.weight > $1.weight || ($0.weight == $1.weight && Tr.table.row($0.key)! <= Tr.table.row($1.key)!) }, "the most specific first, equal ones in the catalog's order", "")

// English to Japanese
Tr.lang = "en"
check(Tr.t("Cancel") == "Cancel", "English is unchanged", Tr.t("Cancel"))
check(Tr.k("common.cancel") == "Cancel", "by key, English", Tr.k("common.cancel"))
Tr.lang = "ja"
check(Tr.k("common.cancel") == "キャンセル", "by key, Japanese", Tr.k("common.cancel"))
check(Tr.k("no.such.key") == "no.such.key", "an unknown key", "")
check(Tr.t("Cancel") == "キャンセル", "exact", Tr.t("Cancel"))
check(Tr.t("3 files changed") == "変更ファイル3件", "plural template", Tr.t("3 files changed"))
check(Tr.t("1 file changed") == "変更ファイル1件", "plural one", Tr.t("1 file changed"))
check(Tr.t("No files changed") == "変更なし", "plural =0", Tr.t("No files changed"))
check(Tr.t("1,234 files changed") == "変更ファイル1,234件", "a grouped number", Tr.t("1,234 files changed"))
check(Tr.t("Agent") != "Agent", "select branch", Tr.t("Agent"))
check(Tr.t("12 tool calls").hasPrefix("ツール呼び出し12"), "a select beside a count", Tr.t("12 tool calls"))
check(Tr.t("Delete board.kicad_pcb?") == Tr.thread_delete_ask(title: "board.kicad_pcb"), "a text hole", Tr.t("Delete board.kicad_pcb?"))
check(Tr.t("Create project 'demo' here") == "ここにプロジェクト「demo」を作成", "apostrophes in a template", Tr.t("Create project 'demo' here"))
check(Tr.t(" · 1–20 of 300") == "・300件中1–20件", "leading space", Tr.t(" · 1–20 of 300"))
// (the pieces' own Japanese is the catalog's: more than one key says "{n} tool calls")
let joined = Tr.t("3 tool calls · Read, Edit · 2 design changes")
check(joined.hasPrefix("ツール呼び出し3") && joined.contains(" · Read, Edit · ") && joined.hasSuffix("設計変更2件"), "pieces joined by ·", joined)
check(Tr.t("my file · other words") == "my file · other words", "pieces none of which is the catalog's", "")
check(Tr.t("Unable to decode model — previous saved revision shown") == Tr.ios_plot_previous(why: Tr.k("ios.plot.undecodable")), "a hole that is a catalog message is translated too", Tr.t("Unable to decode model — previous saved revision shown"))
check(Tr.thread_count(n: 4) == "スレッド4件", "typed function", Tr.thread_count(n: 4))
for s in ["board.kicad_pcb", "I changed the footprint of U3.", "", "src/main.rs", "https://example.com", "7", "Fix the bug in parse()"] {
    check(Tr.t(s) == s, "unknown text unchanged: \(s)", Tr.t(s))
}
check(Tr.t("files changed") == "files changed", "a template needs its hole", Tr.t("files changed"))
check(Tr.t("x files changed") == "x files changed", "a number hole takes digits only", Tr.t("x files changed"))
check(Tr.match("3 files changed")?.key == "files.changed" && Tr.match("3 files changed")?.args["n"] == "3", "match", Tr.match("3 files changed") as Any)

// the hub's machine and queue words (feature machines, the queue strip, the find bar)
check(Tr.t("runs on desktop") == "desktopで実行", "a machine's runs line", Tr.t("runs on desktop"))
check(Tr.t("New thread on desktop (away)") == "desktopに新しいスレッド（応答なし）", "the longer template wins", Tr.t("New thread on desktop (away)"))
check(Tr.t("New thread on desktop") == "desktopに新しいスレッド", "new thread on a machine", Tr.t("New thread on desktop"))
check(Tr.t("3 of 12+") == "12+件中3件目", "the find count", Tr.t("3 of 12+"))
check(Tr.t("Queued") == "待機中" && Tr.t("Unsent") == "未送信", "queue tags", Tr.t("Unsent"))
check(Tr.t("fix the board (goes with the next message)") == "fix the board（次のメッセージと一緒に送られます）", "a handoff row", Tr.t("fix the board (goes with the next message)"))
check(Tr.ios_machine_away(label: "desktop") == "desktop · 応答なし", "away", Tr.ios_machine_away(label: "desktop"))

// the cache follows the language
check(Tr.t("Cancel") == "キャンセル", "cached", "")
Tr.lang = "en"
check(Tr.t("Cancel") == "Cancel" && Tr.t("3 files changed") == "3 files changed", "a language change clears the cache", Tr.t("Cancel"))

// A machine and thread named like catalog messages stay as written, even across a language change.
for (tag, expected) in [("en", "‹ Moved from Home · Cancel"), ("ja", "‹ Homeから移動 · Cancel"), ("es", "‹ Movido desde Home · Cancel")] {
    Tr.lang = tag
    let moved = Tr.mobile_handoff_moved(machine: "Home", title: "Cancel")
    check(moved == expected, "moved thread in \(tag)", moved)
}

// the fleet bar's lines (docs/PHONE-DATA.md, Fleet): every key the hub can send has words in each language with every value in place
let fleetArgs: [String: String] = ["current": "2", "total": "3", "version": "0.18.2", "next": "Laptop", "machine": "Laptop", "until": "14:02", "this": "0.18.1", "min": "0.18.3"]
for tag in ["en", "es", "ja"] {
    Tr.lang = tag
    for k in ["fleet.current", "fleet.rolling", "fleet.draining", "fleet.away.behind", "fleet.probation", "fleet.soak", "fleet.standby.lagging", "fleet.refused.log.too.new", "fleet.refused.log.too.new.generic", "fleet.machine.current", "fleet.machine.older", "fleet.machine.draining", "fleet.machine.away", "fleet.local.behind", "fleet.machine.unknown"] {
        let line = Tr.f(k, fleetArgs)
        check(line != k && !line.contains("{"), "fleet line \(tag) \(k)", line)
    }
}
Tr.lang = "en"
check(Tr.f("fleet.rolling", fleetArgs) == "2 of 3 machines on 0.18.2 \u{b7} Laptop is on an older version", "fleet.rolling in English", Tr.f("fleet.rolling", fleetArgs))
check(Tr.f("fleet.away.behind", ["machine": "Laptop"]).contains("{"), "a fleet line with a missing value keeps its brace (the app then draws nothing)", Tr.f("fleet.away.behind", ["machine": "Laptop"]))

// the second-machine prompt (docs/PHONE-DATA.md): its sentence, with the break between its two sentences, its buttons and its hint
let promptArgs = ["bot": "Bub", "home": "hub-a", "machine": "hub-b"]
check(Tr.said("prompt.second.machine", promptArgs) == "Bub already lives on hub-a.\nAllow Bub to run builds and tools on hub-b?", "the prompt in English", Tr.said("prompt.second.machine", promptArgs) ?? "nil")
check(Tr.said("prompt.second.machine.allow") == "Allow" && Tr.said("prompt.second.machine.skip") == "Not now", "the prompt's buttons", "")
check(Tr.said("prompt.second.machine.settings.hint") == "You can change this later in Settings, Machines.", "the prompt's hint", Tr.said("prompt.second.machine.settings.hint") ?? "nil")
check(Tr.said("prompt.second.machine", ["bot": "Bub", "home": "hub-a"]) == nil && Tr.f("prompt.second.machine", ["bot": "Bub", "home": "hub-a"]).contains("{machine}"), "a prompt with a missing value keeps its brace: nothing is drawn", Tr.f("prompt.second.machine", ["bot": "Bub", "home": "hub-a"]))
check(Tr.said("prompt.no.such.key", promptArgs) == nil && Tr.said("") == nil, "a key with no words draws nothing", "")
for tag in ["en", "es", "ja"] {
    Tr.lang = tag
    let line = Tr.said("prompt.second.machine", promptArgs) ?? ""
    check(line.components(separatedBy: "\n").count == 2 && line.contains("Bub") && line.contains("hub-a") && line.contains("hub-b"), "the prompt \(tag): two sentences, every name", line)
    for k in ["prompt.second.machine.allow", "prompt.second.machine.skip", "prompt.second.machine.settings.hint"] { check(Tr.said(k) != nil, "prompt words \(tag) \(k)", "") }
}
Tr.lang = "ja"
check(Tr.said("prompt.second.machine.allow") == "許可" && Tr.said("prompt.second.machine.skip") == "今はしない", "the prompt's buttons in Japanese", "")
Tr.lang = "en"

// money the hub sends as minor units (maybe a fraction of one): the phone writes it, and never rounds $0.018 to $0.02
let us = Locale(identifier: "en_US"), jp = Locale(identifier: "ja_JP"), es = Locale(identifier: "es_ES"), mx = Locale(identifier: "es_MX")
check(Tr.money(minor: 1.8, currency: "USD", locale: us) == "$0.018", "1.8 minor units of USD", Tr.money(minor: 1.8, currency: "USD", locale: us))
check(Tr.money(minor: 1314, currency: "USD", locale: us) == "$13.14", "1314 minor units of USD", Tr.money(minor: 1314, currency: "USD", locale: us))
check(Tr.money(minor: 1.85, currency: "USD", locale: us) == "$0.0185", "a finer fraction keeps its digits", Tr.money(minor: 1.85, currency: "USD", locale: us))
check(Tr.money(minor: 1.0 / 3.0, currency: "USD", locale: us) == "$0.00333", "at most three digits more", Tr.money(minor: 1.0 / 3.0, currency: "USD", locale: us))
check(Tr.money(minor: 2, currency: "USD", locale: us) == "$0.02" && Tr.money(minor: 0, currency: "USD", locale: us) == "$0.00", "whole cents keep two digits", Tr.money(minor: 2, currency: "USD", locale: us))
check(Tr.money(minor: 123456, currency: "USD", locale: us) == "$1,234.56", "grouped", Tr.money(minor: 123456, currency: "USD", locale: us))
check(Tr.money(minor: 1.8, currency: "USD", locale: jp) == "$0.018" && Tr.money(minor: 1314, currency: "USD", locale: jp) == "$13.14", "USD in Japanese", Tr.money(minor: 1.8, currency: "USD", locale: jp) + " " + Tr.money(minor: 1314, currency: "USD", locale: jp))
check(Tr.money(minor: 1314, currency: "JPY", locale: jp).hasSuffix("1,314") && !Tr.money(minor: 1314, currency: "JPY", locale: jp).contains("."), "yen has no smaller unit", Tr.money(minor: 1314, currency: "JPY", locale: jp))
let esHour = Tr.money(minor: 1.8, currency: "USD", locale: es), esMonth = Tr.money(minor: 1314, currency: "USD", locale: es)
check(esHour.contains("0,018") && esHour.contains("$") && esMonth.contains("13,14"), "USD in Spanish (Spain): a decimal comma", esHour + " | " + esMonth)
check(Tr.money(minor: 1.8, currency: "USD", locale: mx).contains("0.018"), "USD in Spanish (Mexico): a decimal point", Tr.money(minor: 1.8, currency: "USD", locale: mx))
check(Tr.money(minor: 1314, currency: "EUR", locale: us) == "€13.14" && Tr.money(minor: 1314, currency: "", locale: us) == "$13.14", "another currency; none named is USD", Tr.money(minor: 1314, currency: "EUR", locale: us))

// the Cloud VM's price line: specs and prices, then who bills, broken where the catalog breaks it
func costLine(_ tag: String, _ loc: Locale, _ drop: String = "") -> String? {
    Tr.lang = tag
    var a = ["plan": "Small", "cpu": "2", "memory": "4 GB", "hourly": Tr.money(minor: 1.8, currency: "USD", locale: loc), "monthly": Tr.money(minor: 1314, currency: "USD", locale: loc)]
    a[drop] = nil
    return Tr.said("onboard.cloud.cost.summary", a)
}
check(costLine("en", us) == "Small \u{b7} 2 CPU \u{b7} 4 GB \u{b7} $0.018 an hour, about $13.14 a month\nBilled by your hosting provider, not Backplane", "the cost line in English", costLine("en", us) ?? "nil")
check(costLine("ja", jp) == "Small \u{b7} 2 CPU \u{b7} 4 GB \u{b7} 1 時間 $0.018、月額約 $13.14\n請求は Backplane ではなくホスティング事業者から届きます", "the cost line in Japanese", costLine("ja", jp) ?? "nil")
let esLine = costLine("es", es) ?? ""
check(esLine.components(separatedBy: "\n").count == 2 && esLine.contains("0,018") && esLine.contains("13,14") && !esLine.contains("{"), "the cost line in Spanish", esLine)
check(costLine("en", us, "hourly") == nil && costLine("ja", jp, "monthly") == nil, "a cost line with a missing value draws nothing", costLine("en", us, "hourly") ?? "nil")
Tr.lang = "en"
check(Tr.f("onboard.cloud.cost.summary", ["plan": "Small", "cpu": "2", "memory": "4 GB", "monthly": "$13.14"]).contains("{hourly}"), "a card line with a missing value keeps its brace (the app then draws nothing)", Tr.f("onboard.cloud.cost.summary", ["plan": "Small"]))

// a moment that may be days away: the day and the time, in the phone's own form
let moment = 1_796_655_840_000.0, utc = TimeZone(identifier: "UTC")!   // 2026-12-07 15:04 UTC
let now2026 = Date(timeIntervalSince1970: 1_796_655_840.0)
let enWhen = Tr.dateTime(ms: moment, locale: us, timeZone: utc, now: now2026), jaWhen = Tr.dateTime(ms: moment, locale: jp, timeZone: utc, now: now2026), esWhen = Tr.dateTime(ms: moment, locale: es, timeZone: utc, now: now2026)
check(enWhen.contains("Dec 7") && enWhen.contains("3:04") && enWhen.contains("PM") && !enWhen.contains("2026"), "a day and a time in English", enWhen)
check(jaWhen.contains("12月7日") && jaWhen.contains("15:04") && !jaWhen.contains("2026"), "a day and a time in Japanese", jaWhen)
check(esWhen.contains("7 dic") && esWhen.contains("15:04") && !esWhen.contains("2026"), "a day and a time in Spanish", esWhen)

// Year seam: 31 Dec 2026 23:30 America/New_York == 1 Jan 2027 04:30 UTC (still 2026 in NY, already 2027 in UTC)
let ny = TimeZone(identifier: "America/New_York")!
let nowNy2026 = Date(timeIntervalSince1970: 1_798_777_800)
let dec30_2026_ms = 1_798_657_500_000 // 2026-12-30 14:05 EST / 19:05 UTC
let jan01_2027_ms = 1_798_781_400_000 // 2027-01-01 00:30 EST / 05:30 UTC
check(dStampFormat(ms: dec30_2026_ms, lang: "en", timeZone: ny, now: nowNy2026) == "Wed 30 Dec 14:05", "same year in NY has no year", dStampFormat(ms: dec30_2026_ms, lang: "en", timeZone: ny, now: nowNy2026))
check(dStampFormat(ms: jan01_2027_ms, lang: "en", timeZone: ny, now: nowNy2026) == "Fri 1 Jan 2027 00:30", "next year in NY includes year", dStampFormat(ms: jan01_2027_ms, lang: "en", timeZone: ny, now: nowNy2026))
check(dStampFormat(ms: dec30_2026_ms, lang: "en", timeZone: utc, now: nowNy2026) == "Wed 30 Dec 2026 19:05", "same instant in UTC is 2027 so 2026 gets year", dStampFormat(ms: dec30_2026_ms, lang: "en", timeZone: utc, now: nowNy2026))
check(dStampFormat(ms: jan01_2027_ms, lang: "en", timeZone: utc, now: nowNy2026) == "05:30", "same day in UTC is HH:mm", dStampFormat(ms: jan01_2027_ms, lang: "en", timeZone: utc, now: nowNy2026))
check(dStampFormat(ms: jan01_2027_ms, lang: "ja", timeZone: ny, now: nowNy2026).hasPrefix("2027年1月1日("), "ja other year puts year first", dStampFormat(ms: jan01_2027_ms, lang: "ja", timeZone: ny, now: nowNy2026))
check(dStampFormat(ms: jan01_2027_ms, lang: "es", timeZone: ny, now: nowNy2026).contains("2027 00:30"), "es other year includes year", dStampFormat(ms: jan01_2027_ms, lang: "es", timeZone: ny, now: nowNy2026))
check(!Tr.dateTime(ms: Double(dec30_2026_ms), locale: us, timeZone: ny, now: nowNy2026).contains("2026"), "dateTime same year in NY omits year", Tr.dateTime(ms: Double(dec30_2026_ms), locale: us, timeZone: ny, now: nowNy2026))
check(Tr.dateTime(ms: Double(jan01_2027_ms), locale: us, timeZone: ny, now: nowNy2026).contains("2027"), "dateTime other year in NY includes year", Tr.dateTime(ms: Double(jan01_2027_ms), locale: us, timeZone: ny, now: nowNy2026))
check(Tr.dateTime(ms: Double(dec30_2026_ms), locale: us, timeZone: utc, now: nowNy2026).contains("2026"), "dateTime same instant in UTC includes 2026", Tr.dateTime(ms: Double(dec30_2026_ms), locale: us, timeZone: utc, now: nowNy2026))

// Live locale (24-hour clock / region) and system time zone changes flush cached formatters and calendars
check(StampFormatCache.cachedFormatterCount > 0 && StampFormatCache.cachedCalendarCount > 0, "formatters and calendars are cached after formatting", "\(StampFormatCache.cachedFormatterCount)/\(StampFormatCache.cachedCalendarCount)")
NotificationCenter.default.post(name: NSLocale.currentLocaleDidChangeNotification, object: nil)
check(StampFormatCache.cachedFormatterCount == 0 && StampFormatCache.cachedCalendarCount == 0, "currentLocaleDidChangeNotification clears cached formatters and calendars", "\(StampFormatCache.cachedFormatterCount)/\(StampFormatCache.cachedCalendarCount)")
let afterLocaleReset = Tr.dateTime(ms: Double(jan01_2027_ms), locale: us, timeZone: ny, now: nowNy2026)
check(afterLocaleReset.contains("2027") && StampFormatCache.cachedFormatterCount == 1, "formatting after locale change rebuilds cache", afterLocaleReset)
NotificationCenter.default.post(name: .NSSystemTimeZoneDidChange, object: nil)
check(StampFormatCache.cachedFormatterCount == 0 && StampFormatCache.cachedCalendarCount == 0, "NSSystemTimeZoneDidChange clears cached formatters and calendars", "\(StampFormatCache.cachedFormatterCount)/\(StampFormatCache.cachedCalendarCount)")
let afterTzReset = dStampFormat(ms: jan01_2027_ms, lang: "en", timeZone: ny, now: nowNy2026)
check(afterTzReset == "Fri 1 Jan 2027 00:30" && StampFormatCache.cachedFormatterCount == 1, "formatting after time zone change rebuilds cache", afterTzReset)

// Settings, Machines: whether the bot may run builds and tools on a paired machine (the hub's English, the names filled in), and its buttons
let toolsSaid: [(String, String, String)] = [
    ("Bub can run builds and tools on hub-b", "Bub は hub-b でビルドやツールを実行できます", "Bub puede ejecutar compilaciones y herramientas en hub-b"),
    ("Bub cannot run builds and tools on hub-b", "Bub は hub-b でビルドやツールを実行できません", "Bub no puede ejecutar compilaciones y herramientas en hub-b"),
    ("Allowed. You can stop this at any time.", "許可されています。いつでもやめられます。", "Permitido. Puedes dejar de permitirlo cuando quieras."),
    ("Not allowed: what Bub tries to run on hub-b is refused.", "許可されていません：Bub が hub-b で実行しようとするものは拒否されます。", "No permitido: lo que Bub intente ejecutar en hub-b se rechaza."),
    ("Stop allowing", "許可をやめる", "Dejar de permitir"),
    ("Allow", "許可", "Permitir"),
]
for (en, ja, es) in toolsSaid {
    Tr.lang = "en"; check(Tr.t(en) == en, "tools row, English: \(en)", Tr.t(en))
    Tr.lang = "ja"; check(Tr.t(en) == ja, "tools row, Japanese: \(en)", Tr.t(en))
    Tr.lang = "es"; check(Tr.t(en) == es, "tools row, Spanish: \(en)", Tr.t(en))
}
// other names go in as they are (a bot and a machine the person named), and no brace is left
Tr.lang = "ja"
check(Tr.t("Ada Bot can run builds and tools on build box 2") == "Ada Bot は build box 2 でビルドやツールを実行できます", "tools row, names with spaces", Tr.t("Ada Bot can run builds and tools on build box 2"))
check(Tr.t("Not allowed: what Ada Bot tries to run on build box 2 is refused.") == "許可されていません：Ada Bot が build box 2 で実行しようとするものは拒否されます。", "tools note, names with spaces", Tr.t("Not allowed: what Ada Bot tries to run on build box 2 is refused."))
Tr.lang = "en"

print("\(passed) passed, \(failed) failed")
exit(failed == 0 ? 0 : 1)
