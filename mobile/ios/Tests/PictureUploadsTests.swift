// The picture uploader (Backplane/PictureUploads.swift) against a stand-in hub with a clock of its own: counts only, no waiting. Android:
// PictureUploadsTest.kt, the same cases. Compiled with that file alone, outside the app: scripts/mobile/ios-unit-tests.sh.
import Foundation

var failed = 0, passed = 0
@MainActor func check(_ ok: Bool, _ name: String, _ got: Any = "") { if ok { passed += 1 } else { failed += 1; print("FAIL \(name): got \(got)") } }
struct Broke: Error {}

@MainActor final class Hub {
    let rate: Double; var held: [String: Data] = [:], drops: [String] = [], posts = 0, sent = 0, pauses = 0, biggest = 0, clock = 0.0
    var trouble: (_ post: Int, _ size: Int) -> String = { _, _ in "" }
    init(_ rate: Double = 1_000_000) { self.rate = rate }
    func post(_ u: PictureUpload, _ at: Int, _ piece: Data, _ drop: Bool) async throws -> PictureUploads.Answer {
        precondition(posts < 1000, "requests without end")
        await Task.yield(); if drop { drops.append(u.key); held[u.key] = nil; return .init(status: 200, have: nil) }
        let t = trouble(posts, piece.count); posts += 1; sent += piece.count; biggest = max(biggest, piece.count); clock += 0.03 + Double(piece.count) / rate
        switch t { case "cut": throw Broke(); case "old": return .init(status: 200, have: nil); case "413", "503": return .init(status: Int(t)!, have: nil); default: break }
        var b = held[u.key] ?? Data(); let skip = b.count - at
        if skip >= 0, skip < piece.count { b.append(piece.dropFirst(skip)) }
        held[u.key] = b
        if t == "lost" { throw Broke() }
        return .init(status: 200, have: b.count)
    }
    func uploads() -> PictureUploads {
        var n = -1
        return PictureUploads(line: .init(post: post, pause: { self.pauses += 1; self.clock += $0; await Task.yield() }, now: { self.clock }), hub: { "hub" }, newKey: { n += 1; return "k\(n)" })
    }
}
func picture(_ n: Int, _ seed: UInt32 = 1) -> Data { var x = seed, d = Data(capacity: n); while d.count < n { x = x &* 1_664_525 &+ 1_013_904_223; d.append(UInt8(x >> 24)) }; return d }

Task { @MainActor in
    do { let h = Hub(100_000), ups = h.uploads(), b = picture(3_000_000), u = ups.take("t", [b])[0]; await u.settled()
        check(u.state == .there && h.held["k0"] == b && h.sent == b.count, "whole in pieces", h.sent)
        check(h.biggest <= 420_000 && h.posts <= 12, "a slow line gets pieces of about 4 s", (h.biggest, h.posts)) }
    for kind in ["cut", "lost", "503"] { let h = Hub(), ups = h.uploads(), b = picture(4_000_000); h.trouble = { i, _ in (3...5).contains(i) ? kind : "" }
        let u = ups.take("t", [b])[0]; await u.settled()
        check(u.state == .there && h.held["k0"] == b && h.pauses == 3, "\(kind): goes on from what is there", h.pauses)
        check(h.sent <= b.count + PictureUploads.most, "\(kind): no more than the broken piece twice", h.sent) }
    for kind in ["old", "413"] { let h = Hub(), ups = h.uploads(); h.trouble = { _, _ in kind }
        let u = ups.take("t", [picture(900_000)])[0]; await u.settled(); check(u.state == .refused && h.sent == 0 && h.posts == 1, "\(kind): refused", h.posts) }
    do { let h = Hub(), ups = h.uploads(); h.trouble = { $1 > 0 ? "413" : "" }
        let u = ups.take("t", [picture(900_000)])[0]; await u.settled(); check(u.state == .refused && h.posts == 2, "a proxy's limit is seen at the first piece", h.posts) }
    do { let h = Hub(), ups = h.uploads(), a = picture(600_000, 1), b = picture(600_000, 2)
        ups.draft("t", [a, b]); ups.draft("other", [a]); await Task.yield(); ups.draft("t", [b])
        let u = ups.take("t", [b])[0]; await u.settled(); let o = ups.take("other", [a])[0]; await o.settled()
        check(u.key == "k1" && u.state == .there && o.key == "k2" && o.state == .there && h.drops == ["k0"] && h.held["k0"] == nil, "taken out of the draft", (u.key, o.key, h.drops)) }
    do { let h = Hub(), ups = h.uploads(), a = picture(600_000); ups.draft("t", [a]); await Task.yield()
        let u = ups.take("t", [a])[0]; ups.draft("t", []); await u.settled(); check(u.key == "k0" && u.state == .there && h.drops.isEmpty, "a message keeps its pictures", h.drops)
        ups.release([u]); let v = ups.take("t", [a])[0]; await v.settled(); check(v.key == "k1", "the same photo again is a new one", v.key) }
    do { let h = Hub(), ups = h.uploads(), a = picture(70_000), us = ups.take("t", [a, a]); for u in us { await u.settled() }
        check(us.map(\.key) == ["k0", "k1"] && h.held.count == 2, "the same picture twice is two", us.map(\.key)) }
    do { let h = Hub(), ups = h.uploads(), a = picture(600_000), u = ups.take("t", [a])[0]; await u.settled(); h.held = [:]; ups.again(u); await u.settled()
        check(u.state == .there && h.held["k0"] == a, "up again when the hub lost it") }
    print("picture uploads: \(passed) passed, \(failed) failed"); exit(failed == 0 ? 0 : 1)
}
RunLoop.main.run()
