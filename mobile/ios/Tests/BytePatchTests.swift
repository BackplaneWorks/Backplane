// BytePatch against test/mobile/byte_patch_cases.json (written by the hub's own test, native/host/src/wire/bytepatch.rs; Android's BytePatchTest reads it
// too). Compiled with Backplane/BytePatch.swift alone, outside the app: scripts/mobile/ios-unit-tests.sh. The table's path is the first argument.
import Foundation

var failed = 0, passed = 0
func check(_ ok: Bool, _ name: String) { if ok { passed += 1 } else { failed += 1; print("FAIL \(name)") } }
let path = CommandLine.arguments.count > 1 ? CommandLine.arguments[1] : "byte_patch_cases.json"
guard let table = FileManager.default.contents(atPath: path), let cases = (try? JSONSerialization.jsonObject(with: table)) as? [[String: Any]] else { print("no table at \(path)"); exit(2) }
func utf(_ s: String) -> Data { Data(s.utf8) }

check(cases.count >= 6, "the table has cases")
for c in cases {
    let name = c["name"] as! String, r = c["reply"] as! [String: Any], held = utf(c["held"] as! String)
    check(BytePatch.id(held) == r["from"] as! String, "\(name): the held text's name")
    check(BytePatch.apply(held, r["patch"] as! [Any], r["hash"] as! String) == utf(c["whole"] as! String), "\(name): the whole text")
}

do { // bytes cut anywhere, the ends, nothing
    let held = utf("näher 漢"), n = held.count
    var new = held; new[2] = 0x62
    check(BytePatch.apply(held, [0, 2, Data([0x62]), 3, n - 3], BytePatch.id(new)) == new, "a cut inside a character")
    check(BytePatch.apply(held, [0, n], BytePatch.id(held)) == held, "all of it")
    check(BytePatch.apply(held, [], BytePatch.id(Data())) == Data(), "nothing")
    check(BytePatch.apply(held, ["a", 0, n], BytePatch.id(utf("a") + held)) == utf("a") + held, "new at the front")
    let slice = (utf("xx") + held).dropFirst(2)
    check(BytePatch.apply(slice, [0, n], BytePatch.id(held)) == held, "held bytes that do not start at 0")
}
do { // no patch of these bytes
    let held = utf("0123456789"), h = BytePatch.id(held)
    let bad: [[Any]] = [[0, 11], [-1, 5], [0, -1], [11, 0], [3], [3, "x"], [NSNull()], [Int.max, Int.max]]
    for b in bad { check(BytePatch.apply(held, b, h) == nil, "refused: \(b)") }
    check(BytePatch.apply(held, [0, 9], h) == nil, "another hash")
}

/// A hub that answers from a list, and what it was asked.
@MainActor final class Hub {
    let says: [String]; var asked: [String] = []
    init(_ s: String...) { says = s }
    func ask(_ have: String) async throws -> Data {
        let t = says[asked.count]; asked.append(have)
        return BytePatch.result(utf("{\"t\":\"reply\",\"id\":\(asked.count),\"ok\":true,\"result\":\(t)}"), id: asked.count)!
    }
}
let one = "{\"sections\":[{\"id\":\"needs\",\"title\":\"Näher dran\"}],\"tabs\":[]}", two = "{\"sections\":[{\"id\":\"needs\",\"title\":\"Weiter weg\"}],\"tabs\":[]}"
let n1 = BytePatch.id(utf(one)), n2 = BytePatch.id(utf(two))
func patch(_ hash: String) -> String {
    let end = "\"}],\"tabs\":[]}".utf8.count, all = one.utf8.count
    return "{\"from\":\"\(n1)\",\"hash\":\"\(hash)\",\"patch\":[0,\(all - end - "Näher dran".utf8.count),\"Weiter weg\",\(all - end),\(end)]}"
}
do { // the second read is a patch of the first
    let hub = Hub(one, patch(n2), two), h = HeldReply()
    let a = try await h.read(hub.ask), b = try await h.read(hub.ask); _ = try await h.read(hub.ask)
    check(a == utf(one) && b == utf(two), "read whole, then patched")
    check(hub.asked == ["", n1, n2], "each read names what is held: \(hub.asked)")
}
do { // a patch that does not fit: the whole, once
    let hub = Hub(one, patch("0123456789abcdef"), two, two), h = HeldReply()
    _ = try await h.read(hub.ask); let b = try await h.read(hub.ask); _ = try await h.read(hub.ask)
    check(b == utf(two), "the whole after a patch that does not fit")
    check(hub.asked == ["", n1, "", n2], "asked again once: \(hub.asked)")
}
do { // a hub that only sends patches is not asked for ever
    let hub = Hub(patch(n2), patch(n2)), h = HeldReply()
    check((try? await h.read(hub.ask)) == nil && hub.asked == ["", ""], "a patch of nothing: \(hub.asked)")
}
do { // an older hub knows no `have`: the whole each time
    let hub = Hub(one, two), h = HeldReply()
    _ = try await h.read(hub.ask); let b = try await h.read(hub.ask)
    check(b == utf(two) && hub.asked == ["", n1], "an older hub: \(hub.asked)")
}
check(BytePatch.result(utf("{\"id\":1,\"t\":\"reply\",\"ok\":true,\"result\":{}}"), id: 1) == nil, "a frame of another form")
check(BytePatch.result(utf("{\"t\":\"reply\",\"id\":2,\"ok\":true,\"result\":{}}"), id: 1) == nil, "another call's frame")

func sliced(_ json: String) -> Data? {
    let bytes = utf(json)
    let reply = try! JSONSerialization.jsonObject(with: bytes) as! [String: Any]
    return BytePatch.objectResult(bytes, id: 7, reply: reply)
}
let body = #"{"entries":[{"text":"🐈 } \"/"}],"next":null}"#
check(sliced("{\"t\":\"reply\",\"id\":7,\"ok\":true,\"result\":\(body)}") == utf(body), "exact nested object")
check(sliced(#"{"t":"reply","id":7,"ok":true,"result":{},"more":1}"#) == nil, "metadata after the result falls back")
check(sliced(#"{"t":"reply","id":7,"ok":true,"result":null}"#) == nil, "keep null handling")
check(sliced(#"{"id":7,"t":"reply","ok":true,"result":{}}"#) == nil, "other field order falls back")

print("byte patch: \(passed) passed, \(failed) failed")
exit(failed == 0 ? 0 : 1)
