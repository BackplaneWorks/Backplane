import Foundation

// swiftc FileFetch.swift DataLinkGrammar.swift main.swift (scripts/mobile/ios-unit-tests.sh): which link is a file to download, its address, and how a stopped download goes on
var failed = 0
func check(_ ok: Bool, _ what: String) { if !ok { failed += 1; print("FAIL", what) } }
let oldPreview = Data([1]), replacement = Data([2])
check(FileFetch.refreshed(oldPreview, with: replacement) == replacement, "new image or PDF replaces old bytes")
check(FileFetch.refreshed(oldPreview, with: nil) == oldPreview, "failed refresh leaves the preview mounted")
check(FileFetch.refreshed(nil, with: nil) == nil, "failed first read has no preview")
func editableFile(_ sha: String, binary: Bool = false, truncated: Bool = false) -> Bool {
    DFileLoaded(text: "a", sha: sha, binary: binary, truncated: truncated).editable
}
check(!editableFile("") && !editableFile("v", binary: true) && !editableFile("v", truncated: true), "preview alone cannot be edited")
check(editableFile("v"), "complete version can be edited")
var version: DFileLoaded? = DFileLoaded(text: "old", sha: "a", binary: false, truncated: false)
var buffer = "old"
let updated = DFileLoaded(text: "new", sha: "b", binary: false, truncated: false)
check(version?.hasEdits(buffer) == false, "clean editor reloads")
check(DFileLoaded.apply(updated, preview: "old", loaded: &version, text: &buffer) && buffer == "new" && version?.sha == "b", "changed version replaces clean text and SHA")
check(!DFileLoaded.apply(nil, preview: "old", loaded: &version, text: &buffer) && buffer == "new" && version?.sha == "b", "failed reload reports failure and keeps text and SHA")
buffer = "draft"
check(version?.hasEdits(buffer) == true, "unsaved editor skips reload")
for (binary, truncated) in [(true, false), (false, true), (false, false)] {
    let file = DFileLoaded(text: "loaded", sha: "v", binary: binary, truncated: truncated)
    check(file.display("preview") == (binary || truncated ? "preview" : "loaded"), "read-only replies keep the preview as the clean baseline")
}
let tok = "0123456789abcdef0123456789abcdef0123456789abcdef"
let files = [DFileLink(path: "/home/user/p/mfg/gerbers.zip", name: "gerbers.zip", size: 123, open: "download"), DFileLink(path: "~/p/board.kicad_pcb", name: "board.kicad_pcb", size: 9, open: "view"), DFileLink(path: "/home/user/p/docs/My Doc.pdf", name: "My Doc.pdf", size: 456, open: "view")]
func kinds(_ t: String) -> [String] { dLinkRuns(t).compactMap { run in run.url.map { u in (dPathFrom(u).map { "path:" + $0 } ?? u.absoluteString) + "|" + run.text } } }

let pendingSave = FileSubmission(text: "first")
check(!pendingSave.isCurrent("first plus more") && pendingSave.text == "first", "typing during save stays unsaved")
check(pendingSave.isCurrent("first"), "unchanged buffer is saved")

// shares
check(FileFetch.shareRoute("/s/\(tok)/gerbers.zip") == "/s/\(tok)/gerbers.zip", "share")
check(FileFetch.shareRoute("/s/\(tok)/POWER_TEST.md?inline=1#top") == "/s/\(tok)/POWER_TEST.md", "share strips query and fragment")
check(FileFetch.shareRoute("/s/\(tok)/my%20case.step") == "/s/\(tok)/my%20case.step", "share, encoded name")
check(FileFetch.shareRoute("/s/short/gerbers.zip") == nil, "short token")
check(FileFetch.shareRoute("/s/\(tok)/a/b.zip") == nil, "a folder in the name")
for bad in ["..\\..\\file?path=%2Fx", "..", ".", "a\\b", "%zz", "a b", "?b", "#b"] { check(FileFetch.shareRoute("/s/\(tok)/\(bad)") == nil, "not a share: \(bad)") }
// a query or a fragment after the name is dropped, never sent: the route is the name alone
for cut in ["a?b", "a#b", "a?path=%2Fx#L3"] { check(FileFetch.shareRoute("/s/\(tok)/\(cut)") == "/s/\(tok)/a", "query and fragment dropped: \(cut)") }
check(FileFetch.isShare("/s/\(tok)/a.zip") && !FileFetch.isShare("/file"), "is share")
let base = URL(string: "http://h:3787/")!
check(FileFetch.url(base: base, route: "/s/\(tok)/my%20case.step")?.absoluteString == "http://h:3787/s/\(tok)/my%20case.step", "share url kept as written \(String(describing: FileFetch.url(base: base, route: "/s/\(tok)/my%20case.step")))")
check(FileFetch.url(base: base, route: "/s/\(tok)/..") == nil, "no share url for ..")
check(FileFetch.url(base: URL(string: "http://h:3787/?path=%2Fa%20b")!, route: "/file")?.absoluteString == "http://h:3787/file?path=%2Fa%20b", "file url")
check(kinds("get /s/\(tok)/my%20case.step.") == ["path:/s/\(tok)/my%20case.step|/s/\(tok)/my%20case.step"], "share in text \(kinds("get /s/\(tok)/my%20case.step."))")
check(kinds("(/s/\(tok)/README)") == ["path:/s/\(tok)/README|/s/\(tok)/README"], "share without an extension \(kinds("(/s/\(tok)/README)"))")
// a Cloud Hub's base carries the path it is mounted at on its Enterprise server: routes go under it
let cloud = URL(string: "https://ent.example.com/v1/relay/hub/0b0e4c2a-1111-4222-8333-444455556666/?path=%2Fa%20b")!
check(FileFetch.url(base: cloud, route: "/file")?.absoluteString == "https://ent.example.com/v1/relay/hub/0b0e4c2a-1111-4222-8333-444455556666/file?path=%2Fa%20b", "file url under a mount \(String(describing: FileFetch.url(base: cloud, route: "/file")))")
check(FileFetch.url(base: cloud, route: "/s/\(tok)/my%20case.step")?.path == "/v1/relay/hub/0b0e4c2a-1111-4222-8333-444455556666/s/\(tok)/my case.step", "share url under a mount")
check(FileFetch.shareName("/s/\(tok)/my%20case.step") == "my case.step", "share name")
check(FileFetch.safeName("a/b") == "a_b" && FileFetch.safeName("..") == "download", "safe name")

