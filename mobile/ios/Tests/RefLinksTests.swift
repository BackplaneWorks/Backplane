import Foundation

// swiftc RefLinks.swift DataLinkGrammar.swift main.swift (scripts/mobile/ios-unit-tests.sh)
var failed = 0
func check(_ ok: Bool, _ what: String) { if !ok { failed += 1; print("FAIL", what) } }
let t = "t1798070661-6620107", uri = "backplane://thread/t1798070661-6620107"
let links = [
    DNamedLink(ref: uri, kind: "thread", text: "%Backplane · KiCad Parity W3", project: "Backplane", state: "ok"),
    DNamedLink(ref: "backplane://thread/lab~t1798070661-1", kind: "thread", text: "Thread on another machine", state: "missing"),
    DNamedLink(ref: "backplane://thread/t1798070661-9", kind: "thread", text: "%Rover · Motor [v2]", project: "Rover", state: "ok", open: "backplane://thread/L~t1798070661-9"),
]
let words: DRefWords = { "\($0)/\($1)/\($2)" }
func md(_ s: String, _ images: [String] = []) -> String { dNameLinks(s, links: links, images: images, words: words) }

for s in [t, "`\(t)`", uri, "[\(t)](\(uri))", "[`\(t)`](\(uri))", "[](\(uri))", "backplane://open?thread=\(t)"] {
    check(md("see \(s).") == "see [%Backplane · KiCad Parity W3](\(uri)).", "named \(s): \(md("see \(s)."))")
}
check(md("**\(t)**") == "**[%Backplane · KiCad Parity W3](\(uri))**", "bold \(md("**\(t)**"))")
check(md("[the run](\(uri)#m2)") == "[%Backplane · the run](\(uri)#m2)", "own words")
check(md("[Backplane parity](\(uri))") == "[Backplane parity](\(uri))", "project once")
check(md("t1798070661-9") == "[%Rover · Motor \\[v2\\]](backplane://thread/L~t1798070661-9)", "far \(md("t1798070661-9"))")
check(md("lab~t1798070661-1") == "[thread/true/true](backplane://thread/lab~t1798070661-1)", "missing")
check(md("r1798070661-1") == "[room/false/false](backplane://room/r1798070661-1)", "no name yet")
for s in ["```\n\(t)\n```", "~~~sh\n\(t)\n~~~", "`cat \(t).log`", "foo-\(t)", "t123-4 git-123", "[a](https://example.com/\(t))", "\\[x](y)", "a * b"] { check(md(s) == s, "kept \(s): \(md(s))") }
let top = "/home/user/top.png"
check(md("![pending: the top side](\(top))", [top]) == "[the top side](\(top))", "pending words")
check(md("![pending](\(top))", [top]) == "[top.png](\(top))", "pending name")
check(md("![x](/s/a.png)", [top]) == "![x](/s/a.png)", "other picture")
let n = dNameText("look at \(t), and /a/b.md", links: links, words: words)
check(n.text == "look at %Backplane · KiCad Parity W3, and /a/b.md", "plain \(n.text)")
check(n.runs.map(\.text) == ["look at ", "%Backplane · KiCad Parity W3", ", and ", "/a/b.md"], "runs \(n.runs.map(\.text))")
check(n.runs[1].url?.absoluteString == uri, "run link")
check(!dNameText("x \(t) y", links: [], words: words).text.contains(t), "no id")
check([0, 1, 5, 90].map(dPictureAgain) == [1, 2, 30, 30], "waits")

let projects = DProjectLinks([("p1", "Backplane"), ("p2", "OpenRF"), ("p3", "OpenRF Tester"),
                              ("p4", "Fiomet"), ("lab~p5", "Industrial PnP"), ("p 6%#", "Encoded"),
                              ("p7", "Ambiguous"), ("p8", "Ambiguous")])
