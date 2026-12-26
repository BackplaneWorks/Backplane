// The voice upload loop (Backplane/VoiceUpload.swift) against a stand-in hub, ten times as fast as life: the line's delays, the sound and the hub's limits
// alike. The sound is numbers, never speech. Compiled with that file alone, outside the app: scripts/mobile/ios-unit-tests.sh.
import Foundation

let fast = 10.0
var failed = 0, passed = 0
@MainActor func check(_ ok: Bool, _ name: String, _ got: Any = "") { if ok { passed += 1 } else { failed += 1; print("FAIL \(name): got \(got)") } }
func life(_ s: Double) async { if s > 0 { try? await Task.sleep(nanoseconds: UInt64(s / fast * 1e9)) } }
func beat() -> Double { ProcessInfo.processInfo.systemUptime * fast }
func sound(_ s: Double) -> Data { var d = Data(); for i in 0..<UInt32(s * 8000) { withUnsafeBytes(of: (i &* 2_654_435_761).littleEndian) { d.append(contentsOf: $0) } }; return d }

/// `cut`: from 5 s to 7 s every request breaks, the first half way. `noAnswer`: the sound arrives and the answer does not, the 3rd request and the last. `over`: the session is over after 3 s.
enum Trouble { case none, cut, noAnswer, over }
@MainActor final class Hub {
    let rtt: Double, rate: Double, old: Bool, trouble: Trouble, t0 = beat()
    var got = Data(), stopped: Double?, ended = false, broke = false, requests = 0, tells = 0
    init(rtt: Double = 0, rate: Double = 1e9, old: Bool = false, trouble: Trouble = .none) { self.rtt = rtt; self.rate = rate; self.old = old; self.trouble = trouble }
    /// One request: `old` as every hub before `at` was, else as voice/session.rs answers now.
    func answer(_ query: String, _ body: Data) async -> VoiceUpload.Answer {
        let i = requests; requests += 1; precondition(i < 1000, "requests without end")
        let cut = trouble == .cut && beat() - t0 > 5 && beat() - t0 < 7
        if cut && broke { return .broke(sent: false) }
        await life(2 * rtt); let end = query.contains("&end=1")
        // a stop closes the sound 3 s later; a request that began before is still taken
        let closed = ended || stopped.map { beat() - $0 > 3 } == true, over = trouble == .over && beat() - t0 > 3
        await life(rtt + Double(body.count) / rate); if end { check(stopped != nil, "the end before the stop: always on would listen again") }
        let at = Int(query.split(separator: "&").first { $0.hasPrefix("at=") }!.dropFirst(3))!, b = cut ? body.prefix(body.count / 2) : body
        var missed = false
        if !over { let skip = old ? 0 : max(0, min(got.count - at, b.count)); if skip < b.count { if closed { missed = true } else { got.append(b.dropFirst(skip)) } } }
        if end && !cut { ended = true }
        if cut || trouble == .noAnswer && (i == 2 || end && !broke) { broke = true; return .broke(sent: true) }
        return over ? .got(status: 404, has: nil) : old ? .got(status: 200, has: nil) : .got(status: missed ? 409 : 200, has: got.count)
    }
}
struct Told { var got: Data, lost: Int, over: Bool, late: Double }
@MainActor func dictate(_ secs: Double, _ h: Hub) async -> Told {
    var lost: Int?, over = false; let all = sound(secs)
    let u = VoiceUpload(patience: .init(last: 3, deaf: 0.5, again: 0.025, address: 0.8), post: h.answer, tell: { h.tells += 1; h.stopped = h.stopped ?? beat() }, off: {}, done: { lost = $0; over = $1 })
    u.start(); u.address(); var i = 0
    while i < all.count { let n = min(6400, all.count - i); await life(h.t0 + Double(i + n) / 32_000 - beat()); u.add(all.subdata(in: i..<i + n)); i += n }
    let t = beat(); u.end(); while (lost == nil || h.tells == 0) && beat() - t < 200 { await life(0.02) }
    return Told(got: h.got, lost: lost ?? -1, over: over, late: beat() - t)
}
@MainActor func one(_ u: VoiceUpload, _ over: () -> Bool) async { let t = beat(); while !over() && beat() - t < 50 { await life(0.02) } }

/// The cases wait most of the time, so they run side by side.
var jobs: [Task<Void, Never>] = []
@MainActor func job(_ f: @escaping @MainActor () async -> Void) { jobs.append(Task { await f() }) }

