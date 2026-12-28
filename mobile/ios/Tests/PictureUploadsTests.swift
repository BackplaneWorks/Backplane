// The picture uploader (Backplane/PictureUploads.swift) against a stand-in hub with a clock of its own: counts only, no waiting. Android:
// PictureUploadsTest.kt, the same cases. Compiled with that file alone, outside the app: scripts/mobile/ios-unit-tests.sh.
import Foundation

var failed = 0, passed = 0
@MainActor func check(_ ok: Bool, _ name: String, _ got: Any = "") { if ok { passed += 1 } else { failed += 1; print("FAIL \(name): got \(got)") } }
struct Broke: Error {}

@MainActor final class Hub {
    let rate: Double; var held: [String: Data] = [:], drops: [String] = [], posts = 0, sent = 0, pauses = 0, biggest = 0, clock = 0.0, name = "hub", order: [String] = []
    var bad = ""
    var trouble: (_ post: Int, _ size: Int) -> String = { _, _ in "" }
    init(_ rate: Double = 1_000_000) { self.rate = rate }
    func post(_ u: PictureUpload, _ at: Int, _ piece: Data, _ drop: Bool) async throws -> PictureUploads.Answer {
        precondition(posts < 1000, "requests without end")
        await Task.yield(); if u.hub != name { posts += 1; throw Broke() }
        if drop { drops.append(u.key); held[u.key] = nil; return .init(status: 200, have: nil) }
        if u.key == bad { posts += 1; return .init(status: 500, have: nil) }
        let t = trouble(posts, piece.count); posts += 1; sent += piece.count; biggest = max(biggest, piece.count); clock += 0.03 + Double(piece.count) / rate
        switch t { case "cut": throw Broke(); case "old": return .init(status: 200, have: nil); case "413", "503": return .init(status: Int(t)!, have: nil); default: break }
        var b = held[u.key] ?? Data(); let skip = b.count - at
        if skip >= 0, skip < piece.count { b.append(piece.dropFirst(skip)) }
        held[u.key] = b
        if t == "lost" { throw Broke() }
        if b.count >= u.bytes.count, !order.contains(u.key) { order.append(u.key) }
        return .init(status: 200, have: b.count)
    }
    func uploads() -> PictureUploads {
        var n = -1
        return PictureUploads(line: .init(post: post, pause: { self.pauses += 1; self.clock += $0; await Task.yield() }, now: { self.clock }), hub: { self.name }, newKey: { n += 1; return "k\(n)" })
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
    // a draft of another computer rests and goes on when that one is in use again; nothing waits for it
    do { let h = Hub(), ups = h.uploads(), a = picture(3_000_000, 1), b = picture(600_000, 2)
        ups.draft("t", [a]); while h.held["k0"]?.isEmpty != false { await Task.yield() }
        h.name = "other"; let u = ups.take("t", [b])[0]; await u.settled(); check(u.state == .there && h.held["k1"] == b, "two hubs: the one in use goes", u.state)
        let posts = h.posts; for _ in 0..<50 { await Task.yield() }; check(h.posts == posts && h.held["k0"]!.count < a.count, "two hubs: the other rests", h.posts - posts)
        h.name = "hub"; ups.wake(); let o = ups.take("t", [a])[0]; await o.settled(); check(o.key == "k0" && h.held["k0"] == a && h.sent <= a.count + b.count + PictureUploads.most, "two hubs: it goes on from what is there", h.sent) }
    do { let h = Hub(), ups = h.uploads(), big = picture(6_000_000, 1), c = picture(600_000, 2), b = picture(600_000, 3)
        ups.draft("one", [big, c]); while h.held["k0"]?.isEmpty != false { await Task.yield() }
        await ups.take("two", [b])[0].settled(); for u in ups.take("one", [big, c]) { await u.settled() }
        check(h.order.first == "k2" && h.sent <= 7_200_000, "a sent message goes before drafts", (h.order, h.sent)) }
    do { let h = Hub(), ups = h.uploads(); h.bad = "k0"; let us = ups.take("t", [picture(70_000, 1), picture(600_000, 2)]); await us[1].settled()
        check(us[1].state == .there && us[0].state == .up, "one that fails and fails does not hold the others"); ups.forget("hub") }
    do { let h = Hub(), ups = h.uploads(), u = ups.take("t", [picture(3_000_000)])[0]; await Task.yield(); h.name = "other"; ups.forget("hub"); await u.settled()
        let posts = h.posts; for _ in 0..<20 { await Task.yield() }; check(u.state == .gone && h.posts <= posts + 1, "a forgotten hub ends its uploads", h.posts - posts) }
    // after a start: nothing goes up before the hub has said that a picture is missing; then it goes on from what is there
    do { let h = Hub(), ups = h.uploads(), a = picture(3_000_000, 1), b = picture(600_000, 2); h.held = ["x1": a.prefix(2_000_000), "x2": b]
        let us = ups.restore(hub: "hub", thread: "t", [("x1", "photo-1.jpg", "image/jpeg", a), ("x2", "photo-2.jpg", "image/jpeg", b)])
        for u in us { await u.settled() }; for _ in 0..<20 { await Task.yield() }; check(h.posts == 0 && us.allSatisfy { $0.state == .there }, "kept: the hub is asked first", h.posts)
        us.forEach(ups.again); for u in us { await u.settled() }
        check(h.sent == 1_000_000 && h.held["x1"] == a && us.allSatisfy { $0.state == .there }, "kept: only what was missing", h.sent) }
    // Undo while the picture goes up: the upload ends, the hub drops what it has, and the message that waits hears it
    do { let h = Hub(), ups = h.uploads(), us = ups.take("t", [picture(3_000_000)]); while h.held["k0"]?.isEmpty != false { await Task.yield() }
        ups.stop(us); await us[0].settled(); for _ in 0..<20 { await Task.yield() }; let posts = h.posts; for _ in 0..<20 { await Task.yield() }
        check(us[0].state == .gone && h.drops == ["k0"] && h.posts == posts, "taken back", (h.drops, h.posts - posts)) }
    // two photo messages one behind the other: the second's upload, begun in the draft, goes on while the first is still being sent
    do { let h = Hub(), ups = h.uploads(), a = picture(2_000_000, 1), b = picture(2_000_000, 2); var go = false, out: [String] = [], ended = 0
        let lanes = SendLanes { ended += 1 }
        @MainActor func send(_ p: Data, _ wait: Bool) { ups.draft("t", [p]); lanes.add("t", take: { ups.take("t", [p]) }) { us in for u in us { await u.settled() }; while wait, !go { await Task.yield() }; out.append(us[0].key); ups.release(us) }; ups.draft("t", []) }
        send(a, true); send(b, false); while h.order.count < 2 { await Task.yield() }; check(out.isEmpty && lanes.busy == ["t"], "the second waits for the first", out)
        go = true; while !lanes.busy.isEmpty { await Task.yield() }
        check(out == ["k0", "k1"] && h.sent == a.count + b.count && h.drops.isEmpty && ended == 1, "a second photo message keeps what is up", (out, h.sent, ended)) }
    do { var s = SendAgain(), waits: [Double] = []; while waits.count < 100, let w = s.next() { waits.append(w) }; check(waits.count == SendAgain.tries - 1 && waits.first == 1 && waits.max() == 15, "sending again ends", waits) }
    // the time in the background: one for all messages on their way, given back when the last is posted, or at once when iOS ends it
    do { var begun = 0, ended = 0, over: (@MainActor () -> Void)?
        let awake = AwakeTime { gone in begun += 1; over = gone; return { ended += 1 } }
        awake.want(false); check(begun == 0 && ended == 0, "no time without a sent message")
        awake.want(true); awake.want(true); check(begun == 1 && ended == 0, "once for two messages", begun)
        awake.want(false); awake.want(false); check(ended == 1, "given back once", ended)
        awake.want(true); over?(); check(begun == 2 && ended == 2, "over: given back at once", ended)
        awake.want(false); check(ended == 2, "and not twice", ended); awake.want(true); check(begun == 3, "in front again: asked for again", begun) }
    print("picture uploads: \(passed) passed, \(failed) failed"); exit(failed == 0 ? 0 : 1)
}
RunLoop.main.run()