check(FileFetch.clipboardName("take 2.mp4", path: "/uploads/123-take 2.mp4") == "take 2.mp4", "clipboard display name")
check(FileFetch.clipboardName("", path: "C:\\media\\sound.wav") == "sound.wav", "remote clipboard basename")
check(FileFetch.clipboardName("../..", path: "/x") == "download", "no clipboard traversal")

// a tapped path finds its file
check(FileFetch.find("/home/user/p/mfg/gerbers.zip", in: files)?.name == "gerbers.zip", "find")
check(FileFetch.find("file:///home/user/p/mfg/gerbers.zip", in: files)?.name == "gerbers.zip", "find file://")
check(FileFetch.find("file:///home/user/p/docs/My%20Doc.pdf", in: files)?.name == "My Doc.pdf", "find file:// encoded")
check(FileFetch.find("file://localhost/home/user/p/docs/My%20Doc.pdf#page=2", in: files)?.name == "My Doc.pdf", "find file:// localhost fragment")
check(FileFetch.find("~/p/board.kicad_pcb:12", in: files)?.name == "board.kicad_pcb", "find with line")
check(FileFetch.find("~/p/board.kicad_pcb:3:4", in: files)?.name == "board.kicad_pcb", "find with line and column")
check(FileFetch.find("/home/user/p/mfg/gerbers.zip#L4-L9", in: files)?.name == "gerbers.zip", "find with anchor")
check(FileFetch.find("sandbox:/home/user/p/mfg/gerbers.zip", in: files)?.name == "gerbers.zip", "find sandbox:")
check(FileFetch.find("sandbox:///home/user/p/docs/My%20Doc.pdf", in: files)?.name == "My Doc.pdf", "find sandbox:/// encoded")
check(FileFetch.find("/home/user/p/mfg/other.zip", in: files) == nil && FileFetch.find("mfg/gerbers.zip", in: files) == nil, "no file")

// the address
check(FileFetch.fileQuery(path: "/a b.zip", thread: "t12") == [URLQueryItem(name: "path", value: "/a b.zip")], "own thread")
check(FileFetch.fileQuery(path: "~/x.zip", thread: "desk~t9") == [URLQueryItem(name: "path", value: "~/x.zip"), URLQueryItem(name: "thread", value: "desk~t9")], "far thread")

// an entry's files on the wire
let j = #"{"path":"/x/y.zip","name":"y.zip","size":104857600,"project":"pa","absPath":"/real/x/y.zip"}"#
let f = try! JSONDecoder().decode(DFileLink.self, from: Data(j.utf8))
check(f == DFileLink(path: "/x/y.zip", name: "y.zip", size: 104857600, open: "download", project: "pa", absPath: "/real/x/y.zip"), "decode \(f)")
check(FileFetch.find("/real/x/y.zip", in: [f])?.project == "pa", "find by absPath")

let downloadA = DownloadSource(hub: "A"), downloadB = DownloadSource(hub: "B")
let queryA = FileFetch.fileQuery(path: "board.pdf", thread: "t")
check(downloadA.key("/file", queryA) != downloadB.key("/file", queryA), "separate rows and partial files on two hubs")
check(downloadA.accepts("A") && !downloadA.accepts("B") && !downloadA.accepts(""), "retry only on the original hub")