for old in [false, true] {
    for (rtt, secs) in [(0.12, 15.0), (0.2, 15.0), (0.2, 60.0)] {
        job { let h = Hub(rtt: rtt, old: old), t = await dictate(secs, h)
        check(t.got == sound(secs) && t.lost == 0 && h.tells == 1 && t.late < 6, "a long round trip loses nothing: \(rtt) s, \(secs) s, old \(old)", (t.got.count, t.lost, h.tells, t.late)) }
    }
    job { let t = await dictate(15, Hub(rtt: 0.1, rate: 16_000, old: old)); check(t.got == sound(15) && t.lost == 0 && t.late > 10, "a line slower than speech gets it all there, old \(old)", (t.got.count, t.lost, t.late)) }
    job {
        let t = await dictate(15, Hub(rtt: 0.05, old: old, trouble: .cut)), all = sound(15)
        if !old { check(t.got == all && t.lost == 0, "a line cut for two seconds", (t.got.count, t.lost)) } else {
            // an older hub cannot say what it heard of the request that broke: that one is not sent again, and the person is told
            let k = zip(t.got, all).prefix { $0 == $1 }.count, gap = all.count - t.got.count
            check(gap > 0 && t.got.dropFirst(k) == all.dropFirst(k + gap) && t.lost >= gap && t.lost < all.count / 4, "one gap, nothing twice", (t.lost, gap))
        }
    }
    job { let h = Hub(old: old, trouble: .noAnswer), t = await dictate(6, h); check(t.got == sound(6) && (t.lost > 0) == old && h.tells == 1, "an answer that never came puts nothing in twice, old \(old)", (t.got.count, t.lost, h.tells)) }
    job { let h = Hub(old: old), t = await dictate(6, h); check(t.got == sound(6) && h.requests <= 31, "a quick line: a request per 200 ms, old \(old)", h.requests) }
    job { // the end comes while the loop sleeps for want of sound. One that slept on would be late every time, a pause of the test only makes some late: the quickest of five
        var quickest = 99.0
        for _ in 0..<5 {
            let h = Hub(old: old); var over = false; let u = VoiceUpload(post: h.answer, tell: { h.stopped = beat() }, off: {}, done: { _, _ in over = true })
            u.add(sound(0.2)); u.address(); u.start(); await one(u) { h.got.count == 6400 }; await life(0.5); let t = beat(); u.end(); await one(u) { over }; quickest = min(quickest, beat() - t)
        }
        check(quickest < 1.5, "the end at once, old \(old)", quickest)
    }
    job { // half of a sample at the end must not turn into empty requests without a pause (an older hub answers each "ok")
        let h = Hub(old: old), all = sound(1) + [7]; var lost: Int?
        let u = VoiceUpload(post: h.answer, tell: { h.stopped = beat() }, off: {}, done: { l, _ in lost = l }); u.add(all); u.end(); u.address(); u.start(); await one(u) { lost != nil }
        check(lost == 0 && h.got == all && h.requests == 1, "half a sample at the end is the end, old \(old)", (h.requests, lost ?? -1))
    }
}
// the hub's answer ends the session while exactly `waits` bytes are unsent or in flight: by amount, not by the clock, so a pause of the test changes nothing
for (waits, want) in [(6400, 0), (VoiceUpload.last - 2, 0), (VoiceUpload.last, VoiceUpload.last), (96_000, 96_000)] {
    job { var n = 0, lost: Int?, over = false; weak var up: VoiceUpload?
    let u = VoiceUpload(post: { _, b in n += 1; up?.add(Data(count: n == 1 ? 6400 : waits - b.count)); return n == 1 ? .got(status: 200, has: b.count) : .got(status: 404, has: nil) }, tell: nil, off: {}, done: { lost = $0; over = $1 })
    up = u; u.add(Data(count: 6400)); u.address(); u.start(); await one(u) { lost != nil }
    check(lost == want && over && n == 2, "what was on its way as the hub ended it is no loss, a second or more is: \(waits)", (lost ?? -1, over, n)) }
}
job { let h = Hub(rtt: 1, trouble: .over), t = await dictate(6, h); check(t.lost > 0 && t.over && h.tells == 1, "a session that ended under it is said", (t.lost, t.over, h.tells)) }
job {
    let t0 = beat(); var off: Double?, lost: Int?
    let u = VoiceUpload(patience: .init(last: 1.5, deaf: 0.3, again: 0.025), post: { _, _ in .broke(sent: false) }, tell: nil, off: { off = off ?? beat() - t0 }, done: { l, _ in lost = l })
    u.add(sound(2)); u.end(); u.address(); u.start(); await one(u) { lost != nil }
    check(lost == 64_000 && (off ?? 99) < 10, "with no way through the microphone goes off before the last try", (lost ?? -1, off ?? -1))
}
// the hub ended the session itself: what was just on its way is no loss, a queue is
for (n, want) in [(6000, 0), (64_000, 64_000)] {
    job { var lost: Int?; let u = VoiceUpload(post: { _, _ in await life(0.5); return .broke(sent: false) }, tell: nil, off: {}, done: { l, _ in lost = l })
    u.add(Data(count: n)); u.address(); u.start(); await life(1); u.close(); await one(u) { lost != nil }
    check(lost == want, "the hub ends the session with \(n) waiting", lost ?? -1) }
}
// the connection is gone: a request that a dead line swallowed comes back much later, and nobody hears of it
for (ended, late) in [(true, VoiceUpload.Answer.broke(sent: true)), (false, .broke(sent: true)), (true, .got(status: 404, has: nil))] {
    job { var said = 0, requests = 0, back = false, line: CheckedContinuation<Void, Never>?
    let u = VoiceUpload(patience: .init(deaf: 0, again: 0.02), post: { _, _ in requests += 1; await withCheckedContinuation { line = $0 }; back = true; return late }, tell: { said += 1 }, off: { said += 1 }, done: { _, _ in said += 1 })
    u.add(sound(2)); u.address(); if ended { u.end() }; u.start(); while line == nil { await life(0.02) }; let before = said; u.drop(); line?.resume(); await one(u) { back }; await life(1.5)
    check(back && requests == 1 && said == before, "an upload let go says nothing later, ended \(ended)", (requests, said, before)) }
}
do { // always-on starts again when the hub has no session for this phone and no last words are on their way
    var s = HubSession(); check(s.free(sending: false) && !s.free(sending: true), "last words on their way")
    s.view("a", on: true); s.view("b", on: false); check(!s.free(sending: false), "another thread's view"); s.view("a", on: false); check(s.free(sending: false), "its own view")
    s.view("a", on: true); s.view("a", on: false); s.view("b", on: true); check(!s.free(sending: false), "it went to another thread");
    check(s.ask == nil, "nothing to ask"); s.gone(); check(!s.free(sending: false) && s.ask == "b", "the hub may still have it")
    s.asked("b", on: true); s.asked("a", on: false); check(!s.free(sending: false), "still on"); s.asked("b", on: false); check(s.free(sending: false) && s.ask == nil, "the hub ended it")
    s.gone(); check(s.free(sending: false), "there was none"); s.view("c", on: true); s.asked("c", on: false); check(s.ask == nil && !s.free(sending: false), "a new one, on this connection")
}
do { // the last request waits until the hub has the stop
    var order: [String] = [], over = false
    let u = VoiceUpload(post: { q, _ in order.append(q.hasSuffix("&end=1") ? "end" : "sound"); return .got(status: 200, has: 6400) }, tell: { order.append("stop"); await life(0.3); order.append("told") }, off: {}, done: { _, _ in over = true })
    u.add(sound(0.2)); u.end(); u.address(); u.start(); await one(u) { over }; check(order == ["stop", "told", "end"], "the stop before the end", order)
}
// back after a lost connection: the phone stops its own old session, and nobody else's
for (there, want) in [(true, ["&at=4000000000", "stop", "&at=4000000000&end=1"]), (false, ["&at=4000000000"])] {
    var did: [String] = []; await HubSession.endOld(post: { did.append($0); return there }, stop: { did.append("stop") }); check(did == want, "its old session, there \(there)", did)
}
do { // the line fell and the button was pressed to stop: that press starts nothing, the next one does
    var l = LateStop(); check(!l.takes("a", now: 0.5), "nothing fell")
    l.off("a", now: 10); check(!l.takes("b", now: 10.1), "another thread"); check(l.takes("a", now: 10.9), "the stop that came late"); check(!l.takes("a", now: 10.95), "pressed again it starts")
    l.off("a", now: 20); check(!l.takes("a", now: 21), "a second later it starts")
}
for j in jobs { await j.value }
print("\(passed) passed, \(failed) failed"); exit(failed == 0 ? 0 : 1)