func message(_ text: String) -> String { dNameLinks(text, links: links, projects: projects, words: words) }
func bubble(_ text: String, pills: Set<String> = []) -> DNamedText {
    dNameText(text, links: links, projects: projects, pills: pills, words: words)
}
for (label, id) in [("%Backplane", "p1"), ("%OpenRF Tester", "p3"), ("%openrf-tester", "p3"),
                    ("%fiomet", "p4"), ("%industrial-pnp", "lab~p5"), ("%Encoded", "p%206%25%23")] {
    let dest = "backplane://project/" + id
    let source = "🙂 (\(label)), next"
    check(message(source) == "🙂 ([\(label)](\(dest))), next", "project in Markdown: \(message(source))")
    let sent = bubble(source)
    check(sent.text == source && sent.runs.compactMap(\.url).map(\.absoluteString) == [dest], "sent project: \(source)")
    let run = sent.runs.first { $0.url != nil }
    check(run?.text == label, "whole project name")
    let tap = dLinkSpan(run?.text ?? "", url: run?.url).runs.first?.link
    let route = DLinkTarget.reference(kind: tap?.host ?? "", id: tap?.lastPathComponent ?? "")
    check(route?.kind == .project && route?.id == id.removingPercentEncoding, "bare project tap")
}
for source in ["50%", "100%Backplane", "%Backplane-x", "%Backplane.txt", "%unknown", "%Ambiguous", "https://example.com/%Backplane", "\\%Backplane", "`%Backplane`", "```\n%Backplane\n```", "[%Backplane](https://example.com/a%20b)"] {
    check(message(source) == source, "no project substitution: \(source)")
}

// The same row can be painted before the sidebar arrives, after a rename and on another hub.
var parses = 0
func cachedRow(_ text: String, _ directory: DProjectLinks) -> String? {
    let result = DLinkedCache.value(text, projects: directory) {
        parses += 1
        var out = AttributedString()
        for run in dNameText(text, links: [], projects: directory, words: words).runs {
            out.append(dLinkSpan(run.text, url: run.url))
        }
        return out
    }
    return result.runs.compactMap { $0.link?.absoluteString }.first
}
for (directory, target) in [(DProjectLinks(), nil as String?), (projects, "backplane://project/p1"),
                            (DProjectLinks([("p1", "Renamed")]), nil), (DProjectLinks([("p9", "Backplane")]), "backplane://project/p9")] {
    let before = parses
    for _ in 0..<2 { check(cachedRow("%Backplane", directory) == target, "directory change") }
    check(parses == before + 1, "one parse per directory")
}
let spaced = DProjectLinks([("p0", " off"), ("p1", "off")])
for text in ["100%", "100 %", "50 % off"] {
    let before = parses
    for _ in 0..<2 { check(cachedRow(text, spaced) == nil, "plain percentage: \(text)") }
    check(parses == before + 1, "reuse percentage: \(text)")
    check(dNameLinks(text, links: [], projects: spaced, words: words) == text, "plain Markdown percentage")
}

let cases: [(String, String, String, DLinkTarget.Kind)] = [
    ("%Backplane · Thread Title", "thread", "lab~t1", .thread),
    ("%OpenRF Tester · Room Name", "room", "r1", .room),
    ("%Backplane", "project", "p1", .project),
    ("%Backplane · main.swift", "thread", "t%202%25", .thread)
]
for (label, kind, id, screen) in cases {
    let dest = "backplane://\(kind)/\(id)", source = "[\(label)](\(dest))"
    check(message(source) == source, "no nested project: \(source)")
    let sent = bubble(source, pills: ["%Backplane"])
    check(sent.runs.count == 1 && sent.text == label, "entire label is one target: \(sent.text)")
    let span = dLinkSpan(sent.text, url: sent.runs.first?.url)
    let tap = span.runs.first?.link
    check(tap?.absoluteString == dest && tap == dLinkURL(dest, allowRelativePaths: false), "tap URL: \(source)")
    let route = DLinkTarget.reference(kind: tap?.host ?? "", id: tap?.lastPathComponent ?? "")
    check(route?.kind == screen && route?.id == id.removingPercentEncoding, "tap screen: \(source)")
}
check(bubble("`\(t)`").runs.first?.url?.absoluteString == uri, "quoted thread id")
check(bubble("[%Backplane · Test](backplane://thread/t1798070661-9#m2)").runs.first?.url?.absoluteString
      == "backplane://thread/L~t1798070661-9#m2", "hub target and message fragment")
let mixed = bubble("%Backplane and \(t)", pills: ["%Backplane"])
check(mixed.runs.first?.url == nil && mixed.runs.last?.url?.absoluteString == uri, "only the bare word keeps the hub's pill card")
check(DLinkTarget.reference(kind: "project", id: "p1")?.kind == .project, "project card Open")
check(DLinkTarget.reference(kind: "room", id: "r1", swarm: true)?.swarm == true, "swarm board")
check(DLinkTarget.reference(kind: "project", id: "") == nil, "no empty project route")
print(failed == 0 ? "ok: ref links" : "\(failed) failed"); exit(failed == 0 ? 0 : 1)