// resume planning
check(FileFetch.ask(have: 0, etag: "\"1-2\"").isEmpty, "nothing yet")
check(FileFetch.ask(have: 500, etag: "").isEmpty, "no tag: the start again")
check(FileFetch.ask(have: 500, etag: "\"64-abc\"") == ["Range": "bytes=500-", "If-Range": "\"64-abc\""], "the rest")
check(FileFetch.step(code: 206, have: 500, contentRange: "bytes 500-104857599/104857600", contentLength: 104857100) == .write(from: 500, total: 104857600), "206 appends")
check(FileFetch.step(code: 206, have: 500, contentRange: "bytes 0-99/100", contentLength: 100) == .again, "206 that does not join")
check(FileFetch.step(code: 206, have: 500, contentRange: nil, contentLength: 100) == .again, "206 without a range")
check(FileFetch.step(code: 200, have: 500, contentRange: nil, contentLength: 2048) == .write(from: 0, total: 2048), "200 restarts")
check(FileFetch.step(code: 416, have: 2048, contentRange: "bytes */2048", contentLength: 0) == .done, "416: already whole")
check(FileFetch.step(code: 416, have: 4096, contentRange: "bytes */2048", contentLength: 0) == .again, "416: no good")
check(FileFetch.step(code: 403, have: 0, contentRange: nil, contentLength: 23, body: "that file is not shared\n") == .fail("that file is not shared"), "403 words")
check(FileFetch.step(code: 502, have: 0, contentRange: nil, contentLength: 0) == .fail("HTTP 502"), "no words")
check(FileFetch.complete(have: 100, total: 100) && !FileFetch.complete(have: 99, total: 100) && !FileFetch.complete(have: 100, total: -1), "complete")
check(FileFetch.backoff(1) == 1 && FileFetch.backoff(2) == 2 && FileFetch.backoff(9) == 30, "backoff")

// self-contained HTML report preview policy (#2433)
check(DHTMLReportPreview.isHTMLPath("reports/board.html") && DHTMLReportPreview.isHTMLPath("VIEW.HTM") && !DHTMLReportPreview.isHTMLPath("readme.md"), "html ext check")
let sampleHTML = Data("<!doctype html><html><HEAD><title>R</title></HEAD><body><script>1+1</script></body></html>".utf8)
check(DHTMLReportPreview.isPreviewable(path: "report.html", data: sampleHTML), "previewable html")
check(!DHTMLReportPreview.isPreviewable(path: "report.html", data: Data([0, 1, 2])), "reject NUL bytes")
check(!DHTMLReportPreview.isPreviewable(path: "report.html", data: Data(repeating: 65, count: DHTMLReportPreview.maxBytes + 1)), "reject >8MB html")
check(!DHTMLReportPreview.separatePreview(path: "a.html", data: sampleHTML, line: 0, requested: true), "Preview keeps the source editor mounted")
check(DHTMLReportPreview.separatePreview(path: "a.html", data: Data(repeating: 65, count: 200_000), line: 0, requested: true), "large HTML has a standalone preview")
let isolated = DHTMLReportPreview.isolatedHTML(from: sampleHTML)
check(isolated.hasPrefix("<!doctype html>\n\(DHTMLReportPreview.cspMeta)\n<html><HEAD>"), "CSP injected right after the doctype")
let noHead = DHTMLReportPreview.isolatedHTML(from: Data("<div>hi</div>".utf8))
check(noHead.hasPrefix(DHTMLReportPreview.cspMeta), "CSP prepended when no doctype")
// the policy comes before any script the file holds, wherever the file puts its <head> (or a decoy one)
func cspFirst(_ html: String) -> Bool {
    let out = DHTMLReportPreview.isolatedHTML(from: Data(html.utf8))
    guard let csp = out.range(of: DHTMLReportPreview.cspMeta) else { return false }
    if let script = out.range(of: "<script", options: .caseInsensitive), script.lowerBound < csp.lowerBound { return false }
    return out.components(separatedBy: DHTMLReportPreview.cspMeta).count == 2
}
check(cspFirst("<!DOCTYPE html><html><script>fetch('https://example.com')</script><head><title>R</title></head><body></body></html>"), "script before <head> is still after the CSP")
check(cspFirst("<script>1</script><!doctype html><head></head>"), "script before a late doctype is still after the CSP")
check(cspFirst("<!-- <head> --><script>1</script><html><head></head></html>"), "decoy <head> in a comment does not move the CSP")
check(cspFirst("\u{FEFF}  <!doctype html>\n<html><body><script>1</script></body></html>"), "BOM and leading space before the doctype")
check(DHTMLReportPreview.allowsNavigation(url: nil) && DHTMLReportPreview.allowsNavigation(url: URL(string: "about:blank")), "allow initial about:blank")
check(!DHTMLReportPreview.allowsNavigation(url: URL(string: "https://example.com")) && !DHTMLReportPreview.allowsNavigation(url: URL(string: "file:///etc/passwd")), "block external and file navigations")

if failed == 0 { print("file fetch: ok") }
exit(failed == 0 ? 0 : 1)
