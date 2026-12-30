import Foundation

// swiftc DataLinkGrammar.swift main.swift (scripts/mobile/ios-unit-tests.sh)
var failed = 0
func check(_ ok: Bool, _ what: String) { if !ok { failed += 1; print("FAIL", what) } }
let origin = LinkOrigin(hub: "A")
check(origin.accepts("A"), "same hub reconnect resolves the tap")
check(!origin.accepts("B") && !origin.accepts(""), "switching or removing the hub drops the tap and its answer")

func kinds(_ t: String) -> [String] {
    dLinkRuns(t).compactMap { run in run.url.map { u in (dPathFrom(u) != nil ? "path:" + dPathFrom(u)! : u.absoluteString) + "|" + run.text } }
}

check(kinds("see src/x.rs:12 now") == ["path:src/x.rs:12|src/x.rs:12"], "path with line \(kinds("see src/x.rs:12 now"))")
check(kinds("in (src/x.rs).") == ["path:src/x.rs|src/x.rs"], "path in parens")
check(kinds("/home/h/proj/src/a.kt:3:4,") == ["path:/home/h/proj/src/a.kt:3:4|/home/h/proj/src/a.kt:3:4"], "absolute path with line and column")
check(kinds("see README.md.") == ["path:README.md|README.md"], "known file")
check(kinds("src/x.rs#L40-L50") == ["path:src/x.rs#L40-L50|src/x.rs#L40-L50"], "line anchor")
check(kinds("and/or TCP/IP 1/2 e.g. i.e. v1.2.3 a.b") == [], "no prose \(kinds("and/or TCP/IP 1/2 e.g. i.e. v1.2.3 a.b"))")
check(kinds("snake_case_word and foo/bar") == [], "no word")
check(kinds("mail a.b@example.com, ok") == ["mailto:a.b@example.com|a.b@example.com"], "email")
check(kinds("x me@x") == [], "not an email")
check(kinds("call +1 555 123 4567 now") == ["tel:+15551234567|+1 555 123 4567"], "intl phone \(kinds("call +1 555 123 4567 now"))")
check(kinds("call (555) 123-4567.") == ["tel:5551234567|(555) 123-4567"], "nanp phone \(kinds("call (555) 123-4567."))")
check(kinds("ids 1700000000-1 and 20261107") == [], "no number soup")
check(kinds("visit https://example.com/a_(b)). ok") == ["https://example.com/a_(b)|https://example.com/a_(b)"], "web \(kinds("visit https://example.com/a_(b)). ok"))")
check(kinds("(backplane://thread/lab~t9)") == ["backplane://thread/lab~t9|backplane://thread/lab~t9"], "backplane link")
check(kinds("backplane://conv/room%3Aabc") == ["backplane://conv/room%3Aabc|backplane://conv/room%3Aabc"], "conv link")
check(dPathFrom(dPathURL("a b/c.rs:5")!) == "a b/c.rs:5", "path url round trip")
check(dFileURLPath("file:///home/user/proj/docs/Parts%20List.pdf") == "/home/user/proj/docs/Parts List.pdf", "file url spaces")
check(dFileURLPath("file://localhost/home/user/proj/docs/Spec%20Sheet.pdf#page=2") == "/home/user/proj/docs/Spec Sheet.pdf", "file url localhost + page fragment")
check(dFileURLPath("file:///home/user/proj/src/main.rs#L40-L50") == "/home/user/proj/src/main.rs#L40-L50", "file url line anchor")
check(dPathFrom(URL(string: "file:///home/user/proj/docs/Parts%20List.pdf")!) == "/home/user/proj/docs/Parts List.pdf", "dPathFrom file URL")
check(dPathFrom(dLinkURL("file:///home/user/proj/docs/My%20Doc%20(Final).pdf")!) == "/home/user/proj/docs/My Doc (Final).pdf", "dLinkURL file:// with parens")
check(dPathFrom(dLinkURL("<file:///home/user/proj/docs/Parts List.pdf>")!) == "/home/user/proj/docs/Parts List.pdf", "dLinkURL angle-bracket file:// with space")
check(kinds("see file:///home/user/proj/docs/Parts%20List.pdf now") == ["path:/home/user/proj/docs/Parts List.pdf|file:///home/user/proj/docs/Parts%20List.pdf"], "bare file:// in text \(kinds("see file:///home/user/proj/docs/Parts%20List.pdf now"))")
check(dSandboxURLPath("sandbox:/mnt/data/report.pdf") == "/mnt/data/report.pdf", "sandbox url basic")
check(dSandboxURLPath("sandbox:///mnt/data/My%20Report.pdf#L12-L20") == "/mnt/data/My Report.pdf#L12-L20", "sandbox url triple-slash spaces and line anchor")
check(dSandboxURLPath("sandbox:/mnt/data/report.pdf?download=1#page=2") == "/mnt/data/report.pdf", "sandbox url strips query and non-line fragment")
check(dSandboxURLPath("sandbox:relative/report.pdf") == nil, "sandbox url rejects non-rooted path")
check(dPathFrom(URL(string: "sandbox:/mnt/data/report.pdf")!) == "/mnt/data/report.pdf", "dPathFrom sandbox URL")
check(dPathFrom(dLinkURL("sandbox:/mnt/data/My%20Report%20(v2).pdf")!) == "/mnt/data/My Report (v2).pdf", "dLinkURL sandbox:/ with parens")
check(dPathFrom(dLinkURL("sandbox:/mnt/data/report.pdf", allowRelativePaths: false)!) == "/mnt/data/report.pdf", "dLinkURL keeps sandbox:/ when relative paths disallowed")
check(kinds("open sandbox:/mnt/data/report.pdf now") == ["path:/mnt/data/report.pdf|sandbox:/mnt/data/report.pdf"], "bare sandbox:/ in text \(kinds("open sandbox:/mnt/data/report.pdf now"))")
let shareTok = "0123456789abcdef0123456789abcdef0123456789abcdef"
check(dPathFrom(dLinkURL("/s/\(shareTok)/POWER_TEST.md?inline=1")!) == "/s/\(shareTok)/POWER_TEST.md", "dLinkURL share strips query")
check(dPathFrom(dLinkURL("/home/user/My%20Project/.backplane/worktrees/power-test/docs/POWER_TEST.md")!) == "/home/user/My Project/.backplane/worktrees/power-test/docs/POWER_TEST.md", "dLinkURL hub path with %20")
check(dPathFrom(dLinkURL("/home/user/proj/Makefile")!) == "/home/user/proj/Makefile", "dLinkURL extensionless hub path")
// inline /s/ and /blob/ image routes (parity with native/host/src/md/links.rs and web/src/md.ts)
check(dInlineImageRoute("/s/\(shareTok)/chart.png?inline=1") == "/s/\(shareTok)/chart.png", "inline share image route")
check(dInlineImageRoute("/blob/abc123.png") == "/blob/abc123.png", "inline blob image route")
check(dInlineImageRoute("/blob/../secret") == nil, "reject blob traversal")
check(dInlineImageRoute("/home/user/foo.png") == nil, "local path is not hub inline image route")
let segs = dSplitInlineHubImages("See ![chart](/s/\(shareTok)/chart.png?inline=1) and `![code](/blob/no)` and ![b](/blob/abc) now.")
check(segs.count == 5 && !segs[0].isImage && segs[1].isImage && segs[1].alt == "chart" && segs[1].value == "/s/\(shareTok)/chart.png" && !segs[2].isImage && segs[3].isImage && segs[3].value == "/blob/abc" && !segs[4].isImage, "split inline hub images \(segs)")
// cross-project relative file link scoping (allowRelativePaths == false in bots/unbound chats)
func kindsNoRel(_ t: String) -> [String] {
    dLinkRuns(t, allowRelativePaths: false).compactMap { run in run.url.map { u in (dPathFrom(u) != nil ? "path:" + dPathFrom(u)! : u.absoluteString) + "|" + run.text } }
}
check(kindsNoRel("see src/x.rs:12 and README.md now") == [], "relative paths not auto-linked when disallowed")
check(kindsNoRel("see /home/user/proj/a.rs and /s/\(shareTok)/a.md and https://example.com") == [
    "path:/home/user/proj/a.rs|/home/user/proj/a.rs",
    "path:/s/\(shareTok)/a.md|/s/\(shareTok)/a.md",
    "https://example.com|https://example.com",
], "absolute, share, and web links allowed when relative paths disallowed")
check(dLinkURL("src/x.rs", allowRelativePaths: false) == nil, "dLinkURL rejects relative path when disallowed")
check(dLinkURL("./foo.md", allowRelativePaths: false) == nil, "dLinkURL rejects dot-relative path when disallowed")
check(dPathFrom(dLinkURL("/home/user/a.rs", allowRelativePaths: false)!) == "/home/user/a.rs", "dLinkURL keeps absolute path when disallowed")
// a push card's button: outside Backplane (the browser) or the hub's to resolve
check(dPushLinkIsWeb("https://github.com/BackplaneWorks/Backplane/pull/2019"), "a pull request opens in the browser")
check(dPushLinkIsWeb(" http://example.com/a "), "http too, spaces around it or not")
check(dPushLinkIsWeb("mailto:person@example.com"), "an email address")
check(!dPushLinkIsWeb("backplane://thread/t9"), "a thread is the hub's")
check(!dPushLinkIsWeb("backplane://room/r1"), "a room is the hub's")
check(!dPushLinkIsWeb("file:///home/user/p/a.md"), "a file is the hub's")
check(!dPushLinkIsWeb("/home/user/p/a.md"), "a path is the hub's")
check(dLinkFailureNote(target: "/tmp/renders/board.png", reason: "That file is not in this project.") == "board.png: That file is not in this project.", "names failed file with reason")
check(dLinkFailureNote(target: "/tmp/view.html#L12", reason: "") == "view.html: That link does not open here.", "strips anchor and uses fallback reason")
check(dLinkFailureNote(target: "src/main.rs:42", reason: "No such file") == "main.rs: No such file", "strips line suffix")
check(dLinkFailureNote(target: "/tmp/board.png", reason: "Could not open board.png") == "Could not open board.png", "avoids duplicating filename")
// non-full-path explicit markdown links (spaces, fragments, extensionless files, new hardware extensions)
check(dPathFrom(dLinkURL("docs/My%20Spec.md")!) == "docs/My Spec.md", "dLinkURL relative %20 path")
check(dPathFrom(dLinkURL("docs/guide.md#overview")!) == "docs/guide.md", "dLinkURL strips non-line fragment")
check(dPathFrom(dLinkURL("src/main.rs#L42")!) == "src/main.rs#L42", "dLinkURL preserves line anchor")
check(dPathFrom(dLinkURL("../README.md")!) == "../README.md", "dLinkURL parent relative path")
check(dPathFrom(dLinkURL("Makefile")!) == "Makefile", "dLinkURL extensionless filename")
check(dPathFrom(dLinkURL("scripts/build")!) == "scripts/build", "dLinkURL extensionless relative path")
check(dPathFrom(dLinkURL("part.stl")!) == "part.stl", "dLinkURL stl file")
check(dPathFrom(dLinkURL("fab/board.gbr")!) == "fab/board.gbr", "dLinkURL gbr file")
check(dLinkURL("Makefile", allowRelativePaths: false) == nil, "dLinkURL rejects extensionless relative path when disallowed")
check(dLinkURL("#section-heading") == nil, "dLinkURL ignores heading fragment")
check(dLinkURL("javascript:alert(1)") == nil, "dLinkURL rejects javascript scheme")
check(dLinkURL("mailto:user@example.com")?.absoluteString == "mailto:user@example.com", "dLinkURL preserves mailto")
check(dLinkURL("https://example.com/a")?.absoluteString == "https://example.com/a", "dLinkURL preserves https")
check(kinds("print part.stl next") == ["path:part.stl|part.stl"], "bare stl file in text")
check(kinds("check fab/top.gbr now") == ["path:fab/top.gbr|fab/top.gbr"], "relative gbr path in text")
if failed == 0 { print("link grammar: ok") }
exit(failed == 0 ? 0 : 1)
