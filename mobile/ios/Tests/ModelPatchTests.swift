// HeldModel against test/mobile/model_patch_cases.json (the hub's own model frames and patches, written by native/host/src/wire/bytepatch.rs; Android's and
// the web's tests read it too). Compiled with Plot.swift outside the app: scripts/mobile/ios-unit-tests.sh. The table's path is the first argument.
import Foundation

var failed = 0, passed = 0
func check(_ ok: Bool, _ name: String) { if ok { passed += 1 } else { failed += 1; print("FAIL \(name)") } }
let path = CommandLine.arguments.count > 1 ? CommandLine.arguments[1] : "model_patch_cases.json"
guard let table = FileManager.default.contents(atPath: path), let cases = (try? JSONSerialization.jsonObject(with: table)) as? [[String: String]] else { print("no table at \(path)"); exit(2) }
func take(_ h: HeldModel, _ d: Data) -> Data? { h.take(d, Cbor.decode(d) as! [String: Any])?.frame }
check(cases.count >= 3, "the table has cases")
var refused = 0
for c in cases {
    let name = c["name"]!, held = Data(base64Encoded: c["held"]!)!, patch = Data(base64Encoded: c["patch"]!)!, whole = Data(base64Encoded: c["whole"]!)!
    let h = HeldModel()
    check(take(h, patch) == nil, "\(name): nothing held")
    check(take(h, held) == held, "\(name): a whole one as it is")
    check(take(h, patch) == whole, "\(name): put together")
    // not of the one held now: refused, or (a change in place) the same model again
    let again = take(h, patch); if again == nil { refused += 1 }
    check(again == nil || again == whole, "\(name): patched twice")
    check(take(h, whole) == whole, "\(name): the whole again")
    _ = take(h, held)
    _ = h.take(Data([1]), ["key": "2|/p|b", "part": "R1", "mesh": Data(count: 4)])
    check(take(h, patch) == whole, "\(name): a part is not the model")
    _ = h.take(held, ["key": "2|/p|other", "mesh": Data(count: 4)])
    check(take(h, patch) == nil, "\(name): another source's model")
    _ = take(h, held); h.clear()
    check(take(h, patch) == nil, "\(name): cleared")
}
check(refused > 0, "a patch of another model is refused")
print("model patch: \(passed) passed, \(failed) failed")
exit(failed == 0 ? 0 : 1)
