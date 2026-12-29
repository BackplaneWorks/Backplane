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
print(failed == 0 ? "ok: ref links" : "\(failed) failed"); exit(failed == 0 ? 0 : 1)
